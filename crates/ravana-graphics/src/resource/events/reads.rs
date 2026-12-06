//! The registry's uploads, read after the game's statement that their
//! bytes are complete, as the reference reads them: each event queues an
//! upload in event order, and the bytes the levels its view shows take are
//! read from title memory by a texture thread of Ravana's, never faulting,
//! and detiled into upload memory at the host texture's footprints; a drain
//! reaching an upload the thread has not read reads it itself, and waits
//! for one the thread is reading. The game keeps the memory a view names
//! as it is from the view's write until it releases it, so the bytes may
//! be read after its call. A read finding pages not there is counted, as
//! the reads assume the game wrote its view after the bytes landed.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use super::hosted::Hosted;
use crate::memory::factory::{self, Buffer};

/// An upload's bytes.
#[derive(Debug)]
pub enum Bytes {
    /// Not read yet.
    Waiting,
    /// A thread is reading them.
    Reading,
    /// In upload memory, none where they could not be read or detiled.
    Read(Option<Buffer>),
    /// Their memory was released first, or a drain took them.
    Dropped,
}

/// A queued upload: the host texture, where its memory starts, and its
/// bytes' state, with the readers told whenever a read ends.
#[derive(Debug)]
pub struct Late {
    /// The host texture.
    hosted: Arc<Hosted>,
    /// Where the texture's memory starts.
    address: u64,
    /// The bytes' state.
    state: Mutex<Bytes>,
    /// Told when a read ends or the upload is dropped.
    settled: Condvar,
    /// Whether its read found all of its memory there, set before the read
    /// settles with bytes.
    whole: AtomicBool,
}

impl Late {
    /// A new upload into `hosted` of the texture at `address`.
    pub fn new(hosted: Arc<Hosted>, address: u64) -> Arc<Self> {
        Arc::new(Self {
            hosted,
            address,
            state: Mutex::new(Bytes::Waiting),
            settled: Condvar::new(),
            whole: AtomicBool::new(false),
        })
    }

    /// Whether its read found all of its memory there; false before a read
    /// settled with bytes, and for one that took zeros where pages were
    /// missing.
    pub fn whole(&self) -> bool {
        self.whole.load(Ordering::Acquire)
    }

    /// The host texture.
    pub fn hosted(&self) -> &Arc<Hosted> {
        &self.hosted
    }

    /// Where the texture's memory starts.
    pub fn address(&self) -> u64 {
        self.address
    }

    /// The bytes' state, locked.
    pub fn state(&self) -> MutexGuard<'_, Bytes> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the bytes for a drain, which leaves the upload dropped.
    pub fn take(&self) -> Option<Buffer> {
        match std::mem::replace(&mut *self.state(), Bytes::Dropped) {
            Bytes::Read(buffer) => buffer,
            _ => None,
        }
    }

    /// Drops the upload before its memory goes: a read in progress is
    /// thrown away when it ends, and none starts.
    pub fn drop_before_release(&self) {
        let mut state = self.state();
        if let Bytes::Read(Some(buffer)) = std::mem::replace(&mut *state, Bytes::Dropped) {
            factory::give_back(buffer);
        }
        drop(state);
        self.settled.notify_all();
    }

    /// Settles a read with `to` when the upload is still being read, the
    /// readers told; false, and `to` given back, when it was dropped
    /// meanwhile.
    fn settle(&self, to: Bytes) -> bool {
        let mut state = self.state();
        let kept = matches!(*state, Bytes::Reading);
        if kept {
            *state = to;
        } else if let Bytes::Read(Some(buffer)) = to {
            factory::give_back(buffer);
        }
        drop(state);
        self.settled.notify_all();
        kept
    }
}

