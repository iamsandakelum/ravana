//! Final ranges of title memory: bytes the title said, through a call of
//! its own, it will not write until a later call of its own says
//! otherwise. A copy takes a final range's bytes once per generation and
//! from then on neither asks the write log about them nor copies them
//! again; outside final ranges, and for a range no longer final,
//! everything is as before. Each class of final range has its own title
//! calls, which the title-side hooks tell; a buffer of the title's
//! write-combined heap is final from the end of a write of the title's to
//! the next. A final range has a generation no other range has had: a new
//! one over it takes its place, and the class's own ends end it. Ravana's
//! own writes into title memory end what is final where they write, so the
//! write log and the guards see them as everywhere else. With
//! `RAVANA_FINALS_CHECK=1` a final range's bytes are digested at its first
//! take and digested again, once a frame, as copies pass over it and as a
//! write lock opens over it: a range found changed is a write of the
//! title's outside its calls, counted and told, and ends, so copies read it
//! as any other memory.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// The classes of final ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A buffer of the title's write-combined heap.
    WriteCombined,
    /// A physical chunk of a streamed resource, from its placement to its
    /// release (`super::streamed`).
    Streamed,
}

/// Why final ranges stopped being final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// A new final range over them.
    Replaced,
    /// A write of Ravana's that puts what shaders wrote into title memory.
    CopiedBack,
    /// Any other write of Ravana's into title memory.
    Written,
    /// A write lock of the title's opened over them.
    LockOpened,
    /// Their buffer's memory went back to its heap.
    Released,
    /// A fresh allocation of a buffer over them.
    Allocated,
    /// The check found their bytes changed while final.
    Changed,
}

/// How many kinds of [`Ended`] there are.
const ENDS: usize = 7;

/// A final range: title addresses `[start, end)`.
#[derive(Debug)]
pub struct Final {
    /// Its first byte.
    pub start: usize,
    /// The byte past its end.
    pub end: usize,
    /// Its generation, which no other range has had.
    pub generation: u64,
    /// Its class.
    pub class: Class,
    /// Where its class's title calls name it: a buffer's memory, its
    /// allocation's start, which a release names.
    pub origin: usize,
    /// With the check, the digest of its bytes at its first take, never
    /// 0 once taken; 0 before.
    checksum: AtomicU64,
    /// With the check, one past the frame it was last checked in.
    checked: AtomicU64,
}

/// The final ranges by start; they never overlap.
static FINALS: RwLock<BTreeMap<usize, Arc<Final>>> = RwLock::new(BTreeMap::new());

/// The lowest start and highest end any final range had, never narrowed:
/// most ranges asked about lie outside and are answered without a lock.
static SPAN: [AtomicUsize; 2] = [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)];

/// The next generation.
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// Since the meter last spoke: ranges made and their bytes, bytes copies
/// took of final ranges and bytes they left alone, then ranges ended by
/// why, then, with the check, ranges checked and those found changed, and
/// last the bytes between final ranges that refreshes left as no list read
/// them.
static COUNTS: [AtomicU64; 7 + ENDS] = [const { AtomicU64::new(0) }; 7 + ENDS];

/// Where [`COUNTS`] counts ranges checked.
const CHECKED: usize = 4 + ENDS;

/// Where [`COUNTS`] counts ranges found changed while final.
const CHANGED: usize = 5 + ENDS;

/// Where [`COUNTS`] counts bytes outside final ranges no list read.
const UNREAD: usize = 6 + ENDS;

/// Whether final ranges are checked: `RAVANA_FINALS_CHECK`, only with 1.
static CHECK: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_FINALS_CHECK",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Whether the tests check final ranges whatever the switch says.
#[cfg(test)]
pub(crate) static CHECK_TESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether final ranges are checked: `RAVANA_FINALS_CHECK`, or a test that
/// turned the check on.
fn checking() -> bool {
    #[cfg(test)]
    if CHECK_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    CHECK.on()
}

/// The digest of `last`'s bytes in title memory now; none where they
/// cannot be read in place.
fn digest_of(last: &Final) -> Option<u64> {
    crate::resource::copies::digest_in_place(last.start, last.end - last.start)
        .map(|digest| digest.max(1))
}

