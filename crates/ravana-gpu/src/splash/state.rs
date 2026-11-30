//! When the logo shows and when it goes, apart from the card: the look's
//! verdicts, the player's presses, the game's draws and the time decide.

use std::time::{Duration, Instant};

/// How long the logo takes to fade once the player moves on.
pub(super) const FADE: Duration = Duration::from_millis(150);

/// Frames in a row that are not the start screen, once it was seen, after
/// which the logo is freed.
pub(super) const MISSES: u32 = 6;

/// Draws a frame from which the game draws its world, not a screen of its
/// menus.
pub(super) const SCENE_DRAWS: u64 = 100;

/// Frames of the world in a row, before the start screen was seen, after
/// which the look stops.
pub(super) const SCENES: u32 = 30;

/// Why the logo and its look were freed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    /// The player pressed A or Y.
    Press,
    /// The picture stopped being the start screen.
    Picture,
    /// The game drew its world without the start screen ever showing.
    Scene,
    /// What it needs could not be made.
    Failed,
}

impl Why {
    /// A word for the log.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Press => "press",
            Self::Picture => "picture",
            Self::Scene => "scene",
            Self::Failed => "failed",
        }
    }
}

/// Where the logo stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    /// The start screen has not been seen; the logo is drawn on any frame
    /// the card finds it is.
    Armed,
    /// The start screen was seen in a frame recorded once the player had
    /// pressed `presses` times.
    Shown {
        /// Presses by then.
        presses: u64,
    },
    /// The player moved on at `since`, and the logo fades.
    Leaving {
        /// When.
        since: Instant,
    },
    /// The logo is over.
    Gone(Why),
}

/// The logo's state.
#[derive(Debug)]
pub(super) struct State {
    /// Where it stands.
    phase: Phase,
    /// Verdicts in a row that were not the start screen, since it was seen.
    misses: u32,
    /// Frames of the world in a row, before it was seen.
    scenes: u32,
}

impl State {
    /// Armed, nothing seen.
    pub(super) const fn new() -> Self {
        Self {
            phase: Phase::Armed,
            misses: 0,
            scenes: 0,
        }
    }

    /// Where it stands.
    pub(super) const fn phase(&self) -> Phase {
        self.phase
    }

    /// The card's verdict on a frame recorded once the player had pressed
    /// `presses` times: whether it was the start screen. True when it is
    /// the first that was.
    pub(super) fn looked(&mut self, found: bool, presses: u64) -> bool {
        match self.phase {
            Phase::Armed if found => {
                self.phase = Phase::Shown { presses };
                true
            }
            Phase::Shown { .. } if found => {
                self.misses = 0;
                false
            }
            Phase::Shown { .. } => {
                self.misses += 1;
                if self.misses >= MISSES {
                    self.phase = Phase::Gone(Why::Picture);
                }
                false
            }
            _ => false,
        }
    }

    /// The player has pressed A or Y `presses` times by `now`: once the
    /// start screen was seen, a press since starts the fade.
    pub(super) fn pressed(&mut self, presses: u64, now: Instant) {
        if let Phase::Shown { presses: seen } = self.phase
            && presses > seen
        {
            self.phase = Phase::Leaving { since: now };
        }
    }

    /// The game drew `draws` draws a frame lately: before the start screen
    /// was seen, [`SCENES`] frames of its world in a row stop the look.
    pub(super) fn drew(&mut self, draws: u64) {
        if self.phase != Phase::Armed {
            return;
        }
        self.scenes = if draws >= SCENE_DRAWS {
            self.scenes + 1
        } else {
            0
        };
        if self.scenes >= SCENES {
            self.phase = Phase::Gone(Why::Scene);
        }
    }

    /// Something the logo needs could not be made.
    pub(super) fn fail(&mut self) {
        if !matches!(self.phase, Phase::Gone(_)) {
            self.phase = Phase::Gone(Why::Failed);
        }
    }

    /// How strongly the logo is drawn at `now`: fully until the player
    /// moves on, then less and less over [`FADE`]; `None` once it is over.
    pub(super) fn fade(&mut self, now: Instant) -> Option<f32> {
        match self.phase {
            Phase::Armed | Phase::Shown { .. } => Some(1.0),
            Phase::Leaving { since } => {
                let gone = now.saturating_duration_since(since);
                if gone >= FADE {
                    self.phase = Phase::Gone(Why::Press);
                    return None;
                }
                Some(1.0 - gone.as_secs_f32() / FADE.as_secs_f32())
            }
            Phase::Gone(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{FADE, MISSES, Phase, SCENE_DRAWS, SCENES, State, Why};

    /// Frames that are not the start screen, the boot's black ones among
    /// them, never show the logo for good, and presses before it are not
    /// counted.
    #[test]
    fn waits_for_the_start_screen() {
        let mut state = State::new();
        let now = Instant::now();
        for _ in 0..100 {
            assert!(!state.looked(false, 0));
        }
        state.pressed(3, now);
        assert_eq!(state.phase(), Phase::Armed);
        assert!(state.looked(true, 3));
        assert!(!state.looked(true, 3));
        state.pressed(3, now);
        assert_eq!(state.phase(), Phase::Shown { presses: 3 });
    }

    /// A press once it shows fades the logo out over 150 ms, after which it
    /// is gone and stays gone whatever the card sees.
    #[test]
    fn fades_out_after_a_press() {
        let mut state = State::new();
        let start = Instant::now();
        state.looked(true, 0);
        assert_eq!(state.fade(start), Some(1.0));
        state.pressed(1, start);
        let mut last = 1.0;
        for step in 1..15 {
            let fade = state
                .fade(start + Duration::from_millis(step * 10))
                .unwrap();
            assert!(fade < last && fade > 0.0);
            last = fade;
        }
        assert_eq!(state.fade(start + FADE), None);
        assert_eq!(state.phase(), Phase::Gone(Why::Press));
        assert!(!state.looked(true, 1));
        state.drew(SCENE_DRAWS * 10);
        assert_eq!(state.fade(start + FADE * 10), None);
    }

    /// Five frames that are not the start screen in a row are let pass; the
    /// sixth frees the logo.
    #[test]
    fn gives_up_when_the_picture_changes() {
        let mut state = State::new();
        state.looked(true, 0);
        for _ in 0..3 {
            for _ in 0..MISSES - 1 {
                state.looked(false, 0);
            }
            state.looked(true, 0);
        }
        assert_eq!(state.phase(), Phase::Shown { presses: 0 });
        for _ in 0..MISSES {
            state.looked(false, 0);
        }
        assert_eq!(state.phase(), Phase::Gone(Why::Picture));
    }

    /// The game's world stops the look only when the start screen never
    /// showed, and only after a run of such frames.
    #[test]
    fn stops_looking_in_the_world() {
        let mut state = State::new();
        for _ in 0..SCENES - 1 {
            state.drew(SCENE_DRAWS);
        }
        state.drew(7);
        for _ in 0..SCENES - 1 {
            state.drew(SCENE_DRAWS * 20);
        }
        assert_eq!(state.phase(), Phase::Armed);
        state.drew(SCENE_DRAWS);
        assert_eq!(state.phase(), Phase::Gone(Why::Scene));
        let mut seen = State::new();
        seen.looked(true, 0);
        for _ in 0..SCENES * 2 {
            seen.drew(SCENE_DRAWS * 20);
        }
        assert_eq!(seen.phase(), Phase::Shown { presses: 0 });
    }
}
