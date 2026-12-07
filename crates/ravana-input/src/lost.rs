//! Keys held that the keyboard says are up. A release Raw Input never
//! reports, or one the reading loses, would leave a key held for good: a
//! direction held so cancels the opposite one, and the key does nothing
//! until it is pressed and let go again. While the game's window is in
//! front, a key the input thread holds that Windows has said is up for a
//! while is let go.

use crate::context::Micros;
use crate::key::{KEYS, Key};

/// How long Windows must say a held key is up before it is let go: longer
/// than a release takes to reach the input thread.
pub(crate) const UP_FOR: Micros = 60_000;

/// Since when Windows has said each key held is up.
#[derive(Debug, Clone)]
pub(crate) struct Lost {
    /// For each key, since when Windows has said it is up while held.
    since: Vec<Option<Micros>>,
}

impl Lost {
    /// No key seen up yet.
    pub(crate) fn new() -> Self {
        Self {
            since: vec![None; KEYS],
        }
    }

    /// The keys among those `held` to let go at `now`, `up` saying whether
    /// Windows says a key is up: those it has said so of since at least
    /// [`UP_FOR`] before.
    pub(crate) fn released(
        &mut self,
        held: &[bool],
        up: impl Fn(Key) -> bool,
        now: Micros,
    ) -> Vec<Key> {
        let mut released = Vec::new();
        for (index, (&held, since)) in held.iter().zip(&mut self.since).enumerate() {
            match Key::from_index(index) {
                Some(key) if held && up(key) => {
                    let first = *since.get_or_insert(now);
                    if now.saturating_sub(first) >= UP_FOR {
                        released.push(key);
                        *since = None;
                    }
                }
                _ => *since = None,
            }
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::{Lost, UP_FOR};
    use crate::key::{KEYS, Key};

    /// The key named `name`.
    fn key(name: &str) -> Key {
        Key::named(name).unwrap()
    }

    /// A key held that Windows says is up is let go once it has said so
    /// for a while, and only once; one Windows says is down, or that is
    /// not held, never; a key up only for a moment, as a release on its
    /// way, stays held.
    #[test]
    fn lets_go_of_keys_windows_says_are_up() {
        let mut lost = Lost::new();
        let mut held = vec![false; KEYS];
        held[key("D").index()] = true;
        held[key("A").index()] = true;
        let up = |key: Key| key == Key::named("D").unwrap();
        assert_eq!(lost.released(&held, up, 1_000), []);
        assert_eq!(lost.released(&held, up, 1_000 + UP_FOR / 2), []);
        assert_eq!(lost.released(&held, up, 1_000 + UP_FOR), [key("D")]);
        held[key("D").index()] = false;
        assert_eq!(lost.released(&held, up, 1_000 + 3 * UP_FOR), []);
        held[key("D").index()] = true;
        assert_eq!(lost.released(&held, up, 10_000_000), []);
        let never_up = |_: Key| false;
        assert_eq!(lost.released(&held, never_up, 10_000_000 + UP_FOR), []);
        assert_eq!(lost.released(&held, up, 20_000_000), []);
    }
}
