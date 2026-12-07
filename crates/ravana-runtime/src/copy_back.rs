//! The processor's views of textures the card writes, with
//! `RAVANA_TEXTURE_READBACKS=1` (`ravana_graphics::resource::read_backs`):
//! on the console the card and the processor share a texture's memory, and
//! the game's readers read it in place two frames or more after the card
//! wrote it; here the card writes a copy, and what reaches the processor is
//! a copy of it into a read-back buffer. So before the game runs, the
//! game's functions that make a view of such a texture's memory are
//! replaced whole, each doing the game's steps in its order, with the
//! texture's buffer where the game took the texture's own memory, and the
//! water query step's one call that asks for a texture's memory is
//! retargeted to the buffer; the readers stand as they are. Every start and
//! the call site are checked first, all or none. A buffer that cannot be
//! made ends the run, as nothing of the game's stands behind its address.
//!
//! A read-back item the game makes over a texture the card writes, which
//! the stream arena's item making asks about ([`item_block`]), reads a
//! block of Ravana's holding the item's level, rows at the item's pitch,
//! through the layout of the item's own description in the plain layout.
//! The item's copy and the freeing of its destination run through Ravana
//! first: a block of Ravana's is copied into in the game's list and given
//! back, anything else goes on to the game's own code as before. Without
//! both in place no item takes a block.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_graphics::resource::read_backs;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::CopyBack;

/// The table and where the image is, set before the first replacement.
struct At {
    /// The table.
    back: CopyBack,
    /// The image's base.
    base: usize,
}

/// The table and the image, once placed.
static AT: OnceLock<At> = OnceLock::new();

/// The table and the image: set before any replacement can run.
fn at() -> &'static At {
    AT.get().unwrap_or_else(|| std::process::abort())
}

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

