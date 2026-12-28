//! The pool cue's stroke on the left button, while the game reads the
//! stroke on the left stick's up and down (`RAVANA_CUE_STROKE`, on unless
//! 0): holding the button pulls the stick back, further the longer it is
//! held, all the way after 1.2 seconds, and letting it go pushes the stick
//! all the way forward for 0.15 seconds, as a pad's stroke does, where the
//! game showed W and S for it.

use crate::context::Micros;

/// How long the button is held for the stick to be pulled all the way
/// back.
const PULL: Micros = 1_200_000;

/// How long the stick is pushed forward once the button goes up.
const STRIKE: Micros = 150_000;

/// Where a stroke stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stroke {
    /// No stroke.
    #[default]
    Idle,
    /// The button held since then, the stick pulled back.
    Pulling(Micros),
    /// The stick pushed forward until then.
    Striking(Micros),
}

impl Stroke {
    /// The stroke at `now` from `self`, the game reading the stroke, `on`,
    /// and the left button `held`, with the left stick's push up it gives,
    /// none while no stroke runs: a stroke starts as the button is held
    /// with the stroke read, ends without striking if the game stops
    /// reading it, and strikes as the button goes up.
    #[must_use]
    pub fn step(self, on: bool, held: bool, now: Micros) -> (Self, Option<f32>) {
        let next = match self {
            Self::Idle if on && held => Self::Pulling(now),
            Self::Pulling(_) if !on => Self::Idle,
            Self::Pulling(_) if !held => Self::Striking(now + STRIKE),
            Self::Striking(until) if now >= until => Self::Idle,
            other => other,
        };
        let push = match next {
            Self::Idle => None,
            Self::Pulling(since) => {
                let held_for = now.saturating_sub(since).min(PULL);
                let thousandths = u16::try_from(held_for * 1000 / PULL).unwrap_or(1000);
                Some(-f32::from(thousandths) / 1000.0)
            }
            Self::Striking(_) => Some(1.0),
        };
        (next, push)
    }
}

#[cfg(test)]
mod tests {
    use super::{PULL, STRIKE, Stroke};

    /// Holding the button pulls the stick back over the pull's time, no
    /// further than all the way, and letting it go pushes it forward for
    /// the strike's time.
    #[test]
    fn held_pulls_and_let_go_strikes() {
        let (stroke, push) = Stroke::Idle.step(true, true, 1_000);
        assert_eq!(stroke, Stroke::Pulling(1_000));
        assert_eq!(push, Some(-0.0));
        let (stroke, push) = stroke.step(true, true, 1_000 + PULL / 2);
        assert!((push.unwrap() + 0.5).abs() < 1e-6);
        let (stroke, push) = stroke.step(true, true, 1_000 + 2 * PULL);
        assert_eq!(push, Some(-1.0));
        let up = 1_000 + 2 * PULL + 10;
        let (stroke, push) = stroke.step(true, false, up);
        assert_eq!(stroke, Stroke::Striking(up + STRIKE));
        assert_eq!(push, Some(1.0));
        let (stroke, push) = stroke.step(true, false, up + STRIKE);
        assert_eq!(stroke, Stroke::Idle);
        assert_eq!(push, None);
    }

    /// No stroke starts while the game reads none, and one the game stops
    /// reading ends without striking.
    #[test]
    fn only_while_read() {
        assert_eq!(Stroke::Idle.step(false, true, 5), (Stroke::Idle, None));
        let (stroke, _) = Stroke::Idle.step(true, true, 5);
        assert_eq!(stroke.step(false, true, 10), (Stroke::Idle, None));
    }
}
