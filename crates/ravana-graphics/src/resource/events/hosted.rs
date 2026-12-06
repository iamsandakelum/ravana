//! The host textures of the registry, as the reference keeps them: one for
//! the levels an event's view shows, described at the event and made by
//! the first that needs it, in a block of the card's memory in the
//! copy-destination state, as making one inside the title's call would
//! hold its thread. It knows whether a drain has moved it to the
//! shader-read state, the submission whose lists its first copy went
//! ahead of, the copies queued into it not drained yet, and the entries of
//! the registry holding it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATE_COPY_DEST, ID3D12Resource,
};

use super::shape::Shape;
use crate::host::Host;

/// A host texture of the registry.
#[derive(Debug)]
pub struct Hosted {
    /// The host's description of it.
    desc: D3D12_RESOURCE_DESC,
    /// The shape whose levels it holds.
    shape: Arc<Shape>,
    /// The texture and its bytes on the card once made; none inside when
    /// the card had no room for it, for good.
    made: OnceLock<Option<(ID3D12Resource, u64)>>,
    /// Whether a drain has moved it to the shader-read state.
    ready: AtomicBool,
    /// The submission whose lists its first drain's copy went ahead of; 0
    /// before.
    sent: AtomicU64,
    /// Copies into it queued and not drained yet.
    queued: AtomicU32,
    /// The registry's entries holding it.
    entries: AtomicU32,
    /// Whether the last entry holding it left the registry.
    left: AtomicBool,
}

/// Registry textures made, their bytes, and those the card had no room
/// for, since the start.
static MADE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Registry textures alive on the card now, and their bytes.
static ALIVE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether a test has the card refuse registry textures, as a card with no
/// room left does.
#[cfg(test)]
pub(crate) static REFUSE_TESTED: AtomicBool = AtomicBool::new(false);

/// The texture of `desc`, in the copy-destination state, cut from a block
/// of the card's memory on `host`; none where the card refuses it, or a
/// test has it refused.
fn pooled(host: &Host, desc: &D3D12_RESOURCE_DESC) -> Option<ID3D12Resource> {
    #[cfg(test)]
    if REFUSE_TESTED.load(Ordering::Relaxed) {
        return None;
    }
    crate::resource::pool::texture(host, desc, D3D12_RESOURCE_STATE_COPY_DEST)
}

/// Registry textures alive on the card now, and their bytes, which the
/// room counts among the copies of textures the game fills.
pub fn alive() -> (u64, u64) {
    (
        ALIVE[0].load(Ordering::Relaxed),
        ALIVE[1].load(Ordering::Relaxed),
    )
}

/// Registry textures made, their bytes on the card, and those the card had
/// no room for, since the start.
pub fn made_counts() -> [u64; 3] {
    MADE.each_ref().map(|count| count.load(Ordering::Relaxed))
}

impl Hosted {
    /// For the levels of `shape`: described, not made yet.
    pub fn describe(shape: &Arc<Shape>) -> Self {
        Self {
            desc: shape.host_desc(),
            shape: Arc::clone(shape),
            made: OnceLock::new(),
            ready: AtomicBool::new(false),
            sent: AtomicU64::new(0),
            queued: AtomicU32::new(0),
            entries: AtomicU32::new(0),
            left: AtomicBool::new(false),
        }
    }

    /// The host's description of it.
    pub fn desc(&self) -> &D3D12_RESOURCE_DESC {
        &self.desc
    }

    /// The shape whose levels it holds.
    pub fn shape(&self) -> &Arc<Shape> {
        &self.shape
    }

    /// The texture, made now on `host` in a block of the card's memory in
    /// the copy-destination state if none needed it before; none when the
    /// card had no room for it, at this ask and every later one.
    pub fn texture(&self, host: &Host) -> Option<&ID3D12Resource> {
        self.made
            .get_or_init(|| {
                let made = pooled(host, &self.desc);
                let Some(texture) = made else {
                    MADE[2].fetch_add(1, Ordering::Relaxed);
                    return None;
                };
                let bytes = unsafe {
                    host.device()
                        .GetResourceAllocationInfo(0, std::slice::from_ref(&self.desc))
                }
                .SizeInBytes;
                MADE[0].fetch_add(1, Ordering::Relaxed);
                MADE[1].fetch_add(bytes, Ordering::Relaxed);
                ALIVE[0].fetch_add(1, Ordering::Relaxed);
                ALIVE[1].fetch_add(bytes, Ordering::Relaxed);
                crate::resource::room::count_card(bytes);
                Some((texture, bytes))
            })
            .as_ref()
            .map(|(texture, _)| texture)
    }

    /// The texture if it was made.
    pub fn made(&self) -> Option<&ID3D12Resource> {
        self.made.get()?.as_ref().map(|(texture, _)| texture)
    }

    /// Whether the card had no room for it.
    pub fn unmade(&self) -> bool {
        matches!(self.made.get(), Some(None))
    }

    /// Whether a drain has moved it to the shader-read state.
    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    /// Notes its drain recorded ahead of submission `number`'s lists, the
    /// first such number kept: it is in the shader-read state from there.
    pub fn set_sent(&self, number: u64) {
        let _ = self
            .sent
            .compare_exchange(0, number.max(1), Ordering::AcqRel, Ordering::Acquire);
        self.ready.store(true, Ordering::Release);
    }

    /// The submission whose lists its first drain's copy went ahead of; 0
    /// before.
    pub fn sent(&self) -> u64 {
        self.sent.load(Ordering::Acquire)
    }

    /// Notes a copy into it queued.
    pub fn queue(&self) {
        self.queued.fetch_add(1, Ordering::AcqRel);
    }

    /// Notes a queued copy into it taken by a drain.
    pub fn drained(&self) {
        let _ = self
            .queued
            .try_update(Ordering::AcqRel, Ordering::Acquire, |queued| {
                queued.checked_sub(1)
            });
    }

    /// Copies into it queued and not drained yet.
    pub fn queued(&self) -> u32 {
        self.queued.load(Ordering::Acquire)
    }

    /// An entry of the registry holds it from now on.
    pub fn enter(&self) {
        self.entries.fetch_add(1, Ordering::AcqRel);
        self.left.store(false, Ordering::Release);
    }

    /// An entry holding it left the registry: it has left with the last.
    pub fn leave(&self) {
        if self.entries.fetch_sub(1, Ordering::AcqRel) <= 1 {
            self.entries.store(0, Ordering::Release);
            self.left.store(true, Ordering::Release);
        }
    }

    /// Whether the last entry holding it left the registry.
    pub fn has_left(&self) -> bool {
        self.left.load(Ordering::Acquire)
    }
}

impl Drop for Hosted {
    /// Takes a made texture's bytes off those alive; the texture goes with
    /// it, no list holding it any more.
    fn drop(&mut self) {
        if let Some(Some((_, bytes))) = self.made.get() {
            ALIVE[0].fetch_sub(1, Ordering::Relaxed);
            ALIVE[1].fetch_sub(*bytes, Ordering::Relaxed);
        }
    }
}
