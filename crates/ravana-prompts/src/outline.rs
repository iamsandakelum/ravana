//! Outlines in icon units: the 64-unit square cell the game lays every
//! prompt icon out in, x right and y down. Shapes are built here from
//! straight edges and quadratic curves, and become twips only when they
//! are written into the movie.

use std::f64::consts::FRAC_PI_4;

use ravana_formats::gfx::{Contour, Point, Segment};

/// Twips in one icon unit.
pub const TWIPS: f64 = 20.0;

/// A point in units.
pub type At = [f64; 2];

/// One edge of an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edge {
    /// A straight edge to the point.
    Line(At),
    /// A quadratic curve through its control point to its end.
    Quad(At, At),
}

impl Edge {
    /// Where it ends.
    #[must_use]
    pub const fn end(self) -> At {
        match self {
            Self::Line(to) | Self::Quad(_, to) => to,
        }
    }

    /// Its points moved by `map`.
    #[must_use]
    pub fn map(self, map: impl Fn(At) -> At) -> Self {
        match self {
            Self::Line(to) => Self::Line(map(to)),
            Self::Quad(control, to) => Self::Quad(map(control), map(to)),
        }
    }
}

/// A closed outline.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    /// Where it starts and ends.
    pub start: At,
    /// Its edges, the last ending at the start.
    pub edges: Vec<Edge>,
}

impl Outline {
    /// A polygon through `points`, closed back to the first.
    #[must_use]
    pub fn polygon(points: &[At]) -> Self {
        let start = points.first().copied().unwrap_or_default();
        let mut edges: Vec<Edge> = points.iter().skip(1).map(|&to| Edge::Line(to)).collect();
        edges.push(Edge::Line(start));
        Self { start, edges }
    }

    /// Its points moved by `map`.
    #[must_use]
    pub fn map(&self, map: impl Fn(At) -> At + Copy) -> Self {
        Self {
            start: map(self.start),
            edges: self.edges.iter().map(|edge| edge.map(map)).collect(),
        }
    }

    /// The same outline run the other way.
    #[must_use]
    pub fn reversed(&self) -> Self {
        let mut points = vec![self.start];
        points.extend(self.edges.iter().map(|edge| edge.end()));
        let mut edges = Vec::with_capacity(self.edges.len());
        for (index, edge) in self.edges.iter().enumerate().rev() {
            let to = points.get(index).copied().unwrap_or(self.start);
            edges.push(match *edge {
                Edge::Line(_) => Edge::Line(to),
                Edge::Quad(control, _) => Edge::Quad(control, to),
            });
        }
        Self {
            start: self.edges.last().map_or(self.start, |edge| edge.end()),
            edges,
        }
    }

    /// Every point it names, control points included.
    pub fn points(&self) -> impl Iterator<Item = At> + '_ {
        std::iter::once(self.start).chain(self.edges.iter().flat_map(|edge| match *edge {
            Edge::Line(to) => [to, to],
            Edge::Quad(control, to) => [control, to],
        }))
    }

    /// Points along it, `steps` to each curve, ends included.
    #[must_use]
    pub fn trace(&self, steps: u32) -> Vec<At> {
        let mut points = vec![self.start];
        let mut from = self.start;
        for edge in &self.edges {
            match *edge {
                Edge::Line(to) => points.push(to),
                Edge::Quad(control, to) => {
                    for step in 1..=steps {
                        let t = f64::from(step) / f64::from(steps);
                        let u = 1.0 - t;
                        let along = |axis: usize| {
                            u * u * from[axis] + 2.0 * u * t * control[axis] + t * t * to[axis]
                        };
                        points.push([along(0), along(1)]);
                    }
                }
            }
            from = edge.end();
        }
        points
    }

    /// Twice its area over its points, positive when it runs clockwise on
    /// screen.
    #[must_use]
    pub fn turning(&self) -> f64 {
        let points: Vec<At> = self.points().collect();
        points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
            .sum()
    }

    /// The outline in twips, rounded.
    #[must_use]
    pub fn twips(&self) -> Contour {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "icon units are a few hundred at most"
        )]
        let point = |[x, y]: At| Point {
            x: (x * TWIPS).round() as i32,
            y: (y * TWIPS).round() as i32,
        };
        Contour {
            start: point(self.start),
            segments: self
                .edges
                .iter()
                .map(|edge| match *edge {
                    Edge::Line(to) => Segment::Line(point(to)),
                    Edge::Quad(control, to) => Segment::Quad(point(control), point(to)),
                })
                .collect(),
        }
    }
}

/// The bounds of `outlines`: least x and y, then greatest.
#[must_use]
pub fn bounds<'a>(outlines: impl IntoIterator<Item = &'a Outline>) -> Option<(At, At)> {
    let mut found: Option<(At, At)> = None;
    for point in outlines.into_iter().flat_map(Outline::points) {
        let (low, high) = found.get_or_insert((point, point));
        *low = [low[0].min(point[0]), low[1].min(point[1])];
        *high = [high[0].max(point[0]), high[1].max(point[1])];
    }
    found
}

/// An axis-aligned box: left, top, right, bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Its left edge.
    pub left: f64,
    /// Its top edge.
    pub top: f64,
    /// Its right edge.
    pub right: f64,
    /// Its bottom edge.
    pub bottom: f64,
}