/// The game's function at `offset` from the image's base, of `F`'s
/// signature.
///
/// # Safety
///
/// The game's function there takes and gives what `F` says.
unsafe fn function<F: Copy>(offset: usize) -> F {
    let address = at().base + offset;
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// `value` as an address.
fn to_usize(value: u64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// `value` as the game's 64-bit word.
fn to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// The read-back buffer of the texture whose resource object is at
/// `resource`, for the reader `what` names, the object the game's texture
/// holds while it reads; the run ends when there is none, as the reader
/// would read memory of no one's.
fn buffer_of(resource: usize, what: &str) -> u64 {
    let address = ravana_graphics::host::host()
        .and_then(|host| unsafe { read_backs::buffer_of(host, resource) });
    if let Some(address) = address {
        return to_u64(address);
    }
    tracing::error!(target: "d3d12", reader = what, "a texture the card writes and the game reads by address has no read-back buffer; the run ends");
    std::process::abort()
}

/// Where the game's texture object keeps its resource object.
const TEXTURE_RESOURCE_AT: usize = 0x20;

/// The resource object of the game's texture at `texture`, at
/// [`TEXTURE_RESOURCE_AT`].
///
/// # Safety
///
/// `texture` is the game's texture object.
unsafe fn resource_of(texture: usize) -> usize {
    unsafe { peek::<usize>(texture + TEXTURE_RESOURCE_AT) }
}

/// A format's bytes per texel, as the game counts its bits.
fn texel_bytes(format: u8) -> u32 {
    let bits: extern "system" fn(u64) -> u64 = unsafe { function(at().back.calls.bits) };
    u32::try_from(bits(u64::from(format)) >> 3).unwrap_or(0)
}

/// The calling thread's id as the game keeps it in its thread's block,
/// made at the first ask as the game makes it: the flag set, then the id
/// asked for; `u64::MAX`, as the game's own call gives, where the thread has
/// no block.
fn thread_id() -> u64 {
    let back = &at().back;
    let globals = &back.globals;
    let index = unsafe { peek::<u32>(at().base + globals.thread_index) };
    let block = ravana_sys::process::static_storage(index);
    if block == 0 {
        return u64::MAX;
    }
    let set = block + globals.thread_id_set_at;
    let kept = block + globals.thread_id_at;
    if unsafe { peek::<u8>(set) } != 1 {
        unsafe { poke::<u8>(set, 1) };
        let id: extern "system" fn() -> u64 = unsafe { function(back.calls.thread_id) };
        unsafe { poke::<u64>(kept, id()) };
    }
    unsafe { peek::<u64>(kept) }
}

/// In the place of the region map view's making, `(view, rtgt, _)`: the
/// view of an ocean region map, whose rtgt holds its texture at +8 and its
/// level twice over at +0x12, is the rtgt at +0, the texture's read-back
/// buffer at +8, its bytes per texel at +0x10 and the level's width and
/// height at +0x14 and +0x18; the thread's id as the game gives it.
extern "system" fn view_init(view: u64, rtgt: u64, _unused: u64) -> u64 {
    let (view, rtgt) = (to_usize(view), to_usize(rtgt));
    let id = thread_id();
    if rtgt == 0 || id == u64::MAX {
        return id;
    }
    let texture = unsafe { peek::<usize>(rtgt + 8) };
    unsafe { poke::<u64>(view, to_u64(rtgt)) };
    let format = unsafe { peek::<u8>(texture + 0x3F) };
    unsafe { poke::<u32>(view + 0x10, texel_bytes(format)) };
    let level = (unsafe { peek::<u8>(rtgt + 0x12) } >> 1) & 0xF;
    let width = u32::from(unsafe { peek::<u16>(texture + 0x38) });
    let height = u32::from(unsafe { peek::<u16>(texture + 0x3A) });
    unsafe { poke::<u32>(view + 0x14, (width >> level).max(1)) };
    unsafe { poke::<u32>(view + 0x18, (height >> level).max(1)) };
    let resource = unsafe { resource_of(texture) };
    let address = buffer_of(resource, "a region map's view");
    unsafe { poke::<u64>(view + 8, address) };
    address
}

/// Puts at `place` of a water query the region map view `view`'s texture
/// size, the region layout and the view's address, or its texture's
/// read-back buffer where the view has none; the address, or what stood
/// at `place` + 0x18 for a view without a texture.
///
/// # Safety
///
/// `place` is a view's place in the game's water query and `view` the
/// game's view.
unsafe fn query_view(place: usize, view: usize) -> u64 {
    let globals = &at().back.globals;
    let holder = unsafe { peek::<usize>(view + 0x10) };
    let texture = unsafe { peek::<usize>(holder + 8) };
    if texture == 0 {
        return unsafe { peek::<u64>(place + 0x18) };
    }
    let layout = unsafe { peek::<u64>(at().base + globals.region_layout) };
    unsafe { poke::<u64>(place + 0x28, layout) };
    let width = u64::from(unsafe { peek::<u16>(texture + 0x38) });
    let height = u64::from(unsafe { peek::<u16>(texture + 0x3A) });
    unsafe { poke::<u64>(place + 0x20, (height << 32) | width) };
    let mut address = unsafe { peek::<u64>(view + 0x18) };
    if address == 0 {
        let resource = unsafe { resource_of(texture) };
        address = buffer_of(resource, "the water query's view");
    }
    unsafe { poke::<u64>(place + 0x18, address) };
    address
}

/// In the place of the water query's views' making, `(query, slots, a, b,
/// c)`: the three sampler views filled, then for each of the query's three
/// views the current and the previous region map views' addresses, sizes
/// and layout while every view has an address, a view without one taking
/// its texture's read-back buffer; with all of them, the floats and the
/// query's sampler and scale. Whether all were had; its one caller drops
/// it.
extern "system" fn views_setup(query: u64, slots: u64, a: f32, b: f32, c: f32) -> u64 {
    let back = &at().back;
    let globals = &back.globals;
    let base = at().base;
    let (query, slots) = (to_usize(query), to_usize(slots));
    let mut ok = true;
    for (&fill, &view) in back.calls.view_fills.iter().zip(&globals.views) {
        let fill: extern "system" fn() -> u64 = unsafe { function(fill) };
        fill();
        ok &= unsafe { peek::<u64>(base + view) } != 0;
    }
    unsafe { poke::<u32>(query + 0xC, 3) };
    let mut index = 0_usize;
    loop {
        if !ok || unsafe { peek::<u32>(slots + 8 + 16 * index) } == 0 {
            return 0;
        }
        let previous = unsafe { peek::<usize>(slots + 0x68 + 8 * index) };
        let current = unsafe { peek::<usize>(slots + 0x50 + 8 * index) };
        if current == 0 || previous == 0 {
            return 0;
        }
        let place = query + 32 * index;
        unsafe { query_view(place, current) };
        let address = unsafe { query_view(place + 0x60, previous) };
        ok = address != 0 && unsafe { peek::<u64>(place + 0x18) } != 0;
        index += 1;
        let views = unsafe { peek::<u32>(query + 0xC) };
        if index >= usize::try_from(views).unwrap_or(0) {
            break;
        }
    }
    if ok {
        unsafe { poke::<f32>(query + 4, a) };
        unsafe { poke::<f32>(query + 8, b) };
        unsafe { poke::<f32>(query, c) };
        unsafe { poke::<u64>(query + 0xD0, to_u64(base + globals.query_sampler)) };
        let scale = unsafe { peek::<f32>(base + globals.query_scale) };
        unsafe { poke::<f32>(query + 0xD8, scale) };
    }
    u64::from(ok)
}

/// In the place of the water target's view, `(object, format, width,
/// height, cpu)`: the target made as the game makes it, then, unless it
/// has one, its processor pointer at +0x10 is its texture's read-back
/// buffer. Its callers drop what it gives.
extern "system" fn target_view(object: u64, format: u64, width: u64, height: u64, cpu: u64) -> u64 {
    let make: extern "system" fn(u64, u64, u64, u64, u64, u64, u64) -> u64 =
        unsafe { function(at().back.calls.target_create) };
    make(object, format, width, height, 0, cpu & 0xFF, 0);
    let object = to_usize(object);
    if unsafe { peek::<u64>(object + 0x10) } != 0 || thread_id() == u64::MAX {
        return 0;
    }
    let holder = unsafe { peek::<usize>(object) };
    let texture = unsafe { peek::<usize>(holder + 8) };
    let resource = unsafe { resource_of(texture) };
    unsafe { poke::<u64>(object + 0x10, buffer_of(resource, "a water target")) };
    0
}

/// In the place of the water targets' clearing: nothing. The game zeroes
/// the first set's ten targets through their processor pointers once it
/// made them; those are read-back buffers, zeros until their first copy.
extern "system" fn targets_clear() -> u64 {
    0
}

/// In the place of a water query item's making, `(item, layout)`: its two
/// fields and two plain buffers, its square target at +0x278 and the
/// target's texture at +0x288, as the game makes them, and the texture's
/// read-back buffer, made here so that every dispatch into the target is
/// followed by its copy; the texture.
extern "system" fn item_create(item: u64, layout: u64) -> u64 {
    let calls = &at().back.calls;
    let place = to_usize(item);
    unsafe { poke::<u32>(place + 0x38, 0) };
    unsafe { poke::<u32>(place + 0x30, 2) };
    let buffer: extern "system" fn(u64, u64) -> u64 = unsafe { function(calls.item_buffer) };
    buffer(item, layout);
    buffer(item + 0x18, layout);
    let make: extern "system" fn(u64, u64, u64, u64, u64) -> u64 =
        unsafe { function(calls.square_target_create) };
    make(item + 0x278, 0x32, 0x40, 0, 0);
    let target = unsafe { peek::<usize>(place + 0x278) };
    let texture = unsafe { peek::<usize>(target + 8) };
    unsafe { poke::<u64>(place + 0x288, to_u64(texture)) };
    let resource = unsafe { resource_of(texture) };
    buffer_of(resource, "a water query item's target");
    to_u64(texture)
}

/// In the place of the water query step's call that asks for a texture's
/// memory, `(memory, resource)`: the query target's read-back buffer, which
/// the step reads right after.
extern "system" fn query_target(_memory: u64, resource: u64) -> u64 {
    buffer_of(to_usize(resource), "the water query's target")
}

/// In a read-back item of the game's: its description, fourteen bytes.
const ITEM_DESCRIPTION_AT: usize = 8;

/// In a read-back item: where the processor reads it.
const ITEM_SOURCE_AT: usize = 0x18;

/// In a read-back item: its bytes, four.
const ITEM_SIZE_AT: usize = 0x24;

/// In a read-back item: its level, then its slice, four bytes each.
const ITEM_LEVEL_AT: usize = 0x40;

/// In a read-back item: its kind, a byte.
const ITEM_KIND_AT: usize = 0x48;

/// In a read-back item: its copy's destination.
const ITEM_DESTINATION_AT: usize = 0x50;

/// In a read-back item: its row pitch, four bytes.
const ITEM_PITCH_AT: usize = 0x58;

/// In the game's texture: its bind flags, two bytes.
const TEXTURE_BIND_AT: usize = 0xE;

/// In the game's texture: its memory flags, a byte.
const TEXTURE_MEMORY_AT: usize = 0x10;

/// In a layout object's methods: `fn(layout, x, y, z, level) -> offset`
/// of an element.
const LAYOUT_OFFSET_SLOT: usize = 16;

/// In a layout object's methods: `fn(layout) -> bytes` it lays out.
const LAYOUT_SIZE_SLOT: usize = 56;

/// The game's own copy of a read-back item, run for a destination of no
/// block of Ravana's.
static ITEM_COPY: AtomicUsize = AtomicUsize::new(0);

/// The game's own freeing of a read-back item's destination, run for a
/// destination of no block of Ravana's.
static ITEM_FREE: AtomicUsize = AtomicUsize::new(0);

/// Whether the item's copy and freeing run through Ravana, so an item may
/// take a block.
static ITEMS_ON: AtomicBool = AtomicBool::new(false);

/// Whether an item's layout was said to place rows other than its pitch
/// apart.
static ROWS_SAID: AtomicBool = AtomicBool::new(false);

/// Whether an item left with its texture's memory was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// The key of the layout a read-back item over a texture the card writes
/// reads its block through: the item's `description`, its first fourteen
/// bytes, in the plain layout, its swizzle mode at byte 8 none and byte 0xC
/// without 0x10, which would ask for a tiled mode; the texture's memory
/// flags' low two bits at byte 0xE; its first level, all zeros from byte
/// 0x10; the texture's bind flags from byte 0x18 and the item's kind at
/// byte 0x1C.
fn plain_key(description: [u8; 14], memory: u8, bind: u16, kind: u8) -> [u64; 4] {
    let mut key = [0_u8; 32];
    key[..14].copy_from_slice(&description);
    key[8] = 0;
    key[0xC] &= !0x10;
    key[0xE] = memory & 3;
    key[0x18..0x1C].copy_from_slice(&u32::from(bind).to_le_bytes());
    key[0x1C] = kind;
    std::array::from_fn(|word| {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&key[word * 8..word * 8 + 8]);
        u64::from_le_bytes(bytes)
    })
}

/// For the stream arena's making of the read-back item at `item` over the
/// game's texture at `texture`, whose `layout` and `set_layout` make and
/// set the layout an item reads through: an item over a texture the card
/// writes reads a block of Ravana's, as its copy's destination and its
/// source, of its level and slice, rows at its pitch, as large as the
/// layout of its own description in the plain layout says it is, which it
/// reads through; that size, which the item takes. None, the item left to
/// the arena's own steps, for any other texture, with items not run
/// through Ravana, or where no layout or block could be made, said once.
///
/// # Safety
///
/// `item` is the game's read-back item in its making, its pitch and level
/// bytes set; `texture` its texture; `layout` and `set_layout` the game's.
pub(crate) unsafe fn item_block(
    item: usize,
    texture: usize,
    layout: unsafe extern "system" fn(*const u64) -> usize,
    set_layout: unsafe extern "system" fn(usize, usize),
) -> Option<u64> {
    if !ITEMS_ON.load(Ordering::Acquire) {
        return None;
    }
    let resource = unsafe { resource_of(texture) };
    if !unsafe { read_backs::card_written(resource) } {
        return None;
    }
    let key = plain_key(
        unsafe { peek::<[u8; 14]>(item + ITEM_DESCRIPTION_AT) },
        unsafe { peek::<u8>(texture + TEXTURE_MEMORY_AT) },
        unsafe { peek::<u16>(texture + TEXTURE_BIND_AT) },
        unsafe { peek::<u8>(item + ITEM_KIND_AT) },
    );
    let made = unsafe { layout(key.as_ptr()) };
    let block = ravana_graphics::host::host()
        .filter(|_| made != 0)
        .and_then(|host| unsafe { item_block_of(host, item, resource, made) });
    let Some((block, size)) = block else {
        if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", texture = format_args!("{resource:#x}"), "a read-back item of a texture the card writes found no block; it reads the texture's memory as it stands");
        }
        return None;
    };
    unsafe { set_layout(item, made) };
    unsafe { poke::<u64>(item + ITEM_DESTINATION_AT, to_u64(block)) };
    unsafe { poke::<u64>(item + ITEM_SOURCE_AT, to_u64(block)) };
    unsafe { poke::<u32>(item + ITEM_SIZE_AT, size) };
    Some(u64::from(size))
}

/// The block of the item at `item` over the texture whose resource object
/// is at `resource`, made on `host`, and the bytes the layout `made` lays
/// out, which the block holds at least; rows the layout places other than
/// the item's pitch apart are said once.
///
/// # Safety
///
/// As [`item_block`]; `made` is a layout object of the game's.
unsafe fn item_block_of(
    host: &ravana_graphics::host::Host,
    item: usize,
    resource: usize,
    made: usize,
) -> Option<(usize, u32)> {
    let methods = unsafe { peek::<usize>(made) };
    let size_slot = unsafe { peek::<usize>(methods + LAYOUT_SIZE_SLOT) };
    let size_of: unsafe extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute_copy(&size_slot) };
    let offset_slot = unsafe { peek::<usize>(methods + LAYOUT_OFFSET_SLOT) };
    let offset_of: unsafe extern "system" fn(usize, u32, u32, u32, u32) -> u64 =
        unsafe { std::mem::transmute_copy(&offset_slot) };
    let pitch = unsafe { peek::<u32>(item + ITEM_PITCH_AT) };
    let size = u32::try_from(unsafe { size_of(made) } & u64::from(u32::MAX)).unwrap_or(0);
    let row = unsafe { offset_of(made, 0, 1, 0, 0) };
    if row != u64::from(pitch) && !ROWS_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", row, pitch, "a read-back item's layout places its rows other than its pitch apart; its reader finds texels where the block does not hold them");
    }
    let level = unsafe { peek::<u32>(item + ITEM_LEVEL_AT) };
    let slice = unsafe { peek::<u32>(item + ITEM_LEVEL_AT + 4) };
    let bytes = unsafe { peek::<u32>(item + ITEM_SIZE_AT) };
    let block =
        unsafe { read_backs::item_block(host, resource, (level, slice), pitch, size.max(bytes)) }?;
    Some((block, size))
}

