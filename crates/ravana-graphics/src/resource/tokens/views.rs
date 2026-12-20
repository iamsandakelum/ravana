//! The title's views of a token, moved to the texture a slot shows: a
//! token's texture holds the levels from its shape's held level on, its
//! level 0 the shape's base, so the first level a view asks, the levels it
//! counts and its clamp on the level of detail are moved to it, at each
//! making of its slots and of its image handle's view alike.

use super::Shape;

/// The word of a shader view's clamp on the level of detail, by its view
/// dimension: 1D, 3D and cube at 6, 1D array and cube array at 8, 2D at 7,
/// 2D array at 9; none for dimensions without levels.
pub const fn clamp_word(dimension: u32) -> Option<usize> {
    match dimension {
        2 | 8 | 9 => Some(6),
        3 | 10 => Some(8),
        4 => Some(7),
        5 => Some(9),
        _ => None,
    }
}

/// The ten words `words` of the title's shader view of a token, moved to
/// its texture of `shape`: the first level asked, held to the levels the
/// texture holds, counted from its level 0 and held to its last; the levels
/// asked, all of them staying so, else ending where the title's end, moved
/// the same way, held to one at least and those left; the clamp moved down
/// by the title level of its level 0, at least 0. A view of a dimension
/// without levels stays as it is.
pub fn moved_view(mut words: [u32; 10], shape: &Shape) -> [u32; 10] {
    let Some(clamp) = clamp_word(words[1]) else {
        return words;
    };
    let base = shape.base();
    let last = shape.levels().saturating_sub(1);
    let first = words[4].max(shape.held()).saturating_sub(base).min(last);
    if words[5] != u32::MAX {
        let end = words[4].saturating_add(words[5]).saturating_sub(base);
        words[5] = end.saturating_sub(first).clamp(1, last - first + 1);
    }
    words[4] = first;
    let bound = f32::from_bits(words[clamp]);
    if bound > 0.0 {
        let down = f32::from(u16::try_from(base).unwrap_or(u16::MAX));
        words[clamp] = (bound - down).max(0.0).to_bits();
    }
    words
}
