//! What of the keyboard and mouse reaches the game across a switch away
//! from its window and back. The moment the window loses the keyboard and
//! mouse, as its own messages say or as the input thread finds it behind
//! another window, minimised or hidden, every key and mouse button the game
//! sees is let go. Nothing pressed while away reaches the game. On the way
//! back, the keys and buttons Windows says are down then, the Windows, Alt
//! and Tab keys of the switch among them and the click that brought the
//! window back, wait to go up before they count again, so a key held in
//! the background never reaches the game.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_NULL};

use crate::key::{KEYS, Key, Stroke};
use crate::mapper::Event;

/// The times the game's window said it lost the keyboard and mouse.
static LOSSES: AtomicU64 = AtomicU64::new(0);

/// The input thread's window, as an address, woken at a loss; 0 before it
/// is made.
static WAKE: AtomicUsize = AtomicUsize::new(0);

/// The game's window lost the keyboard and mouse, as one of its messages
/// says: counted, and the input thread woken to let go of the keys now.
pub(crate) fn lost() {
    LOSSES.fetch_add(1, Ordering::AcqRel);
    let window = WAKE.load(Ordering::Acquire);
    if window != 0 {
        let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
        let _ = unsafe { PostMessageW(Some(handle), WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

/// Has the input thread's window, `window` as an address, woken at a loss.
#[cfg(not(test))]
pub(crate) fn wake_through(window: usize) {
    WAKE.store(window, Ordering::Release);
}

/// The losses the game's window has told of so far.
#[cfg(not(test))]
pub(crate) fn losses() -> u64 {
    LOSSES.load(Ordering::Acquire)
}

/// How the game's hold of the keyboard and mouse changed in a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    /// It did not.
    Same,
    /// The window lost them: every key the game saw held was let go.
    Lost,
    /// The window has them again: what was reported in the step that
    /// straddles the switch does not count.
    Back,
}

/// The keys the game sees held, and those that must go up before they
/// count, across switches away and back.
#[derive(Debug, Clone)]
pub(crate) struct Gate {
    /// Each key the game sees held.
    held: Vec<bool>,
    /// Each key that must go up before it counts: down as the window came
    /// back.
    waiting: Vec<bool>,
    /// Whether the window has the keyboard and mouse.
    front: bool,
    /// The losses told of when last stepped.
    told: u64,
}

impl Gate {
    /// Nothing held, the window behind.
    pub(crate) fn new() -> Self {
        Self {
            held: vec![false; KEYS],
            waiting: vec![false; KEYS],
            front: false,
            told: 0,
        }
    }

    /// Whether `key` is held, as the game sees it.
    pub(crate) fn holds(&self, key: Key) -> bool {
        self.held[key.index()]
    }

    /// Each key held, as the game sees it.
    pub(crate) fn held(&self) -> &[bool] {
        &self.held
    }

    /// Whether a loss was told of since the last step, `losses` the count
    /// told so far: such a step counts as away, however briefly.
    pub(crate) fn told_away(&mut self, losses: u64) -> bool {
        let new = losses != self.told;
        self.told = losses;
        new
    }

    /// Moves to the window having the keyboard and mouse, `front`, or not:
    /// at a loss, each key held is let go, an `Up` in `events` for each the
    /// game was given (not those `asked` holds); at a return, each key
    /// `down` says Windows has down waits to go up. The switch made.
    pub(crate) fn follow(
        &mut self,
        front: bool,
        down: impl Fn(Key) -> bool,
        asked: &[bool],
        events: &mut Vec<Event>,
    ) -> Switch {
        if front == self.front {
            return Switch::Same;
        }
        self.front = front;
        if !front {
            for (index, held) in self.held.iter_mut().enumerate() {
                if std::mem::take(held)
                    && !asked.get(index).copied().unwrap_or(false)
                    && let Some(key) = Key::from_index(index)
                {
                    events.push(Event::Up(key));
                }
            }
            self.waiting.fill(false);
            return Switch::Lost;
        }
        for (index, waiting) in self.waiting.iter_mut().enumerate() {
            *waiting = Key::from_index(index).is_some_and(&down);
        }
        Switch::Back
    }

    /// The event a key's `stroke` gives the game while the window has the
    /// keyboard and mouse: a press of a key not held and not waiting, or the
    /// release of one held; a key waiting counts again once it goes up;
    /// repeats, and anything while away, give none.
    pub(crate) fn stroke(&mut self, stroke: Stroke) -> Option<Event> {
        if !self.front {
            return None;
        }
        match stroke {
            Stroke::Down(key) => {
                let index = key.index();
                if self.waiting[index] || self.held[index] {
                    return None;
                }
                self.held[index] = true;
                Some(Event::Down(key))
            }
            Stroke::Up(key) => {
                let index = key.index();
                self.waiting[index] = false;
                std::mem::take(&mut self.held[index]).then_some(Event::Up(key))
            }
        }
    }

    /// Lets `key` go as the game sees it, as when Windows says it is up and
    /// its release never came; whether it was held.
    pub(crate) fn let_go(&mut self, key: Key) -> bool {
        std::mem::take(&mut self.held[key.index()])
    }

    /// Counts again each key waiting that `up` says Windows has up, its
    /// release lost or made where Raw Input does not see, as on the lock
    /// screen; how many.
    pub(crate) fn wake_up(&mut self, up: impl Fn(Key) -> bool) -> usize {
        let mut woken = 0;
        for (index, waiting) in self.waiting.iter_mut().enumerate() {
            if *waiting && Key::from_index(index).is_some_and(&up) {
                *waiting = false;
                woken += 1;
            }
        }
        woken
    }

    /// The keys waiting to go up.
    pub(crate) fn waiting(&self) -> impl Iterator<Item = Key> + '_ {
        (0..KEYS)
            .filter(|&index| self.waiting[index])
            .filter_map(Key::from_index)
    }
}

#[cfg(test)]
mod tests;
