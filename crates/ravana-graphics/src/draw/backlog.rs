//! The pick backlog, spec 05 2.12 and 3.17: the title slots whose texture
//! view a shader might pick by index, waiting for the texture pass to
//! bring their textures up to date. Entries lie dense, each with the frame
//! it is due, the frame and number of its write, the looks in a row that
//! found nothing and whether it was fingerprinted or partly uploaded; an
//! index finds a slot's entry, and side maps hold what was learnt of a
//! fingerprinted or partly uploaded slot and the write a slot was held
//! back at for want of room. Every write and every change of memory takes
//! the next write number, and a shadow shared with the PC heap, read
//! without the lock, holds each slot's (0: not queued). A verdict the pass
//! tells back for a write that is no longer the slot's changes nothing.
//! One scan takes the due slots with a census, unordered, and they are
//! served after the lock is let go: slots looked at before first, newest
//! write first, then fresh ones alternating newest and oldest, so the
//! textures of the shot on screen do not wait behind the low slots of a
//! long backlog. Writes and removals may be batched, 64 to a lock.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;

use crate::list::host::Spread;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};

/// Whether the shadow holds slots' write numbers: `RAVANA_QUEUE_MARKS`,
/// on unless 0; off, every question takes the lock.
static QUEUE_MARKS: Flag = Flag::new("RAVANA_QUEUE_MARKS", Rule::OnUnlessZero);

/// Whether a table's read of a queued slot marks it taken in the shadow,
/// with no lock, for the texture pass to take out at its next look:
/// `RAVANA_TABLED_MARKS`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests mark slots only as each test says")
)]
static TABLED_MARKS: Flag = Flag::new("RAVANA_TABLED_MARKS", Rule::OnUnlessZero);

/// Whether one slot marked taken in 16 is found again the locked way and
/// compared: `RAVANA_TABLED_MARKS_CHECK`, only with 1.
static TABLED_MARKS_CHECK: Flag = Flag::new("RAVANA_TABLED_MARKS_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`marks_on`] to say on their thread.
    pub(crate) static MARKS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// What the tests take [`marks_checked`] to say on their thread.
    pub(crate) static MARKS_CHECK_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether slots marked taken are checked against the backlog under its
/// lock: `RAVANA_TABLED_MARKS_CHECK=1`, or the tests' say.
pub fn marks_checked() -> bool {
    #[cfg(test)]
    if MARKS_CHECK_TESTED.get() {
        return true;
    }
    TABLED_MARKS_CHECK.on()
}

/// Whether table reads mark the slots they take out rather than take
/// them out under the backlog's lock: `RAVANA_TABLED_MARKS`, on unless 0;
/// in tests only as the test on the thread says.
pub fn marks_on() -> bool {
    #[cfg(test)]
    {
        MARKS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        TABLED_MARKS.on()
    }
}

/// The flag of an entry fingerprinted.
const FINGERPRINTED: u8 = 1;

/// The flag of an entry partly uploaded.
const PARTLY: u8 = 2;

/// The most operations a batch holds before it is applied.
const BATCH: usize = 64;

/// The most a slot that was not there waits for its next look is 2 to
/// this power frames.
const MOST_BACKOFF: u8 = 16;

/// A slot waiting in the backlog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    /// The frame it is due.
    due: u64,
    /// The frame it was written.
    written: u64,
    /// Its write number.
    write: u64,
    /// The title slot.
    slot: u32,
    /// The looks in a row that found nothing.
    looks: u8,
    /// [`FINGERPRINTED`] and [`PARTLY`].
    flags: u8,
}

/// What a look learnt of the memory of a slot's texture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Print {
    /// The memory looked at.
    pub memory: u64,
    /// Its bytes.
    pub bytes: u64,
    /// Its fingerprint; 0 keeps none.
    pub digest: u64,
    /// The looks that found it unchanged.
    pub looks: u32,
    /// The frame it was uploaded.
    pub uploaded: u64,
}

/// What the texture pass tells of a slot it was handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Uploaded whole: out of the backlog.
    Finished,
    /// Uploaded with `mapped` bytes of its memory there: due again at
    /// `due` for the rest.
    Partly {
        /// The frame it is due again.
        due: u64,
        /// The bytes that were mapped.
        mapped: u64,
    },
    /// Uploaded and fingerprinted: due again at `due` to be looked at.
    Fingerprinted {
        /// The frame it is due again.
        due: u64,
        /// What was learnt.
        print: Print,
    },
    /// Its memory was not there at `frame`: due again after twice as many
    /// frames as the last time, at most `most`.
    NotYet {
        /// The frame it was looked at.
        frame: u64,
        /// The most frames it waits.
        most: u64,
    },
    /// No room on the card: not due before `due`, and due again at once
    /// when there is room.
    NoRoom {
        /// The frame it is due at the earliest.
        due: u64,
    },
}

