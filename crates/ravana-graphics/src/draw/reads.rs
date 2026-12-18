//! The entries of a table a program reads, in order of number below the
//! entries the heap holds of it: with `RAVANA_LIST_READS_ONLY`, on unless
//! 0, walked from those its plan declares, which the plan keeps sorted,
//! merged with those a root constant picks for the call, so a table's list
//! visits the entries read alone, where it asked of every entry the heap
//! holds whether its program reads it, a search of the plan each, several
//! times a bind; the entries it does not read come as the gaps between
//! them. A table read through a list in the busy streets has about eight
//! entries read. `0` asks of every entry, as before. A walk of the
//! descriptors a plan's program reads by address answers each entry asked
//! in ascending order with no search either.

use std::ops::Range;

use ravana_core::switches::{Flag, Rule};

use super::binder::Fresh;
use super::plan::SlotPlan;

/// Whether a table's list walks the entries its program reads alone:
/// `RAVANA_LIST_READS_ONLY`, on unless 0.
static READS_ONLY: Flag = Flag::new("RAVANA_LIST_READS_ONLY", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`reads_only`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static READS_ONLY_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
    /// The descriptors the walks of this test thread stepped on below
    /// their bound, declared or picked, read or not.
    pub(crate) static STEPS_TESTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The entries the walks of this test thread asked [`Fresh::reads`]
    /// of, counted a step at a time.
    pub(crate) static ASKED_TESTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether a table's list walks the entries its program reads alone,
/// `RAVANA_LIST_READS_ONLY`; in tests the test thread's word first.
pub fn reads_only() -> bool {
    #[cfg(test)]
    if let Some(tested) = READS_ONLY_TESTED.get() {
        return tested;
    }
    READS_ONLY.on()
}

/// The entries of a table its program reads below a bound, by number,
/// ascending, each once: those [`Fresh::reads`] answers yes for.
#[derive(Debug, Clone)]
pub enum Reads<'a> {
    /// Walked from the descriptors the plan declares, by number with their
    /// first entry, as the plan keeps them sorted, merged with those a
    /// root constant picks, sorted; a declared one whose first entry the
    /// plan does not hold is not read, as [`SlotPlan::entry`] finds none.
    Walked {
        /// The declared descriptors not walked yet.
        declared: &'a [(u32, usize)],
        /// The picked descriptors not walked yet.
        picked: &'a [u32],
        /// How many entries the plan holds.
        entries: usize,
        /// The bound.
        inside: u32,
    },
    /// Every entry below the bound, each asked whether it is read.
    Asked {
        /// The table.
        table: Fresh<'a>,
        /// The entries not asked yet, up to the bound.
        numbers: Range<u32>,
    },
}

impl<'a> Reads<'a> {
    /// The entries of `table` its program reads below `inside`: walked with
    /// `RAVANA_LIST_READS_ONLY`, else asked one by one.
    pub fn of(table: &Fresh<'a>, inside: u32) -> Self {
        if reads_only() {
            Self::walked(table, inside)
        } else {
            Self::Asked {
                table: *table,
                numbers: 0..inside,
            }
        }
    }

    /// The entries of `table` its program reads below `inside`, walked.
    pub fn walked(table: &Fresh<'a>, inside: u32) -> Self {
        let plan: &'a SlotPlan = table.plan;
        Self::Walked {
            declared: &plan.descriptors,
            picked: table.selected,
            entries: plan.entries.len(),
            inside,
        }
    }

    /// The bound.
    const fn inside(&self) -> u32 {
        match self {
            Self::Walked { inside, .. } => *inside,
            Self::Asked { numbers, .. } => numbers.end,
        }
    }

    /// The entries below the bound the program does not read, ascending:
    /// the gaps between those it reads, of a walk not begun.
    pub fn unread(mut self) -> Unread<'a> {
        let inside = self.inside();
        let until = self.next().unwrap_or(inside);
        Unread {
            read: self,
            from: 0,
            until,
            inside,
        }
    }
}

impl Iterator for Reads<'_> {
    type Item = u32;

    /// The next entry read.
    fn next(&mut self) -> Option<u32> {
        match self {
            Self::Walked {
                declared,
                picked,
                entries,
                inside,
            } => walk((declared, picked), *entries, *inside),
            Self::Asked { table, numbers } => {
                #[cfg(test)]
                let from = numbers.start;
                let found = numbers.find(|&number| table.reads(number));
                #[cfg(test)]
                ASKED_TESTED.set(ASKED_TESTED.get() + u64::from(numbers.start - from));
                found
            }
        }
    }
}

/// The next of the `declared` descriptors and the `picked` ones, merged,
/// below `inside`, each once, both walked past it; a declared one read
/// only where its first entry is among the plan's `entries`. None once the
/// next lies at or past the bound, both then walked to their end.
fn walk(
    (declared, picked): (&mut &[(u32, usize)], &mut &[u32]),
    entries: usize,
    inside: u32,
) -> Option<u32> {
    loop {
        let number = match (declared.first(), picked.first()) {
            (Some(&(first, _)), Some(&other)) => first.min(other),
            (Some(&(number, _)), None) | (None, Some(&number)) => number,
            (None, None) => return None,
        };
        if number >= inside {
            *declared = &[];
            *picked = &[];
            return None;
        }
        #[cfg(test)]
        STEPS_TESTED.set(STEPS_TESTED.get() + 1);
        let mut read = false;
        while let Some((&(first, entry), rest)) = declared.split_first()
            && first == number
        {
            read |= entry < entries;
            *declared = rest;
        }
        while let Some((&first, rest)) = picked.split_first()
            && first == number
        {
            read = true;
            *picked = rest;
        }
        if read {
            return Some(number);
        }
    }
}

/// The entries below a bound a table's program does not read, ascending:
/// the gaps between the entries it reads.
#[derive(Debug, Clone)]
pub struct Unread<'a> {
    /// The entries read not walked yet.
    read: Reads<'a>,
    /// The next entry of the gap walked.
    from: u32,
    /// The entry read that ends the gap walked, or the bound.
    until: u32,
    /// The bound.
    inside: u32,
}

impl Iterator for Unread<'_> {
    type Item = u32;

    /// The next entry not read.
    fn next(&mut self) -> Option<u32> {
        loop {
            if self.from < self.until {
                let number = self.from;
                self.from += 1;
                return Some(number);
            }
            if self.until >= self.inside {
                return None;
            }
            self.from = self.until + 1;
            self.until = self.read.next().unwrap_or(self.inside);
        }
    }
}

/// A walk of the descriptors a plan's program reads by address, sorted as
/// the plan keeps them, asked of entries in ascending order: each answer
/// is [`SlotPlan::by_address`]'s, with no search.
#[derive(Debug, Clone)]
pub struct ByAddress<'a> {
    /// The descriptors read by address not passed yet.
    given: &'a [u32],
}

impl<'a> ByAddress<'a> {
    /// The walk of `plan`'s.
    pub fn of(plan: &'a SlotPlan) -> Self {
        Self { given: &plan.given }
    }

    /// Whether the program reads descriptor `number` by address, `number`
    /// no lower than any asked before.
    pub fn at(&mut self, number: u32) -> bool {
        while let Some((&first, rest)) = self.given.split_first()
            && first < number
        {
            self.given = rest;
        }
        self.given.first() == Some(&number)
    }
}

#[cfg(test)]
mod tests;
