//! A PlayStation pad's pictures of the game's controller icons, shown
//! while one is in use, in the style of the game's own: white faces in the
//! game's black ring, marks in black. The face buttons keep the game's
//! disc and show a cross, a circle, a square or a triangle; the shoulders
//! and triggers are near-square tags reading L1, R1, L2 and R2; the stick
//! presses are discs reading L3 and R3; View is the touchpad and Menu the
//! Options button, as a PlayStation pad's own buttons stand in for them;
//! the d-pad is four arrows apart, white where a direction is asked for
//! and grey elsewhere. A stick's directions keep the game's picture, as
//! both pads draw them alike.

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, SQRT_2, TAU};

use ravana_input::action::Control;
use ravana_input::icon;

use crate::art::{Ink, MIDDLE, RING};
use crate::layout::{self, Glyphs};
use crate::legend::Row;
use crate::outline::{At, Edge, Outline, Rect, arc, round_rect};

/// The game's icons a PlayStation pad pictures its own way: the d-pad's,
/// the stick presses, the face buttons, the shoulders and triggers, Menu
/// and View.
pub(crate) const REDRAWN: [i32; 20] = [
    4, 5, 6, 7, 8, 9, 10, 11, 16, 25, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39,
];

/// The radius of the game's disc, its ring included.
const DISC: f64 = 30.5;

/// The cross: the side of the square it fills, and its bars' width.
const CROSS: (f64, f64) = (35.0, 6.5);

/// The circle: its width, and its line's.
const CIRCLE: (f64, f64) = (39.0, 5.75);

/// The square: its side, and its line's width.
const SQUARE: (f64, f64) = (34.0, 5.5);

/// The triangle: its width, and its line's.
const TRIANGLE: (f64, f64) = (41.5, 6.5);

/// The triangle's height against its width.
const TALL: f64 = 0.9;

/// How far the triangle's bounds stand above the middle, so that it looks
/// centred: its weight sits low in them.
const LIFT: f64 = 4.0;

/// A tag: its width, its height, and its corners' radius.
const TAG: (f64, f64, f64) = (50.0, 42.0, 8.5);

/// The cap height of the two characters on a tag or a stick's disc.
const PAIR_CAP: f64 = 20.0;

/// How much of a face's width its lettering may take.
const LETTERING: f64 = 0.8;

/// The touchpad: the width of its top edge and of its bottom one, its
/// height, and how far its bottom edge bows down.
const TOUCHPAD: [f64; 4] = [60.0, 50.0, 25.0, 3.0];

/// The Options button's three bars: their width, thickness and the gap
/// between two.
const BARS: [f64; 3] = [28.0, 8.0, 3.0];

/// The Options button's pill under the bars: its width and height, and
/// the gap above it.
const PILL: [f64; 3] = [20.0, 26.0, 4.0];

/// A d-pad arrow: how far it reaches from the middle, its width, and the
/// gap from the middle to its point.
const ARROW: [f64; 3] = [28.5, 18.0, 4.0];

/// The ring of the small parts: the Options button's and the d-pad's.
const THIN: f64 = 2.0;

/// The d-pad's directions, in the order the game draws them.
const DIRECTIONS: [Control; 4] = [Control::Up, Control::Down, Control::Left, Control::Right];

/// The d-pad's icon that asks for no direction.
const NEUTRAL: i32 = 8;

/// A face button's mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// The cross, for A.
    Cross,
    /// The circle, for B.
    Circle,
    /// The square, for X.
    Square,
    /// The triangle, for Y.
    Triangle,
}

/// A circle about `centre` of `radius`; clockwise.
fn circle(centre: At, radius: f64) -> Outline {
    let start = [centre[0] + radius, centre[1]];
    let mut edges = arc(centre, radius, 0.0, TAU);
    if let Some(Edge::Quad(control, _)) = edges.pop() {
        edges.push(Edge::Quad(control, start));
    }
    Outline { start, edges }
}

/// Adds a part to `ink`: `outer` black down to its `face`, the face white,
/// or grey when `grey`, with `marks` cut out of it and drawn black.
fn part(ink: &mut Ink, outer: Outline, face: Outline, marks: Vec<Outline>, grey: bool) {
    ink.black.push(outer);
    ink.black.push(face.reversed());
    let fill = if grey { &mut ink.grey } else { &mut ink.white };
    fill.push(face);
    fill.extend(marks.iter().map(Outline::reversed));
    ink.black.extend(marks);
}

