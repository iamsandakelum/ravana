//! The game's streaming pager, replaced whole by Ravana's allocator of
//! streamed memory (`ravana_platform::xmem::pager`). Its init reserves one
//! arena of plain game memory and gives it as both of the pager's windows;
//! its map and unmap hand out and take back the arena's memory; a storage
//! read's destination is always its address, never a span of pool pages;
//! and the texture read-back copies whenever a copy is wanted, as the
//! game's own does while its windows differ, the texture's address taken as
//! it is. Texture levels' memory, which the game takes as blocks of the
//! pager's pool past the resource maps, comes from the arena too: its
//! blocks and their release, the question whether a range's pages are
//! busy, and the page commands that would mark pool pages and record their
//! mappings, which do nothing. All or none: every function's start is checked before the first
//! is written over. The write-back of placed chunks' cache lines, which the
//! game runs while its windows are one, as they now are, does nothing: the
//! card reads copies. The pool's charge, through which the mip streaming
//! counts its texture levels, is Ravana's too unless
//! `RAVANA_STREAM_HEADROOM_MB=0`, so texture levels and maps alike may pass
//! the game's budget by the headroom. On unless `RAVANA_STREAM_ARENA=0`,
//! and only beside the card levels and the loaded textures on the card.

use std::sync::OnceLock;

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::resource::tokens;
use ravana_platform::xmem::pager;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::ReadBackCalls;

/// `RAVANA_STREAM_ARENA`: on unless `0`, the arena in the place of the
/// game's streaming pager; `0` leaves the game its own.
static ARENA: Flag = Flag::new("RAVANA_STREAM_ARENA", Rule::OnUnlessZero);

/// Where the replacements find the game's globals and functions, as
/// addresses.
#[derive(Debug)]
struct Game {
    /// Window A's base.
    window_a: usize,
    /// The windows' size.
    window_size: usize,
    /// Window B's base.
    window_b: usize,
    /// The window the boot reserved.
    reserved: usize,
    /// Its size.
    reserved_size: usize,
    /// The functions the read-back calls, as addresses.
    calls: ReadBackCalls,
}

/// The game's globals and functions, from [`install`].
static GAME: OnceLock<Game> = OnceLock::new();

/// A `T` of the game's at `at`.
///
/// # Safety
///
/// `at` holds a `T` the game wrote, readable.
unsafe fn peek<T: Copy>(at: usize) -> T {
    unsafe { std::ptr::with_exposed_provenance::<T>(at).read_unaligned() }
}

/// Writes `value` over the `T` of the game's at `at`.
///
/// # Safety
///
/// `at` holds a `T` of the game's the caller may write.
unsafe fn poke<T>(at: usize, value: T) {
    unsafe { std::ptr::with_exposed_provenance_mut::<T>(at).write_unaligned(value) };
}

/// In the place of the pager's `init(window_size, pool_size)`: the arena,
/// of the window's size or of the window the boot reserved, given as both
/// windows, holding no more than the pool asked for; no pool, no pool view,
/// no copy queue. 0 when the windows are set already or the arena cannot
/// be reserved.
unsafe extern "system" fn init(window_size: u64, pool_size: u64) -> u64 {
    let Some(game) = GAME.get() else {
        return 0;
    };
    if unsafe { peek::<u64>(game.window_a) } != 0 {
        return 0;
    }
    let reserved = unsafe { peek::<u64>(game.reserved) };
    let reserved_size = unsafe { peek::<u64>(game.reserved_size) };
    let size = if reserved != 0 && reserved_size != 0 {
        reserved_size
    } else {
        window_size
    };
    let bytes = usize::try_from(size).unwrap_or(0);
    let Some(arena) = pager::reserve(bytes) else {
        tracing::error!(target: "xmem", size, "the arena of streamed memory could not be reserved; the streaming pager's windows stay unset");
        return 0;
    };
    pager::open(arena, bytes, pool_size);
    ravana_graphics::memory::streamed::arena_span(arena, bytes);
    let at = u64::try_from(arena).unwrap_or(0);
    unsafe { poke(game.window_size, size) };
    unsafe { poke(game.window_b, at) };
    unsafe { poke(game.window_a, at) };
    1
}

/// In the place of the pager's `map(commands, map)`.
unsafe extern "system" fn map(_commands: usize, map: *mut u8) -> u64 {
    u64::from(unsafe { pager::map(map) })
}

/// In the place of the pager's `unmap(commands, map)`.
unsafe extern "system" fn unmap(_commands: usize, map: *mut u8) {
    unsafe { pager::unmap(map) };
}