/// The list of the game's graphics context at `context`, begun as the
/// game begins it when there is none; 0 when it still has none.
///
/// # Safety
///
/// `context` is the game's graphics context.
unsafe fn list_of(context: usize) -> usize {
    let back = &at().back;
    let list = unsafe { peek::<usize>(context + back.globals.list_at) };
    if list != 0 {
        return list;
    }
    let begin: extern "system" fn(u64) -> u64 = unsafe { function(back.calls.list_begin) };
    let _ = begin(to_u64(context + back.globals.list_begin_at));
    unsafe { peek::<usize>(context + back.globals.list_at) }
}

/// In front of the read-back item's copy, `(context, item)`: an item whose
/// destination is a block of Ravana's has the copy of its texture's level
/// recorded into the block in the context's list, begun first when there
/// is none, where the game records its copy; any other goes on to the
/// game's own.
extern "system" fn item_copy(context: u64, item: u64) -> u64 {
    let destination = to_usize(unsafe { peek::<u64>(to_usize(item) + ITEM_DESTINATION_AT) });
    if destination != 0 && read_backs::is_item_block(destination) {
        let list = unsafe { list_of(to_usize(context)) };
        if list != 0 {
            let list = std::ptr::with_exposed_provenance_mut(list);
            let _ = unsafe { read_backs::item_copy(list, destination) };
        }
        return 0;
    }
    let game: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute_copy(&ITEM_COPY.load(Ordering::Acquire)) };
    game(context, item)
}

