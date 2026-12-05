//! A submission's refreshes not done yet, spec 01 3.8 step 8: every
//! refresh step of the submission's lists joins its copy's pending span,
//! one per copy from the lowest address asked to the highest end, across
//! the lists, and the spans are brought up to date together before a
//! title copy writes title memory and after the last list's steps. A copy
//! that every list reads is so brought up once a submission where it was
//! brought up once a list.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::host::{HostList, Step};
use crate::memory;
use crate::memory::copy::Copy;
use crate::output::costs::{self, Part};

/// A submission's refreshes not done yet: one span per copy.
#[derive(Debug, Default)]
pub struct Pending {
    /// The copies in the order they first came, each with its span of
    /// title addresses.
    spans: Vec<(Arc<Copy>, u64, u64)>,
    /// Where each copy, by serial, stands in `spans`.
    places: HashMap<u64, usize>,
}

impl Pending {
    /// Joins `[from, to)` of `copy` into its pending span; nothing for an
    /// empty range.
    pub fn join(&mut self, copy: &Arc<Copy>, from: u64, to: u64) {
        if from >= to {
            return;
        }
        if let Some(&place) = self.places.get(&copy.serial())
            && let Some(span) = self.spans.get_mut(place)
        {
            span.1 = span.1.min(from);
            span.2 = span.2.max(to);
            return;
        }
        self.places.insert(copy.serial(), self.spans.len());
        self.spans.push((Arc::clone(copy), from, to));
    }

    /// The pending spans, in the order their copies first came.
    pub fn spans(&self) -> &[(Arc<Copy>, u64, u64)] {
        &self.spans
    }

    /// Brings every pending span up to date, its copy and the exact copies
    /// over it, one after another, and forgets them: the bytes taken.
    pub fn bring_up(&mut self) -> u64 {
        self.places.clear();
        self.spans
            .drain(..)
            .map(|(copy, from, to)| refresh(&copy, from, to))
            .sum()
    }
}

/// Brings `[from, to)` of `copy` up to date, and the exact copies over it:
/// the bytes taken.
fn refresh(copy: &Copy, from: u64, to: u64) -> u64 {
    copy.refresh(from, to - from) + memory::exact::refresh_within(from, to)
}

/// Does at submission what `lists` asked of title memory, in their order,
/// spec 03 3.13 with spec 01 3.8 step 8: refreshes join their copies'
/// pending spans across the lists, brought up to date before each title
/// copy and after the last step, and title copies, expansions and fills
/// are done where they stand. The time of each kind is counted as its
/// part of preparing. The bytes refreshed and the bytes copied.
pub fn prepare(lists: &[&HostList]) -> (u64, u64) {
    let mut pending = Pending::default();
    let mut done = (0, 0);
    let mut spent = [Duration::ZERO; costs::PARTS];
    for step in lists.iter().flat_map(|list| list.steps()) {
        let started = Instant::now();
        let part = match step {
            Step::Refresh { copy, from, to } => {
                pending.join(copy, *from, *to);
                Part::Refresh
            }
            Step::Copy { to, from, length } => {
                done.0 += pending.bring_up();
                spent[Part::Refresh as usize] += started.elapsed();
                let copying = Instant::now();
                if memory::copy::copy_title(*to, *from, *length) {
                    done.1 += length;
                }
                spent[Part::TitleCopies as usize] += copying.elapsed();
                continue;
            }
            Step::Expand(expansion) => {
                expansion.run();
                Part::Fills
            }
            Step::Fill { from, into, length } => {
                crate::draw::scratch::fill(*from, *into, *length);
                Part::Fills
            }
        };
        spent[part as usize] += started.elapsed();
    }
    let started = Instant::now();
    done.0 += pending.bring_up();
    spent[Part::Refresh as usize] += started.elapsed();
    for part in [Part::Refresh, Part::TitleCopies, Part::Fills] {
        costs::add_part(part, spent[part as usize]);
    }
    done
}
