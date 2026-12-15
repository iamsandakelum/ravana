//! The game's own screen for a controller that dropped out. The game sees
//! one pad, always there, made of the PC's controllers and the keyboard and
//! mouse, so when the controller in use was switched off or unplugged the
//! game never knew and play went on with nobody at the pad. Now, when the
//! last controller goes while a controller was the device used last, the
//! pad shows as gone ([`crate::gameinput::set_absent`]): the game pauses on
//! its own screen for a disconnected controller. The next use of the
//! keyboard or mouse, or a controller connecting again, brings the pad
//! back. A controller gone while the keyboard and mouse were in use, or
//! while Ravana's menu is open, changes nothing, nor does anything while
//! prompts are pinned to one device.

use crate::device::Device;

/// The PC's devices at one read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    /// Whether a controller is connected.
    pub(crate) any_pad: bool,
    /// The device used last, as prompts follow it; none while prompts are
    /// pinned to one.
    pub(crate) last: Option<Device>,
    /// Whether Ravana's menu holds the input.
    pub(crate) blocked: bool,
}

/// The pad's dropping out, followed from read to read.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Dropout {
    /// Whether a controller was connected at the last read.
    had_pad: bool,
    /// Whether the pad shows as gone.
    gone: bool,
}

impl Dropout {
    /// One read of what is `seen`: whether the pad shows as gone. A change
    /// is logged.
    pub(crate) fn read(&mut self, seen: Seen) -> bool {
        let lost = self.had_pad && !seen.any_pad;
        let found = !self.had_pad && seen.any_pad;
        self.had_pad = seen.any_pad;
        if self.gone {
            if found {
                tracing::info!(target: "input", "a controller connected again; the game has its pad back");
                self.gone = false;
            } else if seen.last == Some(Device::Keyboard) {
                tracing::info!(target: "input", "the keyboard or mouse was used; the game has its pad back");
                self.gone = false;
            }
        } else if lost
            && !seen.blocked
            && matches!(seen.last, Some(Device::Controller | Device::PlayStation))
        {
            tracing::info!(target: "input", "the controller in use dropped out; the game shows its screen for it (RAVANA_PAD_DROP)");
            self.gone = true;
        }
        self.gone
    }
}

#[cfg(test)]
mod tests {
    use super::{Dropout, Seen};
    use crate::device::Device;

    /// A controller connected and in use.
    const PAD: Seen = Seen {
        any_pad: true,
        last: Some(Device::Controller),
        blocked: false,
    };

    /// That controller gone.
    const GONE: Seen = Seen {
        any_pad: false,
        ..PAD
    };

    /// No controller, the keyboard used.
    const KEYS: Seen = Seen {
        any_pad: false,
        last: Some(Device::Keyboard),
        blocked: false,
    };

    /// The controller in use going leaves the pad gone until the keyboard
    /// or mouse is used, a PlayStation pad as much as an Xbox one.
    #[test]
    fn the_pad_in_use_going_shows_it_gone_until_the_keyboard() {
        for last in [Device::Controller, Device::PlayStation] {
            let mut dropout = Dropout::default();
            assert!(!dropout.read(Seen {
                last: Some(last),
                ..PAD
            }));
            let gone = Seen {
                last: Some(last),
                ..GONE
            };
            assert!((0..100).all(|_| dropout.read(gone)));
            assert!(!dropout.read(KEYS));
            assert!(!dropout.read(KEYS));
        }
    }

    /// A controller connecting again brings the pad back, and the next
    /// drop shows it gone again.
    #[test]
    fn a_controller_coming_back_ends_it() {
        let mut dropout = Dropout::default();
        dropout.read(PAD);
        assert!(dropout.read(GONE));
        assert!(!dropout.read(PAD));
        assert!(dropout.read(GONE));
    }

    /// The device used last is the one prompts follow, and none while they
    /// are pinned to one.
    #[test]
    fn the_device_used_last_is_the_one_prompts_follow() {
        use crate::device::Tracker;
        let free = Tracker::new(Device::Controller, None);
        assert_eq!(free.used_last(), Some(Device::Controller));
        let pinned = Tracker::new(Device::Controller, Some(Device::Keyboard));
        assert_eq!(pinned.used_last(), None);
    }

    /// Nothing shows gone when the keyboard was used last, when prompts
    /// are pinned, when Ravana's menu holds the input, or when no
    /// controller was there to begin with.
    #[test]
    fn other_drops_change_nothing() {
        let mut keys = Dropout::default();
        keys.read(Seen {
            last: Some(Device::Keyboard),
            ..PAD
        });
        assert!(!keys.read(KEYS));
        let mut pinned = Dropout::default();
        pinned.read(Seen { last: None, ..PAD });
        assert!(!pinned.read(Seen { last: None, ..GONE }));
        let mut menu = Dropout::default();
        menu.read(PAD);
        assert!(!menu.read(Seen {
            blocked: true,
            ..GONE
        }));
        let mut none = Dropout::default();
        assert!(!none.read(GONE));
    }
}