impl Rect {
    /// The box from `left`, `top` to `right`, `bottom`.
    #[must_use]
    pub const fn new(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The box of `width` and `height` around `centre`.
    #[must_use]
    pub fn around([x, y]: At, width: f64, height: f64) -> Self {
        Self::new(
            x - width / 2.0,
            y - height / 2.0,
            x + width / 2.0,
            y + height / 2.0,
        )
    }

    /// The box moved in by `sides` left and right, `top` and `bottom`.
    #[must_use]
    pub fn inset(self, sides: f64, top: f64, bottom: f64) -> Self {
        Self::new(
            self.left + sides,
            self.top + top,
            self.right - sides,
            self.bottom - bottom,
        )
    }

    /// Its centre.
    #[must_use]
    pub fn centre(self) -> At {
        [
            f64::midpoint(self.left, self.right),
            f64::midpoint(self.top, self.bottom),
        ]
    }

    /// Its width.
    #[must_use]
    pub fn width(self) -> f64 {
        self.right - self.left
    }

    /// Its height.
    #[must_use]
    pub fn height(self) -> f64 {
        self.bottom - self.top
    }
}

/// An arc of the circle about `centre` of `radius`, from angle `from` to
/// angle `to` (radians, clockwise on screen from the right), as curves of
/// at most an eighth of a turn each.
#[must_use]
pub fn arc(centre: At, radius: f64, from: f64, to: f64) -> Vec<Edge> {
    let span = to - from;
    let pieces = (span.abs() / FRAC_PI_4).ceil().max(1.0);
    let step = span / pieces;
    let reach = radius / (step / 2.0).cos();
    let on = |angle: f64, distance: f64| {
        [
            centre[0] + distance * angle.cos(),
            centre[1] + distance * angle.sin(),
        ]
    };
    let mut edges = Vec::new();
    let mut angle = from;
    while (to - angle).abs() > step.abs() / 2.0 {
        edges.push(Edge::Quad(
            on(angle + step / 2.0, reach),
            on(angle + step, radius),
        ));
        angle += step;
    }
    edges
}

/// `rect` with its corners rounded, clockwise on screen from the top left:
/// radii for the top left, top right, bottom right and bottom left
/// corners, each at most half the shorter side.
#[must_use]
pub fn rounded(rect: Rect, radii: [f64; 4]) -> Outline {
    let most = rect.width().min(rect.height()) / 2.0;
    let [tl, tr, br, bl] = radii.map(|radius| radius.clamp(0.0, most));
    let Rect {
        left,
        top,
        right,
        bottom,
    } = rect;
    let half_turn = std::f64::consts::PI;
    let mut edges = Vec::with_capacity(12);
    edges.push(Edge::Line([right - tr, top]));
    if tr > 0.0 {
        edges.extend(arc([right - tr, top + tr], tr, -half_turn / 2.0, 0.0));
    }
    edges.push(Edge::Line([right, bottom - br]));
    if br > 0.0 {
        edges.extend(arc([right - br, bottom - br], br, 0.0, half_turn / 2.0));
    }
    edges.push(Edge::Line([left + bl, bottom]));
    if bl > 0.0 {
        edges.extend(arc(
            [left + bl, bottom - bl],
            bl,
            half_turn / 2.0,
            half_turn,
        ));
    }
    edges.push(Edge::Line([left, top + tl]));
    if tl > 0.0 {
        edges.extend(arc([left + tl, top + tl], tl, half_turn, half_turn * 1.5));
    }
    let start = [left + tl, top];
    if edges.last().map(|edge| edge.end()) != Some(start) {
        edges.push(Edge::Line(start));
    }
    Outline { start, edges }
}

/// `rect` with every corner rounded by `radius`.
#[must_use]
pub fn round_rect(rect: Rect, radius: f64) -> Outline {
    rounded(rect, [radius; 4])
}

#[cfg(test)]
mod tests {
    use super::{Edge, Outline, Rect, bounds, round_rect, rounded};

    /// A rounded box runs clockwise, closes, and stays in its box.
    #[test]
    fn rounded_boxes_close_inside_their_box() {
        let rect = Rect::new(3.5, 3.5, 60.5, 60.5);
        let outline = round_rect(rect, 17.0);
        assert!(outline.turning() > 0.0);
        assert_eq!(
            outline.edges.last().map(|edge| edge.end()),
            Some(outline.start)
        );
        let (low, high) = bounds([&outline]).unwrap();
        assert!(low[0] >= 3.5 - 1e-9 && low[1] >= 3.5 - 1e-9);
        assert!(high[0] <= 60.5 + 1e-9 && high[1] <= 60.5 + 1e-9);
        let corner = outline
            .trace(16)
            .into_iter()
            .map(|[x, y]| (x - 32.0).hypot(y - 32.0))
            .fold(0.0, f64::max);
        assert!(corner < 33.5, "{corner}");
        let square = rounded(rect, [0.0; 4]);
        assert_eq!(square.edges.len(), 4);
    }

    /// Reversing runs the other way through the same points.
    #[test]
    fn reversing_turns_the_other_way() {
        let outline = round_rect(Rect::new(0.0, 0.0, 10.0, 6.0), 2.0);
        let back = outline.reversed();
        assert!(back.turning() < 0.0);
        assert!((back.turning() + outline.turning()).abs() < 1e-9);
        assert_eq!(back.reversed(), outline);
        let twips = outline.twips();
        assert!(twips.closed());
        let triangle = Outline::polygon(&[[0.0, 0.0], [4.0, 0.0], [0.0, 3.0]]);
        assert_eq!(triangle.edges[2], Edge::Line([0.0, 0.0]));
    }
}
