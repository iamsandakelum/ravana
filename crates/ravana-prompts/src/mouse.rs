//! The mouse, in the style of the game's own icons: a white body with the
//! game's black ring, its two buttons and wheel parted by black, and what
//! a prompt asks for filled black, with a mark on the body for the wheel's
//! direction or a side button's number. Drawn in the full 64-unit cell.

use std::f64::consts::PI;

use crate::layout::Glyphs;
use crate::legend::{Mouse, Row};
use crate::outline::{At, Edge, Outline, Rect, arc, round_rect};

/// The body's bounds.
pub const BODY: Rect = Rect::new(14.0, 3.0, 50.0, 61.0);

/// The ring's weight, the game's.
const RING: f64 = 3.0;

/// Where the buttons end.
const BUTTONS_END: f64 = 26.0;

/// Where the lower body starts.
const LOWER: f64 = 29.0;

/// The left and right of the black spine the wheel sits in.
const SPINE: (f64, f64) = (27.5, 36.5);

/// The wheel.
const WHEEL: Rect = Rect::new(30.0, 10.0, 34.0, 22.0);

/// Where a mark sits on the lower body.
const MARK: At = [32.0, 43.5];

/// The parts of the mouse.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    /// Its silhouette.
    pub outer: Outline,
    /// Its white pieces: the buttons, the wheel and the lower body, less
    /// whatever is pressed.
    pub pieces: Vec<Outline>,
    /// Black marks on the lower body.
    pub marks: Vec<Outline>,
}

impl Parts {
    /// The black of it: the silhouette with the white pieces cut out, and
    /// the marks.
    #[must_use]
    pub fn black(&self) -> Vec<Outline> {
        let mut black = vec![self.outer.clone()];
        black.extend(self.pieces.iter().map(Outline::reversed));
        black.extend(self.marks.iter().cloned());
        black
    }

    /// The white of it: the pieces with the marks cut out.
    #[must_use]
    pub fn white(&self) -> Vec<Outline> {
        let mut white = self.pieces.clone();
        white.extend(self.marks.iter().map(Outline::reversed));
        white
    }

    /// Every outline moved by `map`, which must keep the way they turn.
    #[must_use]
    pub fn map(&self, map: impl Fn(At) -> At + Copy) -> Self {
        Self {
            outer: self.outer.map(map),
            pieces: self.pieces.iter().map(|piece| piece.map(map)).collect(),
            marks: self.marks.iter().map(|mark| mark.map(map)).collect(),
        }
    }
}

/// The inner circles' radius: the body's less the ring.
fn inner_radius() -> f64 {
    BODY.width() / 2.0 - RING
}

/// The left button, up to the spine.
fn left_button() -> Outline {
    let radius = inner_radius();
    let centre = [BODY.centre()[0], BODY.top + BODY.width() / 2.0];
    let left = BODY.left + RING;
    let end = PI + ((centre[0] - SPINE.0) / radius).acos();
    let mut edges = vec![Edge::Line([left, centre[1]])];
    edges.extend(arc(centre, radius, PI, end));
    edges.push(Edge::Line([SPINE.0, BUTTONS_END]));
    edges.push(Edge::Line([left, BUTTONS_END]));
    Outline {
        start: [left, BUTTONS_END],
        edges,
    }
}

/// The right button, from the spine.
fn right_button() -> Outline {
    let radius = inner_radius();
    let centre = [BODY.centre()[0], BODY.top + BODY.width() / 2.0];
    let right = BODY.right - RING;
    let start = 2.0 * PI - ((SPINE.1 - centre[0]) / radius).acos();
    let top = [
        centre[0] + radius * start.cos(),
        centre[1] + radius * start.sin(),
    ];
    let mut edges = vec![Edge::Line(top)];
    edges.extend(arc(centre, radius, start, 2.0 * PI));
    edges.push(Edge::Line([right, BUTTONS_END]));
    edges.push(Edge::Line([SPINE.1, BUTTONS_END]));
    Outline {
        start: [SPINE.1, BUTTONS_END],
        edges,
    }
}

/// The lower body.
fn lower() -> Outline {
    let radius = inner_radius();
    let centre = [BODY.centre()[0], BODY.bottom - BODY.width() / 2.0];
    let (left, right) = (BODY.left + RING, BODY.right - RING);
    let mut edges = vec![Edge::Line([right, LOWER]), Edge::Line([right, centre[1]])];
    edges.extend(arc(centre, radius, 0.0, PI));
    edges.push(Edge::Line([left, LOWER]));
    Outline {
        start: [left, LOWER],
        edges,
    }
}

