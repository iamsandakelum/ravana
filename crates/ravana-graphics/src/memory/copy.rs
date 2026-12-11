//! Copies: a PC buffer holding an image of one range of title memory,
//! bound to shaders in its place. A copy knows, per 64 KiB page, the
//! stamp of the write-log question after which it last took that page
//! from title memory, and two whole-range notes, the last range and the
//! longest range it took whole, which also stand for pages a range holds
//! only in part. Refreshing a range asks the write log what was written
//! and takes only the stale pages; memory the log cannot answer for is
//! not watched, for good, and taken whole every time.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, RwLock, Weak};

use ravana_core::switches::{Flag, Rule};
use ravana_watch::merge::Landings;

use super::card::CardSide;
use super::factory::Buffer;

/// Whether ranges a copy took whole stand for the pages they hold in
/// part: `RAVANA_LIGHT_REFRESH`, on unless 0.
static LIGHT_REFRESH: Flag = Flag::new("RAVANA_LIGHT_REFRESH", Rule::OnUnlessZero);

/// Whether a copy notes the 4 KiB parts of a page it took only in part, so
/// a refresh of those parts alone finds them taken: `RAVANA_NOTE_PARTS`, on
/// unless 0.
static NOTE_PARTS: Flag = Flag::new("RAVANA_NOTE_PARTS", Rule::OnUnlessZero);

/// Whether the copies the tests make note parts whatever the switch says.
#[cfg(test)]
pub(crate) static NOTE_PARTS_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether copies made now note the parts of pages they take in part:
/// `RAVANA_NOTE_PARTS=1`, or a test's word.
fn note_parts() -> bool {
    #[cfg(test)]
    if NOTE_PARTS_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    NOTE_PARTS.on()
}

/// The stamps of a page's parts, one per 4 KiB part.
const PART_STAMPS: usize = 16;

/// The parts of `page` that `[from, to)` reaches, bit `n` for part `n`.
fn parts_reached(page: u64, (from, to): (u64, u64)) -> u16 {
    let (low, high) = (from.max(page * PAGE), to.min((page + 1) * PAGE));
    if low >= high {
        return 0;
    }
    let (first, last) = ((low - page * PAGE) / PART, (high - 1 - page * PAGE) / PART);
    (first..=last).fold(0, |mask, part| mask | (1 << part))
}

/// Whether every copy with a card side takes only the dwords title memory
/// changed, as copies that keep stores do: `RAVANA_SEND_CHANGED`, set to
/// anything but 0; off, the others take whole runs.
static SEND_CHANGED: Flag = Flag::new("RAVANA_SEND_CHANGED", Rule::SetNotZero);

/// Whether a refresh compares the pages a landing put shaders' bytes in and
/// takes only those the game changed too: `RAVANA_LAND_ECHO`, on unless 0.
static ECHO_SKIP: Flag = Flag::new("RAVANA_LAND_ECHO", Rule::OnUnlessZero);

/// Since the last counts line: bytes of landed pages found as the landing
/// left them, and bytes of landed pages the game changed too.
static ECHOES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether a landing that could not reach some of title memory was said.
static MISSED_SAID: AtomicBool = AtomicBool::new(false);

