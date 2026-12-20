//! How far a tree's detail reaches at a multiple of the game's own
//! distances: each distance the game gives is multiplied, and where that
//! moves it out, the start of the mesh's fade is held to [`FADE_START`] so
//! the fade ends by [`FARTHEST`]; a distance the game gives past that is
//! its own, as distant billboards already reach further than meshes. A
//! multiple of 1, a distance of 0 or less and one that is no number stay
//! the game's to the bit.

/// The multiple that leaves the game's distances as they are.
pub(super) const SAME: f32 = 1.0;

/// The farthest a lengthened mesh fade ends, in metres.
pub(super) const FARTHEST: f32 = 500.0;

/// The metres of the fade the game adds after the start it is given.
pub(super) const FADE: f32 = 20.0;

/// The farthest a lengthened fade starts.
pub(super) const FADE_START: f32 = FARTHEST - FADE;

/// The largest scale of a tree seen, which a type's billboard distance is
/// held for: the type's distance is cached before a tree's scale applies.
const LARGEST_SCALE: f32 = 1.5;

/// Whether `distance` is one the game measures: a number above 0.
fn measured(distance: f32) -> bool {
    distance.is_finite() && distance > 0.0
}

/// `distance` times `multiple`; the game's own where the multiple is 1 or
/// less or the distance is not [`measured`].
pub(super) fn scaled(distance: f32, multiple: f32) -> f32 {
    if multiple <= SAME || !measured(distance) {
        distance
    } else {
        distance * multiple
    }
}

/// `distance` lengthened by `multiple` up to `limit`, or kept where it
/// reaches past the limit already.
fn lengthened(distance: f32, multiple: f32, limit: f32) -> f32 {
    let wanted = scaled(distance, multiple);
    if multiple > SAME && measured(distance) {
        wanted.min(distance.max(limit))
    } else {
        wanted
    }
}

/// Where a tree's mesh starts to fade, the game's `distance` lengthened by
/// `multiple`.
pub(super) fn fade_start(distance: f32, multiple: f32) -> f32 {
    lengthened(distance, multiple, FADE_START)
}

/// A tree type's billboard distance, the game's `distance` lengthened by
/// `multiple`, held so that a tree of [`LARGEST_SCALE`] starts its mesh's
/// fade no further than [`FADE_START`].
pub(super) fn billboard(distance: f32, multiple: f32) -> f32 {
    lengthened(distance, multiple, FADE_START / LARGEST_SCALE)
}

/// The end of a tree's visibility on the processor, the game's `distance`,
/// its fade's start, lengthened by `multiple`: past the fade's end where it
/// moved out, so the mesh stays drawn through the fade.
pub(super) fn visible_to(distance: f32, multiple: f32) -> f32 {
    let start = fade_start(distance, multiple);
    if start > distance && distance > 0.0 {
        start + FADE
    } else {
        start
    }
}

/// The squared radius of a map's request sphere, `squared`, grown by the
/// most a `multiple` lengthens a mesh's reach: the radius plus its share
/// of the multiple, at most `FARTHEST * (1 - 1 / multiple)`, the largest
/// gain any distance takes under the cap; never smaller than the game's.
pub(super) fn request(squared: f32, multiple: f32) -> f32 {
    if multiple <= SAME || !measured(squared) {
        return squared;
    }
    let radius = squared.sqrt();
    let gain = (radius * (multiple - SAME)).min(FARTHEST * (SAME - multiple.recip()));
    (radius + gain).powi(2).max(squared)
}

/// `value` rounded up to a whole number of metres in 16 bits.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the range of 16 bits first"
)]
fn whole(value: f32) -> u16 {
    value.ceil().clamp(0.0, f32::from(u16::MAX)) as u16
}

/// The activation range of a tree group, the game's `range`, whose tree
/// has the type's `model` distance, lengthened by `multiple`: the model's
/// part of the range multiplied, capped at [`FADE_START`] or the model's
/// own where further, and the rest of the range, the margin the group's
/// spread takes, added back; 0xFFFF, a model of 0 and a multiple of 1 keep
/// the range, and it never reaches 0xFFFF.
pub(super) fn activation(range: u16, model: u32, multiple: f32) -> u16 {
    if range == u16::MAX || model == 0 || multiple <= SAME {
        return range;
    }
    let part = u16::try_from(model).map_or(range, |model| model.min(range));
    let reach = whole(f32::from(part) * multiple).min(part.max(whole(FADE_START)));
    (range - part).saturating_add(reach).min(u16::MAX - 1)
}

