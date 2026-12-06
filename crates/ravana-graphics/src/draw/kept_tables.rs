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
//! ring goes round meanwhile.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use crate::descriptor::pc::{Held, PcHeap};
use crate::host::Host;
use crate::list::host::Spread;

/// Whether lists take the tables made afresh other lists kept:
/// `RAVANA_KEPT_TABLES`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep tables only as each test says")
)]
static KEPT_TABLES: Flag = Flag::new("RAVANA_KEPT_TABLES", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
