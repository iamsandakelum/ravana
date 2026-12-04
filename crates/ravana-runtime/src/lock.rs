//! Ravana's loader lock, which plays the part of Windows' own for the
//! title's libraries: one thread holds it at a time, and the holder may
//! take it again (a library's start may load another library).

use std::sync::{Condvar, Mutex, PoisonError};
use std::thread::ThreadId;

/// A lock one thread holds at a time, any number of times over.
#[derive(Debug)]
pub(crate) struct LoaderLock {
    /// The holder and how many times it holds the lock.
    state: Mutex<(Option<ThreadId>, usize)>,
    /// Signalled when the lock is let go.
    free: Condvar,
}

/// The lock held once by the thread that took it; dropping it lets it go
/// once.
#[derive(Debug)]
pub(crate) struct Held<'a> {
    /// The lock held.
    lock: &'a LoaderLock,
}

impl LoaderLock {
    /// A lock nobody holds.
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new((None, 0)),
            free: Condvar::new(),
        }
    }

    /// Takes the lock, waiting while another thread holds it.
    pub(crate) fn take(&self) -> Held<'_> {
        let me = std::thread::current().id();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while state.0.is_some_and(|holder| holder != me) {
            state = self
                .free
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *state = (Some(me), state.1 + 1);
        Held { lock: self }
    }
}

impl Drop for Held<'_> {
    /// Lets the lock go once; the last letting go frees it for others.
    fn drop(&mut self) {
        let mut state = self
            .lock
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.1 = state.1.saturating_sub(1);
        if state.1 == 0 {
            state.0 = None;
            self.lock.free.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::LoaderLock;

    /// The holder takes the lock again without waiting; another thread
    /// waits until the holder has let go of every hold.
    #[test]
    fn one_holder_may_take_it_again() {
        let lock = Arc::new(LoaderLock::new());
        let outer = lock.take();
        let inner = lock.take();
        let entered = Arc::new(AtomicBool::new(false));
        let waiter = {
            let (lock, entered) = (Arc::clone(&lock), Arc::clone(&entered));
            std::thread::spawn(move || {
                let _held = lock.take();
                entered.store(true, Ordering::SeqCst);
            })
        };
        drop(inner);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!entered.load(Ordering::SeqCst));
        drop(outer);
        waiter.join().unwrap();
        assert!(entered.load(Ordering::SeqCst));
    }
}
