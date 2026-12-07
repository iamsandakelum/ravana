//! The sender: a thread of Ravana's that sends the fed heap's copies and
//! the buffer objects' uploads up on the copy queue as they come, every
//! two milliseconds while any wait, so a submission finds most of them
//! gone up already and sends only what came since, ahead of its lists as
//! before. Each memory's sends take their turn, the bytes of one cut
//! before another going up no later, and a submission waits for a send the
//! sender has begun before its lists go behind the copy queue's fence. On
//! unless `RAVANA_EARLY_SENDS=0`; started at the first submission's sends.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};

use crate::host::Host;

/// Whether the sender runs: `RAVANA_EARLY_SENDS`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests send as submissions do, with no sender")
)]
static EARLY: Flag = Flag::new("RAVANA_EARLY_SENDS", Rule::OnUnlessZero);

/// The time between the sender's passes.
const EVERY: Duration = Duration::from_millis(2);

/// Whether the sender was started, decided once.
static STARTED: OnceLock<bool> = OnceLock::new();

/// The sender's passes that sent anything since the last ask.
static PASSES: AtomicU64 = AtomicU64::new(0);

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
        tracing::info!(target: "d3d12", started, every_ms = EVERY.as_millis(), "the fed heap's copies and the buffer objects' uploads go up as they come");
        started
    });
}

/// The sender's loop: a pass every two milliseconds while the host is
/// there, ending once its device is lost.
fn run() {
    loop {
        std::thread::sleep(EVERY);
        let Some(host) = crate::host::made() else {
            continue;
        };
        if host.removed().is_some() {
            return;
        }
        pass(host);
    }
}

/// One pass on `host`: the buffer objects' uploads and the fed heap's
/// copies waiting now sent up on the copy queue, each memory's in its
/// turn; counted when either sent anything.
pub fn pass(host: &Host) {
    let objects = super::uploaded::send_queued(host);
    let fed = super::feed::send(host);
    if objects || fed {
        PASSES.fetch_add(1, Ordering::Relaxed);
    }
}

/// The sender's passes that sent anything since the last ask, taken.
pub fn passes_taken() -> u64 {
    PASSES.swap(0, Ordering::Relaxed)
}