/// Checks `last` in `frame`, as a copy takes or passes over it: digested at
/// its first take; then, once a frame, digested again and compared, a
/// range found changed counted, told and ended.
fn check(last: &Final, frame: u64) {
    let before = last.checksum.load(Ordering::Acquire);
    if before != 0 && last.checked.swap(frame + 1, Ordering::AcqRel) == frame + 1 {
        return;
    }
    let Some(now) = digest_of(last) else {
        return;
    };
    if before == 0 {
        last.checksum.store(now, Ordering::Release);
        return;
    }
    COUNTS[CHECKED].fetch_add(1, Ordering::Relaxed);
    if now != before {
        changed(
            last,
            "a final range of title memory changed while final: the title wrote it outside its calls",
        );
        end(last.start, last.end, Ended::Changed);
    }
}

/// Counts `last` found changed while final and tells it with `what`, the
/// first 16 times and then at powers of two.
fn changed(last: &Final, what: &'static str) {
    static TOLD: AtomicU64 = AtomicU64::new(0);
    let count = COUNTS[CHANGED].fetch_add(1, Ordering::Relaxed) + 1;
    let told = TOLD.fetch_add(1, Ordering::Relaxed) + 1;
    if told <= 16 || told.is_power_of_two() {
        tracing::warn!(target: "d3d12", told, count, start = format_args!("{:#x}", last.start), end = format_args!("{:#x}", last.end), origin = format_args!("{:#x}", last.origin), generation = last.generation, "{what}");
    }
}

/// Whether the line was given to the meter.
static SPEAKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The final ranges, read.
fn finals() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Final>>> {
    FINALS.read().unwrap_or_else(PoisonError::into_inner)
}

/// The final ranges, to change.
fn finals_mut() -> std::sync::RwLockWriteGuard<'static, BTreeMap<usize, Arc<Final>>> {
    FINALS.write().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `[from, to)` may share a byte with a final range, asked with no
/// lock.
pub fn touches(from: usize, to: usize) -> bool {
    from < to && from < SPAN[1].load(Ordering::Relaxed) && to > SPAN[0].load(Ordering::Relaxed)
}

/// The final ranges of `map` sharing a byte with `[from, to)`, in address
/// order; as they never overlap, their ends rise with their starts.
fn overlapping(map: &BTreeMap<usize, Arc<Final>>, from: usize, to: usize) -> Vec<Arc<Final>> {
    let mut found: Vec<Arc<Final>> = map
        .range(..to)
        .rev()
        .take_while(|(_, last)| last.end > from)
        .map(|(_, last)| Arc::clone(last))
        .collect();
    found.reverse();
    found
}

/// Whether the byte at `at` lies in a final range of `class`.
pub fn in_class(class: Class, at: usize) -> bool {
    touches(at, at + 1)
        && overlapping(&finals(), at, at + 1)
            .iter()
            .any(|last| last.class == class)
}

/// The parts of `[from, to)` no final range holds, in order and apart, none
/// where final ranges hold all of it; no answer where no final range meets
/// it, the whole range then being plain.
pub fn outside(from: usize, to: usize) -> Option<Vec<(usize, usize)>> {
    if !touches(from, to) {
        return None;
    }
    let held: Vec<(usize, usize)> = overlapping(&finals(), from, to)
        .iter()
        .map(|last| (last.start, last.end))
        .collect();
    (!held.is_empty()).then(|| missing(&held, from, to))
}

/// Takes the final ranges of `map` sharing a byte with `[from, to)` out,
/// counted under `why`.
fn end_in(map: &mut BTreeMap<usize, Arc<Final>>, from: usize, to: usize, why: Ended) {
    for gone in overlapping(map, from, to) {
        map.remove(&gone.start);
        COUNTS[4 + why as usize].fetch_add(1, Ordering::Relaxed);
    }
}

/// Ends the final ranges sharing a byte with `[from, to)`, counted under
/// `why`; the write lock is taken only when there are any.
pub fn end(from: usize, to: usize, why: Ended) {
    if !touches(from, to) || overlapping(&finals(), from, to).is_empty() {
        return;
    }
    end_in(&mut finals_mut(), from, to, why);
}

