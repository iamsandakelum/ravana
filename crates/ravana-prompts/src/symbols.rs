//! The signs keyboards print, drawn as outlines at the size of a full cap's
//! single letter and centred on the origin: heavy arrows, Enter's arrow
//! down and left, Shift's hollow arrow, Backspace's long arrow, Tab's two
//! arrows to their stops and Caps Lock's hollow arrow over a bar. Outer
//! contours run clockwise on screen and holes the other way.

use crate::legend::Symbol;
use crate::outline::{At, Outline, bounds};

/// The weight of a solid arrow's stem.
const STEM: f64 = 5.5;

/// The weight of a hollow arrow's line.
const LINE: f64 = 3.0;

/// `outline` running clockwise on screen.
fn clockwise(outline: Outline) -> Outline {
    if outline.turning() < 0.0 {
        outline.reversed()
    } else {
        outline
    }
}

/// `outline` running anticlockwise on screen, as a hole.
fn anticlockwise(outline: Outline) -> Outline {
    clockwise(outline).reversed()
}

/// The polygon through `points`, every corner moved `by` inward along
/// its mitre; the polygon must run clockwise on screen.
fn inset(points: &[At], by: f64) -> Vec<At> {
    let count = points.len();
    let normal = |from: At, to: At| {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let length = dx.hypot(dy).max(f64::EPSILON);
        [-dy / length, dx / length]
    };
    (0..count)
        .map(|index| {
            let previous = points[(index + count - 1) % count];
            let here = points[index];
            let next = points[(index + 1) % count];
            let (a, b) = (normal(previous, here), normal(here, next));
            let along = by / (1.0 + a[0] * b[0] + a[1] * b[1]).max(0.05);
            [
                here[0] + (a[0] + b[0]) * along,
                here[1] + (a[1] + b[1]) * along,
            ]
        })
        .collect()
}

/// A solid polygon and, inside it, the same polygon inset by [`LINE`]
/// as a hole: the polygon drawn as a line.
fn hollow(points: &[At]) -> Vec<Outline> {
    let outer = clockwise(Outline::polygon(points));
    let mut corners: Vec<At> = std::iter::once(outer.start)
        .chain(outer.edges.iter().map(|edge| edge.end()))
        .collect();
    corners.pop();
    let inner = Outline::polygon(&inset(&corners, LINE));
    vec![outer, anticlockwise(inner)]
}

/// An arrow pointing up, centred on the origin.
fn arrow_up() -> Vec<At> {
    vec![
        [0.0, -12.5],
        [10.5, -1.5],
        [STEM / 2.0, -1.5],
        [STEM / 2.0, 12.5],
        [-STEM / 2.0, 12.5],
        [-STEM / 2.0, -1.5],
        [-10.5, -1.5],
    ]
}

/// `points` moved by `map`, as one solid outline.
fn solid(points: &[At], map: impl Fn(At) -> At) -> Outline {
    let moved: Vec<At> = points.iter().map(|&point| map(point)).collect();
    clockwise(Outline::polygon(&moved))
}

/// Enter's arrow: down the right, then left to a head.
fn enter() -> Vec<Outline> {
    let (right, bottom) = (11.0, 6.5);
    let top = -11.0;
    let base = -4.0;
    let middle = bottom - STEM / 2.0;
    vec![solid(
        &[
            [right - STEM, top],
            [right, top],
            [right, bottom],
            [base, bottom],
            [base, middle + 9.0],
            [-13.0, middle],
            [base, middle - 9.0],
            [base, bottom - STEM],
            [right - STEM, bottom - STEM],
        ],
        |point| point,
    )]
}

/// Backspace's long arrow to the left.
fn backspace() -> Vec<Outline> {
    let half = STEM / 2.0;
    vec![solid(
        &[
            [-13.5, 0.0],
            [-3.5, -9.5],
            [-3.5, -half],
            [13.5, -half],
            [13.5, half],
            [-3.5, half],
            [-3.5, 9.5],
        ],
        |point| point,
    )]
}

/// Tab's arrow left to a stop, over its arrow right to a stop.
fn tab() -> Vec<Outline> {
    let half = 1.6;
    let row = -7.0;
    let head = 5.0;
    let top_arrow = [
        [-9.0, row],
        [-2.0, row - head],
        [-2.0, row - half],
        [13.5, row - half],
        [13.5, row + half],
        [-2.0, row + half],
        [-2.0, row + head],
    ];
    let top_stop = [
        [-13.5, row - head],
        [-10.5, row - head],
        [-10.5, row + head],
        [-13.5, row + head],
    ];
    let turn = |[x, y]: At| [-x, -y];
    vec![
        solid(&top_arrow, |point| point),
        solid(&top_stop, |point| point),
        solid(&top_arrow, turn),
        solid(&top_stop, turn),
    ]
}