/// In the place of the pool's `charge(bytes)`: the bytes counted in the
/// pool, past the budget within the headroom.
extern "system" fn charge(bytes: u64) -> u64 {
    u64::from(pager::charge(bytes))
}

/// In the place of the pager's `alloc_block(size)`: a block of the arena.
extern "system" fn alloc_block(size: u64) -> u64 {
    u64::try_from(pager::alloc_block(size)).unwrap_or(0)
}

/// In the place of the pager's `free_block(address, size)`.
extern "system" fn free_block(address: u64, size: u64) {
    pager::free_block(usize::try_from(address).unwrap_or(0), size);
}

/// In the place of the pager's `pages_busy(address, size)`: whether a
/// storage read still writes the range.
extern "system" fn pages_busy(address: u64, size: u64) -> u64 {
    u64::from(pager::busy(usize::try_from(address).unwrap_or(0), size))
}

/// In the place of the pager's page command: nothing, as the arena's
/// blocks stay committed until they go back and nothing is mapped.
extern "system" fn page_command(_commands: usize, _kind: u32, _address: u64, _size: u64) {}

/// In the place of the pager's `span(address, size)`: no span of pool
/// pages, so every storage read names its destination by address.
extern "system" fn span(_address: u64, _size: u64) -> u64 {
    0
}

/// Whether the arena took the pager's place.
static PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the arena took the pager's place.
pub(crate) fn arena_placed() -> bool {
    PLACED.load(std::sync::atomic::Ordering::Acquire)
}

/// In the place of the pager's `write_back(map)`, which every placement
/// ends with: the card reads copies of the memory the processor wrote, so
/// nothing is written back; the placement is told to the streamed chunks'
/// finals first (`crate::streamed`); with loaded textures on the card, the
/// pages of this thread's placements in the map's chunks are given up,
/// those of its card chunks as `crate::levels` says.
extern "system" fn write_back(map: usize) {
    crate::streamed::placed_map(map);
    if !crate::levels::loaded_pages_given_up() {
        return;
    }
    let placed = tokens::take_placed();
    if placed.is_empty() {
        return;
    }
    let at = std::ptr::with_exposed_provenance_mut::<u8>(map);
    let card = crate::levels::loaded_card_pages_given_up();
    let (discarded, reset, kept) = unsafe { pager::give_up_pages(at, &placed, card) };
    tokens::layer().pages_given(discarded, reset, kept);
}

/// Puts Ravana's charge in the place of the pool's at `site` of the image
/// at `base`, so maps and charges may pass the game's budget by the
/// headroom, unless `RAVANA_STREAM_HEADROOM_MB=0` leaves the game its own
/// and the budget its edge; a charge that cannot be replaced keeps the
/// budget the edge too, said.
fn take_charges(base: usize, site: ravana_title::hooks::Function) {
    if !pager::headroom_wanted() {
        return;
    }
    let hook = charge as *const () as usize;
    match unsafe { detour::replace(base + site.offset, site.start, hook) } {
        Ok(()) => pager::take_charges(),
        Err(error) => {
            tracing::warn!(target: "xmem", %error, "the pool's charge could not be replaced; streamed memory is refused at the game's budget");
        }
    }
}

/// Whether the read-back takes `format` through the game's substitution:
/// formats 20, 40, 55 and 118.
fn substituted(format: u32) -> bool {
    (format <= 0x37 && (0x0080_0100_0010_0000_u64 >> format) & 1 != 0) || format == 0x76
}

/// Whether `format` is block-compressed: BC1 to BC5, BC6H and BC7, and 121
/// to 124; a row of its blocks is four rows of texels.
fn block_compressed(format: u32) -> bool {
    (format.wrapping_sub(0x46) & 0xFF) < 0xF
        || (format.wrapping_sub(0x5E) & 0xFF) < 6
        || (format.wrapping_sub(0x79) & 0xFF) < 4
}

/// The row pitch of a read-back `width` blocks wide of `bits` bits each,
/// `shift` 2 for a block-compressed format: bytes on 256, at least 256.
fn read_back_pitch(bits: u32, width: u32, shift: u32) -> u32 {
    let row = (bits.wrapping_mul(width) >> ((shift ^ 3) & 31)).wrapping_add(0xFF) & 0xFFFF_FF00;
    if row >= 0x101 { row } else { 0x100 }
}

