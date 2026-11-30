//! When the GPU has passed what was submitted. Every PC queue behind a
//! console queue signals a timeline fence after each submission; a stamp
//! names, per queue, the timeline value whose completion frees what that
//! work read, so memory, allocators and slots go back only once the GPU is
//! done with them.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

/// The most PC queues Ravana tracks: the game's own, the uploads' copy
/// queue and the presenter's, with room for test processes, whose every
/// test makes queues that live as long as the process.
pub(crate) const MOST_QUEUES: usize = 64;

/// One queue's timeline: its fence, the last value submitted to it, and the
/// last value seen completed.
#[derive(Debug)]
pub(crate) struct Timeline {
    /// The fence the queue signals after each submission.
    fence: ID3D12Fence,
    /// The last value a submission will signal.
    submitted: AtomicU64,
    /// The highest value seen completed.
    completed: AtomicU64,
}

impl Timeline {
    /// The fence the queue signals.
    pub(crate) fn fence(&self) -> &ID3D12Fence {
        &self.fence
    }

    /// Takes the next value to signal.
    pub(crate) fn next(&self) -> u64 {
        self.submitted.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The last value taken to signal.
    pub(crate) fn submitted(&self) -> u64 {
        self.submitted.load(Ordering::Acquire)
    }

    /// Whether the queue has passed `value`, asking the fence only when the
    /// last answer was behind it.
    pub(crate) fn passed(&self, value: u64) -> bool {
        if self.completed.load(Ordering::Acquire) >= value {
            return true;
        }
        let now = unsafe { self.fence.GetCompletedValue() };
        if now == u64::MAX {
            return true;
        }
        self.completed.fetch_max(now, Ordering::AcqRel);
        now >= value
    }
}

/// The timelines made so far, by index.
static TIMELINES: [OnceLock<Timeline>; MOST_QUEUES] = [const { OnceLock::new() }; MOST_QUEUES];

/// How many timeline indices are taken.
static TAKEN: AtomicUsize = AtomicUsize::new(0);

/// Registers a queue's timeline `fence`; its index, or `None` past
/// [`MOST_QUEUES`].
pub(crate) fn register(fence: ID3D12Fence) -> Option<usize> {
    let index = TAKEN.fetch_add(1, Ordering::AcqRel);
    let slot = TIMELINES.get(index)?;
    slot.set(Timeline {
        fence,
        submitted: AtomicU64::new(0),
        completed: AtomicU64::new(0),
    })
    .ok()?;
    Some(index)
}

/// The timeline at `index`, once registered.
pub(crate) fn get(index: usize) -> Option<&'static Timeline> {
    TIMELINES.get(index)?.get()
}

/// How many timelines exist.
fn count() -> usize {
    TAKEN.load(Ordering::Acquire).min(MOST_QUEUES)
}

/// For each queue, the timeline value the GPU must pass first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp([u64; MOST_QUEUES]);

impl Default for Stamp {
    /// Nothing to wait for.
    fn default() -> Self {
        Self([0; MOST_QUEUES])
    }
}

impl Stamp {
    /// Everything submitted so far, on every queue.
    pub(crate) fn now() -> Self {
        let mut stamp = Self::default();
        for (index, value) in stamp.0.iter_mut().enumerate().take(count()) {
            *value = get(index).map_or(0, Timeline::submitted);
        }
        stamp
    }

    /// Also waits for queue `index` to pass `value`.
    pub(crate) fn mark(&mut self, index: usize, value: u64) {
        if let Some(at) = self.0.get_mut(index) {
            *at = (*at).max(value);
        }
    }

    /// Whether every queue has passed its value.
    pub(crate) fn passed(&self) -> bool {
        self.0
            .iter()
            .enumerate()
            .take(count())
            .all(|(index, &value)| value == 0 || get(index).is_none_or(|line| line.passed(value)))
    }
}

#[cfg(test)]
mod tests {
    use super::Stamp;

    /// Marks keep the highest value per queue; an empty stamp has passed.
    #[test]
    fn stamps() {
        let mut stamp = Stamp::default();
        assert!(stamp.passed());
        stamp.mark(3, 7);
        stamp.mark(3, 5);
        stamp.mark(4, 2);
        assert_eq!((stamp.0[3], stamp.0[4]), (7, 2));
        stamp.mark(super::MOST_QUEUES, 9);
        assert_eq!(stamp.0.iter().sum::<u64>(), 9);
    }
}