/// What one scan counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Census {
    /// The slots queued.
    pub entries: usize,
    /// Those due.
    pub due: usize,
    /// Those looked at whose memory was not there, neither partly
    /// uploaded nor fingerprinted.
    pub waiting: usize,
    /// Those partly uploaded.
    pub partly: usize,
    /// The most frames a due slot that is not fingerprinted waited since
    /// its write.
    pub oldest: u64,
    /// Those fingerprinted.
    pub fingerprinted: usize,
}

/// A due slot handed to the texture pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    /// The title slot.
    pub slot: u32,
    /// The write it is due for, which its verdict names.
    pub write: u64,
    /// What was known of its fingerprint.
    pub print: Option<Print>,
}

/// The due slots of one scan, unordered, with its census.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// What it counted.
    pub census: Census,
    /// Slots looked at before or partly uploaded.
    pub looked: Vec<Due>,
    /// Slots never looked at.
    pub fresh: Vec<Due>,
}

/// The frames slots of one kind waited until they were served.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Waited {
    /// How many were served.
    pub count: u64,
    /// The frames they waited, summed.
    pub sum: u64,
    /// The most one waited.
    pub most: u64,
}

impl Waited {
    /// Counts one that waited `frames`.
    const fn add(&mut self, frames: u64) {
        self.count += 1;
        self.sum += frames;
        if frames > self.most {
            self.most = frames;
        }
    }
}

/// What the PC heap reads of the backlog without its lock: each slot's
/// write number, 0 when not queued, the write counter and whether any
/// slot is held for room, stored under the backlog's lock, a reader seeing
/// one from just before or just after any change; and with
/// [`marks_on`], the write each slot was marked taken at, stored with no
/// lock.
#[derive(Debug)]
pub struct Shadow {
    /// Each slot's write number.
    writes: Box<[AtomicU64]>,
    /// The write each slot was marked taken at, 0 for none, made at the
    /// first mark.
    taken: OnceLock<Box<[AtomicU64]>>,
    /// The write counter.
    counter: AtomicU64,
    /// Whether any slot is held for room.
    any_held: AtomicBool,
}

impl Shadow {
    /// The shadow of a heap of `slots` slots, none with
    /// `RAVANA_QUEUE_MARKS=0`.
    pub fn new(slots: u32) -> Self {
        let size = if QUEUE_MARKS.on() { slots } else { 0 };
        Self {
            writes: (0..size).map(|_| AtomicU64::new(0)).collect(),
            taken: OnceLock::new(),
            counter: AtomicU64::new(0),
            any_held: AtomicBool::new(false),
        }
    }

    /// The write number of `slot`, 0 when it is not queued; none past the
    /// shadow, when only the backlog knows.
    pub fn write(&self, slot: u32) -> Option<u64> {
        self.writes
            .get(usize::try_from(slot).ok()?)
            .map(|write| write.load(Ordering::Acquire))
    }

    /// The write number of `slot` as the backlog counts it: 0 when it is
    /// not queued or was marked taken at the write it is queued at; none
    /// past the shadow.
    pub fn untaken(&self, slot: u32) -> Option<u64> {
        let write = self.write(slot)?;
        Some(if self.is_taken(slot, write) { 0 } else { write })
    }

    /// Marks `slot`, queued at `write`, taken: it counts as not queued
    /// from now on, and the texture pass takes it out at its next look;
    /// whether the shadow holds the slot, else the caller takes it out.
    pub fn mark_taken(&self, slot: u32, write: u64) -> bool {
        let Some(at) = usize::try_from(slot)
            .ok()
            .filter(|&at| at < self.writes.len())
        else {
            return false;
        };
        let taken = self
            .taken
            .get_or_init(|| (0..self.writes.len()).map(|_| AtomicU64::new(0)).collect());
        taken.get(at).is_some_and(|place| {
            place.store(write, Ordering::Release);
            true
        })
    }

    /// Whether `slot` was marked taken at `write`.
    fn is_taken(&self, slot: u32, write: u64) -> bool {
        write != 0
            && self
                .taken
                .get()
                .zip(usize::try_from(slot).ok())
                .and_then(|(taken, at)| taken.get(at))
                .is_some_and(|taken| taken.load(Ordering::Acquire) == write)
    }