/// The scale of a tree drawable's last distance, the game's `scale`, for a
/// last distance of `last` metres, by `multiple`: held so the fade starts
/// no further than [`FADE_START`], unless the game's reaches further.
#[expect(
    clippy::cast_precision_loss,
    reason = "distances of a few hundred metres"
)]
pub(super) fn last_scale(scale: f32, multiple: f32, last: u32) -> f32 {
    let wanted = scaled(scale, multiple);
    if multiple > SAME && last != 0 && measured(scale) {
        wanted.min(scale.max(FADE_START / last as f32))
    } else {
        wanted
    }
}

/// The width of a level's band on the processor's visibility test, whose
/// lengthened `end` and game's `width` give `[end - width, end]`: widened
/// by what the end moved out, so the band's inner edge stays where the
/// game had it and the level before it stays chosen near.
pub(super) fn band_width(end: f32, width: f32, multiple: f32) -> f32 {
    if multiple <= SAME || !measured(end) || width < 0.0 || !width.is_finite() {
        return width;
    }
    width + (end - end / multiple)
}

#[cfg(test)]
mod tests {
    use super::{
        FADE, FARTHEST, SAME, activation, band_width, billboard, fade_start, last_scale, request,
        scaled, visible_to,
    };

    /// Every whole multiple offered.
    fn multiples() -> impl DoubleEndedIterator<Item = f32> + Clone {
        (1_u8..=10).map(f32::from)
    }

    /// A multiple of 1, a distance of 0 or less and one that is no number
    /// keep the game's bits.
    #[test]
    fn the_games_values_keep_their_bits() {
        for distance in [
            0.0,
            -0.0,
            -1.0,
            1.25,
            f32::INFINITY,
            f32::from_bits(0x7FC0_1234),
        ] {
            assert_eq!(scaled(distance, SAME).to_bits(), distance.to_bits());
            if !(distance.is_finite() && distance > 0.0) {
                assert_eq!(scaled(distance, 10.0).to_bits(), distance.to_bits());
                assert_eq!(fade_start(distance, 10.0).to_bits(), distance.to_bits());
            }
        }
    }

    /// A fade starts at the distance times the multiple, held to 480 m,
    /// and a distance past it keeps its own.
    #[test]
    fn a_fade_starts_no_further_than_480_metres() {
        assert_eq!(fade_start(120.0, 10.0), 480.0);
        assert_eq!(fade_start(120.0, 2.0), 240.0);
        assert_eq!(fade_start(30.0, 10.0), 300.0);
        assert_eq!(fade_start(120.0, 1.0), 120.0);
        assert_eq!(fade_start(630.0, 10.0), 630.0);
        for multiple in multiples() {
            for distance in [15.0_f32, 90.0, 190.0, 479.0] {
                assert!(fade_start(distance, multiple) + FADE <= FARTHEST);
                assert!(fade_start(distance, multiple) >= distance);
            }
        }
    }

    /// The processor sees a tree through its whole fade where the fade
    /// moved out, and to the game's end where it did not.
    #[test]
    fn a_tree_stays_visible_through_its_fade() {
        let distance = 135.0 * 1.5;
        assert_eq!(visible_to(distance, 1.0), distance);
        assert_eq!(visible_to(distance, 2.0), 425.0);
        assert_eq!(visible_to(distance, 10.0), 500.0);
        assert_eq!(visible_to(550.0, 10.0), 550.0);
        assert_eq!(visible_to(0.0, 10.0), 0.0);
        assert!(visible_to(f32::NAN, 10.0).is_nan());
    }

