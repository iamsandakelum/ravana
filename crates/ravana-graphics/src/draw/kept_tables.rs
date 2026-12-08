//! Tables made afresh kept ready across lists, `RAVANA_KEPT_TABLES=1`: a
//! table a list makes whose views all stand on their own, none left null,
//! none showing a stand-in or levels in waiting, and no constant view over
//! bytes filled into the list's scratch, is kept in a heap of the
//! processor's beside each entry's stride word, what its view holds and the
//! memory table's answers it rests on, by its records' hash and count. A
//! list making a table of the same records later copies its views into its
//! own slots in one copy and writes each entry's stride and hold, where it
//! made each view. A kept table stands while what its views show stands,
//! as a view kept per record does: a texture's copy taken out of its
//! texture's slot, a registry texture that left, or answers moved under a
//! copy of title memory or a constant view let it go at its next use. The
//! heap is a ring: a run handed out takes the tables lying there out of
//! the map first, under their shard's lock, so no list is copying from it
//! while it is written, and while its table is made, until it is kept or
//! given up, no other run is handed out over its slots, however far the
//! ring goes round meanwhile. A table one of whose textures shows a
//! stand-in now is made rather than copied, and kept still. With
//! `RAVANA_KEPT_TABLES_CHECK=1` one kept table copied in 16 is made again
//! into a run of its own beside the list's slots and compared, every
//! view's bytes and every entry's stride and hold, a difference counted
//! and said and the table let go; the slots show the views made. A line a
//! second tells the tables copied in, kept and let go a frame, and those
//! checked and found to differ.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use crate::descriptor::pc::{Held, PcHeap};
use crate::host::Host;
use crate::list::host::Spread;

/// Whether lists take the tables made afresh other lists kept:
/// `RAVANA_KEPT_TABLES`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep tables only as each test says")
)]
static KEPT_TABLES: Flag = Flag::new("RAVANA_KEPT_TABLES", Rule::OnUnlessZero);

/// Whether one kept table copied in 16 is made again and compared:
/// `RAVANA_KEPT_TABLES_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests check kept tables only as each test says")
)]
static KEPT_TABLES_CHECK: Flag = Flag::new("RAVANA_KEPT_TABLES_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// What the tests take [`checks`] to say on their thread.
    pub(crate) static CHECK_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// This thread's kept tables copied in since its last check.
    static COPIED_HERE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether kept tables copied in are checked: `RAVANA_KEPT_TABLES_CHECK=1`;
/// in tests only as the test on the thread says.
fn checks() -> bool {
    #[cfg(test)]
    {
        CHECK_TESTED.get()
    }
    #[cfg(not(test))]
    {
        KEPT_TABLES_CHECK.on()
    }
}

/// One kept table copied in this many is checked.
const CHECKED_ONE_IN: u32 = 16;

/// Whether the kept table this thread just copied in is to be checked:
/// with checks on, the first of every `CHECKED_ONE_IN` (16) it copies.
pub fn check_due() -> bool {
    checks()
        && COPIED_HERE.with(|copied| {
            let turn = copied.get();
            copied.set(turn.wrapping_add(1));
            turn % CHECKED_ONE_IN == 0
        })
}

/// Tables copied in, kept, let go, checked and found to differ, by
/// [`COPIED`], [`KEPT`], [`GONE`], [`CHECKED`] and [`DIFFERED`].
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The place in [`COUNTS`] of tables copied in.
const COPIED: usize = 0;

/// The place in [`COUNTS`] of tables kept.
const KEPT: usize = 1;

/// The place in [`COUNTS`] of tables let go.
const GONE: usize = 2;

/// The place in [`COUNTS`] of tables checked.
const CHECKED: usize = 3;

/// The place in [`COUNTS`] of tables a check found to differ.
const DIFFERED: usize = 4;

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<5> = const { std::cell::Cell::new(([0; 5], 0)) };
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Differences said so far.
static SAID: AtomicU64 = AtomicU64::new(0);

/// The most differences said.
const MOST_SAID: u64 = 16;

/// Counts one at `which` of [`COUNTS`], the line given to the meter the
/// first time.
fn count(which: usize) {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    crate::output::tally::add(&HELD, &COUNTS, which);
}

/// The line each meter second: tables copied in, kept and let go a frame,
/// and tables checked and found to differ.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [copied, kept, gone, checked, differed] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if copied + kept + gone + checked == 0 {
        return;
    }
    tracing::info!(target: "d3d12", copied = format_args!("{:.1}", copied as f64 / frames), kept = format_args!("{:.1}", kept as f64 / frames), gone = format_args!("{:.1}", gone as f64 / frames), checked, differed, "tables made afresh kept across lists, copied in, kept and let go a frame (RAVANA_KEPT_TABLES)");
}

