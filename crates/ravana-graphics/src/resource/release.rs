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
//! under it. With `RAVANA_RELEASE_BOUND`, on unless 0, the thread runs
//! below normal, so handing memory back never takes a processor from the
//! game's threads or Ravana's lines, and what waits on it is bounded by
//! 512 MiB as well as by 65,536 objects.
//!
//! Past the bound a caller never waits for the card
//! (`RAVANA_RELEASE_NEVER_WAITS`, on unless 0): it drops its own at once
//! where the card has run the submission it waits for, and else hands it
//! to the thread all the same and raises the thread to normal until less
//! than the bound waits, so memory let go is not held back long. A
//! submission sent apart is numbered when it is published, and its signal
//! goes on the queue only at the end of its send, after its record round
//! and the slots it makes again, which let go of what those slots held. A
//! caller there that waited for the card waited for a submission its own
//! work held back, and the game hung with the card idle. With the switch
//! at 0 a caller past the bound waits for the card and drops its own, as
//! before; with no releasing thread every caller does.

use std::os::windows::io::AsRawHandle;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::cpu::Priority;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_NORMAL};

use crate::residency::Event;

/// Whether what is let go waits for the card to run every submission
/// numbered by then, so the sweep runs with submissions in the air:
/// `RAVANA_SWEEP_IN_AIR`, on unless 0.
static IN_AIR: Flag = Flag::new("RAVANA_SWEEP_IN_AIR", Rule::OnUnlessZero);

/// Whether the releasing thread runs below normal and takes no more while
/// 512 MiB wait on it: `RAVANA_RELEASE_BOUND`, on unless 0.
static BOUND: Flag = Flag::new("RAVANA_RELEASE_BOUND", Rule::OnUnlessZero);

/// Whether a caller past the bound never waits for the card:
/// `RAVANA_RELEASE_NEVER_WAITS`, on unless 0.
static NEVER_WAITS: Flag = Flag::new("RAVANA_RELEASE_NEVER_WAITS", Rule::OnUnlessZero);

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

/// Objects handed to the releasing thread past its bound, their callers
/// not waiting for the card.
static PAST_BOUND: AtomicU64 = AtomicU64::new(0);

/// Whether the releasing thread was raised to normal priority, what waits
/// on it being past the bound.
static RAISED: AtomicBool = AtomicBool::new(false);

/// The number of the submission the card must have run before the
/// releasing thread drops what it holds now, 0 while that waits for none.
static AWAITED: AtomicU64 = AtomicU64::new(0);

/// The releasing thread: the way in and the thread.
#[derive(Debug)]
struct Releaser {
    /// The way in.
    sender: Sender<Gone>,
    /// The thread, whose priority callers past the bound raise.
    thread: JoinHandle<()>,
}

/// The releasing thread, made the first time anything is let go; none
/// when no thread could be made.
static RELEASER: OnceLock<Option<Releaser>> = OnceLock::new();

/// Whether the sweep runs with submissions in the air, what it lets go
/// waiting on the releasing thread for the card: `RAVANA_SWEEP_IN_AIR`;
/// never in the tests, whose other hosts hand out numbers the shared
/// host's card never runs.
pub fn in_air() -> bool {
    !cfg!(test) && IN_AIR.on()
}

/// The releasing thread, started the first time.
fn releaser() -> Option<&'static Releaser> {
    RELEASER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<Gone>();
            std::thread::Builder::new()
                .name("ravana-release".into())
                .spawn(move || serve(&receiver))
                .ok()
                .map(|thread| Releaser { sender, thread })
        })
        .as_ref()
}

/// The releasing thread's life, below normal with `RAVANA_RELEASE_BOUND`:
/// each object, in the order let go, dropped once the card has run the
/// submission it waits for, the thread's priority set after each as
/// [`pace`] says.
fn serve(receiver: &Receiver<Gone>) {
    let bound = BOUND.on();
    if bound {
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
        if bound {
            pace();
        }
    }
}

/// Sets the releasing thread's priority, called on it: normal while what
/// waits on it is past the bound, below normal once it is not, where it is
/// not so already.
fn pace() {
    let past = !takes(
        WAITING.load(Ordering::Relaxed),
        WAITING_BYTES.load(Ordering::Relaxed),
        true,
    );
    if RAISED.load(Ordering::Acquire) == past {
        return;
    }
    RAISED.store(past, Ordering::Release);
    let priority = if past {
        Priority::Normal
    } else {
        Priority::BelowNormal
    };
    let _ = ravana_sys::cpu::set_current_thread_priority(priority);
}

