//! Calls dropped, by why: the ray-tracing structure builder kept from
//! running, no pipeline set, a pipeline that has no host pipeline (left
//! out by choice, still being made or refused, as the build queue counts
//! them), a pipeline that does not fit its call, arguments or a count that
//! lie in no copy, a clamp that cannot be had, what a call binds that
//! cannot be had, a recording that refuses it, an indirect signature not
//! run, and an indirect mesh dispatch. Each second with any, a line after
//! the frame line says how many a frame each dropped.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::pipeline::build_queue;

/// Why a call was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The ray-tracing structure builder does not run.
    Builder,
    /// No pipeline was set.
    NoPipeline,
    /// The pipeline has no host pipeline, as the build queue tells why.
    Unmade,
    /// The pipeline does not fit the call.
    Misfit,
    /// The arguments or the count lie in no copy, or no command signature
    /// takes them.
    Uncopied,
    /// No clamp of the arguments could be had.
    Unclamped,
    /// What the call binds could not be had.
    Unbound,
    /// The recording refused the call.
    Unrecorded,
    /// The indirect signature is not one Ravana runs.
    Unsigned,
    /// An indirect mesh dispatch.
    IndirectMesh,
}

/// The whys counted here.
const WHYS: usize = 10;

/// The whys, in their order.
const ALL: [Why; WHYS] = [
    Why::Builder,
    Why::NoPipeline,
    Why::Unmade,
    Why::Misfit,
    Why::Uncopied,
    Why::Unclamped,
    Why::Unbound,
    Why::Unrecorded,
    Why::Unsigned,
    Why::IndirectMesh,
];

/// The calls each why dropped so far.
static COUNTS: [AtomicU64; WHYS] = [const { AtomicU64::new(0) }; WHYS];

impl Why {
    /// Its place among the counts.
    fn index(self) -> usize {
        ALL.iter().position(|&why| why == self).unwrap_or(0)
    }
}

/// Counts a call dropped for `why`, the speaker added at the first.
pub fn count(why: Why) {
    static SPEAKER: Once = Once::new();
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
    if let Some(counted) = COUNTS.get(why.index()) {
        counted.fetch_add(1, Ordering::Relaxed);
    }
}

/// The calls `why` dropped so far.
pub fn dropped(why: Why) -> u64 {
    COUNTS
        .get(why.index())
        .map_or(0, |counted| counted.load(Ordering::Relaxed))
}

/// The calls each why dropped so far, in the order of [`Why`].
pub fn totals() -> [u64; WHYS] {
    std::array::from_fn(|index| COUNTS[index].load(Ordering::Relaxed))
}

/// Each of `totals` a frame over the `frames` since the counts in `last`
/// were taken, which become `totals`.
#[expect(
    clippy::cast_precision_loss,
    reason = "calls and frames in a second are far below 2^52"
)]
fn per_frame<const N: usize>(totals: [u64; N], last: &[AtomicU64; N], frames: u64) -> [f64; N] {
    std::array::from_fn(|index| {
        let since =
            totals[index].saturating_sub(last[index].swap(totals[index], Ordering::Relaxed));
        if frames == 0 {
            0.0
        } else {
            since as f64 / frames as f64
        }
    })
}

/// The names of the counts [`spoken`] gives, in its order.
pub const SPOKEN: [&str; WHYS + 2] = [
    "builder",
    "no_pipeline",
    "misfit",
    "uncopied",
    "unclamped",
    "unbound",
    "unrecorded",
    "unsigned",
    "indirect_mesh",
    "left_out",
    "being_made",
    "refused",
];

/// The calls dropped between the totals `before` and `after`, as
/// [`spoken`] gives them, in words: each why that dropped any, with how
/// many; `none` where none did.
pub fn dropped_words(before: &[u64; WHYS + 2], after: &[u64; WHYS + 2]) -> String {
    let words: Vec<String> = SPOKEN
        .iter()
        .zip(before.iter().zip(after))
        .filter_map(|(name, (&before, &after))| {
            let dropped = after.saturating_sub(before);
            (dropped > 0).then(|| format!("{name}={dropped}"))
        })
        .collect();
    if words.is_empty() {
        String::from("none")
    } else {
        words.join(" ")
    }
}

/// The counts the speaker reads, and the frame records and the frame watch
/// take: those of [`Why`] but the unmade, then the build queue's calls left
/// out, still being made and refused, each since the run began.
pub fn spoken() -> [u64; WHYS + 2] {
    let counts = totals();
    let [left_out, being_made, refused] = [
        build_queue::dropped_left_out(),
        build_queue::dropped_being_made(),
        build_queue::dropped_refused(),
    ];
    let mut spoken = [0; WHYS + 2];
    let mut at = 0;
    for (index, &why) in ALL.iter().enumerate() {
        if why == Why::Unmade {
            continue;
        }
        spoken[at] = counts[index];
        at += 1;
    }
    spoken[WHYS - 1] = left_out;
    spoken[WHYS] = being_made;
    spoken[WHYS + 1] = refused;
    spoken
}

/// Says after the frame line, for a second of `frames` frames, how many
/// calls a frame each why dropped; nothing for a second with none.
fn speak(frames: u64, _long: bool) {
    static LAST: [AtomicU64; WHYS + 2] = [const { AtomicU64::new(0) }; WHYS + 2];
    let rates = per_frame(spoken(), &LAST, frames);
    if rates.iter().all(|&rate| rate == 0.0) {
        return;
    }
    let [
        builder,
        no_pipeline,
        misfit,
        uncopied,
        unclamped,
        unbound,
        unrecorded,
        unsigned,
        indirect_mesh,
        left_out,
        being_made,
        refused,
    ] = rates.map(|rate| format!("{rate:.1}"));
    tracing::info!(target: "d3d12", builder, left_out, being_made, refused, no_pipeline, misfit, uncopied, unclamped, unbound, unrecorded, unsigned, indirect_mesh, "calls a frame dropped, by why");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::{ALL, SPOKEN, Why, dropped_words, per_frame};

    /// The calls dropped between two totals read as each why that dropped
    /// any with how many, in the order spoken; none reads as none.
    #[test]
    fn drops_between_totals_read_as_words() {
        let before = [0_u64; SPOKEN.len()];
        let mut after = before;
        assert_eq!(dropped_words(&before, &after), "none");
        after[5] = 407;
        after[10] = 3;
        assert_eq!(dropped_words(&before, &after), "unbound=407 being_made=3");
        assert_eq!(dropped_words(&after, &after), "none");
    }

    /// Each why has a place of its own, in the order of the type.
    #[test]
    fn whys_have_places() {
        for (index, why) in ALL.iter().enumerate() {
            assert_eq!(why.index(), index);
        }
        assert_eq!(Why::IndirectMesh.index(), ALL.len() - 1);
    }

    /// Counts a frame over a second: what came since the last reading,
    /// shared by the frames, the reading kept for the next; nothing in a
    /// second without frames.
    #[test]
    fn counts_a_frame() {
        let last = [AtomicU64::new(10), AtomicU64::new(0)];
        assert_eq!(per_frame([30, 5], &last, 4), [5.0, 1.25]);
        assert_eq!(per_frame([30, 5], &last, 4), [0.0, 0.0]);
        assert_eq!(per_frame([40, 9], &last, 0), [0.0, 0.0]);
        assert_eq!(per_frame([48, 9], &last, 2), [4.0, 0.0]);
    }
}
