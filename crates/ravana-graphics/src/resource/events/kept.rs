//! Which slots keep what they show while the registry's texture for the
//! view written into them is not yet ahead of every list that can read
//! them, as the reference holds them: a list of a submission sent before
//! the new texture's copy may run after the slot is written, and would read
//! the new texture unfilled. A slot keeps showing the texture it shows when
//! the new view is of the same texture at other levels or at another
//! residency, or at the same levels placed elsewhere or made again since,
//! which every list may read; a slot of another texture is made at once,
//! as the console's write is.

use super::shape::first_level;

/// The view dimensions the rules take: 2D, 2D array, 3D, cube and cube
/// array.
const KINDS: [u32; 5] = [4, 5, 8, 9, 10];

/// The view dimensions with a first slice and a slice count: 2D array and
/// cube array.
const ARRAYS: [u32; 2] = [5, 10];

/// Whether the slot showing the placed view `old`, of the resource words
/// `old_key`, keeps showing it while the registry's texture for `new`, of
/// `new_key`, waits: the same texture by [`same_texture`] or
/// [`same_but_place`].
pub fn keeps(old_key: &[u32; 14], old: &[u32; 16], new_key: &[u32; 14], new: &[u32; 16]) -> bool {
    same_texture(old_key, old, new_key, new) || same_but_place(old_key, old, new_key, new)
}

/// Whether the views `old` and `new` read the same slices: the same first
/// slice and count for array views, any for others.
fn same_slices(old: &[u32; 16], new: &[u32; 16]) -> bool {
    !ARRAYS.contains(&new[1]) || (old[6], old[7]) == (new[6], new[7])
}

/// Whether `new`, of the resource words `new_key`, views at the same first
/// level the same description as `old` of `old_key`, in the same format,
/// dimension and slices: the same texture placed elsewhere, or made again
/// since at its address.
pub fn same_but_place(
    old_key: &[u32; 14],
    old: &[u32; 16],
    new_key: &[u32; 14],
    new: &[u32; 16],
) -> bool {
    old_key == new_key
        && old[0] == new[0]
        && old[1] == new[1]
        && KINDS.contains(&new[1])
        && same_slices(old, new)
        && first_level(old) == first_level(new)
}

/// Whether `new`, of the resource words `new_key`, views the texture `old`
/// of `old_key` shows at other levels or at another residency: the same
/// format, dimension and slices, the descriptions alike but for the size
/// and level count, and either the same description viewed from another
/// first level, or sizes one a power of two of the other, the larger with
/// that many more levels.
pub fn same_texture(
    old_key: &[u32; 14],
    old: &[u32; 16],
    new_key: &[u32; 14],
    new: &[u32; 16],
) -> bool {
    let dimension = new[1];
    if old[0] != new[0]
        || old[1] != dimension
        || !KINDS.contains(&dimension)
        || !same_slices(old, new)
    {
        return false;
    }
    let alike = [0, 2, 3, 8, 9, 10, 11, 12]
        .iter()
        .all(|&word| old_key[word] == new_key[word]);
    if !alike || old_key[7] & 0xFFFF != new_key[7] & 0xFFFF {
        return false;
    }
    if old_key == new_key {
        return first_level(old) != first_level(new);
    }
    let (old_levels, new_levels) = (old_key[7] >> 16, new_key[7] >> 16);
    let (big, small, shift) = if old_levels > new_levels {
        (old_key, new_key, old_levels - new_levels)
    } else {
        (new_key, old_key, new_levels.saturating_sub(old_levels))
    };
    (1..16).contains(&shift)
        && big[5] == 0
        && small[5] == 0
        && (big[4] >> shift).max(1) == small[4]
        && (big[6] >> shift).max(1) == small[6]
}

#[cfg(test)]
mod tests;
