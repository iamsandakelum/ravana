//! The entries of a table a bind's list makes words for: with
//! `RAVANA_LIST_WORDS_READ`, on unless 0, those its program declares and
//! those its translated code reads through the list, as its plan keeps
//! them sorted ([`SlotPlan::listed`]), so a list made visits those alone
//! and its key hashes their records alone; the other words hold the null
//! slot. No reader reads another word: a translation reads a list's words
//! only at places its code names outright, each named among the words it
//! reads; the host reads the words of the entries a program declares; a
//! replacement's code, whose reads are not named, has every word made; and
//! the passes after a program that look in its tables make a word the list
//! left out for themselves. A bind picking entries by a root constant, as
//! a bind through a list never does, has every word made too. A table read
//! through a list in the busy streets spans about 58 entries in the heap,
//! of which its program declares about 9. `0` makes a word for every
//! entry, as before.

use std::ops::Range;
use std::slice;

use ravana_core::switches::{Flag, Rule};

use super::binder::Fresh;
use super::plan::SlotPlan;

/// Whether a table's list makes words for the entries its program reads
/// alone: `RAVANA_LIST_WORDS_READ`, on unless 0.
static WORDS_READ: Flag = Flag::new("RAVANA_LIST_WORDS_READ", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`words_read`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static WORDS_READ_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether a table's list makes words for the entries its program reads
/// alone, `RAVANA_LIST_WORDS_READ`; in tests the test thread's word first.
pub fn words_read() -> bool {
    #[cfg(test)]
    if let Some(tested) = WORDS_READ_TESTED.get() {
        return tested;
    }
    WORDS_READ.on()
}

/// The descriptors `plan` lists, whose words alone its lists make, with
/// the switch; none where every word is made.
fn listed(plan: &SlotPlan) -> Option<&[u32]> {
    plan.listed.as_deref().filter(|_| words_read())
}

/// The descriptors whose words alone the list of `table` makes: those its
/// plan lists with the switch, where its program picks none by a root
/// constant, as a bind through a list never does; none where every word
/// is made.
fn listed_for<'a>(table: &Fresh<'a>) -> Option<&'a [u32]> {
    let plan: &'a SlotPlan = table.plan;
    listed(plan).filter(|_| table.selected.is_empty())
}

/// The entries of a table a bind's list makes words for below a bound, by
/// number, ascending, each once.
#[derive(Debug, Clone)]
pub enum Listing<'a> {
    /// Every entry below the bound.
    Every(Range<u32>),
    /// The entries the plan lists below the bound.
    Among {
        /// The entries listed not walked yet.
        listed: slice::Iter<'a, u32>,
        /// The bound.
        below: u32,
    },
}

impl<'a> Listing<'a> {
    /// The entries below `below` whose words the list of `table` makes:
    /// those its plan lists with `RAVANA_LIST_WORDS_READ`, where its program
    /// picks none by a root constant, else every one.
    pub fn of(table: &Fresh<'a>, below: u32) -> Self {
        match listed_for(table) {
            Some(listed) => Self::Among {
                listed: listed.iter(),
                below,
            },
            None => Self::Every(0..below),
        }
    }
}

impl Iterator for Listing<'_> {
    type Item = u32;

    /// The next entry whose word is made.
    fn next(&mut self) -> Option<u32> {
        match self {
            Self::Every(numbers) => numbers.next(),
            Self::Among { listed, below } => {
                let number = *listed.next()?;
                if number < *below {
                    return Some(number);
                }
                *listed = [].iter();
                None
            }
        }
    }
}

/// Whether the list a bind through a list makes of the table `plan`
/// reads, picking none, holds a word made for its entry `number`: with
/// `RAVANA_LIST_WORDS_READ`, where the plan lists it or lists none; else
/// every entry's.
pub fn makes(plan: &SlotPlan, number: u32) -> bool {
    listed(plan).is_none_or(|listed| listed.binary_search(&number).is_ok())
}

/// The key the list of `table` folds into its own for the entries it makes
/// words for: its plan's key of those it lists where [`Listing`] walks
/// them, else 0, as for lists holding every word.
pub fn key(table: &Fresh<'_>) -> u64 {
    if listed_for(table).is_some() {
        table.plan.listed_key
    } else {
        0
    }
}

#[cfg(test)]
mod tests;
