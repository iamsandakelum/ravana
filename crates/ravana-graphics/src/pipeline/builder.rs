//! The console's ray-tracing structure builder, spec 09 3.18. Its
//! pipelines are those of one compute stage whose native program keeps
//! root parameters in a user table. Its stages feed each other through
//! plain title memory between the title's own objects, and a root view has
//! no size, so a stage running on what a stage left out never wrote
//! stores at offsets made of garbage over its neighbours. So it runs all
//! or none: without `RAVANA_BVH_BUILDER=1` never, its draws and dispatches
//! dropped; with it, at a dispatch of it, only while every builder
//! pipeline the title made has a PC pipeline, all made there and then the
//! first time. While one cannot be made the builder stays off, until the
//! title makes another; a dispatch of it that cannot be bound rests it for
//! that frame and the next, said 20 times at most. The first of its
//! pipelines the title makes, and the first call of it dropped while it is
//! off, are said.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::container::{Container, Tag};
use ravana_programs::front::user_table;
use ravana_programs::native;

use super::Shader;
use super::host_build;
use super::record::Record;

/// The builder may run: `RAVANA_BVH_BUILDER=1`.
static BVH_BUILDER: Flag = Flag::new("RAVANA_BVH_BUILDER", Rule::OnlyIfOne);

/// The rests said, up to [`RESTS_TOLD`].
static RESTS: AtomicU32 = AtomicU32::new(0);

/// Whether the first of its pipelines was said.
static FIRST_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a call of it dropped while it may not run was said.
static OFF_SAID: AtomicBool = AtomicBool::new(false);

/// The rests said at most.
const RESTS_TOLD: u32 = 20;

/// The builder's dispatches the title recorded, run or dropped.
static DISPATCHES: AtomicU64 = AtomicU64::new(0);

/// Counts a dispatch of the builder the title recorded.
pub fn dispatched() {
    DISPATCHES.fetch_add(1, Ordering::Relaxed);
}

/// The builder's dispatches the title recorded so far, run or dropped.
pub fn dispatches() -> u64 {
    DISPATCHES.load(Ordering::Relaxed)
}

/// The builder's pipelines and whether it runs.
#[derive(Debug, Default)]
struct Builder {
    /// Every builder pipeline the title made.
    records: Vec<Arc<Record>>,
    /// Whether every one of them has a PC pipeline.
    whole: bool,
    /// The count of pipelines when one could not be made; 0 for none.
    off_at: usize,
    /// The first frame it may run in again.
    rests_until: u64,
}

/// The builder.
static BUILDER: Mutex<Builder> = Mutex::new(Builder {
    records: Vec::new(),
    whole: false,
    off_at: 0,
    rests_until: 0,
});

/// Whether the builder may run at all.
pub fn on() -> bool {
    BVH_BUILDER.on()
}

/// Whether a pipeline of `stages` is one of the builder's: one compute
/// stage whose container holds a native program with a user table, as
/// worked out when the shader was interned.
pub fn of_builder(stages: &[Arc<Shader>]) -> bool {
    let [shader] = stages else {
        return false;
    };
    shader.stage == "compute" && shader.facts.user_table
}

/// Whether the container `bytes` holds a native program keeping root
/// parameters in a user table.
pub(crate) fn keeps_a_user_table(bytes: &[u8]) -> bool {
    Container::parse(bytes)
        .ok()
        .and_then(|container| {
            container
                .part(Tag::DXIL)
                .or_else(|| container.part(Tag::ACCC))
        })
        .and_then(|part| native::programs(part).ok())
        .is_some_and(|programs| programs.iter().any(user_table::has_table))
}

/// Notes `record`, a pipeline the title made: one of the builder's makes
/// the builder whole no more, the first said.
pub fn note(record: &Arc<Record>) {
    if !record.builds() {
        return;
    }
    if !FIRST_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "pipelines", pipeline = %record.key_hex(), runs = on(), "the title makes the ray-tracing structure builder's pipelines; they run only with RAVANA_BVH_BUILDER=1, all or none");
    }
    let mut builder = BUILDER.lock().unwrap_or_else(PoisonError::into_inner);
    builder.records.push(Arc::clone(record));
    builder.whole = false;
}

/// Whether the builder runs at a dispatch of it in `frame`: never without
/// `RAVANA_BVH_BUILDER=1`; otherwise as `decide` says, its pipelines
/// made there and then.
pub fn runs(frame: u64) -> bool {
    if !on() {
        if !OFF_SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "pipelines", "a call of the ray-tracing structure builder is dropped, as are all of its calls without RAVANA_BVH_BUILDER=1");
        }
        return false;
    }
    let mut builder = BUILDER.lock().unwrap_or_else(PoisonError::into_inner);
    decide(&mut builder, frame, |record| {
        if record.result().is_none() {
            record.publish(host_build::make(record));
        }
        record.result().is_some_and(Result::is_ok)
    })
}

/// Whether `builder` runs in `frame`, `made` making a pipeline when it
/// has none and saying whether it has one now: not while it is off for
/// the pipelines it had when one could not be made, which no pipeline
/// also is, or resting; at once when whole; else only once every pipeline
/// is made, said either way.
fn decide(builder: &mut Builder, frame: u64, made: impl Fn(&Arc<Record>) -> bool) -> bool {
    if builder.off_at == builder.records.len() || frame < builder.rests_until {
        return false;
    }
    if builder.whole {
        return true;
    }
    let missing: Vec<String> = builder
        .records
        .iter()
        .filter(|record| !made(record))
        .map(|record| record.key_hex())
        .collect();
    if !missing.is_empty() {
        builder.off_at = builder.records.len();
        tracing::warn!(target: "pipelines", missing = missing.len(), of = builder.records.len(), which = ?missing, "the ray-tracing structure builder stays off: not all of its pipelines have a PC pipeline, and its stages run all or none");
        return false;
    }
    builder.off_at = 0;
    builder.whole = true;
    tracing::info!(target: "pipelines", pipelines = builder.records.len(), "the ray-tracing structure builder runs: all of its pipelines have PC pipelines");
    true
}

/// Rests the builder for `frame` and the next, as a dispatch of it could
/// not be bound for `why`; said 20 times at most.
pub fn rest(frame: u64, why: &str) {
    let mut builder = BUILDER.lock().unwrap_or_else(PoisonError::into_inner);
    builder.rests_until = frame + 2;
    if RESTS.fetch_add(1, Ordering::Relaxed) < RESTS_TOLD {
        tracing::warn!(target: "pipelines", why, "the ray-tracing structure builder sits out two frames, as its stages run together or not at all");
    }
}

#[cfg(test)]
mod tests;
