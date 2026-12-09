//! The card's time between lists on each host queue, with
//! `RAVANA_CARD_TIMES=1`: what no list's stamps cover. Every list that
//! stamps the card's clock lands with its first and last stamp, and how it
//! came to its queue: the submission it was sent in, by a number of its
//! own, the queue's clock read just before the call that sent it, and the
//! waits put on the queue ahead of it, for the copy queue's sends or the
//! other host queue. Once a second each queue's lists are put in the order
//! the card ran them, and each stretch from the end of the work before a
//! list to the list's start is counted by how the list came: between two
//! lists of one submission; before a submission's first list, the part
//! before the submission was sent, where the queue had nothing to run, and
//! the part after, where it had the list and did not begin it, by the waits
//! put ahead of the submission; or, for a list whose sending was not read,
//! as not known. What a stretch holds besides: lists that stamp nothing,
//! and the host's own steps from one list to the next. The time a queue had
//! a list and did not begin it is also counted by the work it followed.
//! Off, nothing is read or kept.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue};
use windows::core::Interface;

use crate::host::HostQueue;
use crate::list::host::Spread;

/// A wait put on a host queue ahead of the lists sent to it next: for the
/// copy queue's sends.
pub const WAIT_COPY: u8 = 1;

/// A wait put on a host queue ahead of the lists sent to it next: for the
/// other host queue.
pub const WAIT_OTHER: u8 = 2;

/// The waits put on each host queue since lists were last sent to it.
static WAITS: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];

/// Submissions numbered so far.
static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);

/// How a list came to its host queue: the submission it was sent in, by
/// its number; what the queue's clock read just before the call that sent
/// it, 0 where it was not read; and the waits put on the queue ahead of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sent {
    /// The submission's number, from 1.
    pub submission: u64,
    /// The queue's clock just before the call that sent it.
    pub clock: u64,
    /// The waits put ahead of it, [`WAIT_COPY`] and [`WAIT_OTHER`].
    pub waits: u8,
}

/// The lists sent and not landed yet, by address, with how each was sent.
type Sending = HashMap<usize, Sent, BuildHasherDefault<Spread>>;

/// [`Sending`], made at the first send.
static SENT: Mutex<Option<Sending>> = Mutex::new(None);

/// The most lists kept as sent and not landed: past it, those sent more than
/// [`KEPT_SUBMISSIONS`] submissions ago are let go, for lists that never
/// land.
const MOST_SENT: usize = 1 << 14;

/// The submissions back a list sent and not landed is kept for once
/// [`MOST_SENT`] lists are kept.
const KEPT_SUBMISSIONS: u64 = 1 << 12;

/// A list landed on a host queue: its first and last stamp, how it was sent
/// when that was read, and the work it ran last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// Its first stamp written.
    pub start: u64,
    /// Its last stamp.
    pub end: u64,
    /// How it was sent.
    pub sent: Option<Sent>,
    /// The work it ran last, by name.
    pub last: String,
}

/// A host queue's lists landed since the last line, and of the lists before
/// them the one that reached furthest: its last stamp, the work it ran last
/// and its submission.
#[derive(Debug, Default)]
pub struct Queue {
    /// The lists landed since the last line.
    pub spans: Vec<Span>,
    /// The furthest last stamp so far, 0 before any.
    pub reach: u64,
    /// The work the list that reached furthest ran last.
    pub last: String,
    /// That list's submission, 0 where its sending was not read.
    pub submission: u64,
}

/// [`Queue`] for each host queue.
static QUEUES: [Mutex<Queue>; 2] = [const {
    Mutex::new(Queue {
        spans: Vec::new(),
        reach: 0,
        last: String::new(),
        submission: 0,
    })
}; 2];

/// Stretches of one kind: how many, their ticks and the longest one's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sum {
    /// How many.
    pub stretches: u64,
    /// Their ticks.
    pub ticks: u64,
    /// The longest one's ticks.
    pub longest: u64,
}

impl Sum {
    /// Takes in a stretch of `ticks`, none for 0.
    fn add(&mut self, ticks: u64) {
        if ticks > 0 {
            self.stretches += 1;
            self.ticks += ticks;
            self.longest = self.longest.max(ticks);
        }
    }
}

/// A host queue's time between its lists by how the list after each
/// stretch came to the queue.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Gaps {
    /// All of it.
    pub all: Sum,
    /// Between two lists of one submission.
    pub inside: Sum,
    /// Before a submission's first list, until the submission was sent.
    pub unsent: Sum,
    /// Before a submission's first list, from when it was sent, by the
    /// waits put ahead of it: none, the copy queue's, the other queue's,
    /// both.
    pub sent: [Sum; 4],
    /// Before a list whose sending was not read.
    pub unknown: Sum,
    /// The time a queue had a list and did not begin it, by the work it
    /// followed.
    pub after: HashMap<String, u64>,
}

/// Whether the card's time between lists is read and kept: with card times.
fn on() -> bool {
    super::on()
}

/// Notes the wait `wait`, [`WAIT_COPY`] or [`WAIT_OTHER`], put on host
/// queue `which`: the lists sent to it next stand behind it. Nothing with
/// card times off.
pub fn waited(which: HostQueue, wait: u8) {
    if on() {
        WAITS[which as usize].fetch_or(wait, Ordering::Relaxed);
    }
}

