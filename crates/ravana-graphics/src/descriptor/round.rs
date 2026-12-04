//! The title's own writes into its placed shader-visible descriptor heaps
//! (spec 05 3.23 at its plainest). The title copies descriptor records
//! into a heap placed in its own memory as bytes, with no call, so the
//! card side never hears of them. Before each submission's lists run, a
//! round asks the write log which pages of every such heap with a card
//! side were written since the round before, and makes again on the card
//! the slots on them: a slot made from the same record is left as it is,
//! and one holding no record that shows nothing is passed by. A run of
//! pages that cannot be read is left for the round after its next write.
//! Memory the write log cannot answer for is looked at whole every round,
//! said once.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::heap::{self, DescriptorHeap};
use super::pc::{self, PcHeap};
use super::record::VIEW_TAG;
use crate::host::Host;
use crate::memory::copy::Notes;

/// Whether a heap the write log cannot answer for was said.
static UNWATCHED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the first slot a round made again was said.
static FIRST_SAID: AtomicBool = AtomicBool::new(false);

/// Slots rounds looked at.
static LOOKED: AtomicU64 = AtomicU64::new(0);

/// Slots rounds made again on the card, or found made from the same
/// record.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// What rounds keep of one heap: the pages last looked at, and whether
/// the write log cannot answer for the heap's memory.
#[derive(Debug, Default)]
pub struct Seen {
    /// Per page of the heap: the write log's stamp it was last looked at
    /// after.
    notes: Notes,
    /// Whether the write log cannot answer for the heap's memory.
    unwatched: bool,
}

impl Seen {
    /// The runs of `[from, to)` written since they were last looked at;
    /// the whole range when the write log cannot answer, from then on.
    fn stale(&mut self, (from, to): (u64, u64)) -> Vec<(u64, u64)> {
        if !self.unwatched {
            let mut written = Vec::new();
            let asked = ravana_watch::ask::query(
                usize::try_from(from).unwrap_or(0),
                usize::try_from(to).unwrap_or(0),
                true,
                &mut written,
            );
            if let Some(now) = asked {
                return self
                    .notes
                    .stale(from, (from, to), &written, now, false)
                    .iter()
                    .map(|run| (run.from, run.to))
                    .collect();
            }
            self.unwatched = true;
            if !UNWATCHED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", from = format_args!("{from:#x}"), "the write log cannot answer for a placed descriptor heap's memory: it is looked at whole each submission");
            }
        }
        vec![(from, to)]
    }
}

/// A heap's slots as a round looks at them: where slot 0 lies, the bytes
/// between slots and how many are mirrored on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// The address of slot 0.
    pub start: u64,
    /// The bytes between slots.
    pub step: u64,
    /// The slots mirrored.
    pub count: u32,
}

impl Shape {
    /// The address past the last mirrored slot.
    pub const fn end(self) -> u64 {
        self.start + self.step * self.count as u64
    }

    /// The slots `[from, to)` of memory touches, whole: the first and the
    /// one past the last, within the mirrored slots; none outside them.
    pub fn slots(self, (from, to): (u64, u64)) -> (u32, u32) {
        let (from, to) = (from.max(self.start), to.min(self.end()));
        if from >= to || self.step == 0 {
            return (0, 0);
        }
        let first = (from - self.start) / self.step;
        let last = (to - self.start).div_ceil(self.step);
        (
            u32::try_from(first).unwrap_or(u32::MAX),
            u32::try_from(last).unwrap_or(u32::MAX).min(self.count),
        )
    }
}

/// The slots of `shape` from `first` that hold a record, read from
/// `bytes`, which hold those slots whole from `first` on.
pub fn with_records(shape: Shape, first: u32, bytes: &[u8]) -> Vec<(u32, bool)> {
    let step = usize::try_from(shape.step).unwrap_or(0).max(4);
    (first..)
        .zip(bytes.chunks_exact(step))
        .map(|(slot, words)| {
            let tag = words
                .first_chunk::<4>()
                .is_some_and(|tag| u32::from_le_bytes(*tag) == VIEW_TAG);
            (slot, tag)
        })
        .collect()
}

/// Makes again on `card` the slots of `title` on the pages written since
/// the round before, on `host`: whether any was asked.
fn round_of(host: &Host, title: &DescriptorHeap, card: &PcHeap) -> bool {
    let shape = Shape {
        start: title.start() as u64,
        step: u64::from(title.increment()),
        count: title.count().min(card.sizing().mirrored),
    };
    if shape.step == 0 || shape.count == 0 {
        return false;
    }
    let runs = title.seen().stale((shape.start, shape.end()));
    let mut asked = false;
    for run in runs {
        let (first, last) = shape.slots(run);
        if first >= last {
            continue;
        }
        let at = shape.start + u64::from(first) * shape.step;
        let length = usize::try_from(u64::from(last - first) * shape.step).unwrap_or(0);
        let mut bytes = vec![0_u8; length];
        if !ravana_sys::safe::read(usize::try_from(at).unwrap_or(0), &mut bytes) {
            continue;
        }
        let slots = with_records(shape, first, &bytes);
        LOOKED.fetch_add(slots.len() as u64, Ordering::Relaxed);
        for (slot, record) in slots {
            if record || card.shows(slot) {
                pc::rebuild_slot(host, card, title, slot, false);
                ASKED.fetch_add(1, Ordering::Relaxed);
                asked = true;
            }
        }
    }
    asked
}

/// Runs a round on `host` over every placed shader-visible heap with a
/// card side, before a submission's lists run; the first slot asked for
/// is said once, with the slots looked at so far.
pub fn round(host: &Host) {
    let mut asked = false;
    heap::each_visible(|title| {
        if !title.placed() {
            return;
        }
        if let Some(card) = title.made_card_side() {
            asked |= round_of(host, title, &card);
        }
    });
    if asked && !FIRST_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "d3d12",
            looked = LOOKED.load(Ordering::Relaxed),
            asked = ASKED.load(Ordering::Relaxed),
            "the title's own writes into its placed descriptor heaps are followed at each submission"
        );
    }
}

/// Slots rounds looked at, and slots they asked the card side to make.
pub fn counts() -> (u64, u64) {
    (
        LOOKED.load(Ordering::Relaxed),
        ASKED.load(Ordering::Relaxed),
    )
}