/// In front of the freeing of a read-back item's destination, `(item)`: a
/// block of Ravana's goes back and the destination is cleared; any other
/// goes on to the game's own.
extern "system" fn item_free(item: u64) -> u64 {
    let at_item = to_usize(item);
    let destination = to_usize(unsafe { peek::<u64>(at_item + ITEM_DESTINATION_AT) });
    if destination != 0 && read_backs::item_free(destination) {
        unsafe { poke::<u64>(at_item + ITEM_DESTINATION_AT, 0) };
        return 0;
    }
    let game: extern "system" fn(u64) -> u64 =
        unsafe { std::mem::transmute_copy(&ITEM_FREE.load(Ordering::Acquire)) };
    game(item)
}

/// Places Ravana in front of the read-back item's copy and freeing in the
/// image at `base`, both or neither in use: items take blocks only once
/// both are placed, a failure said.
fn place_items(back: &CopyBack, base: usize) {
    let hooks = [
        item_copy as *const () as usize,
        item_free as *const () as usize,
    ];
    let originals = [&ITEM_COPY, &ITEM_FREE];
    for (((name, function), hook), original) in back.items().into_iter().zip(hooks).zip(originals) {
        let placed = unsafe {
            detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                original,
            )
        };
        if let Err(error) = placed {
            tracing::warn!(target: "d3d12", function = name, %error, "the read-back items could not be run through Ravana; those over textures the card writes read the texture's memory as it stands");
            return;
        }
    }
    ITEMS_ON.store(true, Ordering::Release);
}