/// Ends the final ranges of `class` whose origin is `origin`, from it on
/// in address order: a buffer's, which lie in its allocation, starting at
/// its origin and holding no other buffer's.
pub fn end_origin(class: Class, origin: usize, why: Ended) {
    if !touches(origin, usize::MAX) {
        return;
    }
    let mine = |map: &BTreeMap<usize, Arc<Final>>| -> Vec<usize> {
        map.range(origin..)
            .take_while(|(_, last)| last.class == class && last.origin == origin)
            .map(|(&start, _)| start)
            .collect()
    };
    if mine(&finals()).is_empty() {
        return;
    }
    let mut map = finals_mut();
    for start in mine(&map) {
        map.remove(&start);
        COUNTS[4 + why as usize].fetch_add(1, Ordering::Relaxed);
    }
}

/// Gives each final range of `class` sharing a byte with `[from, to)` a
/// new generation, in its place and with its bounds, as a write of the
/// title's own that its class's calls tell has changed its bytes: copies
/// take them again. How many ranges took one.
pub fn renew(class: Class, from: usize, to: usize) -> usize {
    if !touches(from, to) {
        return 0;
    }
    let mine: Vec<Arc<Final>> = overlapping(&finals(), from, to)
        .into_iter()
        .filter(|last| last.class == class)
        .collect();
    for last in &mine {
        make(class, (last.start, last.end), last.origin);
    }
    mine.len()
}

/// Makes `[start, end)` final from now on, of `class`, its class's calls
/// naming it by `origin`, with a new generation, in place of any final
/// range it overlaps: the generation.
pub fn make(class: Class, (start, end): (usize, usize), origin: usize) -> u64 {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    let mut map = finals_mut();
    end_in(&mut map, start, end, Ended::Replaced);
    map.insert(
        start,
        Arc::new(Final {
            start,
            end,
            generation,
            class,
            origin,
            checksum: AtomicU64::new(0),
            checked: AtomicU64::new(0),
        }),
    );
    drop(map);
    SPAN[0].fetch_min(start, Ordering::Relaxed);
    SPAN[1].fetch_max(end, Ordering::Relaxed);
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    COUNTS[1].fetch_add(u64::try_from(end - start).unwrap_or(0), Ordering::Relaxed);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    generation
}

/// Ravana is about to write title memory `[at, at + length)` itself, a
/// landing of what shaders wrote when `copied_back`: what is final there
/// stops being so, and the write log and the guards see the write as
/// everywhere else.
pub fn written(at: usize, length: usize, copied_back: bool) {
    if length == 0 {
        return;
    }
    let why = if copied_back {
        Ended::CopiedBack
    } else {
        Ended::Written
    };
    end(at, at.saturating_add(length), why);
}

/// What a copy holds of final ranges: per range, by its start, its
/// generation and the parts of it taken at that generation, in order and
/// apart.
#[derive(Debug, Default)]
pub struct Held(Mutex<Parts>);

/// What a copy holds of final ranges: by each range's start, its
/// generation and the parts taken at it.
type Parts = BTreeMap<usize, (u64, Vec<(usize, usize)>)>;

impl Held {
    /// Nothing held.
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    /// What it holds, its lock taken.
    fn lock(&self) -> std::sync::MutexGuard<'_, Parts> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes `[from, to)` of `last` taken at its generation, unless another
    /// generation took its entry meanwhile, as what was taken then is not
    /// its bytes.
    fn mark(&self, last: &Final, (from, to): (usize, usize)) {
        let mut held = self.lock();
        let entry = held
            .entry(last.start)
            .or_insert_with(|| (last.generation, Vec::new()));
        if entry.0 != last.generation {
            return;
        }
        let parts = &mut entry.1;
        parts.push((from, to));
        parts.sort_unstable();
        let mut joined: Vec<(usize, usize)> = Vec::with_capacity(parts.len());
        for &(low, high) in parts.iter() {
            match joined.last_mut() {
                Some(previous) if low <= previous.1 => previous.1 = previous.1.max(high),
                _ => joined.push((low, high)),
            }
        }
        *parts = joined;
    }
}