/// The cross: two bars `bar` wide at right angles, turned an eighth of a
/// turn, filling a square `span` across about the middle; clockwise.
fn cross(span: f64, bar: f64) -> Outline {
    let half = bar / 2.0;
    let reach = span * FRAC_1_SQRT_2 - half;
    let at = |angle: f64, along: f64, across: f64| {
        let (sin, cos) = angle.sin_cos();
        [
            MIDDLE[0] + along * cos - across * sin,
            MIDDLE[1] + along * sin + across * cos,
        ]
    };
    let mut points = Vec::with_capacity(12);
    for quarter in 0..4 {
        let arm = (f64::from(quarter) - 0.5) * FRAC_PI_2;
        points.push(at(arm, reach, -half));
        points.push(at(arm, reach, half));
        points.push(at(arm + FRAC_PI_4, half * SQRT_2, 0.0));
    }
    Outline::polygon(&points)
}

/// A square `side` across about the middle; clockwise.
fn square(side: f64) -> Outline {
    let half = side / 2.0;
    let [x, y] = MIDDLE;
    Outline::polygon(&[
        [x - half, y - half],
        [x + half, y - half],
        [x + half, y + half],
        [x - half, y + half],
    ])
}

/// The corners of a triangle pointing up, `width` across and [`TALL`] of
/// that high, its bounds [`LIFT`] above the middle; clockwise.
fn triangle(width: f64) -> [At; 3] {
    let height = width * TALL;
    let [x, y] = [MIDDLE[0], MIDDLE[1] - LIFT];
    [
        [x, y - height / 2.0],
        [x + width / 2.0, y + height / 2.0],
        [x - width / 2.0, y + height / 2.0],
    ]
}

/// `corners` drawn in by `by` on every side: scaled about the centre of
/// the circle inside them.
fn drawn_in(corners: [At; 3], by: f64) -> [At; 3] {
    let length = |from: At, to: At| (from[0] - to[0]).hypot(from[1] - to[1]);
    let facing = [0, 1, 2].map(|at| length(corners[(at + 1) % 3], corners[(at + 2) % 3]));
    let perimeter: f64 = facing.iter().sum();
    let inradius = Outline::polygon(&corners).turning().abs() / perimeter;
    let centre =
        [0, 1].map(|axis| (0..3).map(|at| facing[at] * corners[at][axis]).sum::<f64>() / perimeter);
    let scale = 1.0 - by / inradius;
    corners.map(|corner| [0, 1].map(|axis| centre[axis] + (corner[axis] - centre[axis]) * scale))
}

/// The outlines of `mark` about the middle: outer contours clockwise,
/// holes the other way.
fn marked(mark: Mark) -> Vec<Outline> {
    match mark {
        Mark::Cross => vec![cross(CROSS.0, CROSS.1)],
        Mark::Circle => {
            let radius = CIRCLE.0 / 2.0;
            vec![
                circle(MIDDLE, radius),
                circle(MIDDLE, radius - CIRCLE.1).reversed(),
            ]
        }
        Mark::Square => vec![
            square(SQUARE.0),
            square(SQUARE.0 - 2.0 * SQUARE.1).reversed(),
        ],
        Mark::Triangle => {
            let corners = triangle(TRIANGLE.0);
            vec![
                Outline::polygon(&corners),
                Outline::polygon(&drawn_in(corners, TRIANGLE.1)).reversed(),
            ]
        }
    }
}

/// A face button: the game's disc with `mark` on it.
fn face(mark: Mark) -> Ink {
    let mut ink = Ink::default();
    let outer = circle(MIDDLE, DISC);
    part(
        &mut ink,
        outer,
        circle(MIDDLE, DISC - RING),
        marked(mark),
        false,
    );
    ink
}

/// `text` set black about the middle at [`PAIR_CAP`], narrowed to fit a
/// face `width` across; `None` when the font lacks a character.
fn lettering(glyphs: &dyn Glyphs, text: &'static str, width: f64) -> Option<Vec<Outline>> {
    let row = Row {
        text,
        cap: PAIR_CAP,
    };
    layout::text(glyphs, &[row], MIDDLE, 1.0, width * LETTERING)
}

/// A shoulder's or a trigger's tag reading `text`.
fn tag(glyphs: &dyn Glyphs, text: &'static str) -> Option<Ink> {
    let (width, height, radius) = TAG;
    let rect = Rect::around(MIDDLE, width, height);
    let inside = rect.inset(RING, RING, RING);
    let letters = lettering(glyphs, text, inside.width())?;
    let mut ink = Ink::default();
    let (outer, face) = (round_rect(rect, radius), round_rect(inside, radius - RING));
    part(&mut ink, outer, face, letters, false);
    Some(ink)
}