/// What the reads did since the meter last spoke: bytes read and detiled
/// by the thread and their microseconds, the bytes read by drains, reads
/// thrown away as their memory was released meanwhile, reads that found
/// pages not there, and reads with no upload memory.
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Where [`COUNTS`] counts the thread's bytes.
const THREAD_BYTES: usize = 0;
/// Where it counts the thread's microseconds.
const THREAD_MICROS: usize = 1;
/// Where it counts the drains' bytes.
const DRAIN_BYTES: usize = 2;
/// Where it counts reads thrown away.
const THROWN: usize = 3;
/// Where it counts reads that found pages not there.
const NOT_THERE: usize = 4;
/// Where it counts reads with no upload memory.
const NO_MEMORY: usize = 5;

/// What the reads did since the meter last spoke, in the order `COUNTS` keeps it,
/// taken.
pub fn take_counts() -> [u64; 6] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Reads and detiles `late`'s bytes unless that is done, being done by
/// another reader, which a drain (`by_drain`) waits for, or of no use any
/// more: the bytes its levels take read from title memory never faulting,
/// pages not there read as zeros and counted, and detiled into upload
/// memory at its host texture's footprints. A read ending after the upload
/// was dropped is thrown away.
pub fn read(late: &Late, by_drain: bool) {
    {
        let mut state = late.state();
        while by_drain && matches!(*state, Bytes::Reading) {
            state = late
                .settled
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if !matches!(*state, Bytes::Waiting) {
            return;
        }
        *state = Bytes::Reading;
    }
    let began = Instant::now();
    let Some(host) = crate::host::made() else {
        late.settle(Bytes::Read(None));
        return;
    };
    let shape = late.hosted.shape();
    let (Some(footprints), Ok(size)) = (
        shape.footprints(host.device()),
        usize::try_from(shape.size()),
    ) else {
        late.settle(Bytes::Read(None));
        return;
    };
    let Some(buffer) = factory::upload(host, footprints.total).filter(|buffer| buffer.cpu != 0)
    else {
        COUNTS[NO_MEMORY].fetch_add(1, Ordering::Relaxed);
        late.settle(if by_drain {
            Bytes::Read(None)
        } else {
            Bytes::Waiting
        });
        return;
    };
    let mut title = vec![0_u8; size];
    let from = usize::try_from(late.address).unwrap_or(0);
    let whole = crate::memory::copy::read_gap(from, &mut title).is_none();
    if !whole {
        COUNTS[NOT_THERE].fetch_add(1, Ordering::Relaxed);
    }
    late.whole.store(whole, Ordering::Release);
    let length = usize::try_from(buffer.size).unwrap_or(0);
    let upload = unsafe {
        std::slice::from_raw_parts_mut(
            std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu),
            length,
        )
    };
    let detiled = shape.detile(&title, footprints, upload).is_ok();
    let bytes = footprints.total;
    let settled = if detiled {
        late.settle(Bytes::Read(Some(buffer)))
    } else {
        factory::give_back(buffer);
        late.settle(Bytes::Read(None))
    };
    if !settled {
        COUNTS[THROWN].fetch_add(1, Ordering::Relaxed);
        return;
    }
    if by_drain {
        COUNTS[DRAIN_BYTES].fetch_add(bytes, Ordering::Relaxed);
    } else {
        COUNTS[THREAD_BYTES].fetch_add(bytes, Ordering::Relaxed);
        let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        COUNTS[THREAD_MICROS].fetch_add(micros, Ordering::Relaxed);
    }
}

/// Hands `late` to the texture thread, started at the first; without the
/// thread the drains read it.
pub fn send(late: &Arc<Late>) {
    static THREAD: OnceLock<Option<Mutex<Sender<Arc<Late>>>>> = OnceLock::new();
    let thread = THREAD.get_or_init(|| {
        let (sender, receiver) = channel::<Arc<Late>>();
        std::thread::Builder::new()
            .name(String::from("ravana-textures"))
            .spawn(move || {
                for late in receiver {
                    read(&late, false);
                }
            })
            .ok()
            .map(|_| Mutex::new(sender))
    });
    if let Some(sender) = thread {
        let _ = sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(Arc::clone(late));
    }
}
