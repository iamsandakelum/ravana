//! Four small functions the game runs many times a frame, each replaced
//! whole by Ravana's own (`RAVANA_NATIVE_TITLE_JOBS`, on unless 0), which
//! does the same work in fewer steps. In busy streets the frame waits on
//! the game's own threads, so their time saved is frame time.
//!
//! - [`keys::find`], a key's place in an index: a run of numbers, or a
//!   table of open addressing probed as the game probes it.
//! - [`spheres::choose`], the spheres around a point, eight at a time as
//!   the game's, with the record and the point read once, a block of
//!   nothing chosen left unwritten, and one- and two-block calls run
//!   without a loop.
//! - [`buckets::empty`], a bucket table's nodes put on its free list,
//!   sixteen buckets looked at at once and only those holding nodes
//!   written.
//! - [`dependants::release`], a finished job's dependants' counts, kept
//!   in seven planes of bits, lowered 256 jobs at a time where the game
//!   lowers 128.
//!
//! Each goes in only on build 1.0.2.1, where its first bytes are the known
//! ones and the processor has what its code needs: AVX2 for the last
//! three, with FMA and POPCNT for the spheres. Any other stays the game's
//! own, said once in the log.

mod buckets;
mod dependants;
mod keys;
mod spheres;

#[cfg(test)]
mod tests;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::detour;
use ravana_title::hooks::{Function, TitleJobs};

/// `0` keeps the game's own four functions.
static NATIVE_TITLE_JOBS: Flag = Flag::new("RAVANA_NATIVE_TITLE_JOBS", Rule::OnUnlessZero);

/// A processor feature a replacement's code needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Feature {
    /// The 256-bit integer vectors.
    Avx2,
    /// Fused multiply-add.
    Fma,
    /// The count of a word's set bits.
    Popcnt,
}

impl Feature {
    /// Its name, as the processor manuals spell it.
    const fn name(self) -> &'static str {
        match self {
            Self::Avx2 => "AVX2",
            Self::Fma => "FMA",
            Self::Popcnt => "POPCNT",
        }
    }

    /// Whether this processor has it.
    fn present(self) -> bool {
        match self {
            Self::Avx2 => std::arch::is_x86_feature_detected!("avx2"),
            Self::Fma => std::arch::is_x86_feature_detected!("fma"),
            Self::Popcnt => std::arch::is_x86_feature_detected!("popcnt"),
        }
    }
}

/// One of the four: the game's function, the address of Ravana's in its
/// place, and the features Ravana's needs.
#[derive(Debug, Clone, Copy)]
struct Replacement {
    /// Its name for the log.
    name: &'static str,
    /// The game's function.
    function: Function,
    /// Ravana's.
    with: usize,
    /// The features Ravana's needs.
    needs: &'static [Feature],
}

/// The four replacements of `jobs`, in the order they go in.
fn replacements(jobs: &TitleJobs) -> [Replacement; 4] {
    let [find, choose, empty, release] = jobs.functions();
    [
        Replacement {
            name: find.0,
            function: find.1,
            with: keys::find as *const () as usize,
            needs: &[],
        },
        Replacement {
            name: choose.0,
            function: choose.1,
            with: spheres::choose as *const () as usize,
            needs: &[Feature::Avx2, Feature::Fma, Feature::Popcnt],
        },
        Replacement {
            name: empty.0,
            function: empty.1,
            with: buckets::empty as *const () as usize,
            needs: &[Feature::Avx2],
        },
        Replacement {
            name: release.0,
            function: release.1,
            with: dependants::release as *const () as usize,
            needs: &[Feature::Avx2],
        },
    ]
}

/// The first of `needs` the processor lacks, `present` saying which it
/// has; none where it has them all.
fn lacking(needs: &[Feature], present: impl Fn(Feature) -> bool) -> Option<Feature> {
    needs.iter().copied().find(|&feature| !present(feature))
}

/// Puts `replacement` in the place of its function in the image at
/// `base`; why not, where it stays the game's.
fn place(base: usize, replacement: &Replacement) -> Result<(), String> {
    if let Some(feature) = lacking(replacement.needs, Feature::present) {
        return Err(format!("the processor lacks {}", feature.name()));
    }
    let function = replacement.function;
    unsafe { detour::replace(base + function.offset, function.start, replacement.with) }
        .map_err(|error| error.to_string())
}

/// Puts Ravana's four functions in the place of the game's in the image
/// at `base` whose executable hashes to `build`, unless
/// `RAVANA_NATIVE_TITLE_JOBS=0`: each only on build 1.0.2.1, where its
/// first bytes are the known ones and the processor has what Ravana's
/// needs, the rest left to the game and said. Called before the game
/// runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !NATIVE_TITLE_JOBS.on() {
        tracing::info!(target: "host", "four of the game's hot functions stay its own (RAVANA_NATIVE_TITLE_JOBS=0)");
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "host", "four of the game's hot functions stay its own: Ravana's are made for build 1.0.2.1 only (RAVANA_NATIVE_TITLE_JOBS)");
        return;
    };
    let mut placed = Vec::new();
    for replacement in replacements(&hooks.title_jobs) {
        match place(base, &replacement) {
            Ok(()) => placed.push(replacement.name),
            Err(why) => {
                tracing::warn!(target: "host", function = replacement.name, %why, "one of the game's hot functions stays its own (RAVANA_NATIVE_TITLE_JOBS)");
            }
        }
    }
    if !placed.is_empty() {
        tracing::info!(target: "host", functions = %placed.join(", "), "the game's hot functions named run as Ravana's own (RAVANA_NATIVE_TITLE_JOBS)");
    }
}

/// The `u16` at `at`.
///
/// # Safety
///
/// The two bytes at `at` can be read.
unsafe fn half_word(at: usize) -> u16 {
    unsafe { std::ptr::with_exposed_provenance::<u16>(at).read_unaligned() }
}

/// The `u32` at `at`.
///
/// # Safety
///
/// The four bytes at `at` can be read.
unsafe fn word(at: usize) -> u32 {
    unsafe { std::ptr::with_exposed_provenance::<u32>(at).read_unaligned() }
}

/// The address at `at`.
///
/// # Safety
///
/// The eight bytes at `at` can be read.
unsafe fn pointer(at: usize) -> usize {
    unsafe { std::ptr::with_exposed_provenance::<usize>(at).read_unaligned() }
}

/// Writes `value` at `at`.
///
/// # Safety
///
/// The byte at `at` can be written.
unsafe fn put_byte(at: usize, value: u8) {
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(at).write(value) };
}

/// Writes `value` at `at`.
///
/// # Safety
///
/// The four bytes at `at` can be written.
unsafe fn put_word(at: usize, value: u32) {
    unsafe { std::ptr::with_exposed_provenance_mut::<u32>(at).write_unaligned(value) };
}

/// Writes the address `value` at `at`.
///
/// # Safety
///
/// The eight bytes at `at` can be written.
unsafe fn put_pointer(at: usize, value: usize) {
    unsafe { std::ptr::with_exposed_provenance_mut::<usize>(at).write_unaligned(value) };
}