    /// The write counter.
    pub fn counter(&self) -> u64 {
        self.counter.load(Ordering::Acquire)
    }

    /// Whether any slot is held for room.
    pub fn any_held(&self) -> bool {
        self.any_held.load(Ordering::Acquire)
    }

    /// Stores `write` as `slot`'s.
    fn set(&self, slot: u32, write: u64) {
        if let Some(place) = usize::try_from(slot)
            .ok()
            .and_then(|slot| self.writes.get(slot))
        {
            place.store(write, Ordering::Release);
        }
    }
}

/// A map by a view heap's slot, hashed through [`Spread`].
type BySlot<V> = HashMap<u32, V, BuildHasherDefault<Spread>>;

/// The pick backlog of one view heap.
#[derive(Debug)]
pub struct Backlog {
    /// The slots queued, dense.
    entries: Vec<Entry>,
    /// Where each slot's entry is.
    index: BySlot<usize>,
    /// What was learnt of fingerprinted slots.
    prints: BySlot<Print>,
    /// The bytes mapped at the last upload of partly uploaded slots, at
    /// least 1.
    partly: BySlot<u64>,
    /// The write each slot held for room was held at.
    held: BySlot<u64>,
    /// The last write number given.
    counter: u64,
    /// What the PC heap reads without the lock.
    shadow: Arc<Shadow>,
    /// The due slots of the last scan, looked at and fresh, to size the
    /// next.
    hints: [usize; 2],
    /// The frames slots waited until served, at their first look and
    /// after looks.
    waited: [Waited; 2],
}

impl Backlog {
    /// An empty backlog storing into `shadow`.
    pub fn new(shadow: Arc<Shadow>) -> Self {
        Self {
            entries: Vec::new(),
            index: BySlot::default(),
            prints: BySlot::default(),
            partly: BySlot::default(),
            held: BySlot::default(),
            counter: 0,
            shadow,
            hints: [0; 2],
            waited: [Waited::default(); 2],
        }
    }

    /// What the PC heap reads without the lock.
    pub fn shadow(&self) -> &Arc<Shadow> {
        &self.shadow
    }

    /// The slots queued.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no slot is queued.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `slot` is queued, and not marked taken at its write.
    pub fn queued(&self, slot: u32) -> bool {
        self.entry(slot)
            .is_some_and(|entry| !self.shadow.is_taken(slot, entry.write))
    }

    /// The write number `slot` is queued at.
    pub fn write_of(&self, slot: u32) -> Option<u64> {
        self.entry(slot).map(|entry| entry.write)
    }

    /// Whether the shadow, read with the backlog held, says of `slot` what
    /// the backlog holds: the write it is queued at, unless marked taken
    /// at it, else 0; true for a slot past the shadow.
    pub fn agrees(&self, slot: u32) -> bool {
        let held = if self.queued(slot) {
            self.write_of(slot).unwrap_or(0)
        } else {
            0
        };
        self.shadow.untaken(slot).is_none_or(|write| write == held)
    }

    /// The last write number given: what changed since a moment is told
    /// by its growing.
    pub fn news(&self) -> u64 {
        self.counter
    }

    /// What was learnt of `slot`'s fingerprint.
    pub fn print(&self, slot: u32) -> Option<Print> {
        self.prints.get(&slot).copied()
    }

    /// The bytes mapped at `slot`'s last partial upload.
    pub fn mapped(&self, slot: u32) -> Option<u64> {
        self.partly.get(&slot).copied()
    }

    /// The frames slots waited until served: at their first look, and
    /// after looks.
    pub fn waited(&self) -> [Waited; 2] {
        self.waited
    }

    /// The frames slots waited until served since the last taking, at
    /// their first look and after looks, counted afresh from here.
    pub fn take_waited(&mut self) -> [Waited; 2] {
        std::mem::take(&mut self.waited)
    }

    /// The entry of `slot`.
    fn entry(&self, slot: u32) -> Option<&Entry> {
        self.index.get(&slot).map(|&at| &self.entries[at])
    }

    /// The entry of `slot` while it is still at write `write`.
    fn at_write(&mut self, slot: u32, write: u64) -> Option<&mut Entry> {
        let &at = self.index.get(&slot)?;
        let entry = &mut self.entries[at];
        (entry.write == write).then_some(entry)
    }

