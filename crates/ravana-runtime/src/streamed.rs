//! What the game's streaming says of its resources' physical chunks, told
//! to their finals, behind `RAVANA_STREAMED_FINALS=1`, or with Ravana's
//! arena in the pager's place unless it is 0
//! (`ravana_graphics::memory::streamed`). Every placement ends in the
//! pager's write-back with the resource's map: its physical chunks are
//! final from then on, at the addresses the card is given for them in the
//! pager's card window. With the game's own pager, code put in the
//! write-back's place runs it as it was, then tells the chunks; with
//! Ravana's arena in the pager's place, its write-back tells them
//! (`crate::pager`). The chunks given back are told from the pager's two
//! release statements (`crate::releases`), whose code goes in first: a
//! placement told without them would leave chunks final after their
//! release, so without them nothing is told. Code in the place of the
//! game's three fills of vertex copies tells, after each, the vertex
//! buffer the owner's copy now shows, whose bytes copies take again.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_graphics::memory::streamed;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{BufferLayout, VertexCopyFills};

/// The write-back as it was, with the game's own pager.
static WRITE_BACK: AtomicUsize = AtomicUsize::new(0);

/// The fills of vertex copies as they were.
static FILLS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// Where the fills' owners keep their copies, and the write-combined
/// heap's buffer layout their vertex buffers are read with.
static OWNERS: OnceLock<(VertexCopyFills, BufferLayout)> = OnceLock::new();

/// Whether placements are told: the releases are heard.
static TELLING: AtomicBool = AtomicBool::new(false);

/// Whether placements and the fills of vertex copies are told.
pub(crate) fn telling() -> bool {
    TELLING.load(Ordering::Acquire)
}

/// The eight bytes of the game's at `at`, read through the guarded copy; 0
/// where they cannot be read.
fn pointer(at: usize) -> usize {
    let mut bytes = [0_u8; 8];
    if at == 0 || !ravana_sys::safe::read(at, &mut bytes) {
        return 0;
    }
    usize::from_le_bytes(bytes)
}

/// The game placed the resource whose map is at `map`: its physical chunks
/// told final at their card-window addresses, when placements are told.
/// Called after the write-back ran as it was, or by the arena's own.
pub(crate) fn placed_map(map: usize) {
    if !TELLING.load(Ordering::Acquire) {
        return;
    }
    let chunks: Vec<(usize, usize)> =
        crate::releases::physical_chunks(u64::try_from(map).unwrap_or(0))
            .into_iter()
            .filter_map(|(start, size)| {
                Some((
                    usize::try_from(crate::releases::window_b(start)).ok()?,
                    usize::try_from(size).ok()?,
                ))
            })
            .collect();
    streamed::placed(&chunks);
}

/// The game gives back the chunk of `size` bytes at `start`, in the card
/// window: told, when placements are told.
pub(crate) fn released(start: u64, size: u64) {
    if !TELLING.load(Ordering::Acquire) {
        return;
    }
    if let (Ok(start), Ok(size)) = (usize::try_from(start), usize::try_from(size)) {
        streamed::released(start, size);
    }
}

/// In the place of the pager's `write_back(map)`, with the game's own
/// pager: the function as it was, then the map's chunks told.
extern "system" fn writing_back(map: usize) -> u64 {
    let original = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(
            WRITE_BACK.load(Ordering::Acquire),
        )
    };
    let result = original(map);
    placed_map(map);
    result
}

/// Calls the fill kept at `place` of [`FILLS`] with the four argument
/// registers as they came, then tells the vertex buffer the owner's copy
/// now shows, to the streamed chunks' finals and to the streamed buffers'
/// allotments, which send its bytes up again.
fn fill(place: usize, owner: usize, (b, c, d): (usize, usize, usize)) -> u64 {
    let original = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize) -> u64>(
            FILLS[place].load(Ordering::Acquire),
        )
    };
    let result = original(owner, b, c, d);
    if !TELLING.load(Ordering::Acquire) {
        return result;
    }
    if let Some((fills, layout)) = OWNERS.get() {
        let copy = pointer(owner.saturating_add(fills.copy_at));
        let buffer = if copy == 0 {
            0
        } else {
            pointer(copy + fills.buffer_at)
        };
        if buffer != 0 {
            let shown = crate::combined::buffer_at(layout, buffer);
            let start = crate::releases::window_b(u64::try_from(shown.memory).unwrap_or(0));
            if let Ok(start) = usize::try_from(start) {
                streamed::filled(start, shown.length);
            }
            ravana_graphics::memory::allotted::filled(shown.memory, shown.length);
        }
    }
    result
}

/// In the place of the first fill of vertex copies.
extern "system" fn filling_0(owner: usize, b: usize, c: usize, d: usize) -> u64 {
    fill(0, owner, (b, c, d))
}

/// In the place of the second fill of vertex copies.
extern "system" fn filling_1(owner: usize, b: usize, c: usize, d: usize) -> u64 {
    fill(1, owner, (b, c, d))
}

/// In the place of the third fill of vertex copies.
extern "system" fn filling_2(owner: usize, b: usize, c: usize, d: usize) -> u64 {
    fill(2, owner, (b, c, d))
}

/// Puts the streamed chunks' code in the image at `base`, whose executable
/// hashes to `build`, when they are to be final: nothing when the build is
/// unknown or the pager's releases are not heard; the fills of vertex
/// copies first, then, with the game's own pager, the write-back, each
/// start checked, said either way. Called after the releases' code and
/// the arena's, before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !streamed::wanted() {
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; no streamed chunk is final");
        return;
    };
    if !crate::releases::heard() {
        tracing::warn!(target: "d3d12", "the pager's releases are not heard; no streamed chunk is final");
        return;
    }
    let fills = hooks.vertex_copy_fills;
    let _ = OWNERS.set((fills, hooks.write_combined.layout));
    if let Some(offset) = fills.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a fill of vertex copies differs from the known build's; no streamed chunk is final");
        return;
    }
    let hooked = [
        filling_0 as *const () as usize,
        filling_1 as *const () as usize,
        filling_2 as *const () as usize,
    ];
    for (place, ((name, function), hook)) in fills.functions().into_iter().zip(hooked).enumerate() {
        if let Err(error) = unsafe {
            detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                &FILLS[place],
            )
        } {
            tracing::warn!(target: "d3d12", name, %error, "a fill of vertex copies could not be taken over; no streamed chunk is final");
            return;
        }
    }
    if !crate::pager::arena_placed() {
        let site = hooks.stream_pager.write_back;
        let hook = writing_back as *const () as usize;
        if let Err(error) = unsafe {
            detour::detour(
                base + site.offset,
                site.start,
                site.moved,
                hook,
                &WRITE_BACK,
            )
        } {
            tracing::warn!(target: "d3d12", %error, "the pager's write-back could not be taken over; no streamed chunk is final");
            return;
        }
    }
    TELLING.store(true, Ordering::Release);
    tracing::info!(target: "d3d12", arena = crate::pager::arena_placed(), "streamed chunks are final from their placement to their release (RAVANA_STREAMED_FINALS)");
}

#[cfg(test)]
mod tests;