/// Whether lists take the tables made afresh other lists kept:
/// `RAVANA_KEPT_TABLES=1`; in tests only as the test on the thread says.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        KEPT_TABLES.on()
    }
}

/// The slots of the heap of kept tables.
const SLOTS: u32 = 1 << 16;

/// The shards of the map of kept tables.
const SHARDS: usize = 64;

/// What tells a kept table: its records' hash and how many there are.
pub type Key = (u64, u32);

/// An entry of a kept table beside its view: its stride word, what its
/// view holds, and the memory table's answers it rests on, 0 for none.
#[derive(Debug, Clone)]
pub struct Rest {
    /// The stride word.
    pub stride: u32,
    /// What the view holds.
    pub held: Option<Held>,
    /// The memory table's answers its view rests on, 0 for none.
    pub answers: u64,
}

/// A kept table: its number, its first slot in the heap and its entries'
/// rests, one for each of its views.
#[derive(Debug)]
struct Table {
    /// Tells it apart from another table of the same records.
    number: u64,
    /// Its first slot in the heap.
    first: u32,
    /// Its entries' rests.
    rests: Box<[Rest]>,
}

/// The ring's next slot, each slot's table by key and number, the numbers
/// given out and the runs whose tables are being made.
#[derive(Debug)]
struct Ring {
    /// The next slot handed out.
    next: u32,
    /// The table each slot lies in, by its key and number, 0 for none.
    owners: Box<[(Key, u64)]>,
    /// The last number given out.
    numbers: u64,
    /// The runs handed out whose tables are being made: first slot, slots
    /// and number.
    making: Vec<(u32, u32, u64)>,
}

impl Ring {
    /// The first slot of `count` free of the runs being made, from the
    /// next on and round again past each such run met; none when they
    /// leave no room.
    fn free_run(&mut self, count: u32) -> Option<u32> {
        for _ in 0..=self.making.len() + 1 {
            if self.next + count > SLOTS {
                self.next = 0;
            }
            let (first, end) = (self.next, self.next + count);
            match self
                .making
                .iter()
                .find(|&&(at, slots, _)| at < end && first < at + slots)
            {
                Some(&(at, slots, _)) => self.next = at + slots,
                None => return Some(first),
            }
        }
        None
    }
}

/// Kept tables by key, hashed through [`Spread`].
type Tables = HashMap<Key, Table, BuildHasherDefault<Spread>>;

/// The heap of kept tables, its ring and its tables.
#[derive(Debug)]
struct Kept {
    /// The heap, the processor's alone, held while its slots are used.
    _heap: ID3D12DescriptorHeap,
    /// Its first slot's processor address.
    start: usize,
    /// The bytes from one slot to the next.
    increment: u32,
    /// The ring.
    ring: Mutex<Ring>,
    /// The tables by key, in shards by key.
    shards: Box<[Mutex<Tables>]>,
}

impl Kept {
    /// The processor handle of `slot`.
    fn cpu(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.start + usize::try_from(slot * self.increment).unwrap_or(0),
        }
    }

    /// The shard of `key`.
    fn shard(&self, key: Key) -> &Mutex<Tables> {
        let at = usize::try_from(key.0 >> 58).unwrap_or(0) % SHARDS;
        &self.shards[at]
    }
}