    /// The next write number, told to the shadow.
    fn next_write(&mut self) -> u64 {
        self.counter += 1;
        self.shadow.counter.store(self.counter, Ordering::Release);
        self.counter
    }

    /// Forgets what was learnt of `slot`.
    fn forget(&mut self, slot: u32) {
        if !self.prints.is_empty() {
            self.prints.remove(&slot);
        }
        if !self.partly.is_empty() {
            self.partly.remove(&slot);
        }
        if !self.held.is_empty() {
            self.held.remove(&slot);
        }
    }

    /// Puts `entry` in its slot's place, or last when the slot is not
    /// queued, knowing nothing of it yet.
    fn place(&mut self, entry: Entry) {
        self.forget(entry.slot);
        if let Some(&at) = self.index.get(&entry.slot) {
            self.entries[at] = entry;
        } else {
            self.index.insert(entry.slot, self.entries.len());
            self.entries.push(entry);
        }
        self.shadow.set(entry.slot, entry.write);
    }

    /// The title wrote a texture view into `slot` in `frame`, due at
    /// `due` (0: at once), or a draw or a pass made it (`seen`): queued at
    /// a new write number, knowing nothing of it, in its place when it is
    /// queued; a slot `seen` while queued keeps what it is.
    pub fn write(&mut self, slot: u32, frame: u64, due: u64, seen: bool) {
        if seen && self.queued(slot) {
            return;
        }
        let write = self.next_write();
        self.place(Entry {
            due,
            written: frame,
            write,
            slot,
            looks: 0,
            flags: 0,
        });
    }

    /// The memory under `slot`'s texture changed in `frame`: queued at a
    /// new write number, knowing nothing of it, due at `due` or earlier
    /// when it was due earlier, in its place when it is queued.
    pub fn memory_changed(&mut self, slot: u32, frame: u64, due: u64) {
        let earlier = self.entry(slot).map_or(due, |entry| entry.due.min(due));
        let write = self.next_write();
        self.place(Entry {
            due: earlier,
            written: frame,
            write,
            slot,
            looks: 0,
            flags: 0,
        });
    }

    /// Takes `slot` out, its place given to the last entry: whether it was
    /// queued.
    pub fn remove(&mut self, slot: u32) -> bool {
        let Some(at) = self.index.remove(&slot) else {
            return false;
        };
        self.entries.swap_remove(at);
        if let Some(moved) = self.entries.get(at) {
            self.index.insert(moved.slot, at);
        }
        self.forget(slot);
        self.shadow.set(slot, 0);
        true
    }

    /// Takes `slot` out while it is still at write `write`: whether it
    /// was.
    pub fn remove_if(&mut self, slot: u32, write: u64) -> bool {
        self.entry(slot).is_some_and(|entry| entry.write == write) && self.remove(slot)
    }

    /// Takes in what the pass tells of `slot`, handed out at write
    /// `write`; nothing when the slot was written again since.
    pub fn tell(&mut self, slot: u32, write: u64, verdict: Verdict) {
        match verdict {
            Verdict::Finished => {
                self.remove_if(slot, write);
            }
            Verdict::Partly { due, mapped } => {
                let Some(entry) = self.at_write(slot, write) else {
                    return;
                };
                entry.due = due;
                entry.looks = 0;
                entry.flags |= PARTLY;
                self.partly.insert(slot, mapped.max(1));
            }
            Verdict::Fingerprinted { due, print } => {
                let Some(entry) = self.at_write(slot, write) else {
                    return;
                };
                entry.due = due;
                entry.looks = 1;
                entry.flags &= !PARTLY;
                if print.digest == 0 {
                    entry.flags &= !FINGERPRINTED;
                } else {
                    entry.flags |= FINGERPRINTED;
                }
                self.partly.remove(&slot);
                if print.digest == 0 {
                    self.prints.remove(&slot);
                } else {
                    self.prints.insert(slot, print);
                }
            }
            Verdict::NotYet { frame, most } => {
                let Some(entry) = self.at_write(slot, write) else {
                    return;
                };
                let backoff = 1_u64 << entry.looks.min(MOST_BACKOFF);
                entry.due = frame + backoff.min(most.max(1));
                entry.looks = entry.looks.saturating_add(1);
            }
            Verdict::NoRoom { due } => {
                let Some(entry) = self.at_write(slot, write) else {
                    return;
                };
                entry.due = entry.due.max(due);
                self.held.insert(slot, write);
                self.shadow.any_held.store(true, Ordering::Release);
            }
        }
    }

