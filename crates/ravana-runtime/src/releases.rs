//! The streaming pager's statements that memory is given back, heard for
//! the texture registry (`ravana_graphics::resource::events::placing`) and
//! the host ray-tracing structures (`ravana_graphics::structures`), whose
//! prebuilt bottom levels lie in streamed memory and end with it:
//! code put in the place of the function that frees a chunk alone and of
//! the one that releases a resource map's chunks tells the registry each
//! range, moved from the pager's processor window to its card window
//! where placed views name memory, before the function runs as it was, as
//! the range may be handed out again the moment it returns. Neither
//! changes what the game does. Only with the registry taking events,
//! streamed chunks final or host structures asked for; where Ravana's
//! arena takes the pager's place whole, it tells its own releases instead,
//! each map's chunks and each block of texture levels given back.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::resource::events::placing;
use ravana_title::hooks::{MAP_CHUNK_BYTES, MAP_CHUNKS, PagerReleases};

/// The functions as they were: freeing a chunk, then releasing a map.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Where [`ORIGINALS`] keeps the chunk's function.
const SINGLE: usize = 0;

/// Where it keeps the map's.
const MAP: usize = 1;

/// Where the pager keeps window A's base, the windows' size and window
/// B's base, each eight bytes.
static WINDOWS: OnceLock<[usize; 3]> = OnceLock::new();

/// The eight bytes of the game's at `at`, read through the guarded copy; 0
/// where they cannot be read.
fn read_u64(at: usize) -> u64 {
    let mut bytes = [0_u8; 8];
    if at == 0 || !ravana_sys::safe::read(at, &mut bytes) {
        return 0;
    }
    u64::from_le_bytes(bytes)
}

/// `address` in window A moved to window B; as it is outside window A,
/// with the windows one, or before the pager made them.
pub(crate) fn window_b(address: u64) -> u64 {
    let Some(&[a, size, b]) = WINDOWS.get() else {
        return address;
    };
    let (a, size, b) = (read_u64(a), read_u64(size), read_u64(b));
    if a == 0 || size == 0 || address < a || address - a >= size {
        return address;
    }
    address - a + b
}

/// The physical chunks of the resource map at `map`, each its destination
/// in window A and its size: those after its virtual chunks, as its first
/// two bytes count them.
pub(crate) fn physical_chunks(map: u64) -> Vec<(u64, u64)> {
    let Ok(at) = usize::try_from(map) else {
        return Vec::new();
    };
    let mut counts = [0_u8; 2];
    if at == 0 || !ravana_sys::safe::read(at, &mut counts) {
        return Vec::new();
    }
    let (virtual_chunks, physical) = (usize::from(counts[0]), usize::from(counts[1]));
    (virtual_chunks..virtual_chunks + physical)
        .filter_map(|index| {
            let chunk = at.checked_add(MAP_CHUNKS + MAP_CHUNK_BYTES * index)?;
            let destination = read_u64(chunk + 8);
            let size = read_u64(chunk + 16);
            (destination != 0).then_some((destination, size))
        })
        .collect()
}

/// In place of freeing a chunk alone: the registry told the chunk at
/// `address`, in window A, of `size` bytes goes, then the chunk freed as
/// the game asked.
extern "system" fn free_single_chunk(address: u64, size: u64, physical: u64) -> u64 {
    release(window_b(address), size);
    let at = ORIGINALS[SINGLE].load(Ordering::Acquire);
    let function =
        unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64, u64) -> u64>(at) };
    function(address, size, physical)
}

/// In place of releasing a resource map: the registry told each of the
/// map's physical chunks goes, then the map released as the game asked.
extern "system" fn resource_map_release(manager: u64, map: u64) -> u64 {
    for (destination, size) in physical_chunks(map) {
        release(window_b(destination), size);
    }
    let at = ORIGINALS[MAP].load(Ordering::Acquire);
    let function = unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64) -> u64>(at) };
    function(manager, map)
}

/// The code put in each function's place, with the place of
/// [`ORIGINALS`] that keeps it as it was.
fn hooks_of(
    table: &PagerReleases,
) -> [(&'static str, ravana_title::hooks::Function, usize, usize); 2] {
    let [(single_name, single), (map_name, map)] = table.functions();
    [
        (
            single_name,
            single,
            free_single_chunk as *const () as usize,
            SINGLE,
        ),
        (
            map_name,
            map,
            resource_map_release as *const () as usize,
            MAP,
        ),
    ]
}

/// Tells the registry, when it takes events, the streamed chunks' finals
/// (`crate::streamed`), the streamed buffers' allotments and, when they
/// are on, the host structures the range of `size` bytes at `start` given
/// back.
fn release(start: u64, size: u64) {
    if placing::on() {
        placing::released(start, size.max(1));
    }
    if ravana_graphics::structures::on() {
        ravana_graphics::structures::released(start, size);
    }
    crate::streamed::released(start, size);
    if let (Ok(start), Ok(size)) = (usize::try_from(start), usize::try_from(size)) {
        ravana_graphics::memory::allotted::released(start, size);
    }
}

/// Whether the pager's releases are heard: their code in place, or the
/// arena telling its own.
static HEARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the pager's releases are heard.
pub(crate) fn heard() -> bool {
    HEARD.load(Ordering::Acquire)
}

/// Puts code in the place of the pager's two release statements in the
/// image at `base`, whose executable hashes to `build`, when the registry
/// takes events, streamed chunks are final or host structures are asked
/// for, and Ravana knows the build: both starts checked first,
/// neither taken over when one differs, said; with Ravana's arena in the
/// pager's place, the arena tells its releases instead. Called before the
/// game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !placing::on()
        && !ravana_graphics::memory::streamed::wanted()
        && !ravana_graphics::structures::wanted()
    {
        return;
    }
    if crate::pager::arena_placed() {
        ravana_platform::xmem::pager::tell_releases(release);
        HEARD.store(true, Ordering::Release);
        tracing::info!(target: "d3d12", "the arena's releases are told to the texture registry, the streamed chunks' finals and the host structures");
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "d3d12", "the pager's releases are unknown for this build; the texture registry lets idle entries go instead, and prebuilt structures stand until their address is built again");
        return;
    };
    let table = hooks.pager_releases;
    if let Some(offset) = table.verify(base, ravana_sys::patch::holds) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "a release function of the pager is not as this build has it; the texture registry lets idle entries go instead");
        return;
    }
    let pager = hooks.stream_pager;
    let _ = WINDOWS.set([
        base + pager.window_a,
        base + pager.window_size,
        base + pager.window_b,
    ]);
    for (name, function, hook, place) in hooks_of(&table) {
        let placed = unsafe {
            ravana_sys::patch::detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                &ORIGINALS[place],
            )
        };
        if let Err(error) = placed {
            tracing::warn!(target: "d3d12", name, offset = format_args!("{:#x}", function.offset), %error, "a release function of the pager could not be taken over; the texture registry lets idle entries go instead");
            return;
        }
    }
    HEARD.store(true, Ordering::Release);
    tracing::info!(target: "d3d12", "the pager's releases are heard by the texture registry, the streamed chunks' finals and the host structures");
}

#[cfg(test)]
mod tests;