/// `[from, to)` without `parts`, in order and apart.
fn missing(parts: &[(usize, usize)], from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = from;
    for &(low, high) in parts {
        if high <= at {
            continue;
        }
        if low >= to {
            break;
        }
        if low > at {
            out.push((at, low));
        }
        at = at.max(high);
        if at >= to {
            break;
        }
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// The parts of `parts`, title addresses in order and apart, that `reads`,
/// in order and apart, hold: their meetings, in order and apart.
pub fn read_parts(parts: &[(usize, usize)], reads: &[(u64, u64)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut next = 0;
    for &(start, end) in parts {
        let (low, high) = (start as u64, end as u64);
        while reads
            .get(next)
            .is_some_and(|&(_, read_end)| read_end <= low)
        {
            next += 1;
        }
        for &(read_start, read_end) in reads.iter().skip(next) {
            if read_start >= high {
                break;
            }
            let (from, to) = (read_start.max(low), read_end.min(high));
            if let (true, Ok(from), Ok(to)) =
                (from < to, usize::try_from(from), usize::try_from(to))
            {
                out.push((from, to));
            }
        }
    }
    out
}

/// [`read_parts`], the bytes of `parts` that `reads` leaves out counted as
/// left unread for the meter's line.
pub fn read_parts_counted(parts: &[(usize, usize)], reads: &[(u64, u64)]) -> Vec<(usize, usize)> {
    let read = read_parts(parts, reads);
    let bytes =
        |found: &[(usize, usize)]| -> usize { found.iter().map(|&(low, high)| high - low).sum() };
    let unread = bytes(parts).saturating_sub(bytes(&read));
    if unread > 0 {
        COUNTS[UNREAD].fetch_add(u64::try_from(unread).unwrap_or(0), Ordering::Relaxed);
    }
    read
}

/// Brings `[from, to)` of a copy up to date as far as final ranges go: the
/// parts of final ranges the copy does not hold at their generation are
/// taken with `take`, from title memory into the copy, which gives the
/// bytes it took, and noted in `held`; the parts it holds are left alone,
/// nothing asked. The parts outside final ranges, in order, for the caller
/// to bring up to date as before, and what `take` gave in all; none where
/// no final range meets `[from, to)`, nothing done. What the copy holds
/// of ranges no longer final, or final at another generation, starting in
/// `[from, to)` is forgotten, each found by a search among those met.
pub fn refresh(
    held: &Held,
    (from, to): (usize, usize),
    mut take: impl FnMut(usize, usize) -> u64,
) -> Option<(Vec<(usize, usize)>, u64)> {
    if !touches(from, to) {
        return None;
    }
    let met = overlapping(&finals(), from, to);
    if met.is_empty() {
        return None;
    }
    let mut plain = Vec::new();
    let mut wanted: Vec<(usize, usize, &Arc<Final>)> = Vec::new();
    let mut left = 0;
    {
        let mut entries = held.lock();
        let gone: Vec<usize> = entries
            .range(from..to)
            .filter(|&(&start, &(generation, _))| {
                met.binary_search_by_key(&start, |last| last.start)
                    .ok()
                    .and_then(|at| met.get(at))
                    .is_none_or(|last| last.generation != generation)
            })
            .map(|(&start, _)| start)
            .collect();
        for start in gone {
            entries.remove(&start);
        }
        let mut at = from;
        for last in &met {
            let (low, high) = (last.start.max(from), last.end.min(to));
            if at < low {
                plain.push((at, low));
            }
            let entry = entries
                .entry(last.start)
                .or_insert_with(|| (last.generation, Vec::new()));
            if entry.0 != last.generation {
                *entry = (last.generation, Vec::new());
            }
            let parts = missing(&entry.1, low, high);
            let taking: usize = parts.iter().map(|&(start, end)| end - start).sum();
            left += high - low - taking;
            wanted.extend(parts.into_iter().map(|(start, end)| (start, end, last)));
            at = high;
        }
        if at < to {
            plain.push((at, to));
        }
    }
    let mut taken = 0;
    for &(start, end, last) in &wanted {
        taken += take(start, end);
        held.mark(last, (start, end));
    }
    COUNTS[2].fetch_add(taken, Ordering::Relaxed);
    COUNTS[3].fetch_add(u64::try_from(left).unwrap_or(0), Ordering::Relaxed);
    if checking() {
        let frame = crate::queue::presents();
        for last in &met {
            check(last, frame);
        }
    }
    Some((plain, taken))
}

/// Tells the final ranges of the last second, when there were any: ranges
/// made and their kibibytes, the kibibytes copies took of final ranges and
/// left alone, ranges ended by why, and the kibibytes between final ranges
/// that refreshes left as no list read them.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; 7 + ENDS] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    tracing::info!(
        target: "d3d12",
        made = counts[0],
        made_kib = counts[1] >> 10,
        taken_kib = counts[2] >> 10,
        left_alone_kib = counts[3] >> 10,
        replaced = counts[4 + Ended::Replaced as usize],
        copied_back = counts[4 + Ended::CopiedBack as usize],
        written = counts[4 + Ended::Written as usize],
        locks_opened = counts[4 + Ended::LockOpened as usize],
        released = counts[4 + Ended::Released as usize],
        allocated = counts[4 + Ended::Allocated as usize],
        changed = counts[4 + Ended::Changed as usize],
        checked = counts[CHECKED],
        changed_while_final = counts[CHANGED],
        unread_kib = counts[UNREAD] >> 10,
        "final ranges of title memory in the last second"
    );
}

/// Whether the game's write-combined heap may have final ranges:
/// `RAVANA_FINALS`, on unless 0; with 0 the title-side hooks of its locks
/// and unlocks are not put in and its buffers are watched as before.
static FINAL_RANGES: ravana_core::switches::Flag =
    ravana_core::switches::Flag::new("RAVANA_FINALS", ravana_core::switches::Rule::OnUnlessZero);

/// Whether the write-combined heap may have final ranges.
pub fn wanted() -> bool {
    FINAL_RANGES.on()
}

/// Whether a buffer made with initial data is final from its making's
/// return, as the making wrote its bytes: `RAVANA_FINALS_INITIAL`, only
/// with 1, until a check or a run shows no title write outside a lock.
static INITIAL: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_FINALS_INITIAL",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Whether the tests make buffers with initial data final whatever the
/// switch says.
#[cfg(test)]
pub(crate) static INITIAL_TESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether a buffer made with initial data is final from its making's
/// return: `RAVANA_FINALS_INITIAL`, or a test that turned it on.
fn initial_final() -> bool {
    #[cfg(test)]
    if INITIAL_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    INITIAL.on()
}

/// A buffer of the game's as its object holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buffer {
    /// Its memory flags: the processor kind in bits 0 and 1, bit 2 set when
    /// its making allocated its memory, `0x980` under `0x1F80` a texture.
    pub flags: u16,
    /// Its memory.
    pub memory: usize,
    /// Its bytes: its count of elements times their stride.
    pub length: usize,
}

