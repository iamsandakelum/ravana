//! Command allocators and command lists of the PC, lent to the game's lists
//! and queues. Both come back with a stamp and are lent again only once
//! every queue has passed the work recorded with them: an allocator so it
//! can be reset, and a list because a submission held behind a gate runs
//! it later than the game's own submission returned.
//!
//! An allocator keeps the memory of the most any list ever recorded into it
//! for as long as it lives, so one that took a loading screen's commands
//! holds them for the run: an allocator coming back after [`RENEW_AFTER`]
//! is let go and a new one lent in its place.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_FLAG_NONE, D3D12_COMMAND_LIST_TYPE, D3D12_COMMAND_LIST_TYPE_COMPUTE,
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12CommandAllocator,
    ID3D12Device4, ID3D12GraphicsCommandList7,
};
use windows::core::Interface;

use crate::host::host;
use crate::timeline::Stamp;

/// How many of the oldest allocators given back are looked at for one the
/// GPU has passed, so one held back by a stalled queue blocks none.
pub(crate) const LOOK_AHEAD: usize = 8;

/// How long an allocator serves before it is let go for a new one.
const RENEW_AFTER: Duration = Duration::from_secs(30);

/// Allocators made so far, for the heartbeat.
static ALLOCATORS_MADE: AtomicU64 = AtomicU64::new(0);

/// Allocators let go for new ones so far.
static ALLOCATORS_RENEWED: AtomicU64 = AtomicU64::new(0);

/// When each allocator alive was made, by its address.
static MADE: LazyLock<Mutex<HashMap<usize, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Lists made so far, for the heartbeat.
static LISTS_MADE: AtomicU64 = AtomicU64::new(0);

/// The kinds of PC list Ravana records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Graphics, compute and copy work.
    Direct,
    /// Compute and copy work.
    Compute,
    /// Copies.
    Copy,
}

impl Kind {
    /// The kind of PC list a console list or queue of type `kind` records;
    /// types the PC has no queue for record as graphics.
    pub(crate) const fn of(kind: u32) -> Self {
        match kind {
            2 => Self::Compute,
            3 => Self::Copy,
            _ => Self::Direct,
        }
    }

    /// The kind of PC list a console list or queue of type `kind` records
    /// in this run: graphics for every type while all queues share one PC
    /// queue ([`crate::submit::one_queue`]), else as [`Kind::of`] says.
    pub(crate) fn recorded(kind: u32) -> Self {
        if crate::submit::one_queue() {
            Self::Direct
        } else {
            Self::of(kind)
        }
    }

    /// The PC's list type.
    pub(crate) const fn list_type(self) -> D3D12_COMMAND_LIST_TYPE {
        match self {
            Self::Direct => D3D12_COMMAND_LIST_TYPE_DIRECT,
            Self::Compute => D3D12_COMMAND_LIST_TYPE_COMPUTE,
            Self::Copy => D3D12_COMMAND_LIST_TYPE_COPY,
        }
    }

    /// Its index among the pools.
    const fn index(self) -> usize {
        match self {
            Self::Direct => 0,
            Self::Compute => 1,
            Self::Copy => 2,
        }
    }
}

/// Allocators given back per kind, with the stamp each waits for, oldest
/// first.
static ALLOCATORS: [Mutex<VecDeque<(ID3D12CommandAllocator, Stamp)>>; 3] =
    [const { Mutex::new(VecDeque::new()) }; 3];

/// Lists given back per kind, closed.
static LISTS: [Mutex<VecDeque<(ID3D12GraphicsCommandList7, Stamp)>>; 3] =
    [const { Mutex::new(VecDeque::new()) }; 3];

