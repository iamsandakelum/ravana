//! A submission's refreshes not done yet, spec 01 3.8 step 8: every
//! refresh step of the submission's lists joins its copy's pending span,
//! one per copy from the lowest address asked to the highest end, across
//! the lists, and the spans are brought up to date together before a
//! title copy writes title memory and after the last list's steps. A copy
//! that every list reads is so brought up once a submission where it was
//! brought up once a list. Brought up together, spec 01 3.9's flush, the
//! spans whose copies know nothing is new are dropped under one hold of
//! the write log, and the rest spread over the helper threads.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ravana_core::switches::Text;

use super::host::{HostList, Step};
use crate::memory;
use crate::memory::copy::Copy;
use crate::memory::wide;
use crate::output::costs::{self, Part};

/// Whether flushes spread over the helpers: `RAVANA_WIDE_REFRESH`, on
/// with four logical processors or more, `0` never and `1` always.
static WIDE_REFRESH: Text = Text::new("RAVANA_WIDE_REFRESH");

/// The fewest logical processors that spread flushes by default.
const SPREADING_PROCESSORS: usize = 4;

/// The most pending spans dropped under one hold of the write log ahead
/// of the rest; past it, each chunk drops its own under a hold of its own.
const ONE_HOLD: usize = 256;

/// Spans to a chunk on the helpers.
const CHUNK: usize = 32;

/// The fewest spans spread over the helpers.
const FEWEST_SPREAD: usize = 4;

/// A pending span: the copy and the title addresses.
type Span = (Arc<Copy>, u64, u64);

/// A submission's refreshes not done yet: one span per copy.
#[derive(Debug, Default)]
pub struct Pending {
    /// The copies in the order they first came, each with its span of
    /// title addresses.
    spans: Vec<Span>,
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
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Brings every pending span up to date, its copy and the exact copies
    /// over it, and forgets them, spec 01 3.9's flush: with light refresh
    /// and at most 256 pending, the spans whose copies know nothing is new
    /// are dropped under one shared hold of the write log, their exact
    /// copies still brought up; with no submission query standing, the
    /// rest of watched memory is asked of the log in one batch; four or
    /// more go over the helpers when flushes spread, one after another
    /// otherwise. The bytes taken.
    pub fn bring_up(&mut self) -> u64 {
        self.places.clear();
        if self.spans.is_empty() {
            return 0;
        }
        let light = memory::copy::light();
        let mut taken = 0;
        if light && self.spans.len() <= ONE_HOLD {
            let mut known = Vec::new();
            {
                let reading = ravana_watch::reading();
                self.spans.retain(|(copy, from, to)| {
                    let quiet = copy.knows_nothing_new(&reading, *from, *to);
                    if quiet {
                        known.push((*from, *to));
                    }
                    !quiet
                });
            }
            taken += known
                .into_iter()
                .map(|(from, to)| memory::exact::refresh_within(from, to))
                .sum::<u64>();
        }
        let batch = self.spans.len() > 1 && !ravana_watch::standing();
        if batch {
            let ranges: Vec<(usize, usize)> = self
                .spans
                .iter()
                .filter(|(copy, ..)| copy.watched())
                .filter_map(|(_, from, to)| {
                    Some((usize::try_from(*from).ok()?, usize::try_from(*to).ok()?))
                })
                .collect();
            ravana_watch::ask::batch(&ranges);
        }
        let spans = std::mem::take(&mut self.spans);
        taken += if spreads() && spans.len() >= FEWEST_SPREAD {
            spread(spans, light)
        } else {
            spans
                .iter()
                .map(|(copy, from, to)| refresh(copy, *from, *to))
                .sum()
        };
        if batch {
            ravana_watch::ask::end_batch();
        }
        taken
    }
}

/// Whether flushes spread over the helpers, read once.
fn spreads() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        spreading(
            WIDE_REFRESH.get(),
            std::thread::available_parallelism().ok().map(usize::from),
        )
    })
}

/// Whether the setting `text` spreads flushes on a PC of `processors`
/// logical processors, `None` where Windows does not say.
fn spreading(text: Option<&str>, processors: Option<usize>) -> bool {
    text != Some("0") && (text == Some("1") || processors.unwrap_or(0) >= SPREADING_PROCESSORS)
}

/// Brings `spans` up to date on the helpers and this thread, spec 01 3.9
/// step 3: with light refresh in chunks of 32, each chunk of a flush of
/// more than 256 first dropping, under a hold of the write log of its own,
/// the spans whose copies know nothing is new; without, a job each. The
/// bytes taken.
fn spread(spans: Vec<Span>, light: bool) -> u64 {
    let taken = Arc::new(AtomicU64::new(0));
    let spans: Arc<[Span]> = spans.into();
    if light {
        let filtered = spans.len() > ONE_HOLD;
        let (all, sum) = (Arc::clone(&spans), Arc::clone(&taken));
        wide::in_chunks(spans.len(), CHUNK, move |range| {
            let Some(chunk) = all.get(range) else {
                return;
            };
            let mut known = [false; CHUNK];
            if filtered {
                let reading = ravana_watch::reading();
                for (quiet, (copy, from, to)) in known.iter_mut().zip(chunk) {
                    *quiet = copy.knows_nothing_new(&reading, *from, *to);
                }
            }
            let bytes: u64 = chunk
                .iter()
                .zip(known)
                .map(|((copy, from, to), quiet)| {
                    if quiet {
                        memory::exact::refresh_within(*from, *to)
                    } else {
                        refresh(copy, *from, *to)
                    }
                })
                .sum();
            sum.fetch_add(bytes, Ordering::Relaxed);
        });
    } else {
        let jobs = (0..spans.len())
            .map(|index| {
                let (all, sum) = (Arc::clone(&spans), Arc::clone(&taken));
                Box::new(move || {
                    if let Some((copy, from, to)) = all.get(index) {
                        sum.fetch_add(refresh(copy, *from, *to), Ordering::Relaxed);
                    }
                }) as wide::Job
            })
            .collect();
        wide::run(jobs);
    }
    taken.load(Ordering::Relaxed)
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

#[cfg(test)]
mod tests {
    use super::spreading;

    /// Spec 01 3.9 step 3's switch with values of our own: on with four
    /// logical processors or more, `0` never, `1` always, and other text
    /// as unset.
    #[test]
    fn flushes_spread_by_processors() {
        assert!(spreading(None, Some(6)));
        assert!(spreading(None, Some(4)));
        assert!(!spreading(None, Some(3)));
        assert!(!spreading(None, None));
        assert!(spreading(Some("1"), Some(2)));
        assert!(!spreading(Some("0"), Some(64)));
        assert!(spreading(Some("yes"), Some(8)));
    }
}