impl Buffer {
    /// Whether it is a texture, which a lock and an unlock dispatch on.
    const fn texture(&self) -> bool {
        self.flags & 0x1F80 == 0x980
    }

    /// Whether its making allocated its memory from the write-combined
    /// heap: bit 2 set and a processor kind of 0 or 1.
    const fn owned_here(&self) -> bool {
        self.flags & 4 != 0 && self.flags & 3 <= 1
    }
}

/// A lock of the game's as it stands at a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lock {
    /// The memory it hands out.
    pub pointer: usize,
    /// Its bytes.
    pub size: usize,
    /// Its mode: 1 read, 2 write, 3 read and write, 4 discard, 5 no
    /// overwrite.
    pub mode: u8,
    /// Its buffer; none for none.
    pub buffer: Option<Buffer>,
}

/// The write locks seen open, by pointer: the end of their range and how
/// many are open on it.
static OPEN: Mutex<BTreeMap<usize, (usize, u32)>> = Mutex::new(BTreeMap::new());

/// Whether `[at, at + length)` lies in write-combined memory.
fn write_combined(at: usize, length: usize) -> bool {
    ravana_watch::combined::contains(at, length.max(1))
}

/// A lock of the game's opened as `lock`: one that may write ends what is
/// final where it points, before the game has its pointer, and is noted
/// open, the ranges it ends first compared with their bytes at their first
/// take when final ranges are checked; a read lock changes nothing.
pub fn locked(lock: Lock) {
    if lock.pointer == 0 || lock.size == 0 || lock.mode == 1 {
        return;
    }
    let Some(stop) = lock.pointer.checked_add(lock.size) else {
        return;
    };
    if !write_combined(lock.pointer, lock.size) {
        return;
    }
    if checking() && touches(lock.pointer, stop) {
        for last in overlapping(&finals(), lock.pointer, stop) {
            let before = last.checksum.load(Ordering::Acquire);
            if before != 0 && digest_of(&last).is_some_and(|now| now != before) {
                changed(
                    &last,
                    "a final range of title memory changed before a write lock opened over it: the title wrote it outside its calls",
                );
            }
        }
    }
    end(lock.pointer, stop, Ended::LockOpened);
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = open.entry(lock.pointer).or_insert((stop, 0));
    entry.0 = entry.0.max(stop);
    entry.1 += 1;
}

