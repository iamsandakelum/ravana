//! The game's band choice of streamed textures, replaced whole when the
//! texture detail asks: a streamed texture's band of levels, 3 its finest
//! and one level a band, from its squared distance against thresholds four
//! times apart, as the game chooses it, less the levels the texture detail
//! takes off (`ravana_graphics::resource::detail`), at least 0. A part of a
//! level taken off scales the squared distance by the square root of two
//! for each quarter of it, so the textures farthest within their band go a
//! level coarser first, never coarser than the whole level would make
//! them. Every request path of the game's mip streaming asks it and caps
//! the answer by the view after, so the game drops and loads the levels
//! through its own jobs and sets its own views, as when a texture moves
//! away or comes near.

use std::f32::consts::SQRT_2;

use ravana_core::graphics::TextureDetail;
use ravana_graphics::resource::detail;
use ravana_sys::patch::detour;
use ravana_title::hooks::Hooks;

/// The finest band.
const FINEST: u32 = 3;

/// The factor a part of a level scales the squared distance by, by its
/// quarters: a whole level is four times the squared distance, as the
/// thresholds stand four times apart, and a quarter its fourth root.
const PART_SCALES: [f32; 4] = [1.0, SQRT_2, 2.0, 2.0 * SQRT_2];

/// The band of a streamed texture at squared distance `d2` against the
/// game's `thresholds`, scaled by `scale`, `quarters` quarters of a level
/// coarser: [`whole_band`] of its whole levels, the same to the bit as the
/// game's rule with those levels off; with a part of a level besides,
/// [`whole_band`] of the squared distance scaled by [`PART_SCALES`] for
/// it, no coarser than [`whole_band`] of one level more.
pub(super) fn band(d2: f32, thresholds: &[f32], scale: f32, quarters: u32) -> u32 {
    let levels = quarters / 4;
    let plain = whole_band(d2, thresholds, scale, levels);
    let part = usize::try_from(quarters % 4).unwrap_or(0);
    if part == 0 {
        return plain;
    }
    let factor = PART_SCALES.get(part).copied().unwrap_or(1.0);
    let next = whole_band(d2, thresholds, scale, levels + 1);
    whole_band(d2 * factor, thresholds, scale, levels).max(next)
}

/// The band of a streamed texture at squared distance `d2` against the
/// game's `thresholds`, scaled by `scale`: the finest less the thresholds
/// before the first over `d2 * scale`, a comparison with a NaN counting as
/// not over, then `below` levels coarser, at least 0 each way.
fn whole_band(d2: f32, thresholds: &[f32], scale: f32, below: u32) -> u32 {
    let at = d2 * scale;
    let first = thresholds
        .iter()
        .position(|&threshold| threshold > at)
        .unwrap_or(thresholds.len());
    FINEST
        .saturating_sub(u32::try_from(first).unwrap_or(u32::MAX))
        .saturating_sub(below)
}

/// In the place of the game's `band(d2, thresholds, n, scale)`: the band
/// [`band`] gives, the `n` thresholds read only when there are some.
extern "system" fn choose(d2: f32, thresholds: *const f32, n: u32, scale: f32) -> u32 {
    let count = usize::try_from(n).unwrap_or(0);
    let thresholds = if count == 0 || thresholds.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(thresholds, count) }
    };
    band(d2, thresholds, scale, detail::quarters_below())
}

/// Puts [`choose`] in the place of the game's band choice in the image at
/// `base` by `hooks`, its start checked first, unless the texture detail
/// is `all`, which leaves the game its own: whether it went in, said
/// either way.
pub(super) fn install(base: usize, hooks: &Hooks) -> bool {
    let setting = detail::setting();
    if setting == TextureDetail::All {
        return false;
    }
    let site = hooks.mip_levels.band;
    match unsafe { detour::replace(base + site.offset, site.start, choose as *const () as usize) } {
        Ok(()) => {
            detail::placed();
            tracing::info!(target: "d3d12", %setting, "the game's band choice of streamed textures is Ravana's, for the texture detail (RAVANA_TEXTURE_DETAIL)");
            true
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the game's band choice of streamed textures could not be taken over; the texture detail leaves every level");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{band, whole_band};

    /// The band follows the game's rule: 3 less the thresholds before the
    /// first over the scaled distance, none read with none given, a NaN
    /// never over, at least 0 past the third, and the levels taken off
    /// after, at least 0.
    #[test]
    fn bands_follow_the_games_rule() {
        let thresholds = [1.0, 4.0, 16.0];
        assert_eq!(whole_band(0.25, &thresholds, 2.0, 0), 3);
        assert_eq!(whole_band(1.0, &thresholds, 2.0, 0), 2);
        assert_eq!(whole_band(5.0, &thresholds, 2.0, 0), 1);
        assert_eq!(whole_band(9.0, &thresholds, 2.0, 0), 0);
        assert_eq!(whole_band(100.0, &[], 1.0, 0), 3);
        assert_eq!(whole_band(1.0, &[f32::NAN, 4.0], 1.0, 0), 2);
        assert_eq!(whole_band(f32::NAN, &thresholds, 1.0, 0), 0);
        assert_eq!(
            whole_band(9.0, &[1.0, 2.0, 3.0, 4.0, 5.0, 100.0], 1.0, 0),
            0
        );
        assert_eq!(whole_band(0.25, &thresholds, 2.0, 1), 2);
        assert_eq!(whole_band(5.0, &thresholds, 2.0, 2), 0);
    }

    /// Whole levels give the game's rule to the bit; a part of a level
    /// takes a texture a level coarser where its squared distance, scaled
    /// by the square root of two for each quarter, passes its band's
    /// threshold, so half a level takes the farther half of each band; and
    /// at every distance a part lies between the whole levels around it,
    /// one more quarter never finer, with thresholds four times apart or
    /// not.
    #[test]
    fn parts_of_levels_go_the_farthest_first() {
        let fours = [1.0, 4.0, 16.0];
        let uneven = [1.0, 2.0, 16.0, 17.0];
        let mut distances: Vec<f32> = (0_u16..400).map(|step| f32::from(step) * 0.07).collect();
        distances.extend([0.0, f32::NAN, f32::INFINITY, 1e30]);
        for thresholds in [&fours[..], &uneven[..], &[][..]] {
            for &d2 in &distances {
                for levels in 0..3 {
                    let whole = whole_band(d2, thresholds, 1.5, levels);
                    assert_eq!(
                        band(d2, thresholds, 1.5, levels * 4),
                        whole,
                        "{d2} {levels}"
                    );
                    let next = whole_band(d2, thresholds, 1.5, levels + 1);
                    let mut before = whole;
                    for part in 1..4 {
                        let banded = band(d2, thresholds, 1.5, levels * 4 + part);
                        assert!(banded <= before && banded >= next, "{d2} {levels} {part}");
                        before = banded;
                    }
                }
            }
        }
        assert_eq!(band(0.6, &fours, 1.0, 2), 2);
        assert_eq!(band(0.4, &fours, 1.0, 2), 3);
        assert_eq!(band(0.3, &fours, 1.0, 1), 3);
        assert_eq!(band(0.75, &fours, 1.0, 1), 2);
        assert_eq!(band(0.9, &uneven, 1.0, 7), 1);
    }
}
