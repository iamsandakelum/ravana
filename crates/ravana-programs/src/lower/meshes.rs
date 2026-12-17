//! What the lowering made of a mesh program's counts and outputs, and the
//! process's tally of it over the emissions that succeeded, which the
//! bench reports. Each emission counts, so a program the ladder emits twice
//! counts twice.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The tally's name for counts set as the request asks, where their
/// values are made.
pub const ASKED: &str = "as asked, where made";

/// The tally's name for counts set as the request asks, two constants,
/// before the body.
pub const FIXED: &str = "as asked, two constants";

/// Why a mesh program lowered with the switch at 0 keeps its maxima.
pub const SWITCHED_OFF: &str = "the switch at 0";

/// Why a mesh program whose lowering failed with the counts as asked, or
/// with its outputs stored where made, keeps its maxima: it was lowered
/// again without them.
pub const FELL_BACK: &str = "lowered again without them";

/// How a mesh program sets its counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountsSet {
    /// As its allocation request asks, at the end of the block where their
    /// values are made.
    Asked,
    /// As its request asks, two constants, before its body.
    Fixed,
    /// Its maxima, for this reason.
    Maxima(&'static str),
}

impl CountsSet {
    /// Its name in the tally: [`ASKED`], [`FIXED`] or the reason.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Asked => ASKED,
            Self::Fixed => FIXED,
            Self::Maxima(why) => why,
        }
    }
}

/// What the lowering made of a mesh program's counts and outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MeshMade {
    /// How it sets its counts; none for a program of another stage.
    pub counts: Option<CountsSet>,
    /// The channels of its exports stored where their values are made, and
    /// those of its exports that could be.
    pub stored_early: [u32; 2],
}

/// The mesh emissions that succeeded, by how each set its counts, and the
/// channels their exports stored where their values are made.
#[derive(Debug)]
pub struct MeshTally {
    /// The emissions by how they set their counts, by [`CountsSet::name`].
    counts: Mutex<BTreeMap<&'static str, u64>>,
    /// The emissions storing some channel where its value is made.
    early: AtomicU64,
    /// The channels stored where made, and those that could be.
    channels: [AtomicU64; 2],
}

impl MeshTally {
    /// None counted.
    pub const fn new() -> Self {
        Self {
            counts: Mutex::new(BTreeMap::new()),
            early: AtomicU64::new(0),
            channels: [AtomicU64::new(0), AtomicU64::new(0)],
        }
    }

    /// Counts an emission that made `made`; one of another stage is not
    /// counted.
    pub fn count(&self, made: &MeshMade) {
        let Some(counts) = made.counts else {
            return;
        };
        *self
            .counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(counts.name())
            .or_default() += 1;
        if made.stored_early[0] > 0 {
            self.early.fetch_add(1, Ordering::Relaxed);
        }
        for (sum, channels) in self.channels.iter().zip(made.stored_early) {
            sum.fetch_add(u64::from(channels), Ordering::Relaxed);
        }
    }

    /// The emissions by how they set their counts, by name; those storing
    /// some channel where made; and the channels stored where made, and
    /// those that could be.
    pub fn read(&self) -> (Vec<(&'static str, u64)>, u64, [u64; 2]) {
        let counts = self
            .counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(&name, &count)| (name, count))
            .collect();
        (
            counts,
            self.early.load(Ordering::Relaxed),
            self.channels
                .each_ref()
                .map(|sum| sum.load(Ordering::Relaxed)),
        )
    }
}

impl Default for MeshTally {
    fn default() -> Self {
        Self::new()
    }
}

/// The process's tally of mesh emissions, which the bench reports.
pub static MESH_TALLY: MeshTally = MeshTally::new();
