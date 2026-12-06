//! Where the game waits: at each frame's end for the frame before, for
//! every frame in flight, for the present semaphore, in its flushes that
//! wait, its synchronous read-backs and drains, for all its queues and on
//! its lists' rings; the kicks and async batches that hand its work over;
//! and the one function every wait on a card fence goes through. Code put
//! in their place times them, each still run as it was.

use super::Function;

/// The functions the game waits in or hands its work over through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waits {
    /// `frame_end_wait(id)`: puts the frame's fence id in a ring of two
    /// and waits for the frame before's, an id of all ones holding nothing
    /// to wait for, so the next frame is recorded only once the one before
    /// this is done; then moves the frame and back-buffer numbers on and
    /// runs the frame's deferred releases.
    pub frame: Function,
    /// `every_frame_wait()`: calls [`Waits::frame`] once for each back
    /// buffer with no id, which waits for every frame in flight.
    pub every_frame: Function,
    /// `present(lists, ...)`, six arguments: waits for the present
    /// semaphore, whose count is one, then fills the present item and posts
    /// it to the submit thread's ring, which may wait for a free item.
    pub present: Function,
    /// `flush_and_wait(context, ...)`: kicks and flushes the context's
    /// lists, then waits on the processor for its fence.
    pub flush_and_wait: Function,
    /// `read_back(object, context)`: takes a synchronous read-back's slot
    /// in a ring of sixteen; for an object flagged to be read at once it
    /// flushes the context and waits, through [`Waits::flush_and_wait`].
    pub read_back: Function,
    /// `drain(forced)`: from the update side, runs render frames until all
    /// the game's work is through, sleeping between them, the render side
    /// told to wait for all its queues.
    pub drain: Function,
    /// `all_queues_wait(...)`: flushes each of the eleven queues' batches
    /// and waits on the processor for each one's fence.
    pub all_queues: Function,
    /// `ring_take(semaphore, context, ...)` for compute contexts: takes one
    /// of the context's lists from its ring's semaphore; with none free it
    /// sleeps until the context may kick, kicks its own work and blocks.
    pub ring_compute: Function,
    /// The same for graphics contexts.
    pub ring_graphics: Function,
    /// `kick(context)`: closes the context's list, enqueues it and flushes
    /// its batch, one submission; reached from 715 places.
    pub kick: Function,
    /// `async_batch(...)`, eight arguments: hands an async compute batch to
    /// the scheduler, waiting first for the batch 64 before it in its slot.
    pub async_batch: Function,
    /// `card_wait(id, blocking)`: waits on the processor until the fence
    /// of the queue the id's top byte names reaches the id's value; for
    /// the scheduler's queues through their slots, which calls this
    /// function again for the queue underneath.
    pub card_wait: Function,
    /// `fence_wait(fence, id, blocking)`: what [`Waits::card_wait`] goes on
    /// to for a queue of its own: asks the fence for its value's address
    /// through the method at [`FENCE_VALUE_METHOD`] of its table, then,
    /// until the value reaches the id's low 56 bits, watches the value's
    /// line and waits on it with the console's monitor and wait
    /// instructions, sleeping no time between looks when blocking and a
    /// millisecond when not; a value of all ones is a lost device, which it
    /// reports.
    pub fence_wait: Function,
}

/// The word of a list ring's semaphore with one list free: the count of
/// free lists stands from bit 32, and a word below this one, read signed
/// as the game reads it, has none.
pub const RING_ONE_FREE: i64 = 1 << 32;

/// The byte of a fence's table holding its method that gives the address
/// of its value.
pub const FENCE_VALUE_METHOD: usize = 0x60;

/// The bits of a card wait's id that hold the fence value it waits for;
/// the top byte names the queue.
pub const ID_VALUE_MASK: u64 = (1 << 56) - 1;

/// The bit of a fence value less its target that, clear, says the value
/// has reached the target, as the game compares them.
pub const REACHED_BIT: u64 = 1 << 55;

/// A fence value of all ones: the device is lost.
pub const DEVICE_LOST: u64 = u64::MAX;

/// Build 1.0.2.1's: each start whole instructions, none relative to `rip`
/// and none a branch lands inside.
pub(super) const WAITS_1_0_2_1: Waits = Waits {
    frame: Function {
        offset: 0x247_4740,
        start: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28],
        moved: &[],
    },
    every_frame: Function {
        offset: 0x12_6880,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    present: Function {
        offset: 0xCD_7320,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
        moved: &[],
    },
    flush_and_wait: Function {
        offset: 0x97_96D0,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30],
        moved: &[],
    },
    read_back: Function {
        offset: 0x53F_1950,
        start: &[0x41, 0x56, 0x56, 0x57, 0x53],
        moved: &[],
    },
    drain: Function {
        offset: 0x23C_A960,
        start: &[0x41, 0x56, 0x56, 0x57, 0x53],
        moved: &[],
    },
    all_queues: Function {
        offset: 0x5EB_2A00,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x30],
        moved: &[],
    },
    ring_compute: Function {
        offset: 0x247_4CF0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        moved: &[],
    },
    ring_graphics: Function {
        offset: 0x247_4E20,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        moved: &[],
    },
    kick: Function {
        offset: 0x5_6CB0,
        start: &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D, 0x54, 0x24, 0x20],
        moved: &[],
    },
    async_batch: Function {
        offset: 0x10_E250,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
        moved: &[],
    },
    card_wait: Function {
        offset: 0x4FB_0A50,
        start: &[0x48, 0x89, 0xC8, 0x41, 0x89, 0xD0],
        moved: &[],
    },
    fence_wait: Function {
        offset: 0x4FB_0A90,
        start: &[0x48, 0x83, 0xEC, 0x48, 0x45, 0x89, 0xC1],
        moved: &[],
    },
};

impl Waits {
    /// The functions code is put in the place of, each with its name for
    /// the log.
    pub fn functions(&self) -> [(&'static str, Function); 12] {
        [
            ("frame-end wait", self.frame),
            ("wait for every frame", self.every_frame),
            ("present", self.present),
            ("flush and wait", self.flush_and_wait),
            ("synchronous read-back", self.read_back),
            ("drain", self.drain),
            ("wait for all queues", self.all_queues),
            ("compute list ring", self.ring_compute),
            ("graphics list ring", self.ring_graphics),
            ("kick", self.kick),
            ("async batch", self.async_batch),
            ("card wait", self.card_wait),
        ]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when
    /// all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::{DEVICE_LOST, ID_VALUE_MASK, REACHED_BIT, WAITS_1_0_2_1};

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// The fence wait lies in the code apart from the timed functions, its
    /// start whole instructions a jump fits in with nothing moved.
    #[test]
    fn the_fence_wait_lies_in_the_code() {
        let wait = WAITS_1_0_2_1.fence_wait;
        assert!(wait.offset < CODE_END);
        assert!((5..=19).contains(&wait.start.len()));
        assert_eq!(wait.moved, &[] as &[usize]);
        assert!(
            WAITS_1_0_2_1
                .functions()
                .iter()
                .all(|(_, function)| function.offset != wait.offset)
        );
    }

    /// An id's value is its low 56 bits, the reached bit lies inside them,
    /// and a lost device's value has every bit set.
    #[test]
    fn ids_and_values_split_as_the_game_splits_them() {
        assert_eq!(0x0500_0000_0000_1234 & ID_VALUE_MASK, 0x1234);
        assert_eq!(REACHED_BIT & ID_VALUE_MASK, REACHED_BIT);
        assert_eq!(DEVICE_LOST.count_ones(), 64);
    }
}
