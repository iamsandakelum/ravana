//! The rain's height range taken with the view it belongs to, with
//! `RAVANA_RAIN_RANGE` (on unless 0). In rain the game draws a depth map
//! of the scene around the camera from above and the weathering's height
//! map build makes world heights of it with the rain collision phase's top
//! and bottom, which the game tick writes together with the phase's view.
//! The phase's prepare copies the view for the depth draws at the update
//! and render sync, but the build reads the top and bottom when the render
//! thread records it, by when the next tick may have written the next
//! frame's: that frame's depth is then made into heights with another
//! frame's range, so for a frame whenever the range moves, sheltered and
//! open ground swap their wetness and the ground fog jumps. Code put after
//! the prepare copies the range with the view, and the build's two calls of
//! the phase's getter go to code returning an address at which the load
//! after each reads the copy's top or bottom; before any prepare, or where
//! only one call could be changed, both read the phase as the game leaves
//! it. Once a minute the build read the copy, a line tells how often, and
//! how often the phase's own range had moved on by then.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::RainRange;

/// `RAVANA_RAIN_RANGE`, on unless 0: the height map build reads the range
/// the prepare copied with the view.
static RAIN_RANGE: Flag = Flag::new("RAVANA_RAIN_RANGE", Rule::OnUnlessZero);

/// The prepare as it was.
static PREPARE: AtomicUsize = AtomicUsize::new(0);

/// The phase's getter, by address.
static GETTER: AtomicUsize = AtomicUsize::new(0);

/// Where the range lies in the phase.
static RANGE_OFFSET: AtomicUsize = AtomicUsize::new(0);

/// The phase whose prepare ran last; 0 before any did.
static PHASE: AtomicUsize = AtomicUsize::new(0);

/// Whether both of the build's calls go to [`copied_range`].
static BOTH_CALLS: AtomicBool = AtomicBool::new(false);

/// The top and the bottom as the phase had them at its last prepare, the
/// floats' bits in the phase's order: the build's two loads read them here.
static COPIED: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// The build's reads of the copy since the last line, then those at which
/// the phase's own range had moved on from it.
static READS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The meter's seconds since the last line.
static SECONDS: AtomicU64 = AtomicU64::new(0);

/// The meter's seconds a line covers.
const MINUTE: u64 = 60;

/// The prepare: the phase and three registers more.
type Four = extern "system" fn(u64, u64, u64, u64) -> u64;

/// The phase's getter.
type Getter = extern "system" fn() -> usize;

/// The top and bottom of the phase at `phase`, the floats' bits.
///
/// # Safety
///
/// `phase` is the rain collision phase, which lives while the game runs,
/// and the range's offset was set.
unsafe fn range_of(phase: usize) -> [u32; 2] {
    let at = phase + RANGE_OFFSET.load(Ordering::Relaxed);
    unsafe { std::ptr::with_exposed_provenance::<[u32; 2]>(at).read_volatile() }
}

/// Keeps `pair`, the range of the phase at `phase` just prepared, for the
/// build.
fn keep(phase: usize, pair: [u32; 2]) {
    COPIED[0].store(pair[0], Ordering::Relaxed);
    COPIED[1].store(pair[1], Ordering::Relaxed);
    PHASE.store(phase, Ordering::Release);
}

/// After the prepare as it was: the range copied with the view.
extern "system" fn prepared(phase: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    let at = PREPARE.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Four>(at) };
    let result = original(phase, rdx, r8, r9);
    let held = usize::try_from(phase).unwrap_or(0);
    if held != 0 {
        keep(held, unsafe { range_of(held) });
    }
    result
}

/// In the place of the phase's getter at the build's two calls: an address
/// at which the load after each reads the copy's top or bottom, counted
/// with whether the phase's own range moved on; the phase itself before any
/// prepare or while only one call was changed.
extern "system" fn copied_range() -> usize {
    let phase = PHASE.load(Ordering::Acquire);
    if phase == 0 || !BOTH_CALLS.load(Ordering::Relaxed) {
        let getter = GETTER.load(Ordering::Acquire);
        let original = unsafe { std::mem::transmute::<usize, Getter>(getter) };
        return original();
    }
    let copy = [
        COPIED[0].load(Ordering::Relaxed),
        COPIED[1].load(Ordering::Relaxed),
    ];
    READS[0].fetch_add(1, Ordering::Relaxed);
    if unsafe { range_of(phase) } != copy {
        READS[1].fetch_add(1, Ordering::Relaxed);
    }
    copy_address()
}

