//! Motion blur cut while DLSS Frame Generation runs, as NVIDIA asks: the
//! game's motion blur strength divided by the frames shown for each one
//! drawn, half at 2x and a quarter at 4x, so frames made between two of
//! the game's do not carry blur drawn for a whole frame's motion. Only the
//! blocks the game applies are written, by a writer of the settings'
//! apply (`crate::settings`), never `ravana.toml` nor the strength Ravana
//! is asked to give: the strength a block brings, the player's from
//! `ravana.toml` or the game's own menu, is kept as the one divided, and a
//! block that brings back the strength last written keeps it. While the
//! game's settings take changes as it runs, a change of the frames shown,
//! generation switching on or off, reaches the game at the settings
//! manager's next check. Behind `RAVANA_GENERATION_BLUR=1`, off by
//! default: the game keeps its settings in a block it may save, so a save
//! of its settings while generation runs could keep the divided strength
//! as the player's. Set only while frame generation is asked for.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_title::hooks::GameSetting;

/// Whether motion blur is cut while frame generation runs:
/// `RAVANA_GENERATION_BLUR`, only with 1.
static CUT: Flag = Flag::new("RAVANA_GENERATION_BLUR", Rule::OnlyIfOne);

/// The game's setting of motion blur strength, as the settings table names
/// it.
const KEY: &str = "motion_blur_scale";

/// The setting of motion blur strength, once found.
static SETTING: OnceLock<GameSetting> = OnceLock::new();

/// The strength to divide, a float's bits, once a block brought one.
static BASE: AtomicU32 = AtomicU32::new(0);

/// Whether a block brought a strength yet.
static HAS_BASE: AtomicBool = AtomicBool::new(false);

/// The strength last written, a float's bits.
static WRITTEN: AtomicU32 = AtomicU32::new(0);

/// What it was last divided by: the frames shown for each drawn then.
static DIVIDED_BY: AtomicU32 = AtomicU32::new(1);

/// Has the blocks the game applies carry its motion blur strength divided
/// by the frames shown for each drawn, when `RAVANA_GENERATION_BLUR` asks
/// for it, frame generation is asked for and the build `build` offers the
/// setting; called before the settings' install.
pub(crate) fn install(build: Option<&str>) {
    let asked = ravana_graphics::effective::effective()
        .frame_generation
        .asked
        .count();
    if !CUT.on() || asked <= 1 {
        return;
    }
    let Some(setting) = build
        .and_then(ravana_title::hooks::hooks)
        .and_then(|hooks| {
            hooks
                .settings
                .offered
                .iter()
                .find(|setting| setting.key == KEY)
        })
        .copied()
    else {
        return;
    };
    if SETTING.set(setting).is_ok() {
        crate::settings::write_also(write);
        tracing::info!(target: "d3d12", "motion blur is cut to its share of the frames shown while DLSS Frame Generation runs");
    }
}

/// The strength of a float's `base` bits divided by `shown` frames, as
/// bits: the strength itself for a single frame.
pub(crate) fn divided(base: u32, shown: u32) -> u32 {
    if shown <= 1 {
        return base;
    }
    let shown = u16::try_from(shown).unwrap_or(u16::MAX);
    (f32::from_bits(base) / f32::from(shown)).to_bits()
}

/// The strength to divide when a block brings `held`, the last written
/// being `written` and the one kept `base`: the block's own, unless it is
/// the one written last, when the kept one stays.
pub(crate) const fn to_divide(held: u32, written: Option<u32>, base: u32) -> u32 {
    match written {
        Some(written) if written == held => base,
        _ => held,
    }
}

/// The writer of the settings' apply: the block's strength kept as the
/// one to divide, unless it is the one last written, and the block given
/// it divided by the frames shown for each drawn.
fn write(block: &mut [u8]) {
    let Some(setting) = SETTING.get() else {
        return;
    };
    let held = crate::settings::bits(block, setting);
    let written = HAS_BASE
        .load(Ordering::Acquire)
        .then(|| WRITTEN.load(Ordering::Relaxed));
    let base = to_divide(held, written, BASE.load(Ordering::Relaxed));
    let shown = ravana_graphics::upscale::generation::shown_each();
    let out = divided(base, shown);
    BASE.store(base, Ordering::Relaxed);
    WRITTEN.store(out, Ordering::Relaxed);
    DIVIDED_BY.store(shown, Ordering::Relaxed);
    HAS_BASE.store(true, Ordering::Release);
    crate::settings::put_bits(block, setting, out);
}

/// At the settings manager's check: where the frames shown for each drawn
/// changed since the strength was last written, the kept strength divided
/// anew is queued for the manager, as a change made while the game runs.
pub(crate) fn check() {
    let Some(setting) = SETTING.get() else {
        return;
    };
    if !HAS_BASE.load(Ordering::Acquire) {
        return;
    }
    let shown = ravana_graphics::upscale::generation::shown_each();
    if shown == DIVIDED_BY.load(Ordering::Relaxed) {
        return;
    }
    let out = divided(BASE.load(Ordering::Relaxed), shown);
    WRITTEN.store(out, Ordering::Relaxed);
    DIVIDED_BY.store(shown, Ordering::Relaxed);
    crate::settings::queue(*setting, out);
}

#[cfg(test)]
mod tests {
    use super::{divided, to_divide};

    /// The strength is divided by the frames shown, half at 2x and a
    /// quarter at 4x, and kept whole for one frame.
    #[test]
    fn divides_the_strength_by_the_frames_shown() {
        let one = 1.0_f32.to_bits();
        assert_eq!(divided(one, 1), one);
        assert_eq!(divided(one, 0), one);
        assert_eq!(f32::from_bits(divided(one, 2)), 0.5);
        assert_eq!(f32::from_bits(divided(one, 4)), 0.25);
        assert_eq!(f32::from_bits(divided(0.75_f32.to_bits(), 3)), 0.25);
    }

    /// A block's own strength is the one divided, unless it brings back
    /// the one last written, when the kept one stays.
    #[test]
    fn keeps_the_strength_a_block_brings() {
        let (one, half, three_quarters) =
            (1.0_f32.to_bits(), 0.5_f32.to_bits(), 0.75_f32.to_bits());
        assert_eq!(to_divide(one, None, 0), one, "the first block");
        assert_eq!(to_divide(half, Some(half), one), one, "what was written");
        assert_eq!(
            to_divide(three_quarters, Some(half), one),
            three_quarters,
            "a strength chosen since"
        );
    }
}