/// The code a call is sent through to reach `hook`, anywhere: the hook's
/// address loaded and jumped to, so its return comes back to the call.
fn jump_to(hook: usize) -> Vec<u8> {
    let mut code = vec![0x48, 0xB8];
    code.extend(to_u64(hook).to_le_bytes());
    code.extend([0xFF, 0xE0]);
    code
}

/// Replaces the game's views of textures the card writes in the image at
/// `base`, whose executable hashes to `build`, when textures are read back:
/// all or none, every start and the call site checked first; said either
/// way. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !read_backs::wanted() {
        return;
    }
    let Some(back) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.copy_back)
    else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; the game reads the memory of the textures the card writes as it stands");
        return;
    };
    if let Some(offset) = back.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", at = format_args!("{offset:#x}"), "a view of textures the card writes differs from the known build's; the game reads their memory as it stands");
        return;
    }
    if AT.set(At { back, base }).is_err() {
        return;
    }
    if let Some(layout) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.write_combined.layout)
    {
        read_backs::read_maps(read_backs::LockLayout {
            texture: layout.lock_buffer_at,
            resource: TEXTURE_RESOURCE_AT,
            mode: layout.lock_mode_at,
        });
    }
    let site = back.query_read;
    let stub = jump_to(query_target as *const () as usize);
    if let Err(error) = unsafe { detour::call_stub(base + site.offset, &site.bytes, &stub) } {
        tracing::warn!(target: "d3d12", %error, "the water query's read of its target could not be retargeted; the game reads the memory of the textures the card writes as it stands");
        return;
    }
    let hooks: [usize; 5] = [
        item_create as *const () as usize,
        view_init as *const () as usize,
        views_setup as *const () as usize,
        target_view as *const () as usize,
        targets_clear as *const () as usize,
    ];
    for ((name, function), hook) in back.functions().into_iter().zip(hooks) {
        if let Err(error) = unsafe { detour::replace(base + function.offset, function.start, hook) }
        {
            tracing::error!(target: "d3d12", function = name, %error, "a view of textures the card writes could not be replaced after the others were; the run ends");
            std::process::abort();
        }
    }
    place_items(&back, base);
    tracing::info!(target: "d3d12", "the game's views of the textures the card writes take their read-back buffers (RAVANA_TEXTURE_READBACKS)");
}

