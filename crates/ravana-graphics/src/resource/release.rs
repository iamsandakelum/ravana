//! Letting go of what the sweep finds idle, spec 07 3.14: a texture copy,
//! a window on title memory or a pool's buffers let go are dropped on a
//! thread of their own, as handing memory back to the driver takes its
//! time and the sweep runs on the thread that serves the submission line,
//! which waited for every such release. Whatever is let go is held by
//! nothing else by then, no list among them, so dropping it a little later
//! changes nothing but when the memory goes. With `RAVANA_SWEEP_IN_AIR`,
//! on unless 0, it is dropped once the card has run every submission
//! numbered when it was let go, so the sweep need not wait for the
//! submissions in the air to land: none of them meets memory given back
//! under it. Past a bound of objects waiting there, or with no such
//! thread, the caller waits for the card as that thread would and drops
//! its own. With `RAVANA_RELEASE_BOUND`, on unless 0, the thread runs below
//! normal, so handing memory back never takes a processor from the game's
//! threads or Ravana's lines, and past 512 MiB waiting there callers drop
//! their own too, so memory let go is not held back long.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::cpu::Priority;

use crate::residency::Event;

/// Whether what is let go waits for the card to run every submission
/// numbered by then, so the sweep runs with submissions in the air:
/// `RAVANA_SWEEP_IN_AIR`, on unless 0.
static IN_AIR: Flag = Flag::new("RAVANA_SWEEP_IN_AIR", Rule::OnUnlessZero);

/// Whether the releasing thread runs below normal and takes no more while
/// 512 MiB wait on it: `RAVANA_RELEASE_BOUND`, on unless 0.
static BOUND: Flag = Flag::new("RAVANA_RELEASE_BOUND", Rule::OnUnlessZero);

/// Whether the blocks for textures and the buffers of allotments let go
/// under their pool's lock are dropped once it is let go, and a block a
/// texture needs is made with it let go: `RAVANA_HEAPS_UNLOCKED`, on unless
/// 0.
static UNLOCKED: Flag = Flag::new("RAVANA_HEAPS_UNLOCKED", Rule::OnUnlessZero);

/// Whether memory let go under a pool's lock is dropped once the lock is
/// let go, `RAVANA_HEAPS_UNLOCKED`.
pub fn unlocked() -> bool {
    UNLOCKED.on()
}

/// Something let go: the number of the submission the card must have run
/// before it is dropped, 0 for none, its bytes as its caller told them,
/// and it.
type Gone = (u64, u64, Box<dyn Send>);

/// The most objects let go and not dropped yet before callers drop their
/// own.
const MOST_WAITING: u64 = 1 << 16;

/// The most bytes let go and not dropped yet before callers drop their own,
/// with `RAVANA_RELEASE_BOUND`.
const MOST_BYTES: u64 = 512 << 20;

/// Objects handed to the releasing thread and not dropped yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Their bytes, as their callers told them.
static WAITING_BYTES: AtomicU64 = AtomicU64::new(0);

/// Objects their callers dropped, the releasing thread being behind or
/// missing.
static DROPPED_HERE: AtomicU64 = AtomicU64::new(0);

/// The number of the submission the card must have run before the
/// releasing thread drops what it holds now, 0 while that waits for none.
static AWAITED: AtomicU64 = AtomicU64::new(0);

/// The way to the releasing thread, made with it the first time anything
/// is let go; none when no thread could be made.
static RELEASER: OnceLock<Option<Sender<Gone>>> = OnceLock::new();

/// Whether the sweep runs with submissions in the air, what it lets go
/// waiting on the releasing thread for the card: `RAVANA_SWEEP_IN_AIR`;
/// never in the tests, whose other hosts hand out numbers the shared
/// host's card never runs.
pub fn in_air() -> bool {
    !cfg!(test) && IN_AIR.on()
}