/// Raises the releasing thread to normal priority where it runs below
/// normal and was not raised yet, what waits on it being past the bound.
fn hurry(releaser: &Releaser) {
    if !BOUND.on() || RAISED.swap(true, Ordering::AcqRel) {
        return;
    }
    let thread = HANDLE(releaser.thread.as_raw_handle());
    let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_NORMAL) };
}

/// Whether the releasing thread takes more with `waiting` objects of
/// `bytes` on it: while fewer than 65,536 wait, and with `bound` while
/// their bytes stay under 512 MiB.
fn takes(waiting: u64, bytes: u64, bound: bool) -> bool {
    waiting < MOST_WAITING && (!bound || bytes < MOST_BYTES)
}

/// Whether the card has run every submission up to the one numbered
/// `number`: always for 0 and with no host.
fn run(number: u64) -> bool {
    number == 0 || crate::host::made().is_none_or(|host| host.finished() >= number)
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
/// once the card has run every submission numbered now; past the bound,
/// or with no such thread, as `after_bytes` says.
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
/// submission up to the one numbered `number`, 0 for none; past the bound,
/// or when there is no such thread, as [`after_bytes`] says.
pub(crate) fn after(number: u64, gone: impl Send + 'static) {
    after_bytes(number, 0, gone);
}

/// The same for `gone` holding `bytes` of memory. While 65,536 objects
/// wait there, or with `RAVANA_RELEASE_BOUND` 512 MiB, the caller drops
/// `gone` here where the card has run `number`, and else hands it to the
/// thread all the same and raises the thread, never waiting for the card
/// (`RAVANA_RELEASE_NEVER_WAITS`). With the switch at 0, or with no
/// releasing thread, the caller waits for the card itself and drops its
/// own.
pub(crate) fn after_bytes(number: u64, bytes: u64, gone: impl Send + 'static) {
    let past = !takes(
        WAITING.load(Ordering::Relaxed),
        WAITING_BYTES.load(Ordering::Relaxed),
        BOUND.on(),
    );
    let Some(releaser) = releaser().filter(|_| !past || (NEVER_WAITS.on() && !run(number))) else {
        drop_here(number, gone);
        return;
    };
    if past {
        PAST_BOUND.fetch_add(1, Ordering::Relaxed);
        hurry(releaser);
    }
    WAITING.fetch_add(1, Ordering::Relaxed);
    WAITING_BYTES.fetch_add(bytes, Ordering::Relaxed);
    if let Err(back) = releaser.sender.send((number, bytes, Box::new(gone))) {
        WAITING.fetch_sub(1, Ordering::Relaxed);
        WAITING_BYTES.fetch_sub(bytes, Ordering::Relaxed);
        drop_here(number, back.0.2);
    }
}

/// Drops `gone` here, counted, once the card has run every submission up
/// to the one numbered `number`, waiting for it where it has not.
fn drop_here(number: u64, gone: impl Send + 'static) {
    DROPPED_HERE.fetch_add(1, Ordering::Relaxed);
    card_past(number, None);
    drop(gone);
}

/// Objects waiting on the releasing thread now, and those their callers
/// dropped so far.
pub fn counts() -> (u64, u64) {
    (
        WAITING.load(Ordering::Relaxed),
        DROPPED_HERE.load(Ordering::Relaxed),
    )
}

/// The releasing thread as a wait for the card that stands long tells it:
/// the objects and bytes waiting on it, the number of the submission it
/// waits for, 0 for none, whether it was raised to normal priority, and
/// the objects handed to it past the bound and those their callers
/// dropped.
pub(crate) fn backlog() -> String {
    format!(
        "{} objects of {} MiB waiting, the thread waiting for {}, raised {}, {} handed past the bound, {} dropped by callers",
        WAITING.load(Ordering::Relaxed),
        WAITING_BYTES.load(Ordering::Relaxed) >> 20,
        AWAITED.load(Ordering::Acquire),
        RAISED.load(Ordering::Acquire),
        PAST_BOUND.load(Ordering::Relaxed),
        DROPPED_HERE.load(Ordering::Relaxed),
    )
}

/// The number of the submission the card must have run before the
/// releasing thread drops what it holds now, 0 while that waits for none.
#[cfg(test)]
pub(crate) fn awaited() -> u64 {
    AWAITED.load(Ordering::Acquire)
}

/// The releasing thread's priority, as Windows gives it; none before it
/// started.
#[cfg(test)]
pub(crate) fn priority() -> Option<i32> {
    let releaser = RELEASER.get()?.as_ref()?;
    let thread = HANDLE(releaser.thread.as_raw_handle());
    Some(unsafe { windows::Win32::System::Threading::GetThreadPriority(thread) })
}

#[cfg(test)]
mod tests;
