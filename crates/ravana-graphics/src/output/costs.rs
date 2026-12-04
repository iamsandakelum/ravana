//! What submissions cost, for spec 03 3.16's frame-rate line: the
//! processor time a submission takes before its lists go to the card,
//! within it the copies of title memory brought up and sent to card sides
//! and the textures staged for upload with their bytes, the time the card
//! takes to run the lists, and the time and bytes of bringing back what
//! shaders wrote, with the indirect executions recorded; and what held a
//! frame: the staging of uploads a submission waited for, the work queues
//! held for signals, and the draws and dispatches held for their
//! pipelines. Each is counted where it happens and taken by the line once
//! a second.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::meter::Figures;

/// A kind of cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cost {
    /// A submission on the processor before its lists go to the card.
    Preparing,
    /// Title memory brought up into its copies and sent to card sides.
    Copies,
    /// Textures staged for upload.
    Textures,
    /// The card running the lists, waited for.
    Card,
    /// What shaders wrote brought back to title memory.
    CopyBack,
    /// Work a queue held for a signal, from held to let go.
    SignalHold,
    /// Draws and dispatches held for their pipelines, summed over the
    /// threads that waited, so a frame's may pass the frame's length.
    PipelineHold,
}

/// The kinds counted.
const KINDS: usize = 7;

/// Microseconds counted of each kind since the last take.
static MICROS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Bytes counted of each kind since the last take.
static BYTES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// The indirect executions recorded as of the last take.
static INDIRECT_TAKEN: AtomicU64 = AtomicU64::new(0);

/// Counts `elapsed` and `bytes` of `cost`.
pub fn add(cost: Cost, elapsed: Duration, bytes: u64) {
    let at = cost as usize;
    let micros = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    if micros != 0 {
        MICROS[at].fetch_add(micros, Ordering::Relaxed);
    }
    if bytes != 0 {
        BYTES[at].fetch_add(bytes, Ordering::Relaxed);
    }
}

/// The microseconds and bytes of each kind counted between two takes, in
/// the order of [`Cost`], and the indirect executions recorded between
/// them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// Microseconds of each kind.
    pub micros: [u64; KINDS],
    /// Bytes of each kind.
    pub bytes: [u64; KINDS],
    /// Indirect executions.
    pub indirect: u64,
}

/// What was counted since the last take, the counts starting again.
pub fn take() -> Taken {
    let indirect = crate::draw::run::indirect_executions();
    Taken {
        micros: MICROS
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed)),
        bytes: BYTES
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed)),
        indirect: indirect.saturating_sub(INDIRECT_TAKEN.swap(indirect, Ordering::Relaxed)),
    }
}

impl Taken {
    /// The milliseconds and megabytes a frame of `cost` over `frames`
    /// frames; nothing over none.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a second's microseconds and bytes are far below 2^52"
    )]
    pub fn per_frame(&self, cost: Cost, frames: u64) -> (f64, f64) {
        if frames == 0 {
            return (0.0, 0.0);
        }
        let at = cost as usize;
        let frames = frames as f64;
        (
            self.micros[at] as f64 / 1_000.0 / frames,
            self.bytes[at] as f64 / f64::from(1_u32 << 20) / frames,
        )
    }

    /// Fills the cost figures of `figures` for `frames` frames: preparing,
    /// copies, textures, the card, copying back, the indirect executions
    /// and what held a frame, uploads by their staging, signals and
    /// pipelines, each a frame.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a second's indirect executions are far below 2^52"
    )]
    pub fn fill(&self, figures: &mut Figures, frames: u64) {
        figures.preparing = self.per_frame(Cost::Preparing, frames).0;
        figures.copies = self.per_frame(Cost::Copies, frames);
        figures.textures = self.per_frame(Cost::Textures, frames);
        figures.card = self.per_frame(Cost::Card, frames).0;
        figures.copying_back = self.per_frame(Cost::CopyBack, frames);
        figures.held = (
            self.per_frame(Cost::Textures, frames).0,
            self.per_frame(Cost::SignalHold, frames).0,
            self.per_frame(Cost::PipelineHold, frames).0,
        );
        figures.indirect = if frames == 0 {
            0.0
        } else {
            self.indirect as f64 / frames as f64
        };
    }
}
