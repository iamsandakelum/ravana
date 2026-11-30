//! PC fences that queues wait on, with the highest value a signal of each
//! has been submitted for. A queue waits on the GPU only for a value whose
//! signal is already on its way: opening an arena pins its memory, which
//! waits for the GPU to move on, so a queue held on the GPU by a signal
//! the CPU has yet to submit would hold the pinning, and the submission
//! waits behind the pinning for ever. Waits for later signals wait on the
//! CPU instead, in the queue's line, until the signal is submitted.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

/// A PC fence and the highest value submitted to signal it.
#[derive(Debug)]
pub(crate) struct Signalled {
    /// The fence.
    fence: ID3D12Fence,
    /// The highest value a signal has been submitted for, or set from the
    /// CPU.
    submitted: AtomicU64,
}

impl Signalled {
    /// `fence`, which already has `value`.
    pub(crate) fn new(fence: ID3D12Fence, value: u64) -> Arc<Self> {
        Arc::new(Self {
            fence,
            submitted: AtomicU64::new(value),
        })
    }

    /// The fence.
    pub(crate) fn fence(&self) -> &ID3D12Fence {
        &self.fence
    }

    /// Notes that a signal of `value` has been submitted to a queue, or set
    /// from the CPU.
    pub(crate) fn submitted(&self, value: u64) {
        self.submitted.fetch_max(value, Ordering::AcqRel);
    }

    /// Whether the GPU may wait for `value`: a signal of it is on its way or
    /// done.
    pub(crate) fn on_its_way(&self, value: u64) -> bool {
        self.submitted.load(Ordering::Acquire) >= value
            || unsafe { self.fence.GetCompletedValue() } >= value
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;

    use super::Signalled;

    /// A value is on its way once submitted, or once the fence has it.
    #[test]
    fn values_on_their_way() {
        let Some(host) = crate::host::card() else {
            return;
        };
        let fence = unsafe { host.device().CreateFence(2, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let signalled = Signalled::new(fence, 2);
        assert!(signalled.on_its_way(2));
        assert!(!signalled.on_its_way(3));
        signalled.submitted(4);
        assert!(signalled.on_its_way(4));
        unsafe { signalled.fence().Signal(7) }.unwrap();
        assert!(signalled.on_its_way(7));
    }
}
