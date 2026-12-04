//! Shader and unordered views of texture copies fitted to the copies'
//! shapes before they are made, spec 05 3.14.6 at its plainest, as the
//! host refuses a view that does not fit and removes the device for it.
//! A view's ten words are the PC's description: a shader view's parts of
//! its kind start at word 4, an unordered view's at word 2.

use crate::resource::targets::Shape;

/// The kinds of texture view, as shader and unordered views number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A 1D texture.
    Line,
    /// A 1D array.
    Lines,
    /// A 2D texture.
    Plane,
    /// A 2D array.
    Planes,
    /// A multisampled 2D texture.
    Sampled,
    /// A multisampled 2D array.
    SampledArray,
    /// A 3D texture.
    Volume,
    /// A cube, for shader views alone.
    Cube,
    /// An array of cubes, for shader views alone.
    Cubes,
}

impl Kind {
    /// The kind a view's dimension `number` names; an unordered view's
    /// for `unordered`.
    const fn of(number: u32, unordered: bool) -> Option<Self> {
        Some(match number {
            2 => Self::Line,
            3 => Self::Lines,
            4 => Self::Plane,
            5 => Self::Planes,
            6 => Self::Sampled,
            7 => Self::SampledArray,
            8 => Self::Volume,
            9 if !unordered => Self::Cube,
            10 if !unordered => Self::Cubes,
            _ => return None,
        })
    }

    /// The kind's dimension number.
    const fn number(self) -> u32 {
        match self {
            Self::Line => 2,
            Self::Lines => 3,
            Self::Plane => 4,
            Self::Planes => 5,
            Self::Sampled => 6,
            Self::SampledArray => 7,
            Self::Volume => 8,
            Self::Cube => 9,
            Self::Cubes => 10,
        }
    }

    /// The host's dimension of the resources the kind views.
    const fn resource(self) -> u32 {
        match self {
            Self::Line | Self::Lines => 2,
            Self::Volume => 4,
            Self::Plane
            | Self::Planes
            | Self::Sampled
            | Self::SampledArray
            | Self::Cube
            | Self::Cubes => 3,
        }
    }

    /// Whether the kind views multisampled textures.
    const fn sampled(self) -> bool {
        matches!(self, Self::Sampled | Self::SampledArray)
    }
}

/// Faces of a cube.
const FACES: u32 = 6;

/// Cuts the run `first` and `count` name to the `total` there are, as
/// levels or slices: none when the first is past them; a count of 0 or
/// past the end cut to the rest, and all of them, `u32::MAX`, kept.
pub fn cut(first: u32, count: u32, total: u32) -> Option<u32> {
    if first >= total {
        return None;
    }
    let rest = total - first;
    Some(if count == u32::MAX || (1..=rest).contains(&count) {
        count
    } else {
        rest
    })
}

/// Something when `at` is below `count`, as a level or slice.
fn within(at: u32, count: u32) -> Option<()> {
    (at < count).then_some(())
}

/// The shader or unordered view `words` made to fit a copy of `shape`:
/// none where its kind is not of the copy's dimension and samples, a cube
/// is asked of fewer than six slices, or its first level, slice or face
/// lies past the copy's; a single view of an array taken as the array's
/// first slice, levels and slices cut to those there are, and the plane
/// the first, or for the stencil read formats the second.
pub fn fit(words: [u32; 10], shape: Shape, unordered: bool) -> Option<[u32; 10]> {
    let mut words = words;
    let mut kind = Kind::of(words[1], unordered)?;
    if kind.resource() != shape.dimension || kind.sampled() != (shape.samples > 1) {
        return None;
    }
    let at = if unordered { 2 } else { 4 };
    if shape.slices > 1 && kind == Kind::Plane {
        kind = Kind::Planes;
        if unordered {
            words[5] = words[3];
            words[3] = 0;
            words[4] = 1;
        } else {
            words[9] = words[7];
            words[8] = words[6];
            words[6] = 0;
            words[7] = 1;
        }
    } else if shape.slices > 1 && kind == Kind::Sampled {
        kind = Kind::SampledArray;
        words[at] = 0;
        words[at + 1] = 1;
    }
    let levels = shape.levels.max(1);
    match (kind, unordered) {
        (Kind::Sampled, _) => {}
        (Kind::SampledArray, _) => words[at + 1] = cut(words[at], words[at + 1], shape.slices)?,
        (Kind::Line | Kind::Plane, true) => within(words[at], levels)?,
        (Kind::Lines | Kind::Planes, true) => {
            within(words[at], levels)?;
            words[at + 2] = cut(words[at + 1], words[at + 2], shape.slices)?;
        }
        (Kind::Volume, true) => {
            within(words[at], levels)?;
            let deep = shape.slices.checked_shr(words[at]).unwrap_or(0).max(1);
            words[at + 2] = cut(words[at + 1], words[at + 2], deep)?;
        }
        (Kind::Line | Kind::Plane | Kind::Volume | Kind::Cube, false) => {
            words[at + 1] = cut(words[at], words[at + 1], levels)?;
        }
        (Kind::Lines | Kind::Planes, false) => {
            words[at + 1] = cut(words[at], words[at + 1], levels)?;
            words[at + 3] = cut(words[at + 2], words[at + 3], shape.slices)?;
        }
        (Kind::Cubes, false) => {
            words[at + 1] = cut(words[at], words[at + 1], levels)?;
            let cubes = shape.slices.saturating_sub(words[at + 2]) / FACES;
            words[at + 3] = match words[at + 3] {
                0 | u32::MAX => cubes,
                count => count.min(cubes),
            };
            if words[at + 3] == 0 {
                return None;
            }
        }
        (Kind::Cube | Kind::Cubes, true) => return None,
    }
    if kind == Kind::Cube && shape.slices < FACES {
        return None;
    }
    let plane = u32::from(!unordered && matches!(words[0], 22 | 47));
    match (kind, unordered) {
        (Kind::Plane, false) => words[at + 2] = plane,
        (Kind::Planes, false) => words[at + 4] = plane,
        (Kind::Plane, true) => words[at + 1] = 0,
        (Kind::Planes, true) => words[at + 3] = 0,
        _ => {}
    }
    words[1] = kind.number();
    Some(words)
}
