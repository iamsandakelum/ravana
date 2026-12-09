//! The mouse placing a stick while a drag key is held, for the game's
//! stick puzzles: the stick starts at its centre and follows the mouse,
//! [`RANGE`] counts from the centre to the rim, and stays inside the rim,
//! so a still mouse holds the angle and a circle traced with it turns the
//! stick round. Let go, the stick centres again. Short of [`REST`] the
//! stick stays centred; past it, its length is lifted past the game's dead
//! zone, so a small drag already shows its direction.

use crate::action::Stick;

/// Counts of the mouse from the stick's centre to its rim: about half an
/// inch at 800 counts an inch.
pub(crate) const RANGE: f32 = 400.0;

/// The game's dead zone of a stick, which a drag's length is lifted past.
const DEAD_ZONE: f32 = 0.24;

/// The length below which a drag leaves the stick centred.
const REST: f32 = 0.02;

/// A drag in progress: the stick it moves and where the mouse placed it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Drag {
    /// The stick, and its place, right and up, inside the unit circle.
    held: Option<(Stick, (f32, f32))>,
}

impl Drag {
    /// Moves the drag of `stick` by the mouse's `motion`, right and down; a
    /// drag of another stick, or none, starts at the centre. The stick's
    /// place as the game is given it, right and up.
    pub(crate) fn step(&mut self, stick: Stick, (dx, dy): (i32, i32)) -> (f32, f32) {
        let start = match self.held {
            Some((held, at)) if held == stick => at,
            _ => (0.0, 0.0),
        };
        let at = inside_rim(start.0 + counts(dx) / RANGE, start.1 - counts(dy) / RANGE);
        self.held = Some((stick, at));
        lifted(at)
    }

    /// Ends the drag: the stick centres.
    pub(crate) fn release(&mut self) {
        self.held = None;
    }
}

/// `(x, y)` brought onto the rim when past it.
fn inside_rim(x: f32, y: f32) -> (f32, f32) {
    let length = x.hypot(y);
    if length > 1.0 {
        (x / length, y / length)
    } else {
        (x, y)
    }
}

/// The place `(x, y)` as the game is given it: centred short of [`REST`],
/// else its direction kept and its length lifted past [`DEAD_ZONE`].
fn lifted((x, y): (f32, f32)) -> (f32, f32) {
    let length = x.hypot(y);
    if length < REST {
        return (0.0, 0.0);
    }
    let out = (1.0 - DEAD_ZONE).mul_add(length.min(1.0), DEAD_ZONE);
    (x / length * out, y / length * out)
}

/// A count of motion as a float.
#[expect(clippy::cast_precision_loss, reason = "counts of one step")]
fn counts(value: i32) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::{DEAD_ZONE, Drag};
    use crate::action::Stick;

    /// Whether `a` and `b` are the same place to a millionth.
    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    /// A drag starts at the centre and follows the mouse: half the range
    /// right pushes the stick right past the dead zone, the mouse up pushes
    /// it up, and a still mouse keeps it where it is.
    #[test]
    fn the_stick_follows_the_mouse() {
        let mut drag = Drag::default();
        let half = drag.step(Stick::Right, (200, 0));
        assert!(
            near(half, (DEAD_ZONE + (1.0 - DEAD_ZONE) * 0.5, 0.0)),
            "{half:?}"
        );
        let still = drag.step(Stick::Right, (0, 0));
        assert!(near(still, half), "{still:?}");
        let up = drag.step(Stick::Right, (-200, -400));
        assert!(near(up, (0.0, 1.0)), "{up:?}");
    }

    /// The stick never passes its rim: a circle traced with the mouse turns
    /// it round the rim.
    #[test]
    fn the_stick_stays_inside_its_rim() {
        let mut drag = Drag::default();
        let far = drag.step(Stick::Right, (4_000, 0));
        assert!(near(far, (1.0, 0.0)), "{far:?}");
        let turned = drag.step(Stick::Right, (-400, -400));
        assert!(near(turned, (0.0, 1.0)), "{turned:?}");
    }

    /// A drag shorter than the rest leaves the stick centred; letting go
    /// centres it, and a drag of the other stick starts at the centre.
    #[test]
    fn short_drags_and_releases_centre_the_stick() {
        let mut drag = Drag::default();
        assert_eq!(drag.step(Stick::Left, (4, 0)), (0.0, 0.0));
        let _ = drag.step(Stick::Left, (400, 0));
        drag.release();
        assert_eq!(drag.step(Stick::Left, (0, 0)), (0.0, 0.0));
        let _ = drag.step(Stick::Left, (400, 0));
        let other = drag.step(Stick::Right, (0, 0));
        assert_eq!(other, (0.0, 0.0));
    }
}