/// Right before `lists` go to host queue `which`, `queue`: the queue's
/// clock read and each list noted as sent in a submission of its own
/// number, behind the waits put on the queue since lists were last sent to
/// it. Nothing with card times off.
pub fn sending(queue: &ID3D12CommandQueue, which: HostQueue, lists: &[Option<ID3D12CommandList>]) {
    if !on() {
        return;
    }
    let (mut card, mut processor) = (0_u64, 0_u64);
    let clock = unsafe { queue.GetClockCalibration(&raw mut card, &raw mut processor) }
        .map_or(0, |()| card);
    let sent = Sent {
        submission: SUBMISSIONS.fetch_add(1, Ordering::Relaxed) + 1,
        clock,
        waits: WAITS[which as usize].swap(0, Ordering::Relaxed),
    };
    let mut kept = SENT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(Sending::default);
    if kept.len() >= MOST_SENT {
        let oldest = sent.submission.saturating_sub(KEPT_SUBMISSIONS);
        kept.retain(|_, known| known.submission > oldest);
    }
    for list in lists.iter().flatten() {
        kept.insert(list.as_raw().addr(), sent);
    }
}

/// How the list at `list` was last sent, taken; none where it was not noted.
pub fn sent_of(list: usize) -> Option<Sent> {
    SENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|kept| kept.remove(&list))
}

/// Keeps a list landed on host queue `which`, its stamps `ticks`, sent as
/// `sent`, its last work `last`; nothing for a list with no stamp written.
pub fn landed(which: HostQueue, ticks: &[u64], sent: Option<Sent>, last: &str) {
    let Some(start) = ticks.iter().copied().find(|&tick| tick != 0) else {
        return;
    };
    let end = ticks.last().copied().unwrap_or(start).max(start);
    QUEUES[which as usize]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .spans
        .push(Span {
            start,
            end,
            sent,
            last: last.to_owned(),
        });
}

/// The waits' place among [`Gaps::sent`].
fn waits_place(waits: u8) -> usize {
    usize::from(waits & (WAIT_COPY | WAIT_OTHER))
}

/// The time between the lists `queue` holds, in the order of their first
/// stamps, from where the lists before them reached: each stretch counted
/// by how the list after it came to the queue, as [`Gaps`] tells them. The
/// lists are taken; the furthest reach, its work and submission kept for
/// the next lists.
pub fn gaps(queue: &mut Queue) -> Gaps {
    let mut spans = std::mem::take(&mut queue.spans);
    spans.sort_unstable_by_key(|span| span.start);
    let mut gaps = Gaps::default();
    for span in spans {
        if queue.reach != 0 && span.start > queue.reach {
            let gap = span.start - queue.reach;
            gaps.all.add(gap);
            let had = match span.sent {
                Some(sent) if sent.submission == queue.submission && sent.submission != 0 => {
                    gaps.inside.add(gap);
                    gap
                }
                Some(sent) if sent.clock != 0 => {
                    let cut = sent.clock.clamp(queue.reach, span.start);
                    gaps.unsent.add(cut - queue.reach);
                    gaps.sent[waits_place(sent.waits)].add(span.start - cut);
                    span.start - cut
                }
                _ => {
                    gaps.unknown.add(gap);
                    0
                }
            };
            if had > 0 {
                *gaps.after.entry(queue.last.clone()).or_default() += had;
            }
        }
        if span.end >= queue.reach {
            queue.reach = span.end;
            queue.last = span.last;
            queue.submission = span.sent.map_or(0, |sent| sent.submission);
        }
    }
    gaps
}

/// The work the time a queue had a list and did not begin it followed most,
/// `told` of them, longest first, ties by name.
pub fn followed<S: std::hash::BuildHasher>(
    after: &HashMap<String, u64, S>,
    told: usize,
) -> Vec<(&str, u64)> {
    let mut all: Vec<(&str, u64)> = after
        .iter()
        .map(|(name, &ticks)| (name.as_str(), ticks))
        .collect();
    all.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    all.truncate(told);
    all
}

/// Says for each host queue with lists landed in the second, a frame over
/// the second's `frames`, `ticks_in_a_ms` ticks to a millisecond, the card's
/// time between its lists, all of it and by how the lists after it came, the
/// stretches a frame and the longest, and the three kinds of work the time
/// it had a list and did not begin it followed most.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's ticks and stretches are far below 2^52"
)]
pub fn speak(frames: f64, ticks_in_a_ms: f64) {
    for which in [HostQueue::Main, HostQueue::Second] {
        let gaps = {
            let mut queue = QUEUES[which as usize]
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if queue.spans.is_empty() {
                continue;
            }
            gaps(&mut queue)
        };
        let ms = |ticks: u64| format!("{:.2}", ticks as f64 / ticks_in_a_ms / frames);
        let [bare, copy, other, both] = gaps.sent.map(|sum| sum.ticks);
        let sent = bare + copy + other + both;
        let after: Vec<String> = followed(&gaps.after, 3)
            .into_iter()
            .map(|(name, ticks)| format!("{name} {}", ms(ticks)))
            .collect();
        let queue = match which {
            HostQueue::Main => "main",
            HostQueue::Second => "second",
        };
        tracing::info!(target: "d3d12", queue, all_ms = ms(gaps.all.ticks), inside_ms = ms(gaps.inside.ticks), unsent_ms = ms(gaps.unsent.ticks), sent_ms = ms(sent), sent_bare_ms = ms(bare), sent_copy_ms = ms(copy), sent_other_ms = ms(other), sent_both_ms = ms(both), unknown_ms = ms(gaps.unknown.ticks), stretches = format_args!("{:.1}", gaps.all.stretches as f64 / frames), longest_ms = format_args!("{:.2}", gaps.all.longest as f64 / ticks_in_a_ms), after = %after.join(", "), "the card's time between lists on a host queue, a frame: all of it; between lists of one submission; before a submission was sent; after it was sent, by the waits put ahead of it (none, the copy queue's, the other queue's, both); not known; the stretches a frame and the longest; and the work the time after a send followed most (RAVANA_CARD_TIMES)");
    }
}

#[cfg(test)]
mod tests;
