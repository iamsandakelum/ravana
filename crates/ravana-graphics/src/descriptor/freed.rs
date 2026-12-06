//! View slots the title gives back to its view heap's pool of single
//! views, held back from the pool until no list in flight can name them,
//! as the reference holds them. The pool hands out the slot freed last at
//! once, with no frame count or fence, while lists recorded before the
//! free, and some recorded after it in the frame being made, still pick
//! the slot by an index in their data: on the console that reads the old
//! memory until the slot is written again, but here the slot's next view
//! is of a host texture its submission's drain fills, and a list sent
//! before would read it unfilled. So a slot freed goes back to the pool
//! once three frames have begun since and every submission given a value
//! by then has finished, those published to be sent and not yet signalled
//! among them, its host slot showing what it showed until then and made
//! null just before; only while the registry serves slots, else at once.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::resource::events::placing;

/// The frames that begin between a slot's free and its return to the pool.
const FRAMES: u64 = 3;

/// The call that gives a slot back to the title's pool: the title's
/// function as it was.
static PUSH: OnceLock<fn(usize)> = OnceLock::new();

/// The slots held back, oldest first: each record's address, the frames
/// begun at its free and the highest value of the submit fence handed out
/// then.
static WAITING: Mutex<VecDeque<(usize, u64, u64)>> = Mutex::new(VecDeque::new());

/// Slots held back and slots given back since the start.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The frames a test has begun, read in place of the frames begun when
/// not 0.
#[cfg(test)]
pub(crate) static FRAMES_TESTED: AtomicU64 = AtomicU64::new(0);

/// The frames begun, or a test's.
fn frames() -> u64 {
    #[cfg(test)]
    {
        let tested = FRAMES_TESTED.load(Ordering::Relaxed);
        if tested != 0 {
            return tested;
        }
    }
    crate::frames_begun()
}

/// Sets the call that gives a slot back to the title's pool, the function
/// as it was; false when one was set already.
pub fn set_push(push: fn(usize)) -> bool {
    PUSH.set(push).is_ok()
}

/// The slots held back and the slots given back, since the start.
pub fn counts() -> [u64; 2] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// The title gives back the view slot whose record is at `handle`: held
/// back while the registry serves slots, its host slot left showing what it
/// showed, else given back at once; then the slots whose time has come go
/// back, as [`give_back`] says.
pub fn freeing(handle: usize) {
    let Some(&push) = PUSH.get() else {
        return;
    };
    if !placing::serving() {
        push(handle);
        return;
    }
    let started = crate::host::numbered();
    WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back((handle, frames(), started));
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    give_back();
}

/// Gives back to the title's pool, oldest first, the slots held back since
/// three frames have begun and every submission given a value by their
/// free has finished, those published and not yet signalled then among
/// them, each one's host slot made null first, as the title may write
/// another view in it the moment it is back.
pub fn give_back() {
    let (Some(&push), Some(host)) = (PUSH.get(), crate::host::made()) else {
        return;
    };
    let (frames, finished) = (frames(), host.finished());
    let due: Vec<usize> = {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let mut due = Vec::new();
        while let Some(&(handle, frame, started)) = waiting.front() {
            if frames < frame + FRAMES || finished < started {
                break;
            }
            waiting.pop_front();
            due.push(handle);
        }
        due
    };
    for handle in due {
        super::heap::holding(handle, |heap, slot| {
            if let Some(pc) = heap.card_side() {
                super::pc::null_slot(host, &pc, slot, None, pc.built_key(slot));
            }
        });
        push(handle);
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