/// Shift's hollow arrow.
fn shift() -> Vec<Outline> {
    hollow(&[
        [0.0, -13.0],
        [12.5, 0.0],
        [5.5, 0.0],
        [5.5, 12.5],
        [-5.5, 12.5],
        [-5.5, 0.0],
        [-12.5, 0.0],
    ])
}

/// Caps Lock's hollow arrow over a bar.
fn caps_lock() -> Vec<Outline> {
    let mut outlines = hollow(&[
        [0.0, -13.0],
        [11.5, -1.5],
        [5.0, -1.5],
        [5.0, 6.0],
        [-5.0, 6.0],
        [-5.0, -1.5],
        [-11.5, -1.5],
    ]);
    outlines.push(solid(
        &[[-5.0, 9.0], [5.0, 9.0], [5.0, 13.0], [-5.0, 13.0]],
        |point| point,
    ));
    outlines
}

/// `outlines` moved so the middle of their bounds is the origin.
fn centred(outlines: Vec<Outline>) -> Vec<Outline> {
    let Some((low, high)) = bounds(&outlines) else {
        return outlines;
    };
    let middle = [
        f64::midpoint(low[0], high[0]),
        f64::midpoint(low[1], high[1]),
    ];
    outlines
        .iter()
        .map(|outline| outline.map(|[x, y]| [x - middle[0], y - middle[1]]))
        .collect()
}

/// The outlines of `symbol`, centred on the origin at a full cap's size.
#[must_use]
pub fn outlines(symbol: Symbol) -> Vec<Outline> {
    let arrow = arrow_up();
    let drawn = match symbol {
        Symbol::Up => vec![solid(&arrow, |point| point)],
        Symbol::Down => vec![solid(&arrow, |[x, y]| [x, -y])],
        Symbol::Left => vec![solid(&arrow, |[x, y]| [y, x])],
        Symbol::Right => vec![solid(&arrow, |[x, y]| [-y, x])],
        Symbol::Enter => enter(),
        Symbol::Shift => shift(),
        Symbol::Backspace => backspace(),
        Symbol::Tab => tab(),
        Symbol::CapsLock => caps_lock(),
    };
    centred(drawn)
}

#[cfg(test)]
mod tests {
    use super::outlines;
    use crate::legend::Symbol;
    use crate::outline::bounds;

    /// Every sign fits a full cap's letter box, its outer contours run
    /// clockwise and the hollow ones carry one hole.
    #[test]
    fn signs_fit_and_turn_the_right_way() {
        for symbol in [
            Symbol::Up,
            Symbol::Down,
            Symbol::Left,
            Symbol::Right,
            Symbol::Enter,
            Symbol::Shift,
            Symbol::Backspace,
            Symbol::Tab,
            Symbol::CapsLock,
        ] {
            let drawn = outlines(symbol);
            let (low, high) = bounds(&drawn).unwrap();
            assert!(high[0] - low[0] <= 28.0, "{symbol:?}");
            assert!(high[1] - low[1] <= 27.0, "{symbol:?}");
            assert!((low[0] + high[0]).abs() < 1e-9, "{symbol:?}");
            let holes = drawn
                .iter()
                .filter(|outline| outline.turning() < 0.0)
                .count();
            let expected = usize::from(matches!(symbol, Symbol::Shift | Symbol::CapsLock));
            assert_eq!(holes, expected, "{symbol:?}");
            assert!(drawn[0].turning() > 0.0, "{symbol:?}");
        }
    }

    /// The hollow arrow's hole sits inside its outline.
    #[test]
    fn hollow_arrows_have_their_hole_inside() {
        let drawn = outlines(Symbol::Shift);
        let (outer_low, outer_high) = bounds(&drawn[..1]).unwrap();
        let (inner_low, inner_high) = bounds(&drawn[1..]).unwrap();
        assert!(inner_low[0] > outer_low[0] && inner_low[1] > outer_low[1]);
        assert!(inner_high[0] < outer_high[0] && inner_high[1] < outer_high[1]);
    }
}
