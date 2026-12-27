//! The game's band choice of streamed textures, replaced whole when the
//! texture detail asks: a streamed texture's band of levels as
//! `ravana_graphics::resource::detail::band` gives it, the game's own rule
//! with the levels the texture detail takes off, at least 0, the textures
//! the camera stands closest to keeping their finest level. Every request
//! path of the game's mip streaming asks it and caps the answer by the view
//! after, so the game drops and loads the levels through its own jobs and
//! sets its own views, as when a texture moves away or comes near.

use ravana_core::graphics::TextureDetail;
use ravana_graphics::resource::detail;
use ravana_sys::patch::detour;
use ravana_title::hooks::Hooks;

/// In the place of the game's `band(d2, thresholds, n, scale)`: the band
/// [`detail::band`] gives, the `n` thresholds read only when there are
/// some.
extern "system" fn choose(d2: f32, thresholds: *const f32, n: u32, scale: f32) -> u32 {
    let count = usize::try_from(n).unwrap_or(0);
    let thresholds = if count == 0 || thresholds.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(thresholds, count) }
    };
    detail::band(d2, thresholds, scale, detail::quarters_below())
}

/// The memory of its own of the card the game's work runs on, as the
/// device will be made on it; 0 when there is none or it does not say.
fn card_memory() -> u64 {
    ravana_graphics::adapter::chosen().map_or(0, |card| card.own_memory)
}

/// Puts [`choose`] in the place of the game's band choice in the image at
/// `base` by `hooks`, its start checked first, unless the texture detail
/// leaves the game its own: `all`, or `larp mode` on a card that keeps
/// every level. The levels `larp mode` takes off by the card's memory are
/// set before the choice goes in. Whether it went in, said either way.
pub(super) fn install(base: usize, hooks: &Hooks) -> bool {
    let setting = detail::setting();
    if setting == TextureDetail::All {
        return false;
    }
    if setting == TextureDetail::ByCard && !detail::start(setting, card_memory()).asks() {
        return false;
    }
    let site = hooks.mip_levels.band;
    match unsafe { detour::replace(base + site.offset, site.start, choose as *const () as usize) } {
        Ok(()) => {
            detail::placed();
            tracing::info!(target: "d3d12", %setting, below = detail::below(), "the game's band choice of streamed textures is Ravana's, for the texture detail (RAVANA_TEXTURE_DETAIL)");
            true
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the game's band choice of streamed textures could not be taken over; the texture detail leaves every level");
            false
        }
    }
}
