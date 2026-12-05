//! Letting go of what the sweep finds idle, spec 07 3.14: a texture copy,
//! a window on title memory or a pool's buffers let go are dropped on a
//! thread of their own, as handing memory back to the driver takes its
//! time and the sweep runs on the thread that serves the submission line,
//! which waited for every such release. Whatever is let go is held by
//! nothing else by then, no list among them, so dropping it a little later
//! changes nothing but when the memory goes. Past a bound of objects
//! waiting there, or with no such thread, the caller drops its own.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};

/// Something let go.
type Gone = Box<dyn Send>;

/// The most objects let go and not dropped yet before callers drop their
/// own.
const MOST_WAITING: u64 = 1 << 16;

/// Objects handed to the releasing thread and not dropped yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Objects their callers dropped, the releasing thread being behind or
/// missing.
static DROPPED_HERE: AtomicU64 = AtomicU64::new(0);

/// The way to the releasing thread, made with it the first time anything
/// is let go; none when no thread could be made.
static RELEASER: OnceLock<Option<Sender<Gone>>> = OnceLock::new();

/// The releasing thread's way in, the thread started the first time.
fn releaser() -> Option<&'static Sender<Gone>> {
    RELEASER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<Gone>();
            std::thread::Builder::new()
                .name("ravana-release".into())
                .spawn(move || {
                    for gone in receiver {
                        drop(gone);
                        WAITING.fetch_sub(1, Ordering::Relaxed);
                    }
                })
                .ok()
                .map(|_| sender)
        })
        .as_ref()
}

/// Lets go of `gone` on the releasing thread; here and now while more than
/// 65,536 objects wait there, or when there is no such thread.
pub fn elsewhere(gone: impl Send + 'static) {
    let Some(sender) = releaser().filter(|_| WAITING.load(Ordering::Relaxed) < MOST_WAITING) else {
        DROPPED_HERE.fetch_add(1, Ordering::Relaxed);
        drop(gone);
        return;
    };
    WAITING.fetch_add(1, Ordering::Relaxed);
    if let Err(back) = sender.send(Box::new(gone)) {
        WAITING.fetch_sub(1, Ordering::Relaxed);
        DROPPED_HERE.fetch_add(1, Ordering::Relaxed);
        drop(back.0);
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

#[cfg(test)]
mod tests;