#[cfg(test)]
mod tests {
    use super::{jump_to, plain_key};

    /// An item's layout key is its description in the plain layout: the
    /// swizzle mode none and the tiled ask taken from its flags byte, the
    /// memory flags' low two bits, the first level, the bind flags and the
    /// kind, the description's other bytes as given.
    #[test]
    fn items_read_through_their_description_s_plain_layout() {
        let description = [
            0x40, 0x00, 0x10, 0x00, 0x01, 0x00, 0x03, 0x1C, 0x0D, 0x00, 0x00, 0x00, 0x13, 0x00,
        ];
        let key = plain_key(description, 0xFE, 0x0128, 7);
        let bytes: Vec<u8> = key.iter().flat_map(|word| word.to_le_bytes()).collect();
        assert_eq!(&bytes[..8], &description[..8]);
        assert_eq!(bytes[8], 0);
        assert_eq!(&bytes[9..0xC], &[0, 0, 0]);
        assert_eq!(bytes[0xC], 0x03);
        assert_eq!(bytes[0xD], 0);
        assert_eq!(bytes[0xE], 2);
        assert_eq!(bytes[0xF], 0);
        assert_eq!(&bytes[0x10..0x18], &[0; 8]);
        assert_eq!(&bytes[0x18..0x1C], &[0x28, 0x01, 0, 0]);
        assert_eq!(bytes[0x1C], 7);
        assert_eq!(&bytes[0x1D..], &[0; 3]);
    }

    /// A call goes through a load of the hook's address and a jump to it.
    #[test]
    fn calls_jump_to_their_hooks() {
        let code = jump_to(0x1122_3344_5566_7788);
        assert_eq!(
            code,
            [
                0x48, 0xB8, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0xFF, 0xE0
            ]
        );
    }
}