/// The releasing thread's way in, the thread started the first time, below
/// normal with `RAVANA_RELEASE_BOUND`.
fn releaser() -> Option<&'static Sender<Gone>> {
    RELEASER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<Gone>();
            std::thread::Builder::new()
                .name("ravana-release".into())
                .spawn(move || {
                    if BOUND.on() {
                        let _ = ravana_sys::cpu::set_current_thread_priority(Priority::BelowNormal);
                    }
                    let event = Event::new().ok();
                    for (number, bytes, gone) in receiver {
                        AWAITED.store(number, Ordering::Release);
                        card_past(number, event.as_ref());
                        AWAITED.store(0, Ordering::Release);
                        drop(gone);
                        WAITING.fetch_sub(1, Ordering::Relaxed);
                        WAITING_BYTES.fetch_sub(bytes, Ordering::Relaxed);
                    }
                })
                .ok()
                .map(|_| sender)
        })
        .as_ref()
}

/// Whether the releasing thread takes more with `waiting` objects of
/// `bytes` on it: while fewer than 65,536 wait, and with `bound` while
/// their bytes stay under 512 MiB.
fn takes(waiting: u64, bytes: u64, bound: bool) -> bool {
    waiting < MOST_WAITING && (!bound || bytes < MOST_BYTES)
}

/// Waits on `event`, or on one made for the wait, until the card has run
/// every submission up to the one numbered `number`; at once for 0, with
/// no host, or once it has.
fn card_past(number: u64, event: Option<&Event>) {
    let Some(host) = crate::host::made().filter(|host| number > 0 && host.finished() < number)
    else {
        return;
    };
    let made = event.is_none().then(Event::new).and_then(Result::ok);
    if let Some(event) = event.or(made.as_ref()) {
        host.wait_for(number, event);
    }
}

/// Lets go of `gone` on the releasing thread, with `RAVANA_SWEEP_IN_AIR`
/// once the card has run every submission numbered now; past the bound of
/// what waits there, or with no such thread, the caller waits for the card
/// itself and drops it here and now.
pub fn elsewhere(gone: impl Send + 'static) {
    elsewhere_bytes(0, gone);
}

/// The same for `gone` holding `bytes` of memory, which count against the
/// bound of bytes waiting.
pub fn elsewhere_bytes(bytes: u64, gone: impl Send + 'static) {
    let number = if in_air() { crate::host::numbered() } else { 0 };
    after_bytes(number, bytes, gone);
}

/// Lets go of `gone` on the releasing thread once the card has run every
/// submission up to the one numbered `number`, 0 for none; past the bound
/// of what waits there, or when there is no such thread, the caller waits
/// for the card itself and drops it here and now.
pub(crate) fn after(number: u64, gone: impl Send + 'static) {
    after_bytes(number, 0, gone);
}

/// The same for `gone` holding `bytes` of memory: while 65,536 objects
/// wait there, or with `RAVANA_RELEASE_BOUND` 512 MiB, the caller drops its
/// own.
pub(crate) fn after_bytes(number: u64, bytes: u64, gone: impl Send + 'static) {
    let waiting = (
        WAITING.load(Ordering::Relaxed),
        WAITING_BYTES.load(Ordering::Relaxed),
    );
    let Some(sender) = releaser().filter(|_| takes(waiting.0, waiting.1, BOUND.on())) else {
        DROPPED_HERE.fetch_add(1, Ordering::Relaxed);
        card_past(number, None);
        drop(gone);
        return;
    };
    WAITING.fetch_add(1, Ordering::Relaxed);
    WAITING_BYTES.fetch_add(bytes, Ordering::Relaxed);
    if let Err(back) = sender.send((number, bytes, Box::new(gone))) {
        WAITING.fetch_sub(1, Ordering::Relaxed);
        WAITING_BYTES.fetch_sub(bytes, Ordering::Relaxed);
        DROPPED_HERE.fetch_add(1, Ordering::Relaxed);
        card_past(number, None);
        drop(back.0.2);
    }
}

/// Objects waiting on the releasing thread now, and those their callers
/// dropped so far.
pub fn counts() -> (u64, u64) {
    (
        WAITING.load(Ordering::Relaxed),
        DROPPED_HERE.load(Ordering::Relaxed),
    )
}

/// The number of the submission the card must have run before the
/// releasing thread drops what it holds now, 0 while that waits for none.
#[cfg(test)]
pub(crate) fn awaited() -> u64 {
    AWAITED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests;
