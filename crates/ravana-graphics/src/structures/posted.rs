//! The compacted sizes the card writes after builds, read back by the
//! host: a structure built to be compacted has the card write its
//! compacted size, as its build ends, into a slot of one buffer of memory
//! the processor reads, the slot its own while anything holds it, zeroed
//! as it is taken so a size read there is one the card wrote. A
//! compaction copy reads it when the title asks, after it has waited for
//! the build as it does for the sizes it reads itself.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The slots of the buffer.
const SLOTS: u32 = 1 << 16;

/// The bytes of a slot.
const SLOT_BYTES: u64 = 8;

/// The buffer and its free slots.
struct Sizes {
    /// The buffer, in memory the processor reads.
    buffer: Buffer,
    /// The slots given back, then the first never given out.
    free: Mutex<(Vec<u32>, u32)>,
}

// SAFETY: a D3D12 resource is free-threaded, the free slots are kept
// behind a lock, and a slot is written by the card alone once taken.
unsafe impl Send for Sizes {}
// SAFETY: as above.
unsafe impl Sync for Sizes {}

/// The buffer, made the first time a slot is asked for; none, said once,
/// when it cannot be.
static SIZES: OnceLock<Option<Sizes>> = OnceLock::new();

/// Slots asked for with none free, since the start.
static FULL: AtomicU64 = AtomicU64::new(0);

/// The buffer on `host`, made the first time.
fn sizes(host: &Host) -> Option<&'static Sizes> {
    SIZES
        .get_or_init(|| {
            let made = factory::make(host, Kind::Shared, u64::from(SLOTS) * SLOT_BYTES)
                .filter(|buffer| buffer.cpu != 0);
            if made.is_none() {
                tracing::warn!(target: "d3d12", "the buffer for structures' compacted sizes cannot be made: structures are copied whole where the title compacts them");
            }
            made.map(|buffer| Sizes {
                buffer,
                free: Mutex::new((Vec::new(), 0)),
            })
        })
        .as_ref()
}

/// A slot the card writes a structure's compacted size into, free again
/// once dropped.
#[derive(Debug)]
pub(super) struct Slot {
    /// Its place in the buffer.
    place: u32,
}

impl Slot {
    /// The processor's view of the slot, once the buffer is made.
    fn cpu(&self) -> Option<*mut u64> {
        let sizes = SIZES.get()?.as_ref()?;
        let offset = usize::try_from(u64::from(self.place) * SLOT_BYTES).ok()?;
        Some(std::ptr::with_exposed_provenance_mut::<u64>(
            sizes.buffer.cpu + offset,
        ))
    }

    /// Its card address, once the buffer is made.
    pub(super) fn gpu(&self) -> Option<u64> {
        let sizes = SIZES.get()?.as_ref()?;
        Some(sizes.buffer.gpu + u64::from(self.place) * SLOT_BYTES)
    }

    /// The size the card wrote there; 0 where it has not yet.
    pub(super) fn read(&self) -> u64 {
        self.cpu().map_or(0, |at| unsafe { at.read_volatile() })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(sizes) = SIZES.get().and_then(Option::as_ref) {
            sizes
                .free
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .0
                .push(self.place);
        }
    }
}

/// A slot of the buffer on `host`, zeroed; none, counted, when every slot
/// is taken or the buffer cannot be had.
pub(super) fn take(host: &Host) -> Option<Arc<Slot>> {
    let sizes = sizes(host)?;
    let place = {
        let mut free = sizes.free.lock().unwrap_or_else(PoisonError::into_inner);
        match free.0.pop() {
            Some(place) => Some(place),
            None if free.1 < SLOTS => {
                free.1 += 1;
                Some(free.1 - 1)
            }
            None => None,
        }
    };
    let Some(place) = place else {
        FULL.fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let slot = Slot { place };
    if let Some(at) = slot.cpu() {
        unsafe { at.write_volatile(0) };
    }
    Some(Arc::new(slot))
}

/// Slots asked for with none free since the start.
pub(super) fn full() -> u64 {
    FULL.load(Ordering::Relaxed)
}