/// In the place of the pager's `read_back(item)`, the game's own steps
/// with two left out: the copy into the general heap is made whenever one
/// is wanted, where the game makes it only while its windows differ, and
/// the texture's address is taken as it is, where the game moves one in
/// window B into window A, the arena being both. It sizes the item, sets
/// the layout it reads through, and says where the processor reads the
/// texture: the item's description at +8 (width +8, height +0xA, depth
/// +0xC, dimension +0xE, format +0xF), the source at +0x18, the size at
/// +0x24, the texture at +0x30, the level at +0x40, the kind at +0x48, the
/// copy at +0x50 and the row pitch at +0x58; the texture's count at +8, its
/// stride at +0xC, its bind flags at +0xE, its memory flags at +0x10, its
/// memory at +0x18, its resource at +0x20, its attributes at +0x30 and its
/// description from +0x38, with flags at +0x44. A texture whose memory is
/// a token, which no processor read may meet, is said. With
/// `RAVANA_TEXTURE_READBACKS=1` an item over a texture the card writes,
/// once sized, reads a block of Ravana's instead, as
/// `crate::copy_back::item_block` says. The item's size.
///
/// # Safety
///
/// `item` is the game's read-back item, alive for the call.
unsafe extern "system" fn read_back(item: *mut u8) -> u64 {
    let Some(game) = GAME.get() else {
        return 0;
    };
    let calls = game.calls;
    let item = item.expose_provenance();
    let substitute = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> u32>(calls.substitute)
    };
    let blocks = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32, u32) -> u32>(calls.blocks)
    };
    let bits =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> u32>(calls.bits) };
    let layout = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const u64) -> usize>(calls.layout)
    };
    let set_layout = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize)>(calls.set_layout)
    };
    let copy_wanted = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, u8) -> u64>(calls.copy_wanted)
    };
    let new16 =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64) -> u64>(calls.new16) };
    let plain_size = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u32>(calls.plain_size)
    };
    let mut format = u32::from(unsafe { peek::<u8>(item + 0xF) });
    if substituted(format) {
        format = unsafe { substitute(format) };
        unsafe { poke(item + 0xF, format.to_le_bytes()[0]) };
    }
    let texture = unsafe { peek::<usize>(item + 0x30) };
    let shift = if block_compressed(format) { 2 } else { 0 };
    let wide = u32::from(unsafe { peek::<u16>(item + 8) });
    let width = unsafe { blocks(wide, format, 0) };
    let high = u32::from(unsafe { peek::<u16>(item + 0xA) });
    let height = unsafe { blocks(high, format, 0) };
    let pitch = read_back_pitch(unsafe { bits(format) }, width, shift);
    unsafe { poke(item + 0x58, pitch) };
    let depth = if unsafe { peek::<u8>(item + 0xE) } == 3 {
        u32::from(unsafe { peek::<u16>(item + 0xC) })
    } else {
        1
    };
    let level_bytes = depth.wrapping_mul(height).wrapping_mul(pitch >> shift);
    unsafe { poke(item + 0x24, level_bytes) };
    unsafe { poke(item + 0x50, 0_u64) };
    if ravana_graphics::resource::read_backs::wanted()
        && let Some(size) =
            unsafe { crate::copy_back::item_block(item, texture, layout, set_layout) }
    {
        return size;
    }
    let mut key = [0_u8; 32];
    key[..8].copy_from_slice(&unsafe { peek::<[u8; 8]>(texture + 0x38) });
    key[6..14].copy_from_slice(&unsafe { peek::<[u8; 8]>(texture + 0x3E) });
    key[0xE] = unsafe { peek::<u8>(texture + 0x10) } & 3;
    key[0x10..0x18].copy_from_slice(&unsafe { peek::<[u8; 8]>(item + 0x40) });
    key[0x18..0x1C]
        .copy_from_slice(&u32::from(unsafe { peek::<u16>(texture + 0xE) }).to_le_bytes());
    key[0x1C] = unsafe { peek::<u8>(item + 0x48) };
    let words: [u64; 4] = std::array::from_fn(|word| {
        u64::from_le_bytes(key[word * 8..word * 8 + 8].try_into().unwrap_or_default())
    });
    let made = unsafe { layout(words.as_ptr()) };
    unsafe { set_layout(item, made) };
    let mut memory = unsafe { peek::<u64>(texture + 0x18) };
    if tokens::is_token(memory) && !crate::levels::reading_back() {
        tokens::layer().read_of(memory);
    }
    if memory == 0 {
        let resource = unsafe { peek::<usize>(texture + 0x20) };
        let table = unsafe { peek::<usize>(resource) };
        let slot = unsafe { peek::<usize>(table + 0x58) };
        let address =
            unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u64>(slot) };
        memory = unsafe { address(resource) };
    }
    let stride = u32::from(unsafe { peek::<u16>(texture + 0xC) } & 0xFFF);
    let bytes = stride.wrapping_mul(unsafe { peek::<u32>(texture + 8) });
    let attributes = unsafe { peek::<usize>(texture + 0x30) };
    let flags = unsafe { peek::<u8>(texture + 0x44) };
    if unsafe { copy_wanted(attributes, flags) } != 0 {
        memory = unsafe { new16(u64::from(bytes)) };
        unsafe { poke(item + 0x50, memory) };
    }
    unsafe { poke(item + 0x18, memory) };
    let size = if bytes != 0 {
        bytes
    } else {
        unsafe { plain_size(item + 8) }
    };
    unsafe { poke(item + 0x24, size) };
    u64::from(size)
}