/// A stick press: the game's disc reading `text`.
fn press_disc(glyphs: &dyn Glyphs, text: &'static str) -> Option<Ink> {
    let letters = lettering(glyphs, text, 2.0 * (DISC - RING))?;
    let mut ink = Ink::default();
    let outer = circle(MIDDLE, DISC);
    part(&mut ink, outer, circle(MIDDLE, DISC - RING), letters, false);
    Some(ink)
}

/// The touchpad about the middle, drawn in by `by` on every side: wider at
/// the top, its bottom edge bowed; clockwise.
fn touchpad(by: f64) -> Outline {
    let [top_width, bottom_width, height, bow] = TOUCHPAD;
    let slope = (top_width - bottom_width) / 2.0 / height;
    let shift = by * slope.hypot(1.0);
    let rim = MIDDLE[1] - height / 2.0;
    let (top, bottom) = (rim + by, rim + height - by);
    let half = |y: f64| top_width / 2.0 - shift - slope * (y - rim);
    let (upper, lower) = (half(top), half(bottom));
    let x = MIDDLE[0];
    Outline {
        start: [x - upper, top],
        edges: vec![
            Edge::Line([x + upper, top]),
            Edge::Line([x + lower, bottom]),
            Edge::Quad([x, bottom + 2.0 * bow], [x - lower, bottom]),
            Edge::Line([x - upper, top]),
        ],
    }
}

/// View, as the touchpad.
fn view() -> Ink {
    let mut ink = Ink::default();
    part(&mut ink, touchpad(0.0), touchpad(RING), Vec::new(), false);
    ink
}

/// Menu, as the Options button: three bars over an upright pill.
fn options() -> Ink {
    let [width, thickness, gap] = BARS;
    let [pill_width, pill_height, above] = PILL;
    let total = 3.0 * thickness + 2.0 * gap + above + pill_height;
    let left = MIDDLE[0] - width / 2.0;
    let mut top = MIDDLE[1] - total / 2.0;
    let mut ink = Ink::default();
    for _ in 0..3 {
        let bar = Rect::new(left, top, left + width, top + thickness);
        let inside = bar.inset(THIN, THIN, THIN);
        part(
            &mut ink,
            round_rect(bar, THIN),
            round_rect(inside, 0.0),
            Vec::new(),
            false,
        );
        top += thickness + gap;
    }
    top += above - gap;
    let pill = Rect::around(
        [MIDDLE[0], top + pill_height / 2.0],
        pill_width,
        pill_height,
    );
    let round = pill_width / 2.0;
    let inside = pill.inset(THIN, THIN, THIN);
    part(
        &mut ink,
        round_rect(pill, round),
        round_rect(inside, round - THIN),
        Vec::new(),
        false,
    );
    ink
}

/// The corners of the d-pad's up arrow, drawn in by `by` on every side:
/// an arm whose point faces the middle; clockwise.
fn arrow(by: f64) -> [At; 5] {
    let [reach, width, gap] = ARROW;
    let half = width / 2.0 - by;
    let [x, y] = MIDDLE;
    let point = y - gap - by * SQRT_2;
    let shoulder = point - half;
    let end = y - reach + by;
    [
        [x - half, end],
        [x + half, end],
        [x + half, shoulder],
        [x, point],
        [x - half, shoulder],
    ]
}

/// `at` turned about the middle from up to `direction`, one of
/// [`DIRECTIONS`] by its place.
fn turned([x, y]: At, direction: usize) -> At {
    let [dx, dy] = [x - MIDDLE[0], y - MIDDLE[1]];
    let [u, v] = match direction {
        1 => [-dx, -dy],
        2 => [dy, -dx],
        3 => [-dy, dx],
        _ => [dx, dy],
    };
    [MIDDLE[0] + u, MIDDLE[1] + v]
}