/// A pool, locked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An allocator of `kind` ready to record with: one given back whose work
/// the GPU has passed, reset, or a new one.
pub(crate) fn allocator(kind: Kind) -> Option<ID3D12CommandAllocator> {
    let pool = ALLOCATORS.get(kind.index())?;
    let reused = {
        let mut pool = lock(pool);
        pool.iter()
            .take(LOOK_AHEAD)
            .position(|(_, stamp)| stamp.passed())
            .and_then(|at| pool.remove(at))
            .map(|(allocator, _)| allocator)
    };
    if let Some(allocator) = reused {
        let address = allocator.as_raw() as usize;
        let old = lock(&MADE)
            .get(&address)
            .is_some_and(|made| made.elapsed() >= RENEW_AFTER);
        if old {
            lock(&MADE).remove(&address);
            drop(allocator);
            ALLOCATORS_RENEWED.fetch_add(1, Ordering::Relaxed);
        } else {
            match unsafe { allocator.Reset() } {
                Ok(()) => return Some(allocator),
                Err(error) => {
                    tracing::warn!(target: "d3d12", %error, "a command allocator would not reset");
                }
            }
        }
    }
    let device = host()?.device();
    let made: windows::core::Result<ID3D12CommandAllocator> =
        unsafe { device.CreateCommandAllocator(kind.list_type()) };
    match made {
        Ok(allocator) => {
            ALLOCATORS_MADE.fetch_add(1, Ordering::Relaxed);
            lock(&MADE).insert(allocator.as_raw() as usize, Instant::now());
            Some(allocator)
        }
        Err(error) => {
            tracing::error!(target: "d3d12", %error, "no command allocator");
            None
        }
    }
}

/// Gives `allocator` of `kind` back, to be reset once the GPU has passed
/// `stamp`.
pub(crate) fn give_allocator(kind: Kind, allocator: ID3D12CommandAllocator, stamp: &Stamp) {
    if let Some(pool) = ALLOCATORS.get(kind.index()) {
        lock(pool).push_back((allocator, *stamp));
    }
}

/// A closed list of `kind`: one given back, or a new one.
pub(crate) fn list(kind: Kind) -> Option<ID3D12GraphicsCommandList7> {
    let reused = LISTS.get(kind.index()).and_then(|pool| {
        let mut pool = lock(pool);
        pool.iter()
            .take(LOOK_AHEAD)
            .position(|(_, stamp)| stamp.passed())
            .and_then(|at| pool.remove(at))
            .map(|(list, _)| list)
    });
    if reused.is_some() {
        return reused;
    }
    let device: ID3D12Device4 = host()?.device().cast().ok()?;
    let made: windows::core::Result<ID3D12GraphicsCommandList7> =
        unsafe { device.CreateCommandList1(0, kind.list_type(), D3D12_COMMAND_LIST_FLAG_NONE) };
    match made {
        Ok(list) => {
            LISTS_MADE.fetch_add(1, Ordering::Relaxed);
            Some(list)
        }
        Err(error) => {
            tracing::error!(target: "d3d12", %error, "no command list");
            None
        }
    }
}

/// Gives closed `list` of `kind` back, to be lent again once the GPU has
/// passed `stamp`.
pub(crate) fn give_list(kind: Kind, list: ID3D12GraphicsCommandList7, stamp: &Stamp) {
    if let Some(pool) = LISTS.get(kind.index()) {
        lock(pool).push_back((list, *stamp));
    }
}

/// Allocators let go for new ones so far.
pub(crate) fn renewed() -> u64 {
    ALLOCATORS_RENEWED.load(Ordering::Relaxed)
}

/// Allocators and lists made so far.
pub(crate) fn made() -> (u64, u64) {
    (
        ALLOCATORS_MADE.load(Ordering::Relaxed),
        LISTS_MADE.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use super::{Kind, allocator, give_allocator, give_list, list};
    use crate::timeline::Stamp;

    /// Kinds follow the console's list types; allocators and lists come
    /// back to be lent again.
    #[test]
    fn lends() {
        assert_eq!(Kind::of(0), Kind::Direct);
        assert_eq!(Kind::of(2), Kind::Compute);
        assert_eq!(Kind::of(3), Kind::Copy);
        assert_eq!(Kind::of(9), Kind::Direct);
        let Some(_card) = crate::host::card() else {
            return;
        };
        let lent = allocator(Kind::Copy).unwrap();
        let recorded = list(Kind::Copy).unwrap();
        unsafe { recorded.Reset(&lent, None) }.unwrap();
        unsafe { recorded.Close() }.unwrap();
        give_list(Kind::Copy, recorded, &Stamp::default());
        give_allocator(Kind::Copy, lent, &Stamp::default());
        assert!(allocator(Kind::Copy).is_some());
        assert!(list(Kind::Copy).is_some());
    }
}