/// Puts Ravana's allocator in the place of the game's streaming pager in
/// the image at `base`, whose executable hashes to `build`: all or none,
/// every function's start checked before the first is written over. The
/// game keeps its own pager, which is logged, when the switch says so, the
/// build is unknown, a start differs or the first replacement is refused.
/// With the write-back in Ravana's hands too, the placements it ends make
/// their streamed chunks final unless `RAVANA_STREAMED_FINALS=0`, so the
/// kernel's write watch is not asked about the arena's placed memory at
/// each submission.
///
/// # Errors
///
/// A message when a replacement after the first is refused, which would
/// leave the pager half replaced.
pub(crate) fn install(base: usize, build: Option<&str>) -> Result<(), String> {
    if !ARENA.on() || !crate::levels::whole_set_asked() {
        tracing::info!(target: "xmem", "the game's streaming pager stays its own (RAVANA_STREAM_ARENA, RAVANA_CARD_LEVELS or RAVANA_LOADED_ON_CARD is 0)");
        return Ok(());
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "xmem", "this build is unknown to Ravana; the game's streaming pager stays its own");
        return Ok(());
    };
    let sites = hooks.stream_pager;
    if let Some(offset) = sites.verify(base, patch::holds) {
        tracing::warn!(target: "xmem", function = format_args!("{offset:#x}"), "a function of the streaming pager differs from the known build's; the pager stays its own");
        return Ok(());
    }
    let calls = sites.read_back_calls;
    let _ = GAME.set(Game {
        window_a: base + sites.window_a,
        window_size: base + sites.window_size,
        window_b: base + sites.window_b,
        reserved: base + sites.reserved,
        reserved_size: base + sites.reserved_size,
        calls: ReadBackCalls {
            substitute: base + calls.substitute,
            blocks: base + calls.blocks,
            bits: base + calls.bits,
            layout: base + calls.layout,
            set_layout: base + calls.set_layout,
            copy_wanted: base + calls.copy_wanted,
            new16: base + calls.new16,
            plain_size: base + calls.plain_size,
        },
    });
    pager::install(pager::Title {
        lock: base + sites.lock,
        take_lock: base + sites.take_lock,
        give_lock: base + sites.give_lock,
        used: base + sites.used,
        budget: base + sites.budget,
        starved: base + sites.starved,
        peak: base + sites.peak,
        categories: base + sites.categories,
    });
    let hooks = [
        init as *const () as usize,
        map as *const () as usize,
        unmap as *const () as usize,
        span as *const () as usize,
        read_back as *const () as usize,
        alloc_block as *const () as usize,
        free_block as *const () as usize,
        pages_busy as *const () as usize,
        page_command as *const () as usize,
    ];
    for (number, ((name, site), hook)) in sites.functions().into_iter().zip(hooks).enumerate() {
        match unsafe { detour::replace(base + site.offset, site.start, hook) } {
            Ok(()) => {}
            Err(error) if number == 0 => {
                tracing::warn!(target: "xmem", %error, "the streaming pager's init could not be replaced; the pager stays its own");
                return Ok(());
            }
            Err(error) => {
                return Err(format!(
                    "the streaming pager's {name} at {:#x} could not be replaced after its init was ({error}); the pager would be half replaced",
                    site.offset
                ));
            }
        }
    }
    let site = sites.write_back;
    let hook = write_back as *const () as usize;
    match unsafe { detour::replace(base + site.offset, site.start, hook) } {
        Ok(()) => ravana_graphics::memory::streamed::arena_placed(),
        Err(error) => {
            tracing::warn!(target: "xmem", %error, "the write-back of placed chunks could not be replaced; it writes back their cache lines, and no streamed chunk is final");
        }
    }
    take_charges(base, sites.charge);
    PLACED.store(true, std::sync::atomic::Ordering::Release);
    tracing::info!(target: "xmem", "streamed memory comes from Ravana's arena in the place of the game's streaming pager");
    Ok(())
}