/// The game is about to unlock `lock`, the end of a write window: the part
/// of its buffer it locked becomes final with a new generation when the
/// lock was seen open, this was its last opener, it was a write lock and
/// its buffer is no texture and holds memory it allocated from the
/// write-combined heap.
pub fn unlocking(lock: Lock) {
    if lock.pointer == 0 || lock.size == 0 {
        return;
    }
    let Some(buffer) = lock.buffer else {
        return;
    };
    if !write_combined(lock.pointer, lock.size) {
        return;
    }
    let last = {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        match open.get_mut(&lock.pointer) {
            None => None,
            Some(entry) => {
                entry.1 = entry.1.saturating_sub(1);
                let last = entry.1 == 0;
                if last {
                    open.remove(&lock.pointer);
                }
                Some(last)
            }
        }
    };
    let start = lock.pointer.max(buffer.memory);
    let stop = lock
        .pointer
        .saturating_add(lock.size)
        .min(buffer.memory.saturating_add(buffer.length));
    if last == Some(true)
        && lock.mode == 2
        && !buffer.texture()
        && buffer.owned_here()
        && start < stop
        && write_combined(start, stop - start)
    {
        make(Class::WriteCombined, (start, stop), buffer.memory);
    }
}

/// The game made `buffer`, allocating its memory: whatever was final where
/// it lies was another buffer's, and ends; given `initial` data, written
/// by the making, a buffer that is no texture and lies in write-combined
/// memory is final from now on with a new generation, its origin its
/// memory, until a write lock, its release or another making over it,
/// with `RAVANA_FINALS_INITIAL=1`. None is made for a buffer object,
/// whose events answer for it.
pub fn created(buffer: Buffer, initial: bool) {
    if buffer.memory == 0 || buffer.length == 0 || !buffer.owned_here() {
        return;
    }
    let range = (buffer.memory, buffer.memory.saturating_add(buffer.length));
    end(range.0, range.1, Ended::Allocated);
    if initial
        && initial_final()
        && !buffer.texture()
        && write_combined(buffer.memory, buffer.length)
    {
        make(Class::WriteCombined, range, buffer.memory);
    }
}

/// The game gives back the memory at `memory` of a buffer whose processor
/// kind is `kind`: what is final in it ends.
pub fn released(memory: usize, kind: u8) {
    if memory != 0 && kind <= 1 {
        end_origin(Class::WriteCombined, memory, Ended::Released);
    }
}

/// The game lets go of `buffer`, whose memory may be borrowed and so never
/// given back by its release: what is final in it ends.
pub fn buffer_released(buffer: Buffer) {
    if buffer.memory != 0 && buffer.length != 0 && !buffer.owned_here() {
        end(
            buffer.memory,
            buffer.memory.saturating_add(buffer.length),
            Ended::Released,
        );
    }
}

#[cfg(test)]
mod tests;