/// The heap of kept tables on `host`, made at the first ask; none when
/// the device refuses it.
fn kept(host: &Host) -> Option<&'static Kept> {
    static KEPT: OnceLock<Option<Kept>> = OnceLock::new();
    KEPT.get_or_init(|| {
        let device = host.device();
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: SLOTS,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const description) }.ok()?;
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let increment = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        let none = ((0, 0), 0);
        Some(Kept {
            _heap: heap,
            start,
            increment,
            ring: Mutex::new(Ring {
                next: 0,
                owners: vec![none; usize::try_from(SLOTS).unwrap_or(0)].into_boxed_slice(),
                numbers: 0,
                making: Vec::new(),
            }),
            shards: (0..SHARDS)
                .map(|_| Mutex::new(HashMap::default()))
                .collect(),
        })
    })
    .as_ref()
}

/// Whether the entry `rest` of a kept table stands no longer: a texture's
/// copy taken out of its texture's slot, a registry texture that left, or
/// answers moved from `answers` under a view resting on them.
fn gone(rest: &Rest, answers: u64) -> bool {
    let held_gone = match &rest.held {
        Some(Held::Texture(copy)) => copy.is_taken_out(),
        Some(Held::Registry(hosted)) => hosted.has_left(),
        Some(Held::Memory(_)) | None => false,
    };
    held_gone || (rest.answers != 0 && rest.answers != answers)
}

/// Whether the entry `rest` of a kept table holds a texture whose view
/// shows a stand-in now, which the table's maker shows and never keeps.
fn stands_in(rest: &Rest) -> bool {
    matches!(&rest.held, Some(Held::Texture(copy)) if crate::descriptor::standin::stands_in(copy))
}

/// Whether `one` and `other` hold the same: the same texture's copy, copy
/// of title memory or host texture, or nothing.
pub(crate) fn same_held(one: Option<&Held>, other: Option<&Held>) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(Held::Texture(a)), Some(Held::Texture(b))) => Arc::ptr_eq(a, b),
        (Some(Held::Memory(a)), Some(Held::Memory(b))) => Arc::ptr_eq(a, b),
        (Some(Held::Registry(a)), Some(Held::Registry(b))) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// What `held` holds, for the check's line.
pub(crate) fn told(held: Option<&Held>) -> &'static str {
    match held {
        None => "nothing",
        Some(Held::Texture(_)) => "a texture's copy",
        Some(Held::Memory(_)) => "a copy of title memory",
        Some(Held::Registry(_)) => "a host texture",
    }
}

/// Copies the kept table of `key` on `host` into slots `first` on of
/// `pc`, under its shard's lock, and hands each entry's rest to `each`
/// with its number: whether one stood; one gone is let go.
pub fn copy_into(
    host: &Host,
    key: Key,
    (pc, first): (&PcHeap, u32),
    mut each: impl FnMut(u32, &Rest),
) -> bool {
    let Some(kept) = kept(host) else {
        return false;
    };
    let answers = crate::memory::table::answers();
    let mut shard = kept
        .shard(key)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(table) = shard.get(&key) else {
        return false;
    };
    if table.rests.iter().any(|rest| gone(rest, answers)) {
        shard.remove(&key);
        drop(shard);
        count(GONE);
        return false;
    }
    if table.rests.iter().any(stands_in) {
        return false;
    }
    let device = host.device();
    unsafe {
        device.CopyDescriptorsSimple(
            key.1,
            pc.cpu(first),
            kept.cpu(table.first),
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        );
    }
    for (number, rest) in (0..).zip(table.rests.iter()) {
        each(number, rest);
    }
    drop(shard);
    count(COPIED);
    true
}

/// The `increment` bytes of the view in `slot` of the heap of kept
/// tables, on the processor.
fn view_bytes(kept: &Kept, slot: u32) -> &[u8] {
    let bytes = usize::try_from(kept.increment).unwrap_or(0);
    unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(kept.cpu(slot).ptr),
            bytes,
        )
    }
}