    /// Takes in what the pass tells of several slots, as one by one.
    pub fn tell_all(&mut self, told: &[(u32, u64, Verdict)]) {
        for &(slot, write, verdict) in told {
            self.tell(slot, write, verdict);
        }
    }

    /// Takes in what the pass tells of several slots, `told`, as
    /// [`Backlog::tell_all`] does, those it made, `made` by slot and write,
    /// counted as served in `frame` first.
    pub fn tell_served(&mut self, told: &[(u32, u64, Verdict)], made: &[(u32, u64)], frame: u64) {
        for &(slot, write) in made {
            self.served(slot, write, frame);
        }
        self.tell_all(told);
    }

    /// There is room on the card again in `frame`: every slot held for
    /// room still at the write it was held at is due now. How many.
    pub fn room(&mut self, frame: u64) -> usize {
        let held = std::mem::take(&mut self.held);
        self.shadow.any_held.store(false, Ordering::Release);
        let mut freed = 0;
        for (slot, write) in held {
            if let Some(entry) = self.at_write(slot, write) {
                entry.due = entry.due.min(frame);
                freed += 1;
            }
        }
        freed
    }

    /// Counts the frames `slot`, handed out at write `write`, waited until
    /// served in `frame`: from when it was due or written at its first
    /// look, from its write after looks; slots partly uploaded or
    /// fingerprinted are not counted.
    pub fn served(&mut self, slot: u32, write: u64, frame: u64) {
        let Some(&entry) = self.entry(slot) else {
            return;
        };
        if entry.write != write || entry.flags != 0 {
            return;
        }
        if entry.looks == 0 {
            self.waited[0].add(frame.saturating_sub(entry.due.max(entry.written)));
        } else {
            self.waited[1].add(frame.saturating_sub(entry.written));
        }
    }

    /// The census of the backlog in `frame`.
    pub fn census(&self, frame: u64) -> Census {
        let mut census = Census::default();
        for entry in self
            .entries
            .iter()
            .filter(|entry| !self.shadow.is_taken(entry.slot, entry.write))
        {
            census.entries += 1;
            count(&mut census, entry, frame);
        }
        census
    }

    /// Takes out the slots marked taken at the writes they are queued at.
    fn take_out_marked(&mut self) {
        if self.shadow.taken.get().is_none() {
            return;
        }
        let mut at = 0;
        while let Some(&entry) = self.entries.get(at) {
            if self.shadow.is_taken(entry.slot, entry.write) {
                self.remove(entry.slot);
            } else {
                at += 1;
            }
        }
    }

    /// The slots due in `frame`, looked at before and fresh, unordered,
    /// with the census, in one pass over the entries.
    pub fn scan(&mut self, frame: u64) -> Scan {
        self.take_out_marked();
        let room = |hint: usize| hint + (hint / 8).max(16);
        let mut scan = Scan {
            census: Census {
                entries: self.entries.len(),
                ..Census::default()
            },
            looked: Vec::with_capacity(room(self.hints[0])),
            fresh: Vec::with_capacity(room(self.hints[1])),
        };
        for entry in &self.entries {
            count(&mut scan.census, entry, frame);
            if entry.due > frame {
                continue;
            }
            if entry.looks > 0 || entry.flags & PARTLY != 0 {
                scan.looked.push(Due {
                    slot: entry.slot,
                    write: entry.write,
                    print: self.prints.get(&entry.slot).copied(),
                });
            } else {
                scan.fresh.push(Due {
                    slot: entry.slot,
                    write: entry.write,
                    print: None,
                });
            }
        }
        self.hints = [scan.looked.len(), scan.fresh.len()];
        scan
    }
}

/// Counts `entry` into `census` in `frame`.
fn count(census: &mut Census, entry: &Entry, frame: u64) {
    let fingerprinted = entry.flags & FINGERPRINTED != 0;
    let partly = entry.flags & PARTLY != 0;
    census.fingerprinted += usize::from(fingerprinted);
    census.partly += usize::from(partly);
    census.waiting += usize::from(entry.looks > 0 && !partly && !fingerprinted);
    if entry.due <= frame {
        census.due += 1;
        if !fingerprinted {
            census.oldest = census.oldest.max(frame.saturating_sub(entry.written));
        }
    }
}