/// The address at which the range's offset finds the copy.
fn copy_address() -> usize {
    COPIED
        .as_ptr()
        .expose_provenance()
        .wrapping_sub(RANGE_OFFSET.load(Ordering::Relaxed))
}

/// Once a minute the build read the copy: how often, and how often the
/// phase's own range had moved on by then.
fn speak(_frames: u64, _long: bool) {
    if SECONDS.fetch_add(1, Ordering::Relaxed) + 1 < MINUTE {
        return;
    }
    SECONDS.store(0, Ordering::Relaxed);
    let [reads, moved] = READS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if reads > 0 {
        tracing::info!(target: "host", reads, moved, "the rain's height map was built with the range copied with its view, a minute; moved: reads after the game's own range had moved on (RAVANA_RAIN_RANGE)");
    }
}

/// Puts the copy in place in the image at `base` whose executable hashes
/// to `build`, with `RAVANA_RAIN_RANGE` on: the prepare's start and the
/// build's two calls checked first, nothing changed when one differs.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !RAIN_RANGE.on() {
        return;
    }
    let Some(range): Option<RainRange> = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.rain_range)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; the rain's height range is read as the game leaves it (RAVANA_RAIN_RANGE)");
        return;
    };
    if let Some(offset) = range.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's rain collision phase differs from the known build's; its height range is read as the game leaves it");
        return;
    }
    RANGE_OFFSET.store(range.range_offset, Ordering::Release);
    GETTER.store(base + range.getter, Ordering::Release);
    let prepare = range.prepare;
    let placed = unsafe {
        detour::detour(
            base + prepare.offset,
            prepare.start,
            prepare.moved,
            prepared as *const () as usize,
            &PREPARE,
        )
    };
    if let Err(error) = placed {
        tracing::warn!(target: "host", %error, "the rain collision phase's prepare could not be taken over; its height range is read as the game leaves it");
        return;
    }
    let retargeted = range.build_calls.iter().try_for_each(|call| unsafe {
        patch::retarget(
            base + call.offset,
            base + range.getter,
            copied_range as *const () as usize,
        )
    });
    if let Err(error) = retargeted {
        tracing::warn!(target: "host", %error, "the height map build's reads could not both be changed; the rain's height range is read as the game leaves it");
        return;
    }
    BOTH_CALLS.store(true, Ordering::Release);
    ravana_graphics::output::meter::add_speaker(speak);
    tracing::info!(target: "host", "the rain's height map is built with the range copied with its view (RAVANA_RAIN_RANGE)");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{BOTH_CALLS, COPIED, RANGE_OFFSET, READS, copied_range, copy_address, keep};

    /// A phase's range at offset 0xF50, top then bottom, as its floats'
    /// bits.
    fn phase_with(top: f32, bottom: f32) -> Vec<u32> {
        let mut words = vec![0; 0xF58 / 4];
        words[0xF50 / 4] = top.to_bits();
        words[0xF54 / 4] = bottom.to_bits();
        words
    }

    /// After a prepare, the build's getter gives an address at which the
    /// top and the bottom read as the prepare left them though the phase's
    /// own range has moved on, which is counted; reads of a range that
    /// stayed count as reads only.
    #[test]
    fn the_build_reads_the_range_its_view_was_prepared_with() {
        RANGE_OFFSET.store(0xF50, Ordering::Release);
        BOTH_CALLS.store(true, Ordering::Release);
        let mut phase = phase_with(120.0, -30.0);
        let at = phase.as_ptr().expose_provenance();
        keep(at, [phase[0xF50 / 4], phase[0xF54 / 4]]);
        phase[0xF50 / 4] = 125.5_f32.to_bits();
        let before = READS.each_ref().map(|count| count.load(Ordering::Relaxed));
        let given = copied_range();
        let read = |offset: usize| {
            f32::from_bits(unsafe {
                std::ptr::with_exposed_provenance::<u32>(given + offset).read()
            })
        };
        assert_eq!(given, copy_address());
        assert_eq!((read(0xF50), read(0xF54)), (120.0, -30.0));
        keep(at, [phase[0xF50 / 4], phase[0xF54 / 4]]);
        let _ = copied_range();
        let after = READS.each_ref().map(|count| count.load(Ordering::Relaxed));
        assert_eq!([after[0] - before[0], after[1] - before[1]], [2, 1]);
        assert_eq!(COPIED[0].load(Ordering::Relaxed), 125.5_f32.to_bits());
        drop(phase);
        keep(0, [0, 0]);
        BOTH_CALLS.store(false, Ordering::Release);
    }
}