/// Compares on `host` the kept table of `run`'s records with the views
/// just made into `run`, `made` holding each entry's rest where it could
/// be kept: every view's bytes, and every entry's stride and hold; a
/// difference counted and said, and the table let go. Whether it
/// differed; not when no table of its records stands now.
pub fn compare(host: &Host, run: Run, made: &[Option<Rest>]) -> bool {
    let Some(kept) = kept(host) else {
        return false;
    };
    count(CHECKED);
    let mut shard = kept
        .shard(run.key)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(table) = shard.get(&run.key) else {
        return false;
    };
    let differs = (0..run.key.1)
        .zip(made)
        .zip(table.rests.iter())
        .find(|&((at, made), rest)| {
            made.as_ref().is_none_or(|made| {
                made.stride != rest.stride || !same_held(made.held.as_ref(), rest.held.as_ref())
            }) || view_bytes(kept, table.first + at) != view_bytes(kept, run.first + at)
        })
        .map(|((at, made), rest)| (at, made.clone(), rest.clone()));
    let Some((at, made, rest)) = differs else {
        return false;
    };
    shard.remove(&run.key);
    drop(shard);
    count(DIFFERED);
    if SAID.fetch_add(1, Ordering::Relaxed) < MOST_SAID {
        tracing::warn!(target: "d3d12", records = format_args!("{:#x}", run.key.0), entries = run.key.1, entry = at, kept_stride = rest.stride, kept = told(rest.held.as_ref()), made_stride = made.as_ref().map(|made| made.stride), made = made.as_ref().map_or("no view it can keep", |made| told(made.held.as_ref())), "a kept table differs from the one its records make now: let go");
    }
    true
}

/// A run of the heap handed out for the table of `key` while it is made.
#[derive(Debug, Clone, Copy)]
pub struct Run {
    /// The table's key.
    key: Key,
    /// The table's number.
    number: u64,
    /// The run's first slot.
    first: u32,
}

impl Run {
    /// The processor handle of the run's slot `at`, on `host`.
    pub fn at(&self, host: &Host, at: u32) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
        kept(host).map(|kept| kept.cpu(self.first + at))
    }
}

/// Hands out on `host` a run for the table of `key`, clear of the runs
/// whose tables are being made, the tables lying there taken out of the
/// map first; none for a table longer than the heap, no room clear of the
/// runs being made, or no heap. The run is [`publish`]ed or given up with
/// [`abandon`].
pub fn reserve(host: &Host, key: Key) -> Option<Run> {
    let kept = kept(host)?;
    let count = key.1;
    if count == 0 || count > SLOTS {
        return None;
    }
    let (run, lying) = {
        let mut ring = kept.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let first = ring.free_run(count)?;
        ring.next = first + count;
        ring.numbers += 1;
        let number = ring.numbers;
        ring.making.push((first, count, number));
        let from = usize::try_from(first).ok()?;
        let to = usize::try_from(first + count).ok()?;
        let mut lying: Vec<(Key, u64)> = Vec::new();
        for owner in &mut ring.owners[from..to] {
            if owner.1 != 0 && !lying.contains(owner) {
                lying.push(*owner);
            }
            *owner = (key, number);
        }
        (Run { key, number, first }, lying)
    };
    for (owner, number) in lying {
        let mut shard = kept
            .shard(owner)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if shard
            .get(&owner)
            .is_some_and(|table| table.number == number)
        {
            shard.remove(&owner);
        }
    }
    Some(run)
}

/// Keeps on `host` the table whose views were made into `run`, each
/// entry's rest among `rests`, for lists making the same records; then
/// the run is made no longer, so later runs may take its slots, which
/// take the table out first.
pub fn publish(host: &Host, run: Run, rests: Vec<Rest>) {
    let Some(kept) = kept(host) else {
        return;
    };
    if u32::try_from(rests.len()).ok() == Some(run.key.1) {
        kept.shard(run.key)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                run.key,
                Table {
                    number: run.number,
                    first: run.first,
                    rests: rests.into_boxed_slice(),
                },
            );
        count(KEPT);
    }
    made(kept, run);
}

/// Gives up on `host` the table being made into `run`, which is not
/// kept: its slots are free for later runs.
pub fn abandon(host: &Host, run: Run) {
    if let Some(kept) = kept(host) {
        made(kept, run);
    }
}

/// The table of `run` is no longer being made.
fn made(kept: &Kept, run: Run) {
    kept.ring
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .making
        .retain(|&(_, _, number)| number != run.number);
}

#[cfg(test)]
mod tests;