/// The order the slots of `scan` are served in, at most `most`: those
/// looked at before first, newest write first, the newest kept when there
/// are more; then fresh ones alternating newest and oldest write, half
/// the room each, the newest taking the odd one.
pub fn serve(scan: Scan, most: usize) -> Vec<Due> {
    let Scan {
        mut looked,
        mut fresh,
        ..
    } = scan;
    looked.sort_unstable_by_key(|due| std::cmp::Reverse(due.write));
    looked.truncate(most);
    let room = (most - looked.len()).min(fresh.len());
    fresh.sort_unstable_by_key(|due| due.write);
    let newest = fresh.len() - room.div_ceil(2);
    let mut served = looked;
    served.reserve(room);
    let mut low = fresh[..room / 2].iter();
    let mut high = fresh[newest..].iter().rev();
    while served.len() < most {
        let Some(&next) = high.next() else {
            break;
        };
        served.push(next);
        if let Some(&next) = low.next() {
            served.push(next);
        }
    }
    served
}

/// A change a batch holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// [`Backlog::write`].
    Write {
        /// The slot.
        slot: u32,
        /// The frame.
        frame: u64,
        /// The frame due.
        due: u64,
        /// Whether a draw or pass made it.
        seen: bool,
    },
    /// [`Backlog::remove_if`].
    RemoveIf {
        /// The slot.
        slot: u32,
        /// The write it must still be at.
        write: u64,
    },
    /// [`Backlog::remove`].
    Remove {
        /// The slot.
        slot: u32,
    },
}

impl Change {
    /// The slot it changes.
    const fn slot(&self) -> u32 {
        match *self {
            Self::Write { slot, .. } | Self::RemoveIf { slot, .. } | Self::Remove { slot } => slot,
        }
    }
}

/// Writes and removals held back to be applied 64 to a lock: one change
/// a slot, a second for the same slot applying those held first unless it
/// is the same as the last held for it; applied when dropped.
#[derive(Debug)]
pub struct Batch<'a> {
    /// The backlog they go to.
    backlog: &'a Mutex<Backlog>,
    /// The changes held, in order.
    changes: Vec<Change>,
    /// A bit for each slot mod 64 a change is held for.
    bloom: u64,
}

impl<'a> Batch<'a> {
    /// An empty batch for `backlog`.
    pub fn new(backlog: &'a Mutex<Backlog>) -> Self {
        Self {
            backlog,
            changes: Vec::with_capacity(BATCH),
            bloom: 0,
        }
    }

    /// The backlog the changes go to.
    pub fn backlog(&self) -> &'a Mutex<Backlog> {
        self.backlog
    }

    /// Whether a change is held for `slot`.
    pub fn holds(&self, slot: u32) -> bool {
        self.bloom & (1 << (slot & 63)) != 0
            && self.changes.iter().any(|change| change.slot() == slot)
    }

    /// Holds `change`, applying those held first when another is held for
    /// its slot, nothing more when the last held for its slot is the same,
    /// and all when the batch is full.
    fn hold(&mut self, change: Change) {
        if self.holds(change.slot()) {
            let last = self
                .changes
                .iter()
                .rev()
                .find(|held| held.slot() == change.slot());
            if last == Some(&change) {
                return;
            }
            self.flush();
        }
        self.bloom |= 1 << (change.slot() & 63);
        self.changes.push(change);
        if self.changes.len() >= BATCH {
            self.flush();
        }
    }

    /// [`Backlog::write`], held.
    pub fn write(&mut self, slot: u32, frame: u64, due: u64, seen: bool) {
        self.hold(Change::Write {
            slot,
            frame,
            due,
            seen,
        });
    }

    /// [`Backlog::remove_if`], held.
    pub fn remove_if(&mut self, slot: u32, write: u64) {
        self.hold(Change::RemoveIf { slot, write });
    }

    /// [`Backlog::remove`], held.
    pub fn remove(&mut self, slot: u32) {
        self.hold(Change::Remove { slot });
    }

    /// Applies the changes held, in order, under one lock.
    pub fn flush(&mut self) {
        if self.changes.is_empty() {
            return;
        }
        let mut backlog = self.backlog.lock().unwrap_or_else(PoisonError::into_inner);
        for change in self.changes.drain(..) {
            match change {
                Change::Write {
                    slot,
                    frame,
                    due,
                    seen,
                } => backlog.write(slot, frame, due, seen),
                Change::RemoveIf { slot, write } => {
                    backlog.remove_if(slot, write);
                }
                Change::Remove { slot } => {
                    backlog.remove(slot);
                }
            }
        }
        drop(backlog);
        self.bloom = 0;
    }
}

impl Drop for Batch<'_> {
    /// Applies what is held.
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests;