/// What the landing-echo takes counted since the last call, the counts
/// starting again: bytes left as the landing left them, then bytes taken.
pub fn echo_tally() -> [u64; 2] {
    ECHOES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Since the last counts line: parts of long takes given to the helpers;
/// then, of takes of changes only, the bytes compared, those of pages
/// found unchanged, those taken and the runs they made.
static TAKES: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// What the takes counted since the last call, the counts starting again:
/// parts, then bytes compared, unchanged and taken, then runs.
pub fn changes_tally() -> [u64; 5] {
    TAKES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Since the last counts line: refreshes of memory the write log cannot
/// answer for and the bytes they took whole, then the bytes of stale runs
/// of pages the copy held and of pages it never held, and of those last
/// the bytes on a page the refresh held only part of, which the copy's
/// notes cannot mark taken, so it takes them again at its next refresh.
static TAKEN: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The bytes of the runs among `runs` the copy never held that lie on a
/// page of the copy of bounds `(start, end)` whose part in it `[from,
/// to)` does not hold whole: only the first and the last page of the
/// range can be such.
pub(crate) fn fresh_on_partial_pages(
    runs: &[Run],
    (start, end): (u64, u64),
    (from, to): (u64, u64),
) -> u64 {
    if from >= to {
        return 0;
    }
    let partial = |page: u64| {
        let (low, high) = ((page * PAGE).max(start), ((page + 1) * PAGE).min(end));
        !(from <= low && high <= to)
    };
    let (first, last) = (from / PAGE, (to - 1) / PAGE);
    let edges: &[u64] = if first == last {
        &[first]
    } else {
        &[first, last]
    };
    runs.iter()
        .filter(|run| !run.known)
        .map(|run| {
            edges
                .iter()
                .filter(|&&page| partial(page))
                .map(|&page| {
                    let (low, high) = (run.from.max(page * PAGE), run.to.min((page + 1) * PAGE));
                    high.saturating_sub(low)
                })
                .sum::<u64>()
        })
        .sum()
}

/// Since the last counts line, summed over the threads that refreshed:
/// microseconds of asking the write log and planning the stale runs,
/// microseconds of taking them, microseconds of the question to the log
/// alone, and microseconds of looking whether the log knows nothing new.
static TIMES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Since the last counts line: refreshes that asked the write log, and the
/// 64 KiB pages they planned.
static ASKED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the last counts line: copies that learnt at a refresh that views
/// show their memory, made thinking otherwise.
static LEARNT_VIEWS: AtomicU64 = AtomicU64::new(0);

/// The copies that learnt at a refresh that views show their memory, the
/// count starting again.
pub fn learnt_tally() -> u64 {
    LEARNT_VIEWS.swap(0, Ordering::Relaxed)
}

/// What the refreshes' times hold, the counts starting again: microseconds
/// asking and planning, taking, the question alone and the looks whether
/// nothing is new.
pub fn time_tally() -> [u64; 4] {
    TIMES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// The refreshes that asked the write log and the pages they planned since
/// the last call, the counts starting again.
pub fn asked_tally() -> [u64; 2] {
    ASKED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

thread_local! {
    /// Room for the write log's answer to a refresh's question.
    static WRITTEN: RefCell<Vec<(u64, u64)>> = const {
        RefCell::new(Vec::new())
    };
}

/// Adds `since`'s time to the count of `kind` in [`TIMES`].
fn count_time(kind: usize, since: std::time::Instant) {
    let micros = u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX);
    if let Some(count) = TIMES.get(kind) {
        count.fetch_add(micros, Ordering::Relaxed);
    }
}

/// What the refreshes took since the last call, the counts starting
/// again: refreshes of memory not watched and their bytes, then bytes of
/// stale runs held before and never held, and of those last the bytes on
/// pages a refresh held only part of.
pub fn taken_tally() -> [u64; 5] {
    TAKEN
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// A span of title memory read for a merge under flights' writes: where it
/// starts, its bytes, and the runs of them the PC side holds otherwise.
type Differing = (u64, Vec<u8>, Vec<(usize, usize)>);

/// Why the game's bytes could not be merged under flights' writes, spec
/// 01 3.14, so the submission waits for the flights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unmerged {
    /// The memory is not watched.
    NotWatched,
    /// The write log cannot say what was written.
    Silent,
    /// The copy has no card side whose PC side would take the bytes.
    OneSided,
    /// More changed runs than a submission sends up.
    Budget,
}

impl Unmerged {
    /// Its place among the counts after pages, runs and bytes.
    const fn slot(self) -> usize {
        match self {
            Self::NotWatched => 3,
            Self::Silent => 4,
            Self::OneSided => 5,
            Self::Budget => 6,
        }
    }
}

/// Since the last counts line, of the merges under flights' writes: pages
/// merged, changed runs and their bytes, then merges refused by why.
static UNDER: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// What the merges under flights' writes counted since the last call, the
/// counts starting again: pages, runs and bytes merged, then refusals for
/// memory not watched, a silent log, no card side and the budget.
pub fn under_tally() -> [u64; 7] {
    UNDER
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

thread_local! {
    /// Title memory read by the takes that compare, a piece at a time.
    static PIECE_READ: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The bytes of a page the write log keeps.
pub const PAGE: u64 = 64 << 10;

/// The bytes of a part of a page, the kernel's page.
const PART: u64 = 4 << 10;

/// The parts of a page.
const PARTS: u64 = PAGE / PART;

/// Stale bytes of one refresh from which they are taken on the helpers.
const LONG_TAKE: u64 = 1 << 20;

/// The most bytes of a part of a long take past the page line at or
/// before its start.
const TAKE_PART: u64 = 256 << 10;

/// Whether ranges a copy took whole stand for the pages they hold in
/// part, `RAVANA_LIGHT_REFRESH`: refreshes then drop what is known to be
/// unchanged and spread over the helpers.
pub fn light() -> bool {
    LIGHT_REFRESH.on()
}

/// Puts into `runs` the byte runs of `title`, read from title address
/// `at`, that differ from `held` by whole dwords of title memory: a dword
/// with any byte changed goes whole, cut to the slices, and neighbours
/// join.
pub(crate) fn changed_dwords(at: u64, title: &[u8], held: &[u8], runs: &mut Vec<(usize, usize)>) {
    runs.clear();
    let length = title.len().min(held.len());
    let mut add = |from: usize, to: usize| match runs.last_mut() {
        Some(last) if last.1 == from => last.1 = to,
        _ => runs.push((from, to)),
    };
    let lead = usize::try_from((4 - at % 4) % 4).unwrap_or(0).min(length);
    if title[..lead] != held[..lead] {
        add(0, lead);
    }
    let mut position = lead;
    while position + 4 <= length {
        if position + 64 <= length
            && title[position..position + 64] == held[position..position + 64]
        {
            position += 64;
            continue;
        }
        if title[position..position + 4] != held[position..position + 4] {
            add(position, position + 4);
        }
        position += 4;
    }
    if title[position..length] != held[position..length] {
        add(position, length);
    }
}

/// `runs` with each run the copy held cut to the 4 KiB parts of its pages
/// the write log marks written since their taking, spec 01 3.9's stale
/// planning: `again` gives each such page in page order, with the stamp
/// it was taken at, and `masks` its parts, bit `n` for part `n`.
/// Neighbouring parts join, across page lines too, so a page with every
/// part marked stays whole; a page the log gives no parts for, and runs
/// the copy never held, stay whole.
pub fn cut_to_parts(runs: Vec<Run>, again: &[(u64, u64)], masks: &[u16]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs {
        if !run.known || run.from >= run.to {
            out.push(run);
            continue;
        }
        for page in run.from / PAGE..=(run.to - 1) / PAGE {
            let mask = again
                .binary_search_by_key(&page, |&(known, _)| known)
                .ok()
                .and_then(|at| masks.get(at).copied())
                .unwrap_or(u16::MAX);
            for part in (0..PARTS).filter(|part| mask & (1 << part) != 0) {
                let low = (page * PAGE + part * PART).max(run.from);
                let high = (page * PAGE + (part + 1) * PART).min(run.to);
                if low >= high {
                    continue;
                }
                match out.last_mut() {
                    Some(last) if last.known && last.to == low => last.to = high,
                    _ => out.push(Run {
                        from: low,
                        to: high,
                        known: true,
                    }),
                }
            }
        }
    }
    out
}

/// `run` cut into parts that each end at most [`TAKE_PART`] bytes past
/// the page line at or before their start.
fn parts_of(run: Run) -> impl Iterator<Item = Run> {
    let mut at = run.from;
    std::iter::from_fn(move || {
        if at >= run.to {
            return None;
        }
        let end = (at / PAGE * PAGE + TAKE_PART).min(run.to);
        let part = Run {
            from: at,
            to: end,
            known: run.known,
        };
        at = end;
        Some(part)
    })
}

/// The serial numbers given out.
static SERIALS: AtomicU64 = AtomicU64::new(1);

/// A range a copy took whole: from, to and the stamp it was taken after.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WholeNote {
    /// The first title address.
    pub from: u64,
    /// The title address past the end.
    pub to: u64,
    /// The stamp.
    pub stamp: u64,
}

impl WholeNote {
    /// Whether it holds `[from, to)`.
    const fn holds(&self, from: u64, to: u64) -> bool {
        self.stamp != 0 && self.from <= from && to <= self.to
    }
}

/// What a copy knows of the pages it took.
#[derive(Debug, Default)]
pub struct Notes {
    /// Per page from the one holding the copy's start: the stamp after
    /// which it was last taken, 0 for never.
    pub taken: Vec<u64>,
    /// The last range taken whole.
    pub last: WholeNote,
    /// The longest range taken whole.
    pub longest: WholeNote,
    /// The pages the copy held that the last planning found written since,
    /// each with the stamp it was taken at, in page order.
    pub again: Vec<(u64, u64)>,
    /// With [`Notes::note_parts`], per page from the one holding the copy's
    /// start, of the pages taken only in part, the stamp after which each
    /// of its parts was last taken, 0 for never.
    pub parts: HashMap<usize, [u64; PART_STAMPS]>,
    /// Whether the parts of pages taken in part are noted,
    /// `RAVANA_NOTE_PARTS=1` as the copy was made.
    pub note_parts: bool,
}

/// A run of stale bytes to take: title addresses, and whether the copy
/// held them before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// The first title address.
    pub from: u64,
    /// The title address past the end.
    pub to: u64,
    /// Whether the copy held these pages before.
    pub known: bool,
}

impl Notes {
    /// The pages of `[from, to)` stale against the write log's page stamps
    /// `written` (page, stamp), for a copy starting at `start`, in page
    /// order with the stamp each was taken at, 0 for never: a page is stale
    /// when it was never taken or written since; with light refresh, a
    /// whole-range note holding the range counts as its taking, and of a
    /// page taken only in part the oldest stamp of the parts the range
    /// reaches does, 0 where one of them was never taken. Nothing is
    /// noted.
    pub fn stale_pages(
        &self,
        start: u64,
        (from, to): (u64, u64),
        written: &[(u64, u64)],
        light: bool,
    ) -> Vec<(u64, u64)> {
        let ranged = if light {
            [self.last, self.longest]
                .iter()
                .filter(|note| note.holds(from, to))
                .map(|note| note.stamp)
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let base = start / PAGE;
        let mut out = Vec::new();
        let mut written = written.iter().peekable();
        for page in from / PAGE..=(to - 1) / PAGE {
            while written.next_if(|&&(found, _)| found < page).is_some() {}
            let stamp = written
                .peek()
                .filter(|&&&(found, _)| found == page)
                .map_or(0, |&&(_, stamp)| stamp);
            let index = usize::try_from(page - base).unwrap_or(usize::MAX);
            let mut taken = self.taken.get(index).copied().unwrap_or(0).max(ranged);
            if taken == 0 {
                taken = self.part_stamp(index, page, (from, to));
            }
            if taken == 0 || stamp > taken {
                out.push((page, taken));
            }
        }
        out
    }

    /// Notes each of `pages` taken at `now` whose part in the copy of
    /// bounds `(start, end)` lies wholly inside `[from, to)`, spec 01 3.9: a
    /// copy that starts or ends off a 64 KiB line has its first and last
    /// pages noted by a range holding its part of them. With
    /// [`Notes::note_parts`], a page never taken whole whose part in the
    /// copy the range holds only some of has those of its 4 KiB parts noted
    /// whose part in the copy lies wholly inside the range.
    pub fn note_taken(
        &mut self,
        (start, end): (u64, u64),
        (from, to): (u64, u64),
        pages: &[u64],
        now: u64,
    ) {
        let base = start / PAGE;
        for &page in pages {
            let index = usize::try_from(page - base).unwrap_or(usize::MAX);
            let (low, high) = ((page * PAGE).max(start), ((page + 1) * PAGE).min(end));
            if from <= low && high <= to {
                if let Some(slot) = self.taken.get_mut(index) {
                    *slot = now;
                }
                self.parts.remove(&index);
            } else if self.note_parts && self.taken.get(index) == Some(&0) {
                let stamps = self.parts.entry(index).or_insert([0; PART_STAMPS]);
                for (part, stamp) in (0..PARTS).zip(stamps.iter_mut()) {
                    let part_low = (page * PAGE + part * PART).max(start);
                    let part_high = (page * PAGE + (part + 1) * PART).min(end);
                    if part_low < part_high && from <= part_low && part_high <= to {
                        *stamp = now;
                    }
                }
            }
        }
    }

    /// The stamp after which `[from, to)` was taken on `page`, at `index`
    /// among the copy's pages, by the parts of a page taken only in part:
    /// the oldest stamp of the parts the range reaches, 0 where one of
    /// them was never taken or no part of the page was.
    pub fn part_stamp(&self, index: usize, page: u64, range: (u64, u64)) -> u64 {
        let Some(stamps) = self.parts.get(&index) else {
            return 0;
        };
        let reached = parts_reached(page, range);
        stamps
            .iter()
            .enumerate()
            .filter(|&(part, _)| reached & (1 << part) != 0)
            .map(|(_, &stamp)| stamp)
            .min()
            .unwrap_or(0)
    }

    /// The runs of `[from, to)` that are stale against the write log's
    /// page stamps `written` (page, stamp) and its answer `now`, for a copy
    /// of bounds `(start, end)`, as [`Notes::stale_pages`] finds them; stale
    /// pages whose part in the copy lies wholly inside the range are noted
    /// taken at `now`, and with light refresh the whole-range notes become
    /// the range. Runs join consecutive stale pages of the same knowledge,
    /// cut to the range.
    pub fn stale(
        &mut self,
        (start, end): (u64, u64),
        (from, to): (u64, u64),
        written: &[(u64, u64)],
        now: u64,
        light: bool,
    ) -> Vec<Run> {
        let stale = self.stale_pages(start, (from, to), written, light);
        let mut runs: Vec<Run> = Vec::new();
        self.again.clear();
        for &(page, taken) in &stale {
            let known = taken != 0;
            if known {
                self.again.push((page, taken));
            }
            let (low, high) = ((page * PAGE).max(from), ((page + 1) * PAGE).min(to));
            match runs.last_mut() {
                Some(run) if run.to == low && run.known == known => run.to = high,
                _ => runs.push(Run {
                    from: low,
                    to: high,
                    known,
                }),
            }
        }
        let pages: Vec<u64> = stale.iter().map(|&(page, _)| page).collect();
        self.note_taken((start, end), (from, to), &pages, now);
        if light {
            let note = WholeNote {
                from,
                to,
                stamp: now,
            };
            self.last = note;
            if to - from >= self.longest.to - self.longest.from {
                self.longest = note;
            }
        }
        runs
    }
}

/// A range of offsets of a copy shaders of submissions not done yet may
/// write, spec 01 3.11 step 2: how many such submissions declared it, and
/// the last that did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Writes {
    /// The offsets.
    range: (u64, u64),
    /// The submissions that declared it and are not done with it.
    writers: u32,
    /// The number of the last submission that declared it.
    by: u64,
}

/// A copy of one range of title memory.
#[derive(Debug)]
pub struct Copy {
    /// Its serial number, never reused.
    serial: u64,
    /// The first title address it copies.
    start: u64,
    /// How many bytes.
    length: u64,
    /// The PC buffer the processor fills; shaders bind it when there is
    /// no card side.
    buffer: Buffer,
    /// The card side, when the card had room for one.
    card: Option<CardSide>,
    /// What it knows of the pages it took.
    notes: Mutex<Notes>,
    /// Whether its memory is not watched: then every refresh takes all.
    unwatched: AtomicBool,
    /// Whether it is a window: memory outside buffer objects.
    window: bool,
    /// Whether write-combined memory holds all of it: memory the game's
    /// processor writes and the card reads, never the other way.
    combined: bool,
    /// Whether views of sections show its memory, which the guards watch
    /// and the kernel's write watch refuses: decided when it was made, and
    /// learnt at a refresh that finds the guards holding its range.
    on_views: AtomicBool,
    /// Whether its card side takes only the dwords title memory changed:
    /// shaders store into it where nothing declares, spec 01 3.6.
    changes_only: AtomicBool,
    /// Whether shaders' writes were left on its card side, where nothing
    /// brings them back, so its card side differs from its PC side.
    left: AtomicBool,
    /// Whether it is on the touched list since its card side last sent.
    touched: AtomicBool,
    /// Whether its card side was ever sent to.
    sent: AtomicBool,
    /// Itself, for the touched list.
    myself: Weak<Copy>,
    /// Offset ranges shaders of submissions not yet written back may be
    /// writing.
    pending: Mutex<Vec<Writes>>,
    /// Held shared while a landing merges pieces of it, each its own bytes
    /// on several threads, and alone while the game's bytes go in under
    /// shaders' writes, as the spec's copies keep it: neither sees the
    /// other's half-done work on the PC side. Taken ahead of its other
    /// locks.
    merging: RwLock<()>,
    /// The card buffer of its pieces' hashes, made at its first declared
    /// write.
    hashes: Mutex<Option<Buffer>>,
    /// Per 4 KiB page from the one holding its start, whether a landing
    /// put shaders' bytes there since the page was last taken: bit `n % 64`
    /// of word `n / 64`, made at the first landing.
    landed_pages: Mutex<Vec<u64>>,
    /// Whether a landing was ever noted.
    landed_any: AtomicBool,
    /// Whether shaders were ever declared to write it.
    written: AtomicBool,
    /// When it was last asked for, in the sweep's milliseconds.
    used: AtomicU64,
    /// The frame it was last asked for in.
    used_frame: AtomicU64,
    /// Whether it is the title's graphics heap fed on the card,
    /// `super::feed`: its buffer is on the card and fed by the title's
    /// statements alone; nothing refreshes it, declares its shaders'
    /// writes or brings them back.
    fed: bool,
    /// What it holds of final ranges of title memory, `super::finals`.
    finals: super::finals::Held,
    /// The buffer object it is the copy of, `super::uploaded`, for a copy
    /// of one.
    object: Option<Weak<super::uploaded::Object>>,
    /// The class of memory it covers, for the census.
    class: super::census::Class,
}

/// Puts the runs where `merged` differs from `title`, both of title
/// memory at `at`, into title memory, told to the watch; a run that cannot
/// be put while a change of mapping is under way is put again once it has
/// ended, and one that still cannot is warned of. Whether any byte was
/// put.
fn put_runs(at: usize, merged: &[u8], title: &[u8]) -> bool {
    let mut index = 0;
    let mut put = false;
    while index < merged.len() {
        if merged[index] == title[index] {
            index += 1;
            continue;
        }
        let end = (index..merged.len())
            .find(|&place| merged[place] == title[place])
            .unwrap_or(merged.len());
        let run = &merged[index..end];
        let since = ravana_watch::mapping::changes();
        let written = ravana_sys::safe::write(at + index, run)
            || ravana_watch::mapping::retry_after_change(since, || {
                ravana_sys::safe::write(at + index, run)
            });
        if !written {
            tracing::warn!(target: "d3d12", address = format_args!("{:#x}", at + index), "what shaders wrote could not be put into title memory");
        }
        ravana_watch::ask::our_writes(at + index, end - index);
        super::feed::layer_wrote(at + index, end - index);
        super::finals::written(at + index, end - index, true);
        super::uploaded::our_write(at + index, end - index);
        put = true;
        index = end;
    }
    put
}

/// Reads title memory at `source` into `out`, never faulting and never
/// making a view kept only in the platform's books real, spec 01 3.28:
/// what book views show is read from their pages, the rest whole when it
/// can be, else 64 KiB at a time, else 4 KiB at a time, with zeros for
/// what cannot be read.
pub fn read_title(source: usize, out: &mut [u8]) {
    read_whole(source, out);
}

/// Reads title memory at `source` into `out` as [`read_title`] does;
/// whether every byte was read.
pub fn read_whole(source: usize, out: &mut [u8]) -> bool {
    read_gap(source, out).is_none()
}

/// Reads title memory at `source` into `out` as [`read_title`] does; the
/// offset in `out` of the first byte it could not read, none when it read
/// every one. A texture's smaller levels lie at the start of its memory,
/// so the bytes before the gap tell which of its levels are all there. At
/// a streamed buffer's allotment, which is no memory, the bytes it was made
/// from in the arena are read.
pub fn read_gap(source: usize, out: &mut [u8]) -> Option<usize> {
    if let Some(system) = u64::try_from(source).ok().and_then(super::allotted::system) {
        return read_gap(system, out);
    }
    let mut runs = Vec::new();
    ravana_watch::hooks::book_runs(source, out.len(), &mut runs);
    let mut gap = None;
    let mut done = 0;
    for (start, end) in runs {
        let (from, to) = (start - source, end - source);
        let plain = plain_gap(source + done, &mut out[done..from]).map(|at| done + at);
        let pages = pages_gap(start, &mut out[from..to]).map(|at| from + at);
        gap = gap.or(plain).or(pages);
        done = to;
    }
    gap.or(plain_gap(source + done, &mut out[done..]).map(|at| done + at))
}

/// The bytes of a pool page that a page mapping shows whole.
const POOL_PAGE: usize = 1 << 16;

/// The pool memory `at` will show once the page mapping not made yet over
/// it is made, and the bytes from `at` to the end of its 64 KiB page:
/// none when none waits, or the pool memory is not there either.
fn ahead_of(at: usize) -> Option<(usize, usize)> {
    let pool = crate::queue::pages::pending_source(at as u64)?;
    let pool = usize::try_from(pool).ok()?;
    let left = POOL_PAGE - at % POOL_PAGE;
    whole_there(pool, left).then_some((pool, left))
}

/// Whether every byte of title memory `[source, source + length)` is there,
/// as [`whole_there`] says, or for the 64 KiB pages with no view at their
/// address yet, will be shown from pool memory that is there by a page
/// mapping not made yet: the pages the game's streaming wrote by number,
/// whose mapping waits behind its queue's place.
pub fn whole_there_ahead(source: usize, length: usize) -> bool {
    let end = source.saturating_add(length);
    let mut at = source;
    while at < end {
        let left = (POOL_PAGE - at % POOL_PAGE).min(end - at);
        if !whole_there(at, left) && ahead_of(at).is_none() {
            return false;
        }
        at += left;
    }
    true
}

/// Reads title memory at `source` into `out` as [`read_gap`] does, a 64 KiB
/// page with no view at its address yet read from the pool memory a page
/// mapping not made yet will show there; the offset in `out` of the first
/// byte it could read neither way, none when it read every one.
pub fn read_gap_ahead(source: usize, out: &mut [u8]) -> Option<usize> {
    let gap = read_gap(source, out)?;
    let first = source + gap;
    let mut done = (first - first % POOL_PAGE).saturating_sub(source);
    while done < out.len() {
        let at = source + done;
        let left = (POOL_PAGE - at % POOL_PAGE).min(out.len() - done);
        let part = &mut out[done..done + left];
        if let Some(missing) = read_gap(at, part) {
            let Some((pool, _)) = ahead_of(at) else {
                return Some(done + missing);
            };
            if let Some(short) = read_gap(pool, part) {
                return Some(done + short);
            }
        }
        done += left;
    }
    None
}

/// Whether the game has mapped every byte of title memory `[source,
/// source + length)`, asked without reading it: what book views show is
/// mapped, and the rest is asked of Windows, lazily mapped views made real
/// first, as a read would make them.
pub fn whole_there(source: usize, length: usize) -> bool {
    let mut runs = Vec::new();
    ravana_watch::hooks::book_runs(source, length, &mut runs);
    let mut done = source;
    for (start, end) in runs {
        if start > done && !ravana_watch::hooks::mapped(done, start - done) {
            return false;
        }
        done = done.max(end);
    }
    let end = source.saturating_add(length);
    done >= end || ravana_watch::hooks::mapped(done, end - done)
}

/// Reads into `out` the bytes at `at` that book views show, from their
/// pages, view after view; what no view serves is read as [`read_plain`]
/// reads it. Whether every byte was read.
fn read_pages(at: usize, out: &mut [u8]) -> bool {
    pages_gap(at, out).is_none()
}

/// Reads into `out` the bytes at `at` as [`read_pages`] does; the offset
/// in `out` of the first byte it could not read, none when it read every
/// one.
fn pages_gap(at: usize, out: &mut [u8]) -> Option<usize> {
    let mut done = 0;
    while done < out.len() {
        let read = ravana_watch::hooks::read_books(at + done, &mut out[done..]);
        if read == 0 {
            break;
        }
        done += read;
    }
    plain_gap(at + done, &mut out[done..]).map(|gap| done + gap)
}

/// Reads title memory at `source` into `out`, never faulting: whole when
/// it can be, else 64 KiB at a time, else 4 KiB at a time, with zeros for
/// what cannot be read; whether every byte was read.
fn read_plain(source: usize, out: &mut [u8]) -> bool {
    plain_gap(source, out).is_none()
}

/// Reads title memory at `source` into `out` as [`read_plain`] does; the
/// offset in `out` of the first 4 KiB it could not read, none when it read
/// every byte.
fn plain_gap(source: usize, out: &mut [u8]) -> Option<usize> {
    if out.is_empty() || ravana_sys::safe::read(source, out) {
        return None;
    }
    let mut gap = None;
    for (index, piece) in out.chunks_mut(64 << 10).enumerate() {
        let at = source.wrapping_add(index << 16);
        if ravana_sys::safe::read(at, piece) {
            continue;
        }
        for (part, bytes) in piece.chunks_mut(4 << 10).enumerate() {
            if !ravana_sys::safe::read(at.wrapping_add(part << 12), bytes) {
                bytes.fill(0);
                gap = gap.or(Some((index << 16) + (part << 12)));
            }
        }
    }
    gap
}

/// The 64 KiB blocks of a range of title memory that a read as
/// [`read_whole`]'s cannot read whole, by why.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unread {
    /// The blocks the range touches.
    pub blocks: u32,
    /// Those with no book view where the plain read fails.
    pub without_book: u32,
    /// Those whose book views' pages cannot be read whole.
    pub in_book: u32,
}

/// The 64 KiB blocks, on 64 KiB boundaries, of title memory `[source,
/// source + length)` that a read as [`read_whole`]'s cannot read whole:
/// read again block by block, a block counted once, by its book views
/// first, for what is told of uploads left out.
pub fn unread_blocks(source: usize, length: usize) -> Unread {
    const BLOCK: usize = 64 << 10;
    let end = source.saturating_add(length);
    let mut unread = Unread::default();
    let mut scratch = vec![0_u8; BLOCK];
    let mut runs = Vec::new();
    let mut at = source;
    while at < end {
        let next = (at / BLOCK + 1).saturating_mul(BLOCK).min(end);
        runs.clear();
        ravana_watch::hooks::book_runs(at, next - at, &mut runs);
        let (mut book, mut plain) = (true, true);
        let mut done = at;
        for &(start, stop) in &runs {
            plain &= read_plain(done, &mut scratch[..start - done]);
            book &= read_pages(start, &mut scratch[..stop - start]);
            done = stop;
        }
        plain &= read_plain(done, &mut scratch[..next - done]);
        unread.blocks += 1;
        if !book {
            unread.in_book += 1;
        } else if !plain {
            unread.without_book += 1;
        }
        at = next;
    }
    unread
}

/// Reads title memory at `at` into `into` for a landing, never faulting,
/// spec 02 3.4: memory away while a change of mapping is under way is read
/// again once the change has ended, as the runtime maps pages anew there;
/// whether it was read.
pub(crate) fn read_landing(at: usize, into: &mut [u8]) -> bool {
    let since = ravana_watch::mapping::changes();
    ravana_sys::safe::read(at, into)
        || ravana_watch::mapping::retry_after_change(since, || ravana_sys::safe::read(at, into))
}

/// Title copies left out or cut short, for the warnings.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// Copies `length` bytes of title memory from `from` to `to` as the
/// processor does a title copy at submission, spec 03 3.13: read as
/// [`read_title`] reads, a book view's bytes from its pages, and written
/// through the safe path, which makes memory kept only in the books of
/// views real as any touch does, overlapping ranges as if through a
/// buffer between. A source that cannot be read whole is copied with
/// zeros for the 4 KiB pages it cannot read, as unmapped pages of a tiled
/// source read as zeros, and a destination that cannot be written whole
/// cuts the copy short, each warned the first 16 times; what was written
/// is told to the write log so later refreshes take it, and a source a
/// buffer taken as the card's holds is counted, as title memory there is
/// not what the card wrote. Whether it was written whole.
pub fn copy_title(to: u64, from: u64, length: u64) -> bool {
    let (Ok(to), Ok(from), Ok(bytes)) = (
        usize::try_from(to),
        usize::try_from(from),
        usize::try_from(length),
    ) else {
        return false;
    };
    super::taken::note_read(super::taken::Reader::TitleCopy, from as u64, length);
    super::owned::note_read(super::taken::Reader::TitleCopy, from as u64, length);
    let mut held = vec![0_u8; bytes];
    if !read_whole(from, &mut held) {
        left_out(
            to,
            from,
            bytes,
            "a title copy from memory partly unreadable copies zeros for the pages it cannot read",
        );
    }
    let written = ravana_sys::safe::write(to, &held);
    ravana_watch::ask::our_writes(to, bytes);
    super::feed::layer_wrote(to, bytes);
    super::finals::written(to, bytes, false);
    super::uploaded::our_write(to, bytes);
    if !written {
        left_out(
            to,
            from,
            bytes,
            "a title copy into memory that cannot be written is cut short",
        );
    }
    written
}

/// Warns, the first 16 times, of a title copy of `bytes` from `from` to
/// `to` that `what` says went wrong.
fn left_out(to: usize, from: usize, bytes: usize, what: &str) {
    let count = LEFT_OUT.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= 16 {
        tracing::warn!(target: "d3d12", to = format_args!("{to:#x}"), from = format_args!("{from:#x}"), bytes, count, "{what}");
    }
}

impl Drop for Copy {
    /// Ends its wait in the first-show meter when its card side was never
    /// sent to, so a copy let go does not wait there for ever.
    fn drop(&mut self) {
        if self.card.is_some() && !self.sent.load(Ordering::Relaxed) {
            super::meter::forget(self.serial);
        }
    }
}

impl Copy {
    /// A copy of `length` bytes from `start` in `buffer`, with `card` as its
    /// card side when the card had room, a window when `window`; `myself`
    /// is the reference it will be shared by.
    pub fn new(
        start: u64,
        length: u64,
        (buffer, card): (Buffer, Option<CardSide>),
        window: bool,
        myself: Weak<Self>,
    ) -> Self {
        let pages = (start + length.max(1) - 1) / PAGE - start / PAGE + 1;
        let notes = Notes {
            taken: vec![0; usize::try_from(pages).unwrap_or(0)],
            note_parts: note_parts(),
            ..Notes::default()
        };
        Self {
            serial: SERIALS.fetch_add(1, Ordering::Relaxed),
            start,
            length,
            buffer,
            card,
            notes: Mutex::new(notes),
            unwatched: AtomicBool::new(false),
            window,
            combined: ravana_watch::combined::contains(
                usize::try_from(start).unwrap_or(usize::MAX),
                usize::try_from(length).unwrap_or(usize::MAX),
            ),
            on_views: AtomicBool::new(!matches!(
                ravana_watch::views::coverage(
                    usize::try_from(start).unwrap_or(usize::MAX),
                    usize::try_from(length).unwrap_or(0),
                ),
                ravana_watch::views::Coverage::None
            )),
            changes_only: AtomicBool::new(false),
            left: AtomicBool::new(false),
            touched: AtomicBool::new(false),
            sent: AtomicBool::new(false),
            myself,
            pending: Mutex::new(Vec::new()),
            merging: RwLock::new(()),
            hashes: Mutex::new(None),
            landed_pages: Mutex::new(Vec::new()),
            landed_any: AtomicBool::new(false),
            written: AtomicBool::new(false),
            used: AtomicU64::new(0),
            used_frame: AtomicU64::new(0),
            fed: false,
            finals: super::finals::Held::new(),
            object: None,
            class: super::census::of(start, length, window),
        }
    }

    /// The class of memory it covers, as the census counts it.
    pub const fn class(&self) -> super::census::Class {
        self.class
    }

    /// The copy of the buffer object `object` of `length` bytes from `start`
    /// in `buffer`, a buffer of the card's own memory, `super::uploaded`:
    /// card-only as the fed heap is, its bytes sent up whole by the
    /// object's events, nothing refreshing it or declaring its shaders'
    /// writes; `myself` is the reference it will be shared by.
    pub fn uploaded(
        start: u64,
        length: u64,
        buffer: Buffer,
        object: Weak<super::uploaded::Object>,
        myself: Weak<Self>,
    ) -> Self {
        let mut copy = Self::fed(start, length, buffer, myself);
        copy.object = Some(object);
        copy
    }

    /// The buffer object it is the copy of, while it is registered.
    pub fn object(&self) -> Option<std::sync::Arc<super::uploaded::Object>> {
        self.object.as_ref().and_then(Weak::upgrade)
    }

    /// Whether it was made the copy of a buffer object, registered still
    /// or not: fixed when it is made, as whether it is fed is.
    pub const fn has_object(&self) -> bool {
        self.object.is_some()
    }

    /// The title's graphics heap of `length` bytes from `start` fed on the
    /// card in `buffer`, a buffer of the card's own memory shaders bind,
    /// `super::feed`; `myself` is the reference it will be shared by. Its
    /// memory counts as unwatched and as written, so nothing asks the write
    /// log of it and a title copy reads it where the card holds it.
    pub fn fed(start: u64, length: u64, buffer: Buffer, myself: Weak<Self>) -> Self {
        let mut copy = Self::new(start, length, (buffer, None), false, myself);
        *copy.unwatched.get_mut() = true;
        *copy.on_views.get_mut() = false;
        *copy.written.get_mut() = true;
        copy.fed = true;
        copy
    }

    /// Whether it is the title's graphics heap fed on the card.
    pub fn is_fed(&self) -> bool {
        self.fed
    }

    /// The offsets of `[address, address + length)` cut to the copy; none
    /// for a range outside it.
    pub fn cut(&self, address: u64, length: u64) -> Option<(u64, u64)> {
        let from = address.max(self.start);
        let to = address.saturating_add(length).min(self.start + self.length);
        (from < to).then(|| (from - self.start, to - self.start))
    }

    /// Declares the offsets `range` written by shaders of submission
    /// number `submission`, kept pending until every submission that
    /// declared it is done with it, spec 01 3.11 step 2: a new range starts
    /// at one writer, and one pending already counts again only when no
    /// submission still declares it or another declared it last; one
    /// submission counts once, however often it declares.
    pub fn declare(&self, range: (u64, u64), submission: u64) {
        if self.fed {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        match pending.iter_mut().find(|writes| writes.range == range) {
            Some(writes) => {
                if writes.writers == 0 || writes.by != submission {
                    writes.writers += 1;
                    writes.by = submission;
                }
            }
            None => pending.push(Writes {
                range,
                writers: 1,
                by: submission,
            }),
        }
    }

    /// Notes that shaders are declared to write it, whether or not what
    /// they write comes back.
    pub fn note_written(&self) {
        if !self.written.load(Ordering::Relaxed) {
            self.written.store(true, Ordering::Relaxed);
        }
    }

    /// Whether what its card holds may not be what title memory holds:
    /// shaders were ever declared to write it, or store into it where
    /// nothing declares.
    pub fn written(&self) -> bool {
        self.written.load(Ordering::Relaxed) || self.changes_only.load(Ordering::Relaxed)
    }

    /// Takes `bytes`, which a title copy done on the card at its place in
    /// a submission's lists put into title memory at `address` as the
    /// submission was prepared, into the PC side, cut to the copy, once
    /// its sends are taken, spec 04 3.4: the card side gets them from the
    /// lists, so they are not marked for it, and they are noted as a
    /// landing's, so a refresh leaves them while title memory holds them.
    pub fn take_placed(&self, address: u64, bytes: &[u8]) {
        let from = address.max(self.start);
        let to = address
            .saturating_add(bytes.len() as u64)
            .min(self.start + self.length);
        if from >= to || self.buffer.cpu == 0 {
            return;
        }
        let (Ok(offset), Ok(skip), Ok(count)) = (
            usize::try_from(from - self.start),
            usize::try_from(from - address),
            usize::try_from(to - from),
        ) else {
            return;
        };
        let Some(taken) = bytes.get(skip..skip + count) else {
            return;
        };
        let place = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
        unsafe { std::ptr::copy_nonoverlapping(taken.as_ptr(), place, count) };
        self.note_landed(from - self.start, to - self.start);
    }

    /// Whether shaders of submissions not done yet may write any of title
    /// memory `[from, to)`.
    pub fn pending_overlaps(&self, from: u64, to: u64) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|writes| self.start + writes.range.0 < to && from < self.start + writes.range.1)
    }

    /// Merges the game's bytes written since the copy took them into the
    /// ranges of title memory `[from, to)` that shaders of flights may be
    /// writing, spec 01 3.14, rather than waiting for the flights: each
    /// such range is asked of the write log, and on each of its stale pages,
    /// the parts written since their taking where the copy held the page,
    /// the dwords title memory holds otherwise go into the PC side and to
    /// the card side, marked first as a refresh does; a page at a time
    /// while `budget` changed runs are left, the pages merged that lie
    /// wholly inside a range noted taken, under the merging lock alone, so
    /// no landing merges into the copy meanwhile. What keeps the
    /// submission waiting for the flights, if anything, counted.
    pub fn merge_under_writes(&self, from: u64, to: u64, budget: &mut usize) -> Option<Unmerged> {
        let from = from.max(self.start);
        let to = to.min(self.start + self.length);
        if from >= to {
            return None;
        }
        let busy: Vec<(u64, u64)> = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|writes| {
                (
                    (self.start + writes.range.0).max(from),
                    (self.start + writes.range.1).min(to),
                )
            })
            .filter(|&(low, high)| low < high)
            .collect();
        if busy.is_empty() {
            return None;
        }
        let why = match &self.card {
            _ if self.unwatched.load(Ordering::Relaxed) => Some(Unmerged::NotWatched),
            Some(card) if self.buffer.cpu != 0 => {
                let _alone = self.merging.write().unwrap_or_else(PoisonError::into_inner);
                self.merge_ranges(card, &super::pieces::join_ranges(&busy), budget)
            }
            _ => Some(Unmerged::OneSided),
        };
        if let Some(why) = why {
            UNDER[why.slot()].fetch_add(1, Ordering::Relaxed);
        }
        why
    }

    /// Merges the game's bytes into `ranges` of title memory, sorted and
    /// joined, for [`Copy::merge_under_writes`], with `card` its card
    /// side: what stopped it, if anything.
    fn merge_ranges(
        &self,
        card: &CardSide,
        ranges: &[(u64, u64)],
        budget: &mut usize,
    ) -> Option<Unmerged> {
        let _caller = ravana_watch::ask::asking_for("merge");
        let mut marked = false;
        let mut stopped = None;
        for &(low, high) in ranges {
            let mut written = Vec::new();
            let (Ok(first), Ok(last)) = (usize::try_from(low), usize::try_from(high)) else {
                continue;
            };
            let Some(now) = ravana_watch::ask::query(first, last, true, &mut written) else {
                stopped = Some(Unmerged::Silent);
                break;
            };
            let stale = self
                .notes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .stale_pages(self.start, (low, high), &written, LIGHT_REFRESH.on());
            if stale.is_empty() {
                continue;
            }
            let masks: Vec<u16> = {
                let reading = ravana_watch::reading();
                stale
                    .iter()
                    .map(|&(page, taken)| {
                        if taken == 0 {
                            u16::MAX
                        } else {
                            reading.parts_after(page, taken)
                        }
                    })
                    .collect()
            };
            let mut merged = Vec::with_capacity(stale.len());
            for (&(page, _), &mask) in stale.iter().zip(&masks) {
                let Some(changed) = self.merge_page(card, page, mask, (low, high), budget) else {
                    stopped = Some(Unmerged::Budget);
                    break;
                };
                marked |= changed;
                merged.push(page);
            }
            self.notes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .note_taken(
                    (self.start, self.start + self.length),
                    (low, high),
                    &merged,
                    now,
                );
            if stopped.is_some() {
                break;
            }
        }
        if marked && !self.touched.swap(true, Ordering::AcqRel) {
            super::card::touch(self.myself.clone());
        }
        stopped
    }

    /// Merges into the PC side, and marks for `card`, the dwords title
    /// memory holds otherwise within the 4 KiB parts `mask` gives of the
    /// 64 KiB page `page`, cut to title memory `[low, high)`: whether any
    /// changed; none, nothing merged, when they make more runs than
    /// `budget` has left, which they are taken from otherwise. Runs a send
    /// takes as pairs of offset and word, which one dispatch stores, are
    /// not counted, as the spec sends the bytes under flights' writes by
    /// whole words: by runs, nearly every float's changed bytes were a copy
    /// of their own, and a submission past the budget waited.
    fn merge_page(
        &self,
        card: &CardSide,
        page: u64,
        mask: u16,
        (low, high): (u64, u64),
        budget: &mut usize,
    ) -> Option<bool> {
        let mut spans: Vec<(u64, u64)> = Vec::new();
        for part in (0..PARTS).filter(|part| mask & (1 << part) != 0) {
            let at = page * PAGE + part * PART;
            let (from, to) = (at.max(low), (at + PART).min(high));
            if from >= to {
                continue;
            }
            match spans.last_mut() {
                Some(last) if last.1 == from => last.1 = to,
                _ => spans.push((from, to)),
            }
        }
        let mut found: Vec<Differing> = Vec::new();
        let mut count = 0;
        let pairs = super::own::pairs_on();
        for (from, to) in spans {
            let (Ok(offset), Ok(bytes), Ok(source)) = (
                usize::try_from(from - self.start),
                usize::try_from(to - from),
                usize::try_from(from),
            ) else {
                continue;
            };
            let mut title = vec![0_u8; bytes];
            read_title(source, &mut title);
            let place = std::ptr::with_exposed_provenance::<u8>(self.buffer.cpu + offset);
            let held = unsafe { std::slice::from_raw_parts(place, bytes) };
            let mut runs = Vec::new();
            changed_dwords(from, &title, held, &mut runs);
            let base = from - self.start;
            count += runs
                .iter()
                .filter(|&&(start, end)| {
                    !(pairs && super::own::short(base + start as u64, (end - start) as u64))
                })
                .count();
            if !runs.is_empty() {
                found.push((from, title, runs));
            }
        }
        if count > *budget {
            return None;
        }
        *budget -= count;
        UNDER[0].fetch_add(1, Ordering::Relaxed);
        for (from, title, runs) in &found {
            let offset = from - self.start;
            let Ok(place) = usize::try_from(offset) else {
                continue;
            };
            let at = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + place);
            let held = unsafe { std::slice::from_raw_parts_mut(at, title.len()) };
            for &(start, end) in runs {
                card.changed(offset + start as u64, offset + end as u64);
                held[start..end].copy_from_slice(&title[start..end]);
                UNDER[2].fetch_add((end - start) as u64, Ordering::Relaxed);
            }
            UNDER[1].fetch_add(runs.len() as u64, Ordering::Relaxed);
        }
        Some(!found.is_empty())
    }

    /// The offset ranges pending.
    pub fn pending(&self) -> Vec<(u64, u64)> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|writes| writes.range)
            .collect()
    }

    /// Done with `ranges` of a submission that has landed, as it declared
    /// them, spec 01 3.12: each pending range that is one of them exactly
    /// has one writer fewer, and goes once none is left; a range inside one
    /// of them that another submission declared stays its writer's.
    pub fn done(&self, ranges: &[(u64, u64)]) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain_mut(|writes| {
                if ranges.contains(&writes.range) {
                    writes.writers = writes.writers.saturating_sub(1);
                }
                writes.writers > 0
            });
    }

    /// The card address of its hashes, made now when it has none, and
    /// whether they were; none without a card side or room for them.
    pub fn hash_buffer(&self, host: &crate::host::Host) -> Option<(u64, bool)> {
        self.card.as_ref()?;
        let mut hashes = self.hashes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(buffer) = hashes.as_ref() {
            return Some((buffer.gpu, false));
        }
        let pieces = super::pieces::count(self.start, self.length);
        let buffer =
            super::factory::make(host, super::factory::Kind::Unordered, (pieces + 2) * 16)?;
        let gpu = buffer.gpu;
        *hashes = Some(buffer);
        Some((gpu, true))
    }

    /// The card address of its hashes, when they were made.
    pub fn hash_buffer_made(&self) -> Option<u64> {
        self.hashes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|buffer| buffer.gpu)
    }

    /// The processor address of the PC side's byte at offset `from`; none
    /// without a PC mapping.
    pub fn pc_at(&self, from: u64) -> Option<usize> {
        let offset = usize::try_from(from).ok()?;
        (self.buffer.cpu != 0).then(|| self.buffer.cpu + offset)
    }

    /// Puts the PC side's bytes from offset `from` to `to` into `out` in
    /// place of what it held; nothing without a PC mapping.
    pub fn hold_into(&self, from: u64, to: u64, out: &mut Vec<u8>) {
        out.clear();
        let (Ok(offset), Ok(bytes)) = (
            usize::try_from(from),
            usize::try_from(to.saturating_sub(from)),
        ) else {
            return;
        };
        if self.buffer.cpu == 0 {
            return;
        }
        let at = std::ptr::with_exposed_provenance::<u8>(self.buffer.cpu + offset);
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(at, bytes) });
    }

    /// Whether the PC side's bytes from offset `from` are still those of
    /// `before`; yes without a PC mapping.
    pub fn unchanged(&self, from: u64, before: &[u8]) -> bool {
        let (Ok(offset), true) = (usize::try_from(from), self.buffer.cpu != 0) else {
            return true;
        };
        let at = std::ptr::with_exposed_provenance::<u8>(self.buffer.cpu + offset);
        let now = unsafe { std::slice::from_raw_parts(at, before.len()) };
        now == before
    }

    /// The PC side's bytes from offset `from` to `to`; none without a PC
    /// mapping.
    pub fn held(&self, from: u64, to: u64) -> Vec<u8> {
        let (Ok(offset), Ok(bytes)) = (
            usize::try_from(from),
            usize::try_from(to.saturating_sub(from)),
        ) else {
            return Vec::new();
        };
        if self.buffer.cpu == 0 {
            return Vec::new();
        }
        let at = std::ptr::with_exposed_provenance::<u8>(self.buffer.cpu + offset);
        unsafe { std::slice::from_raw_parts(at, bytes) }.to_vec()
    }

    /// Merges what shaders wrote into the bytes from offset `from`, whose
    /// snapshot before the lists was `before`, with title memory: within
    /// the first and last byte the copy changed, a byte the copy changed
    /// while title memory still holds the snapshot's is the copy's, every
    /// other the title's; the runs differing from title memory are put
    /// there, and the copy takes the merged bytes unless `flying`, spec 01
    /// 3.13: a later flight's shaders may be writing it then, and a store
    /// there, even of a byte just read, could undo their write. Title
    /// memory that cannot be read is left as it is.
    pub fn merge_snapshot(&self, from: u64, before: &[u8], flying: bool) {
        let (Ok(offset), true) = (usize::try_from(from), self.buffer.cpu != 0) else {
            return;
        };
        let at = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
        let held = unsafe { std::slice::from_raw_parts_mut(at, before.len()) };
        let changed = |index: &usize| held[*index] != before[*index];
        let Some(first) = (0..before.len()).find(changed) else {
            return;
        };
        let last = (0..before.len()).rev().find(changed).unwrap_or(first);
        let stretch = first..last + 1;
        let title_at = usize::try_from(self.start + from).unwrap_or(0) + first;
        let mut title = vec![0_u8; stretch.len()];
        if !read_landing(title_at, &mut title) {
            return;
        }
        let merged: Vec<u8> = stretch
            .clone()
            .zip(&title)
            .map(|(index, &now)| {
                if held[index] != before[index] && now == before[index] {
                    held[index]
                } else {
                    now
                }
            })
            .collect();
        let _ = put_runs(title_at, &merged, &title);
        if !flying {
            held[stretch].copy_from_slice(&merged);
        }
    }

    /// The merging lock as a landing takes it, for the tests to stand in
    /// for a landing under way.
    #[cfg(test)]
    pub fn landing_turn(&self) -> std::sync::RwLockReadGuard<'_, ()> {
        self.merging.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Merges `fetched`, the card side's bytes from offset `from`, into the
    /// PC side and title memory while flights are on, spec 01 3.13: the
    /// fetch ran behind send `behind`, so where the PC side holds bytes not
    /// sent yet, or sent later, the card's older bytes are not taken for
    /// shader writes and those runs are left out; elsewhere each byte the
    /// card changed goes into the PC side and title memory, every other
    /// byte of both left to the refresh, landed as `Copy::land` lands
    /// them, its notes joining `landings`. The PC side is read before the
    /// runs left out are asked, as a refresh marks its runs before it
    /// writes them. Nothing goes back up: the card holds these bytes or a
    /// later flight's. Under the merging lock shared, beside other jobs of
    /// the landing, while no merge under writes runs.
    pub fn merge_in_flight(&self, from: u64, fetched: &[u8], behind: u64, landings: &mut Landings) {
        let (Ok(offset), true, Some(card)) = (
            usize::try_from(from),
            self.buffer.cpu != 0,
            self.card.as_ref(),
        ) else {
            return;
        };
        let _shared = self.merging.read().unwrap_or_else(PoisonError::into_inner);
        let at = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
        let held = unsafe { std::slice::from_raw_parts_mut(at, fetched.len()) };
        let was = held.to_vec();
        let changed = |index: &usize| fetched[*index] != was[*index];
        let Some(first) = (0..fetched.len()).find(changed) else {
            return;
        };
        let last = (0..fetched.len()).rev().find(changed).unwrap_or(first);
        let stretch = first..last + 1;
        let low = from + first as u64;
        let mut taken = vec![true; stretch.len()];
        for (left, right) in card.left_out(low, from + stretch.end as u64, behind) {
            let (Ok(left), Ok(right)) = (usize::try_from(left - low), usize::try_from(right - low))
            else {
                continue;
            };
            taken[left..right].fill(false);
        }
        let mut parts: Vec<(usize, usize)> = Vec::new();
        for (index, _) in stretch.clone().zip(&taken).filter(|&(_, &card)| card) {
            match parts.last_mut() {
                Some((_, end)) if *end == index => *end = index + 1,
                _ => parts.push((index, index + 1)),
            }
        }
        if !parts.is_empty() {
            self.land(from, fetched, held, &parts, landings);
        }
    }

    /// Merges `fetched`, the card side's bytes from offset `from`, into the
    /// copy and title memory: within the first and last byte the card
    /// changed, a byte the card changed is the card's and every other the
    /// title's in title memory; the PC side takes the card's bytes, which
    /// the card holds already, so nothing goes back up, spec 03 3.10, and
    /// the title's newer bytes come with the refresh as any of its writes
    /// do. Landed as `Copy::land` lands them, its notes joining
    /// `landings`. Under the merging lock shared, as
    /// [`Copy::merge_in_flight`].
    pub fn merge(&self, from: u64, fetched: &[u8], landings: &mut Landings) {
        let (Ok(offset), true) = (usize::try_from(from), self.buffer.cpu != 0) else {
            return;
        };
        let _shared = self.merging.read().unwrap_or_else(PoisonError::into_inner);
        let at = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
        let held = unsafe { std::slice::from_raw_parts_mut(at, fetched.len()) };
        let changed = |index: &usize| fetched[*index] != held[*index];
        let Some(first) = (0..fetched.len()).find(changed) else {
            return;
        };
        let last = (0..fetched.len()).rev().find(changed).unwrap_or(first);
        self.land(from, fetched, held, &[(first, last + 1)], landings);
    }

    /// Lands `parts` of `fetched`, the card side's bytes from offset `from`
    /// within one 64 KiB block of title memory, into title memory and into
    /// `held`, the PC side over the same bytes, as the spec's landing
    /// does: a byte the card changed goes in, as whole dwords read just
    /// before they are stored so the title's writes beside them stay, and
    /// `held` takes the card's bytes even where title memory cannot be
    /// reached. Through Ravana's own view of the game's pages where there
    /// is one, the guards left as they are and the write noted in the log
    /// with the rest of `landings` once the job is done; else at the
    /// game's address, its guards opened first and the write noted while a
    /// submission query stands. The pages put in are noted landed for the
    /// echo take. With `RAVANA_LAND_LATE=1` it is held back to the game's
    /// first touch instead where [`super::late::defer`] takes it, `held`
    /// taking the card's bytes now.
    fn land(
        &self,
        from: u64,
        fetched: &[u8],
        held: &mut [u8],
        parts: &[(usize, usize)],
        landings: &mut Landings,
    ) {
        let (Some(&(low, _)), Some(&(_, high))) = (parts.first(), parts.last()) else {
            return;
        };
        let title = usize::try_from(self.start + from).unwrap_or(0);
        if super::late::defer(self, title, fetched, held, parts) {
            return;
        }
        let frame = crate::queue::presents();
        let landed = ravana_watch::merge::land(
            title,
            fetched,
            held,
            parts,
            true,
            self.serial,
            frame,
            landings,
        );
        if landed.missing > 0 && !MISSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", address = format_args!("{title:#x}"), pages = landed.missing, "what shaders wrote could not be put into title memory");
        }
        if landed.bytes == 0 {
            return;
        }
        if !landed.own_view {
            ravana_watch::ask::our_writes(title + low, high - low);
            super::feed::layer_wrote(title + low, high - low);
            super::finals::written(title + low, high - low, true);
            super::uploaded::our_write(title + low, high - low);
        }
        self.note_landed(from + low as u64, from + high as u64);
    }

    /// Notes that a landing beside the guards in 64 KiB block `block`,
    /// noted in the log under `now`, left the copy holding the block, when
    /// the copy alone landed there: its note of the block is raised to
    /// `now` if it took the block at or after `before`, the block's stamp
    /// before the landing, and the block is quiet, as the spec notes such
    /// a copy up to date; whether it was.
    pub fn held_after_landing(&self, block: u64, before: u64, now: u64) -> bool {
        let Some(index) = block
            .checked_sub(self.start / PAGE)
            .and_then(|index| usize::try_from(index).ok())
        else {
            return false;
        };
        let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        notes.taken.get_mut(index).is_some_and(|note| {
            ravana_watch::guards::up_to_date_after_landing(block, before, now, note)
        })
    }

    /// The buffer shaders bind: the card side's when there is one, else the
    /// PC buffer.
    pub fn shader_buffer(&self) -> &Buffer {
        self.card.as_ref().map_or(&self.buffer, |card| &card.card)
    }

    /// The card address shaders read title `address` at: in the buffer
    /// shaders bind, as far into it as the address lies past the copy's
    /// start; none outside the copy.
    pub fn gpu_at(&self, address: u64) -> Option<u64> {
        let offset = address.checked_sub(self.start)?;
        (offset < self.length).then(|| self.shader_buffer().gpu + offset)
    }

    /// The card side, when it has one.
    pub const fn card(&self) -> Option<&CardSide> {
        self.card.as_ref()
    }

    /// Takes the PC side's runs changed since its card side last sent,
    /// leaving the touched list; none without a card side.
    pub fn take_changes(&self) -> Vec<(u64, u64)> {
        self.take_changes_sent(None)
    }

    /// Takes the PC side's runs changed since its card side last sent, as
    /// [`Copy::take_changes`] does, logged under send `number` when given.
    pub fn take_changes_sent(&self, number: Option<u64>) -> Vec<(u64, u64)> {
        self.touched.store(false, Ordering::Release);
        self.card
            .as_ref()
            .map_or_else(Vec::new, |card| card.take(number))
    }

    /// Notes a send to its card side: true the first time.
    pub fn first_send(&self) -> bool {
        !self.sent.swap(true, Ordering::Relaxed)
    }

    /// Notes it asked for at `now` milliseconds of the sweep's clock and
    /// frame `frame`, each stored only when it changed.
    pub fn touch(&self, now: u64, frame: u64) {
        if self.used.load(Ordering::Relaxed) != now {
            self.used.store(now, Ordering::Relaxed);
        }
        if self.used_frame.load(Ordering::Relaxed) != frame {
            self.used_frame.store(frame, Ordering::Relaxed);
        }
    }

    /// Whether it was last asked for at or before `before` milliseconds
    /// and `frames` frames or more before frame `frame`.
    pub fn idle(&self, before: u64, frame: u64, frames: u64) -> bool {
        self.used.load(Ordering::Relaxed) <= before
            && self
                .used_frame
                .load(Ordering::Relaxed)
                .saturating_add(frames)
                <= frame
    }

    /// Its serial number.
    pub const fn serial(&self) -> u64 {
        self.serial
    }

    /// The first title address it copies and how many bytes.
    pub const fn range(&self) -> (u64, u64) {
        (self.start, self.length)
    }

    /// The buffer shaders bind.
    pub const fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Whether it is a window.
    pub const fn is_window(&self) -> bool {
        self.window
    }

    /// Whether write-combined memory holds all of it, as decided when it
    /// was made.
    pub const fn combined(&self) -> bool {
        self.combined
    }

    /// Notes that shaders' writes were left on its card side and switches it
    /// to changes only, so its refreshes send up only the dwords title
    /// memory changed and never put title memory's older bytes over what
    /// shaders wrote there.
    pub fn keep_left(&self) {
        self.left.store(true, Ordering::Relaxed);
        self.keep_stores();
    }

    /// Switches it to changes only from now on, spec 01 3.6's keep stores:
    /// shaders store into it where nothing declares, so its refreshes send
    /// up only the dwords title memory changed and leave the card's other
    /// bytes alone.
    pub fn keep_stores(&self) {
        if !self.changes_only.swap(true, Ordering::Relaxed) {
            tracing::debug!(target: "d3d12", start = format_args!("{:#x}", self.start), bytes = self.length, "a copy keeps what shaders store in it: its refreshes send up only what title memory changed");
        }
    }

    /// Takes the stale run `run` into the copy, spec 01 3.9's taking of
    /// one run: a copy with a card side that keeps stores, or any with
    /// `RAVANA_SEND_CHANGED`, takes the dwords that differ from its PC
    /// side; one with a card side that held the run, with landings noted
    /// and `RAVANA_LAND_ECHO`, leaves what only a landing wrote; any other
    /// takes the run whole.
    fn take_run(&self, run: Run) {
        match &self.card {
            Some(card) if self.changes_only.load(Ordering::Relaxed) || SEND_CHANGED.on() => {
                self.take_changed(card, run);
            }
            Some(card)
                if run.known && self.landed_any.load(Ordering::Acquire) && ECHO_SKIP.on() =>
            {
                self.take_echoed(card, run);
            }
            _ => self.take(run.from, run.to),
        }
    }

    /// Notes that a landing put shaders' bytes into title memory over the
    /// offsets `[from, to)`, spec 01 3.12: the 4 KiB pages holding them.
    fn note_landed(&self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        let first = self.start / PART;
        let (Ok(low), Ok(high), Ok(all)) = (
            usize::try_from((self.start + from) / PART - first),
            usize::try_from((self.start + to).div_ceil(PART) - first),
            usize::try_from((self.start + self.length).div_ceil(PART) - first),
        ) else {
            return;
        };
        let mut pages = self
            .landed_pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if pages.is_empty() {
            pages.resize(all.div_ceil(64), 0);
        }
        for page in low..high.min(all) {
            if let Some(word) = pages.get_mut(page / 64) {
                *word |= 1 << (page % 64);
            }
        }
        drop(pages);
        self.landed_any.store(true, Ordering::Release);
    }

    /// Takes `run`, which the copy held, leaving what only a landing wrote,
    /// spec 01 3.9's landing-echo take: the notes of its 4 KiB pages lying
    /// wholly in the run are cleared, pages without a note are taken as
    /// any run, joined up to 64 KiB, and a noted page that title memory
    /// holds as the PC side does is left as it is, while one the game
    /// changed too is taken whole and marked for the card side.
    fn take_echoed(&self, card: &CardSide, run: Run) {
        let first = self.start / PART;
        let mut stretches: Vec<(u64, u64, bool)> = Vec::new();
        {
            let mut pages = self
                .landed_pages
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut at = run.from;
            while at < run.to {
                let next = ((at / PART + 1) * PART).min(run.to);
                let page = usize::try_from(at / PART - first).unwrap_or(usize::MAX);
                let word = pages.get_mut(page / 64);
                let noted = word
                    .as_ref()
                    .is_some_and(|word| **word >> (page % 64) & 1 != 0);
                if noted
                    && next - at == PART
                    && let Some(word) = word
                {
                    *word &= !(1 << (page % 64));
                }
                match stretches.last_mut() {
                    Some(last) if last.2 == noted && next - last.0 <= PAGE => last.1 = next,
                    _ => stretches.push((at, next, noted)),
                }
                at = next;
            }
        }
        let mut marked = false;
        PIECE_READ.with_borrow_mut(|read| {
            for &(from, to, noted) in &stretches {
                if !noted {
                    self.take(from, to);
                    continue;
                }
                let (Ok(offset), Ok(bytes), Ok(source)) = (
                    usize::try_from(from - self.start),
                    usize::try_from(to - from),
                    usize::try_from(from),
                ) else {
                    continue;
                };
                if self.buffer.cpu == 0 {
                    continue;
                }
                read.resize(bytes, 0);
                read_title(source, read.as_mut_slice());
                let place = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
                let held = unsafe { std::slice::from_raw_parts_mut(place, bytes) };
                let mut at = from;
                while at < to {
                    let next = ((at / PART + 1) * PART).min(to);
                    let range = usize::try_from(at - from).unwrap_or(0)
                        ..usize::try_from(next - from).unwrap_or(0);
                    if read[range.clone()] == held[range.clone()] {
                        ECHOES[0].fetch_add(next - at, Ordering::Relaxed);
                    } else {
                        ECHOES[1].fetch_add(next - at, Ordering::Relaxed);
                        card.changed(at - self.start, next - self.start);
                        held[range.clone()].copy_from_slice(&read[range]);
                        marked = true;
                    }
                    at = next;
                }
            }
        });
        if marked && !self.touched.swap(true, Ordering::AcqRel) {
            super::card::touch(self.myself.clone());
        }
    }

    /// Takes into the PC side the dwords of `run` that title memory holds
    /// otherwise, a 64 KiB page at a time, each run marked for the card
    /// side; the whole run where the copy never held it and no shader
    /// write was ever declared, as both sides then began as zeros together,
    /// but never in a copy whose shaders' writes were left on its card
    /// side, which a page the notes call never held, as a refresh took it
    /// in part only, holds as well.
    fn take_changed(&self, card: &CardSide, run: Run) {
        if self.buffer.cpu == 0 {
            return;
        }
        let whole =
            !run.known && self.hash_buffer_made().is_none() && !self.left.load(Ordering::Relaxed);
        let mut runs = Vec::new();
        let mut marked = false;
        PIECE_READ.with_borrow_mut(|read| {
            let mut at = run.from;
            while at < run.to {
                let end = (at / PAGE * PAGE + PAGE).min(run.to);
                let (Ok(offset), Ok(bytes), Ok(source)) = (
                    usize::try_from(at - self.start),
                    usize::try_from(end - at),
                    usize::try_from(at),
                ) else {
                    return;
                };
                read.resize(bytes, 0);
                read_title(source, read.as_mut_slice());
                let place = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
                let held = unsafe { std::slice::from_raw_parts_mut(place, bytes) };
                if whole {
                    runs.clear();
                    runs.push((0, bytes));
                } else {
                    changed_dwords(at, read, held, &mut runs);
                }
                let taken: usize = runs.iter().map(|&(low, high)| high - low).sum();
                TAKES[1].fetch_add(bytes as u64, Ordering::Relaxed);
                if runs.is_empty() {
                    TAKES[2].fetch_add(bytes as u64, Ordering::Relaxed);
                }
                TAKES[3].fetch_add(taken as u64, Ordering::Relaxed);
                TAKES[4].fetch_add(runs.len() as u64, Ordering::Relaxed);
                for &(low, high) in &runs {
                    let first = at - self.start + low as u64;
                    card.changed(first, first + (high - low) as u64);
                    held[low..high].copy_from_slice(&read[low..high]);
                    marked = true;
                }
                at = end;
            }
        });
        if marked && !self.touched.swap(true, Ordering::AcqRel) {
            super::card::touch(self.myself.clone());
        }
    }

    /// Takes title memory `[from, to)` into the copy, marked for its card
    /// side first, so a landing merging meanwhile leaves the bytes out,
    /// spec 01 3.13.
    fn take(&self, from: u64, to: u64) {
        let (Ok(offset), Ok(bytes)) = (
            usize::try_from(from - self.start),
            usize::try_from(to - from),
        ) else {
            return;
        };
        if self.buffer.cpu == 0 {
            return;
        }
        if let Some(card) = &self.card {
            card.changed(from - self.start, to - self.start);
        }
        let at = std::ptr::with_exposed_provenance_mut::<u8>(self.buffer.cpu + offset);
        let out = unsafe { std::slice::from_raw_parts_mut(at, bytes) };
        read_title(usize::try_from(from).unwrap_or(0), out);
        if self.card.is_some() && !self.touched.swap(true, Ordering::AcqRel) {
            super::card::touch(self.myself.clone());
        }
    }

    /// Brings `[address, address + length)` of the copy up to date with
    /// title memory, spec 01 3.9: the bytes taken. Ranges shaders of
    /// submissions not done yet may be writing are left alone, and only the
    /// gaps between them brought up; a submission declares its own after its
    /// refreshes, so these are the flights' alone. Ranges a buffer taken as
    /// the card's holds, its copy made, are left alone too, as their title
    /// memory has none of the card's writes and the submission copies them
    /// in from the take's copy. Nothing for the fed heap, which the title's
    /// statements feed.
    pub fn refresh(&self, address: u64, length: u64) -> u64 {
        self.refresh_with(address, length, false)
    }

    /// [`Copy::refresh`] for a span whose flush has just looked whether the
    /// write log knows nothing new there and found it does not, so the look
    /// is not made again.
    pub fn refresh_checked(&self, address: u64, length: u64) -> u64 {
        self.refresh_with(address, length, true)
    }

    /// [`Copy::refresh`], the look whether the log knows nothing new left
    /// out when `checked`.
    fn refresh_with(&self, address: u64, length: u64, checked: bool) -> u64 {
        if self.fed {
            return 0;
        }
        let from = address.max(self.start);
        let to = address.saturating_add(length).min(self.start + self.length);
        if from >= to {
            return 0;
        }
        let taken = self.refresh_between(from, to, checked);
        super::census::count(self.class, super::census::Work::Refreshes, 1);
        super::census::count(self.class, super::census::Work::RefreshBytes, taken);
        taken
    }

    /// [`Copy::refresh_with`] over `[from, to)`, a range of the copy: the
    /// gaps between the ranges flights may be writing and those takes
    /// hold brought up.
    fn refresh_between(&self, from: u64, to: u64, checked: bool) -> u64 {
        let mut busy: Vec<(u64, u64)> = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|writes| (self.start + writes.range.0, self.start + writes.range.1))
            .filter(|&(low, high)| low < to && from < high)
            .collect();
        busy.extend(
            super::taken::copies_meeting(from, to - from)
                .into_iter()
                .map(|(start, length, _)| (start, start + length))
                .filter(|&(low, high)| low < to && from < high),
        );
        if busy.is_empty() {
            return self.refresh_free(from, to, checked);
        }
        busy.sort_unstable();
        let mut at = from;
        let mut taken = 0;
        for (low, high) in busy {
            if low > at {
                taken += self.refresh_free(at, low, false);
            }
            at = at.max(high);
        }
        if at < to {
            taken += self.refresh_free(at, to, false);
        }
        taken
    }

    /// Brings `[from, to)` of the copy, where no shader of a submission not
    /// done yet writes, up to date with title memory: the bytes taken. The
    /// parts of final ranges it meets are taken once a generation and else
    /// left alone, nothing asked, `super::finals`. Elsewhere nothing is
    /// asked or taken where the write log already knows nothing new was
    /// written there, looked at unless `checked`; otherwise the log is
    /// asked what was written and only stale runs are taken; memory it
    /// cannot answer for is marked not watched, for good, and taken whole.
    fn refresh_free(&self, from: u64, to: u64, checked: bool) -> u64 {
        let (Ok(low), Ok(high)) = (usize::try_from(from), usize::try_from(to)) else {
            return self.refresh_plain(from, to, checked);
        };
        let finals = super::finals::refresh(&self.finals, (low, high), |start, end| {
            let (start, end) = (start as u64, end as u64);
            self.take(start, end);
            end - start
        });
        let Some((plain, taken)) = finals else {
            return self.refresh_plain(from, to, checked);
        };
        taken
            + plain
                .into_iter()
                .map(|(start, end)| self.refresh_plain(start as u64, end as u64, false))
                .sum::<u64>()
    }

    /// Brings `[from, to)`, which shaders of no flight write and no final
    /// range meets, up to date as the write log answers for it, the look
    /// whether it knows nothing new left out when `checked`: the bytes
    /// taken.
    fn refresh_plain(&self, from: u64, to: u64, checked: bool) -> u64 {
        if !self.unwatched.load(Ordering::Relaxed) {
            if !checked {
                let looking = std::time::Instant::now();
                let known = {
                    let reading = ravana_watch::reading();
                    self.knows_nothing_new(&reading, from, to)
                };
                count_time(3, looking);
                if known {
                    return 0;
                }
            }
            let asking = std::time::Instant::now();
            let _caller = ravana_watch::ask::asking_for("refresh");
            let mut written = WRITTEN.take();
            let asked = ravana_watch::ask::query(
                usize::try_from(from).unwrap_or(0),
                usize::try_from(to).unwrap_or(0),
                true,
                &mut written,
            );
            count_time(2, asking);
            ASKED[0].fetch_add(1, Ordering::Relaxed);
            ASKED[1].fetch_add(to.div_ceil(PAGE) - from / PAGE, Ordering::Relaxed);
            if let Some(now) = asked {
                self.learn_views(from, to);
                let (runs, again) = {
                    let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
                    let bounds = (self.start, self.start + self.length);
                    let runs = notes.stale(bounds, (from, to), &written, now, LIGHT_REFRESH.on());
                    TAKEN[4].fetch_add(
                        fresh_on_partial_pages(&runs, bounds, (from, to)),
                        Ordering::Relaxed,
                    );
                    (runs, std::mem::take(&mut notes.again))
                };
                let runs = if again.is_empty() {
                    runs
                } else {
                    let masks: Vec<u16> = {
                        let reading = ravana_watch::reading();
                        again
                            .iter()
                            .map(|&(page, taken)| reading.parts_after(page, taken))
                            .collect()
                    };
                    cut_to_parts(runs, &again, &masks)
                };
                count_time(0, asking);
                WRITTEN.set(written);
                let taking = std::time::Instant::now();
                let bytes = self.take_runs(runs);
                count_time(1, taking);
                return bytes;
            }
            WRITTEN.set(written);
            self.unwatched.store(true, Ordering::Relaxed);
        }
        TAKEN[0].fetch_add(1, Ordering::Relaxed);
        TAKEN[1].fetch_add(to - from, Ordering::Relaxed);
        self.take(from, to);
        to - from
    }

    /// Takes the stale `runs` into the copy, spec 01 3.9's taking of runs:
    /// with light refresh, runs of 1 MiB or more in all are cut into parts
    /// ending at most 256 KiB past a page line, taken on the helpers a part
    /// at a time; otherwise one after another. The bytes taken.
    fn take_runs(&self, runs: Vec<Run>) -> u64 {
        let bytes = runs.iter().map(|run| run.to - run.from).sum();
        let held: u64 = runs
            .iter()
            .filter(|run| run.known)
            .map(|run| run.to - run.from)
            .sum();
        TAKEN[2].fetch_add(held, Ordering::Relaxed);
        TAKEN[3].fetch_add(bytes - held, Ordering::Relaxed);
        if bytes >= LONG_TAKE
            && LIGHT_REFRESH.on()
            && let Some(copy) = self.myself.upgrade()
        {
            let parts: Vec<Run> = runs.into_iter().flat_map(parts_of).collect();
            TAKES[0].fetch_add(parts.len() as u64, Ordering::Relaxed);
            super::wide::each(parts.len(), move |index| {
                if let Some(&part) = parts.get(index) {
                    copy.take_run(part);
                }
            });
            return bytes;
        }
        for run in runs {
            self.take_run(run);
        }
        bytes
    }

    /// Whether memory it copies is watched: the write log can answer for
    /// it, so it takes part in batch questions.
    pub fn watched(&self) -> bool {
        !self.unwatched.load(Ordering::Relaxed)
    }

    /// Whether views of sections show its memory, the guards' to watch:
    /// as decided when it was made, or as learnt since at a refresh.
    pub fn on_views(&self) -> bool {
        self.on_views.load(Ordering::Relaxed)
    }

    /// Learns, after a question about `[from, to)` the write log answered,
    /// that the guards hold its range, as the spec's refresh does: from then
    /// on the submission's batch question to the kernel leaves it out, and
    /// the guard batch takes it, where each refresh guarded it on the spot
    /// and the kernel refused the batch it was asked in. Counted the first
    /// time.
    fn learn_views(&self, from: u64, to: u64) {
        if self.on_views() {
            return;
        }
        let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
            return;
        };
        if ravana_watch::guards::guarded(from, to) && !self.on_views.swap(true, Ordering::Relaxed) {
            LEARNT_VIEWS.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether the write log, held by `reading`, knows that nothing was
    /// written in title memory `[from, to)` since the copy took it, spec
    /// 01 3.10: yes for a range outside the copy; no for memory not
    /// watched or for a range shaders of a submission not done yet may be
    /// writing; else whether the range is quiet or inside a standing
    /// query's coverage, every page taken, and none found written after
    /// its taking or after a whole-range note holding the range.
    pub fn knows_nothing_new(&self, reading: &ravana_watch::Reading, from: u64, to: u64) -> bool {
        let from = from.max(self.start);
        let to = to.min(self.start + self.length);
        if from >= to {
            return true;
        }
        if self.unwatched.load(Ordering::Relaxed) {
            return false;
        }
        let (low, high) = (from - self.start, to - self.start);
        if self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|writes| writes.range.0 < high && low < writes.range.1)
        {
            return false;
        }
        self.log_knows_nothing_new(reading, from, to)
    }

    /// Whether title memory `[from, to)` was written since the copy took
    /// it, as far as the write log, held by `reading`, can tell: no when it
    /// knows nothing new was written there, yes otherwise, memory not
    /// watched among it; pending ranges are not looked at.
    pub fn written_since_taken(&self, reading: &ravana_watch::Reading, from: u64, to: u64) -> bool {
        let from = from.max(self.start);
        let to = to.min(self.start + self.length);
        from < to
            && (self.unwatched.load(Ordering::Relaxed)
                || !self.log_knows_nothing_new(reading, from, to))
    }

    /// The write log's answer, held by `reading`, whether nothing was
    /// written in title memory `[from, to)` of the copy since it took those
    /// pages: the range quiet or inside a standing query's coverage, every
    /// page taken, or of a page taken only in part every part the range
    /// reaches, and none found written after its taking, the oldest of
    /// those parts', or after a whole-range note holding the range.
    fn log_knows_nothing_new(&self, reading: &ravana_watch::Reading, from: u64, to: u64) -> bool {
        let first = from / PAGE;
        let last = to.div_ceil(PAGE);
        let notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        let (Ok(offset), Ok(count)) = (
            usize::try_from(first - self.start / PAGE),
            usize::try_from(last - first),
        ) else {
            return false;
        };
        let Some(pages) = notes.taken.get(offset..offset + count) else {
            return false;
        };
        let whole = [notes.last, notes.longest]
            .iter()
            .filter(|note| note.holds(from, to))
            .map(|note| note.stamp)
            .max()
            .unwrap_or(0);
        if notes.parts.is_empty() {
            return reading.nothing_new(first, last, pages, whole);
        }
        let by_parts: Vec<u64> = (first..last)
            .zip(pages)
            .enumerate()
            .map(|(at, (page, &taken))| {
                if taken == 0 {
                    notes.part_stamp(offset + at, page, (from, to))
                } else {
                    taken
                }
            })
            .collect();
        reading.nothing_new(first, last, &by_parts, whole)
    }
}
