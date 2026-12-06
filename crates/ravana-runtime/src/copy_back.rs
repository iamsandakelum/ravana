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

use std::sync::OnceLock;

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
    let address = ravana_graphics::host::host().and_then(|host| unsafe {
        ravana_graphics::resource::read_backs::buffer_of(host, resource)
    });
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
    if !ravana_graphics::resource::read_backs::wanted() {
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
        ravana_graphics::resource::read_backs::read_maps(
            ravana_graphics::resource::read_backs::LockLayout {
                texture: layout.lock_buffer_at,
                resource: TEXTURE_RESOURCE_AT,
                mode: layout.lock_mode_at,
            },
        );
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
    tracing::info!(target: "d3d12", "the game's views of the textures the card writes take their read-back buffers (RAVANA_TEXTURE_READBACKS)");
}

#[cfg(test)]
mod tests {
    use super::jump_to;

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
