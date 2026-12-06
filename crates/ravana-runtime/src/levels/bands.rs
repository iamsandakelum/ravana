//! The game's band choice of streamed textures, replaced whole when the
//! texture detail asks: a streamed texture's band of levels, 3 its finest
//! and one level a band, from its squared distance against thresholds four
//! times apart, as the game chooses it, less the levels the texture detail
//! takes off (`ravana_graphics::resource::detail`), at least 0. Every
//! request path of the game's mip streaming asks it and caps the answer by
//! the view after, so the game drops and loads the levels through its own
//! jobs and sets its own views, as when a texture moves away or comes near.

use ravana_core::graphics::TextureDetail;
use ravana_graphics::resource::detail;
use ravana_sys::patch::detour;
use ravana_title::hooks::Hooks;

/// The finest band.
const FINEST: u32 = 3;

/// The band of a streamed texture at squared distance `d2` against the
/// game's `thresholds`, scaled by `scale`: the finest less the thresholds
/// before the first over `d2 * scale`, a comparison with a NaN counting as
/// not over, then `below` levels coarser, at least 0 each way.
pub(super) fn band(d2: f32, thresholds: &[f32], scale: f32, below: u32) -> u32 {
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
    band(d2, thresholds, scale, detail::below())
}

/// Puts [`choose`] in the place of the game's band choice in the image at
/// `base` by `hooks`, its start checked first, when `RAVANA_TEXTURE_DETAIL`
/// names a setting other than `all`, which, like the switch unset, leaves
/// the game its own: whether it went in, said either way.
pub(super) fn install(base: usize, hooks: &Hooks) -> bool {
    let Some(setting) = detail::asked().filter(|&setting| setting != TextureDetail::All) else {
        return false;
    };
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
    use super::band;

    /// The band follows the game's rule: 3 less the thresholds before the
    /// first over the scaled distance, none read with none given, a NaN
    /// never over, at least 0 past the third, and the levels taken off
    /// after, at least 0.
    #[test]
    fn bands_follow_the_games_rule() {
        let thresholds = [1.0, 4.0, 16.0];
        assert_eq!(band(0.25, &thresholds, 2.0, 0), 3);
        assert_eq!(band(1.0, &thresholds, 2.0, 0), 2);
        assert_eq!(band(5.0, &thresholds, 2.0, 0), 1);
        assert_eq!(band(9.0, &thresholds, 2.0, 0), 0);
        assert_eq!(band(100.0, &[], 1.0, 0), 3);
        assert_eq!(band(1.0, &[f32::NAN, 4.0], 1.0, 0), 2);
        assert_eq!(band(f32::NAN, &thresholds, 1.0, 0), 0);
        assert_eq!(band(9.0, &[1.0, 2.0, 3.0, 4.0, 5.0, 100.0], 1.0, 0), 0);
        assert_eq!(band(0.25, &thresholds, 2.0, 1), 2);
        assert_eq!(band(5.0, &thresholds, 2.0, 2), 0);
    }
}
