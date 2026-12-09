//! The sender: a thread of Ravana's that sends the fed heap's copies and
//! the buffer objects' uploads up on the copy queue as they come, every
//! two milliseconds while any wait, so a submission finds most of them
//! gone up already and sends only what came since, ahead of its lists as
//! before. Each memory's sends take their turn, the bytes of one cut
//! before another going up no later, and a submission waits for a send the
//! sender has begun before its lists go behind the copy queue's fence.
//! Its passes can hold the fed heap's small writes until the next
//! submission's send, so more of them merge (`RAVANA_FEED_HOLD`). On unless
//! `RAVANA_EARLY_SENDS=0`; started at the first submission's sends.
//!
//! With `RAVANA_SENDS_ASIDE=1`, the sender does all of the
//! sending, the allotments' bytes too, in passes the copy queue's fence is
//! signalled behind once: a submission sends nothing, is promised the
//! value of the next pass and wakes the sender for it, and its lists wait
//! for that pass on the card.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};

use super::copy_queue;
use crate::host::Host;

/// Whether the sender runs: `RAVANA_EARLY_SENDS`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests send as submissions do, with no sender")
)]
static EARLY: Flag = Flag::new("RAVANA_EARLY_SENDS", Rule::OnUnlessZero);

/// Whether the sender does all of the sending: `RAVANA_SENDS_ASIDE`, only
/// at 1.
static ASIDE: Flag = Flag::new("RAVANA_SENDS_ASIDE", Rule::OnlyIfOne);

/// The time between the sender's passes.
const EVERY: Duration = Duration::from_millis(2);

/// Whether the sender was started, decided once.
static STARTED: OnceLock<bool> = OnceLock::new();

/// The sender's passes that sent anything since the last ask.
static PASSES: AtomicU64 = AtomicU64::new(0);

/// Whether a submission asked the sender for a pass since its last.
static ASKED: Mutex<bool> = Mutex::new(false);

/// Rung when a submission asks the sender for a pass.
static BELL: Condvar = Condvar::new();

#[cfg(test)]
/// Whether a test does the sending aside, making the passes itself.
pub(crate) static ASIDE_TESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the sender runs: the switch, never in tests, which send as
/// submissions do.
fn wanted() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        EARLY.on()
    }
}

/// Starts the sender once, where it runs; nothing after the first call.
pub fn start() {
    STARTED.get_or_init(|| {
        if !wanted() {
            return false;
        }
        let started = std::thread::Builder::new()
            .name(String::from("ravana sender"))
            .spawn(run)
            .is_ok();
        tracing::info!(target: "d3d12", started, every_ms = EVERY.as_millis(), aside = ASIDE.on(), "the fed heap's copies and the buffer objects' uploads go up as they come");
        started
    });
}

/// Whether the sender does all of the sending: started, with
/// `RAVANA_SENDS_ASIDE` on, or a test doing it aside.
pub fn aside() -> bool {
    #[cfg(test)]
    if ASIDE_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    STARTED.get().copied().unwrap_or(false) && ASIDE.on()
}

/// Promises a submission on `host` the sender's next pass, which takes
/// everything cut before now, and wakes the sender for it: the value of
/// the copy queue's fence the pass signals, none without a copy queue.
pub fn promise(host: &Host) -> Option<u64> {
    let value = copy_queue::promise(host);
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
    BELL.notify_one();
    value
}

/// The sender's loop: a pass every two milliseconds, or sooner when asked
/// for one, while the host is there, ending once its device is lost. With
/// `RAVANA_SENDS_ASIDE` on its passes do all of the sending from the
/// first, before the submission that started it is told it runs.
fn run() {
    let aside = ASIDE.on();
    loop {
        rest(aside);
        let Some(host) = crate::host::made() else {
            continue;
        };
        if host.removed().is_some() {
            return;
        }
        pass_as(host, aside);
    }
}

/// Waits for the sender's next pass: two milliseconds, or, when it does
/// all of the sending, `aside`, until a submission asks for one if that is
/// sooner.
fn rest(aside: bool) {
    if !aside {
        std::thread::sleep(EVERY);
        return;
    }
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if !*asked {
        asked = BELL
            .wait_timeout(asked, EVERY)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    *asked = false;
}

/// One pass on `host` as the sender makes it, doing all of the sending
/// where it does.
pub fn pass(host: &Host) {
    pass_as(host, aside());
}

/// One pass on `host`: the buffer objects' uploads and the fed heap's
/// copies waiting now sent up on the copy queue, each memory's in its
/// turn, and when it does all of the sending, `aside`, the allotments'
/// bytes too, in one pass of the copy queue's; counted when any sent
/// anything.
fn pass_as(host: &Host, aside: bool) {
    let went = if aside {
        let mut went = false;
        copy_queue::pass(host, |pass| {
            let objects = super::uploaded::send_in(pass, host);
            let fed = super::feed::send_in(pass, host);
            let allotted = super::allotted::send_in(pass, host);
            went = objects || fed || allotted;
        });
        went
    } else {
        let objects = super::uploaded::send_queued(host);
        let fed = super::feed::send_early(host);
        objects || fed
    };
    if went {
        PASSES.fetch_add(1, Ordering::Relaxed);
    }
}

/// The sender's passes that sent anything since the last ask, taken.
pub fn passes_taken() -> u64 {
    PASSES.swap(0, Ordering::Relaxed)
}