    /// A type's billboard distance, at any tree's scale up to 1.5, starts
    /// no further than that tree's mesh fade, and ends no further than its
    /// visibility.
    #[test]
    fn a_billboard_waits_for_the_mesh_fade() {
        for multiple in multiples() {
            for base in [30.0_f32, 80.0, 135.0, 190.0, 320.0, 400.0, 550.0] {
                let cut = billboard(base, multiple);
                assert!(cut >= base);
                assert!(cut <= fade_start(base, multiple));
                for size in [1.0_f32, 1.125, 1.25, 1.5] {
                    let distance = base * size;
                    assert!(cut * size <= fade_start(distance, multiple) + 0.001);
                    if fade_start(distance, multiple) > distance {
                        assert!(cut * size + FADE <= visible_to(distance, multiple) + 0.001);
                    }
                }
            }
        }
        assert_eq!(billboard(135.0, 2.0), 270.0);
        assert_eq!(billboard(135.0, 10.0) * 1.5, 480.0);
        assert_eq!(billboard(550.0, 10.0), 550.0);
    }

    /// The last distance's scale and the processor's visibility give the
    /// same fade, both ways through the multiples.
    #[test]
    fn the_card_and_the_processor_agree_on_the_fade() {
        for multiple in multiples().chain(multiples().rev()) {
            for last in [30_u32, 50, 91, 120, 350, 480, 550, 630] {
                for scale in [0.75_f32, 1.0, 1.096_12, 1.5] {
                    let distance = f32::from(u16::try_from(last).unwrap()) * scale;
                    let start = fade_start(distance, multiple);
                    let card =
                        last_scale(scale, multiple, last) * f32::from(u16::try_from(last).unwrap());
                    assert!((start - card).abs() < 0.001);
                    let end = if start > distance { card + FADE } else { card };
                    assert!((visible_to(distance, multiple) - end).abs() < 0.001);
                }
            }
        }
    }

    /// A group's range keeps its margin and grows its model's part, held
    /// to 480 m, past which the model's own reach stays; the reserved
    /// range, a model of 0 and a multiple of 1 keep it.
    #[test]
    fn a_groups_range_grows_with_its_margin() {
        assert_eq!(activation(126, 120, 10.0), 486);
        assert_eq!(activation(126, 120, SAME), 126);
        assert_eq!(activation(65_534, 120, 1.5), 65_534);
        assert_eq!(activation(12_000, 12_000, 10.0), 12_000);
        for multiple in multiples() {
            let range = activation(126, 120, multiple);
            assert!(range >= 126);
            assert!(f32::from(range) >= 6.0 + (120.0 * multiple).min(480.0) - 0.0001);
            assert_eq!(activation(0, 120, multiple), 0);
            assert_eq!(activation(126, 0, multiple), 126);
            assert_eq!(activation(u16::MAX, 120, multiple), u16::MAX);
        }
        for (range, model) in [(227_u16, 102_u32), (238, 111), (231, 80), (724, 600)] {
            let margin = range - u16::try_from(model).unwrap();
            let grown = activation(range, model, 10.0);
            assert_eq!(grown - margin, 480_u16.max(u16::try_from(model).unwrap()));
        }
    }

    /// A map's request grows by the most any distance's reach grows under
    /// the cap and keeps the game's load ahead; never smaller.
    #[test]
    fn a_maps_request_covers_the_lengthened_reach() {
        for multiple in multiples() {
            for authored in [40.0_f32, 90.0, 120.0, 250.0, 550.0] {
                let radius = authored + 84.0;
                let grown = request(radius * radius, multiple).sqrt();
                assert!(grown >= radius);
                assert!(grown + 0.001 >= fade_start(authored, multiple) + 84.0);
                if multiple <= SAME {
                    assert_eq!(grown, radius);
                }
            }
        }
        assert!(request(41_516.45, 10.0) > 540.0_f32.powi(2));
        assert_eq!(request(0.0, 10.0), 0.0);
    }

    /// A level's band keeps its inner edge where the game had it.
    #[test]
    fn a_band_keeps_its_inner_edge() {
        for multiple in multiples() {
            for authored in [15.0_f32, 35.0, 50.0] {
                let end = authored * multiple;
                let width = band_width(end, 5.0, multiple);
                assert!((end - width - (authored - 5.0)).abs() < 0.001);
            }
        }
        assert_eq!(band_width(15.0, 5.0, 0.5), 5.0);
        assert_eq!(band_width(15.0, -1.0, 10.0), -1.0);
    }
}
