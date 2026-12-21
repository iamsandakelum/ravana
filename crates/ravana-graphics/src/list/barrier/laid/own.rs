//! The uses of Ravana's own in a title's list that take a laid copy to a
//! layout of their own, named for the barriers' line, and what each came
//! to a second: the lead-ins' moves to where a list took a copy and back
//! to where the title last stated one, the title's barriers told where a
//! copy was, and the entries that stated a layout a copy was not in, each
//! by the use that left the copy where it was, the title's own among them.

use std::sync::atomic::{AtomicU64, Ordering};

/// A use of Ravana's own of a laid copy inside a title's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// DLSS or FSR in the game's upscaler's place.
    Upscale = 0,
    /// The plain scale in the upscaler's place.
    Scale = 1,
    /// Frame generation's copy of the frame without the interface.
    Frame = 2,
    /// An alias fill from a placed copy's writer.
    AliasFill = 3,
    /// A read-back item's copy.
    Item = 4,
    /// A discard of the title's, which leaves the copy in the layout it has
    /// where the list has got to.
    Discard = 5,
}

/// How many uses [`Own`] names.
const USES: usize = 6;

impl Own {
    /// Every use, in order.
    const ALL: [Self; USES] = [
        Self::Upscale,
        Self::Scale,
        Self::Frame,
        Self::AliasFill,
        Self::Item,
        Self::Discard,
    ];

    /// Its name in the log.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Upscale => "upscaler",
            Self::Scale => "plain scale",
            Self::Frame => "frame copy",
            Self::AliasFill => "alias fill",
            Self::Item => "read-back item",
            Self::Discard => "discard",
        }
    }
}

/// The name of the use `by` in the log, the title's own for none.
pub const fn name_of(by: Option<Own>) -> &'static str {
    match by {
        Some(own) => own.name(),
        None => "the title",
    }
}

/// What is counted for each use.
#[derive(Debug, Clone, Copy)]
pub enum Fix {
    /// A lead-in moved a copy to where its list's own work took it.
    LedIn = 0,
    /// A lead-in moved a copy back to where the title last stated it.
    Returned = 1,
    /// A barrier of the title's was told where the use left a copy.
    Told = 2,
    /// An entry stated a layout before that the copy was not in.
    Disagreed = 3,
    /// A lead-in moved a copy to where a barrier of the title's states it,
    /// elsewhere than the title last stated it.
    Stated = 4,
}

/// How many kinds [`Fix`] names.
const FIXES: usize = 5;

/// The counts since the line last spoke, by use, the title's last.
static BY_USE: [[AtomicU64; FIXES]; USES + 1] =
    [const { [const { AtomicU64::new(0) }; FIXES] }; USES + 1];

/// Counts `amount` of `fix` by the use `by`, the title's for none.
pub fn count(by: Option<Own>, fix: Fix, amount: u64) {
    let at = by.map_or(USES, |own| own as usize);
    BY_USE[at][fix as usize].fetch_add(amount, Ordering::Relaxed);
}

/// The counts since the last time asked, taken: for each use with any, its
/// name and its moves led in and returned, barriers told, entries
/// disagreeing and moves led to where the title's barriers state, the
/// title's last.
pub fn taken() -> Vec<(&'static str, [u64; FIXES])> {
    let names = Own::ALL.map(Some);
    names
        .iter()
        .chain(std::iter::once(&None))
        .zip(&BY_USE)
        .map(|(&by, counts)| {
            (
                name_of(by),
                std::array::from_fn(|at| counts[at].swap(0, Ordering::Relaxed)),
            )
        })
        .filter(|(_, counts)| counts.iter().any(|&amount| amount > 0))
        .collect()
}

/// The counts `taken` in words: each use's nonzero ones, `-` for none.
pub fn words(taken: &[(&'static str, [u64; FIXES])]) -> String {
    let said: Vec<String> = taken
        .iter()
        .map(|(name, counts)| {
            let parts: Vec<String> = ["led in", "returned", "told", "disagreed", "led to stated"]
                .iter()
                .zip(counts)
                .filter(|&(_, &amount)| amount > 0)
                .map(|(what, amount)| format!("{what} {amount}"))
                .collect();
            format!("{name}: {}", parts.join(", "))
        })
        .collect();
    if said.is_empty() {
        String::from("-")
    } else {
        said.join("; ")
    }
}

#[cfg(test)]
mod tests;