/// The d-pad of icon `number`: its four arrows apart, white where the icon
/// asks for the direction and grey elsewhere; `None` for an icon not the
/// d-pad's.
fn dpad(number: i32) -> Option<Ink> {
    let controls = icon::controls(number)?;
    if !controls.iter().all(|control| DIRECTIONS.contains(control)) {
        return None;
    }
    let mut ink = Ink::default();
    for (direction, control) in DIRECTIONS.iter().enumerate() {
        let asked = number != NEUTRAL && controls.contains(control);
        let corners = |by: f64| arrow(by).map(|corner| turned(corner, direction));
        let (outer, face) = (
            Outline::polygon(&corners(0.0)),
            Outline::polygon(&corners(THIN)),
        );
        part(&mut ink, outer, face, Vec::new(), !asked);
    }
    Some(ink)
}

/// The PlayStation picture of the game's icon `number`, its lettering set
/// in `glyphs`; `None` for an icon both pads picture alike, or lettering
/// the font lacks.
#[must_use]
pub(crate) fn draw(glyphs: &dyn Glyphs, number: i32) -> Option<Ink> {
    let one = match icon::controls(number)? {
        [control] => Some(*control),
        _ => None,
    };
    match one {
        Some(Control::A) => Some(face(Mark::Cross)),
        Some(Control::B) => Some(face(Mark::Circle)),
        Some(Control::X) => Some(face(Mark::Square)),
        Some(Control::Y) => Some(face(Mark::Triangle)),
        Some(Control::LeftShoulder) => tag(glyphs, "L1"),
        Some(Control::RightShoulder) => tag(glyphs, "R1"),
        Some(Control::LeftTrigger) => tag(glyphs, "L2"),
        Some(Control::RightTrigger) => tag(glyphs, "R2"),
        Some(Control::LeftStickPress) => press_disc(glyphs, "L3"),
        Some(Control::RightStickPress) => press_disc(glyphs, "R3"),
        Some(Control::Menu) => Some(options()),
        Some(Control::View) => Some(view()),
        _ => dpad(number),
    }
}

#[cfg(test)]
mod tests {
    use super::{Mark, REDRAWN, draw, marked};
    use crate::art::{Ink, MIDDLE};
    use crate::layout::tests::Squares;
    use ravana_input::icon::ICONS;

    /// The furthest any outline of `ink` reaches from the middle.
    fn reach(ink: &Ink) -> f64 {
        ink.outlines()
            .flat_map(|outline| outline.trace(16))
            .map(|[x, y]| (x - MIDDLE[0]).hypot(y - MIDDLE[1]))
            .fold(0.0, f64::max)
    }

    /// Every icon a PlayStation pad pictures its own way is drawn inside
    /// the cell and clear of the hold ring, and no other is.
    #[test]
    fn draws_its_icons_inside_the_hold_ring() {
        for number in ICONS {
            let ink = draw(&Squares, number);
            assert_eq!(ink.is_some(), REDRAWN.contains(&number), "{number}");
            let Some(ink) = ink else {
                continue;
            };
            assert!(!ink.black.is_empty(), "{number}");
            assert!(!ink.white.is_empty() || !ink.grey.is_empty(), "{number}");
            assert!(reach(&ink) <= 33.5, "{number} reaches {}", reach(&ink));
            for outline in ink.outlines() {
                for [x, y] in outline.trace(16) {
                    assert!(
                        (0.0..=64.0).contains(&x) && (0.0..=64.0).contains(&y),
                        "{number}"
                    );
                }
            }
        }
        assert_eq!(draw(&Squares, 3), None);
    }

    /// Each mark's outer contour runs clockwise and its hole the other way,
    /// the hole inside it.
    #[test]
    fn marks_turn_the_right_way() {
        for mark in [Mark::Cross, Mark::Circle, Mark::Square, Mark::Triangle] {
            let outlines = marked(mark);
            assert!(outlines[0].turning() > 0.0, "{mark:?}");
            for hole in &outlines[1..] {
                assert!(hole.turning() < 0.0, "{mark:?}");
                assert!(hole.turning().abs() < outlines[0].turning(), "{mark:?}");
            }
        }
        assert_eq!(marked(Mark::Cross)[0].edges.len(), 12);
    }

    /// The d-pad's arrows are white where the icon asks for a direction and
    /// grey elsewhere: all grey for the pad at rest, all white for the
    /// whole pad, one white for one direction.
    #[test]
    fn the_dpad_asks_with_white() {
        let whites = |number: i32| draw(&Squares, number).unwrap().white.len();
        assert_eq!(draw(&Squares, 8).unwrap().grey.len(), 4);
        assert_eq!(whites(8), 0);
        assert_eq!(whites(9), 4);
        assert_eq!(whites(4), 1);
        assert_eq!(whites(10), 2);
    }
}
