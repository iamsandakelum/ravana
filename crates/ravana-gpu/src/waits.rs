//! The fences PC queues wait on, kept so that no wait outlives the game.
//! When the game crashes for good or exits, each is signalled past any value
//! a queue could wait for: the driver can then retire the process's work and
//! Windows can let it go, instead of keeping it, and the memory it pinned,
//! until the machine restarts.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::core::Interface;

/// The most fences kept; the oldest are let go past it.
const MOST: usize = 4096;

/// The fences waited on, by their interface pointer, and those pointers in
/// the order first seen.
type Waited = (HashMap<usize, ID3D12Fence>, Vec<usize>);

/// Fences queues waited on.
static WAITED: Mutex<Option<Waited>> = Mutex::new(None);

/// Notes that a queue waits on `fence`.
pub(crate) fn waited_on(fence: &ID3D12Fence) {
    let key = fence.as_raw() as usize;
    let mut waited = WAITED.lock().unwrap_or_else(PoisonError::into_inner);
    let (fences, order) = waited.get_or_insert_with(Default::default);
    if fences.contains_key(&key) {
        return;
    }
    if order.len() >= MOST {
        let oldest = order.remove(0);
        fences.remove(&oldest);
    }
    fences.insert(key, fence.clone());
    order.push(key);
}

/// Signals every fence a queue waited on to its highest value, from the
/// CPU. Skipped when another thread holds the list, as one may when the
/// game stops in the middle of a submission.
pub fn release() {
    let Ok(waited) = WAITED.try_lock() else {
        return;
    };
    let Some((fences, _)) = waited.as_ref() else {
        return;
    };
    for fence in fences.values() {
        let _ = unsafe { fence.Signal(u64::MAX) };
    }
}

#[cfg(test)]
mod tests {
    use super::{WAITED, release, waited_on};

    /// A fence waited on is kept once, and released to its highest value.
    #[test]
    fn released_fences_reach_their_highest_value() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let fence: windows::Win32::Graphics::Direct3D12::ID3D12Fence = unsafe {
            host.device().CreateFence(
                0,
                windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE,
            )
        }
        .unwrap();
        waited_on(&fence);
        waited_on(&fence);
        let kept = WAITED
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |(fences, _)| fences.len());
        assert!(kept >= 1);
        release();
        assert_eq!(unsafe { fence.GetCompletedValue() }, u64::MAX);
    }
}