/// A triangle pointing along `direction`, about `at`, `size` times the
/// size of a lone one.
fn pointer(direction: At, at: At, size: f64) -> Outline {
    let [dx, dy] = direction;
    let tip = [at[0] + dx * 5.5 * size, at[1] + dy * 5.5 * size];
    let back = [at[0] - dx * 4.0 * size, at[1] - dy * 4.0 * size];
    let across = [-dy * 6.5 * size, dx * 6.5 * size];
    let outline = Outline::polygon(&[
        tip,
        [back[0] + across[0], back[1] + across[1]],
        [back[0] - across[0], back[1] - across[1]],
    ]);
    if outline.turning() < 0.0 {
        outline.reversed()
    } else {
        outline
    }
}

/// The way a wheel move points; `None` for anything else.
fn wheel_way(pressed: Mouse) -> Option<At> {
    match pressed {
        Mouse::WheelUp => Some([0.0, -1.0]),
        Mouse::WheelDown => Some([0.0, 1.0]),
        Mouse::WheelLeft => Some([-1.0, 0.0]),
        Mouse::WheelRight => Some([1.0, 0.0]),
        Mouse::Button(_) | Mouse::Motion => None,
    }
}

/// The mouse with `pressed` shown.
///
/// See [`parts_for`].
#[must_use]
pub fn parts(pressed: Mouse, glyphs: &dyn Glyphs) -> Option<Parts> {
    parts_for(&[pressed], glyphs)
}

/// The mouse with everything in `pressed` shown: buttons and the wheel
/// filled black, a triangle on the body for each way the wheel turns, a
/// side button's number; set in `glyphs`, `None` when a number has no
/// glyph.
#[must_use]
pub fn parts_for(pressed: &[Mouse], glyphs: &dyn Glyphs) -> Option<Parts> {
    let outer = round_rect(BODY, BODY.width() / 2.0);
    let wheel = round_rect(WHEEL, WHEEL.width() / 2.0);
    let (mut left, mut right, mut middle) =
        (Some(left_button()), Some(right_button()), Some(wheel));
    let mut marks = Vec::new();
    let ways: Vec<At> = pressed.iter().filter_map(|&one| wheel_way(one)).collect();
    for &one in pressed {
        match one {
            Mouse::Button(1) => left = None,
            Mouse::Button(2) => right = None,
            Mouse::Button(3) => middle = None,
            Mouse::Button(number) if marks.is_empty() && ways.is_empty() => {
                let text = if number == 4 { "4" } else { "5" };
                let row = Row { text, cap: 14.0 };
                marks.extend(crate::layout::text(glyphs, &[row], MARK, 1.0, 20.0)?);
            }
            _ => {}
        }
    }
    if !ways.is_empty() {
        middle = None;
    }
    if let [way] = ways.as_slice() {
        marks.push(pointer(*way, MARK, 1.0));
    } else {
        for &[dx, dy] in &ways {
            let at = [MARK[0] + dx * 6.5, MARK[1] + dy * 6.5];
            marks.push(pointer([dx, dy], at, 0.62));
        }
    }
    let pieces = [left, right, middle, Some(lower())]
        .into_iter()
        .flatten()
        .collect();
    Some(Parts {
        outer,
        pieces,
        marks,
    })
}

#[cfg(test)]
mod tests {
    use super::{BODY, parts};
    use crate::layout::tests::Squares;
    use crate::legend::Mouse;
    use crate::outline::bounds;

    /// Every piece runs clockwise inside the body, and a pressed part is
    /// left black.
    #[test]
    fn pieces_sit_inside_and_pressed_parts_are_black() {
        let plain = parts(Mouse::Motion, &Squares).unwrap();
        assert_eq!(plain.pieces.len(), 4);
        for piece in &plain.pieces {
            assert!(piece.turning() > 0.0);
            let (low, high) = bounds([piece]).unwrap();
            assert!(low[0] > BODY.left && high[0] < BODY.right);
            assert!(low[1] > BODY.top && high[1] < BODY.bottom);
        }
        assert!(plain.outer.turning() > 0.0);
        for pressed in [Mouse::Button(1), Mouse::Button(2), Mouse::Button(3)] {
            assert_eq!(parts(pressed, &Squares).unwrap().pieces.len(), 3);
        }
        let wheel = parts(Mouse::WheelUp, &Squares).unwrap();
        assert_eq!((wheel.pieces.len(), wheel.marks.len()), (3, 1));
        assert!(wheel.marks[0].turning() > 0.0);
        let side = parts(Mouse::Button(4), &Squares).unwrap();
        assert_eq!(side.pieces.len(), 4);
        assert_ne!(side.marks, []);
        let corner = plain
            .outer
            .trace(16)
            .into_iter()
            .map(|[x, y]| (x - 32.0).hypot(y - 32.0))
            .fold(0.0, f64::max);
        assert!(corner <= 33.5, "{corner}");
    }
}
