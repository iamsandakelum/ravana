//! What a present does (spec 04 3.11.3), decided before anything is
//! recorded: the back-buffer format, whether the swap chain is resized,
//! where the picture goes, and whether the planes are drawn together,
//! copied whole, drawn scaled or copied at their own size into a black
//! screen.

use super::fit::{Place, fit, whole};
use super::formats::swap_format;

/// Why nothing is shown for a present.
pub const CANNOT_PRESENT: &str = "cannot present this format";

/// Where the composer stands for the swap chain's format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Composer {
    /// Made, for the format the present needs.
    Ready,
    /// Being made aside; not yet there.
    BeingMade,
    /// Not there: never asked for, or its making failed.
    Missing,
}

/// The overlay a present is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    /// None.
    Absent,
    /// One that can be drawn, read in this format.
    Drawable(u32),
    /// One with no format it can be drawn in.
    Undrawable,
}

/// How a present shows its planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// Both planes drawn together by the composer.
    Composed,
    /// The base copied as it is: it is the screen's size.
    Whole,
    /// The base drawn by the composer, scaled into its place.
    Scaled,
    /// The base copied at its own size into its place, the rest black.
    AtOwnSize,
}

/// What a present is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Given {
    /// The picture's size: the base's width and height.
    pub picture: (u32, u32),
    /// The base's format.
    pub format: u32,
    /// The base's view format, when it can be drawn.
    pub base_view: Option<u32>,
    /// The overlay.
    pub overlay: Overlay,
    /// Where the composer stands.
    pub composer: Composer,
    /// The swap chain's width, height and format, once made.
    pub chain: Option<(u32, u32, u32)>,
    /// The window's client size, none while it has no area.
    pub client: Option<(u32, u32)>,
}

/// What a present does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The back-buffer format.
    pub format: u32,
    /// The screen: the client size, or the picture's while there is none.
    pub screen: (u32, u32),
    /// Whether the swap chain is resized to the screen and format first.
    pub resize: bool,
    /// Where the picture goes.
    pub place: Place,
    /// How the planes are shown.
    pub path: Path,
    /// Whether two planes were given but only the base is shown.
    pub overlay_dropped: bool,
}

/// What a present given `given` does; [`CANNOT_PRESENT`] when its base
/// has a format no back buffer shows.
///
/// # Errors
///
/// Returns why nothing is shown.
pub fn plan(given: &Given) -> Result<Plan, &'static str> {
    let drawable_pair = matches!(given.overlay, Overlay::Drawable(_)) && given.base_view.is_some();
    let format = swap_format(given.format, drawable_pair).ok_or(CANNOT_PRESENT)?;
    let screen = given.client.unwrap_or(given.picture);
    let resize = given.chain != Some((screen.0, screen.1, format));
    let place = fit(given.picture, screen);
    let shown_whole = whole(given.picture, screen, place);
    let composed = drawable_pair && given.composer == Composer::Ready;
    let path = if composed {
        Path::Composed
    } else if shown_whole {
        Path::Whole
    } else if (place.width, place.height) != given.picture
        && given.composer == Composer::Ready
        && given.base_view.is_some()
    {
        Path::Scaled
    } else {
        Path::AtOwnSize
    };
    Ok(Plan {
        format,
        screen,
        resize,
        place,
        path,
        overlay_dropped: given.overlay != Overlay::Absent && !composed,
    })
}
