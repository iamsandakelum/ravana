//! The picture on the display (spec 03 3.16, spec 04 3.11, PLAN step
//! D10): where a picture goes on the screen, the formats it is shown in,
//! the displays, how frames are paced to them and the route they take,
//! what each present does, where each of its planes goes, the shapes
//! the game makes its picture in,
//! the presenter and its swap chain, the first-start hold, the composer
//! drawing planes, Ravana's
//! logo on the start screen, Ravana's panels over the picture, the watch
//! on each picture shown, the frames kept for checks, the frame meter
//! with what submissions cost and the window's caption that follows it.

pub mod caption;
pub mod capture;
pub mod card_clock;
pub mod card_state;
pub mod card_times;
pub mod composer;
pub mod costs;
pub mod display;
pub mod draw;
pub mod fit;
pub mod formats;
pub mod frame_records;
pub mod frame_watch;
pub mod hold;
pub mod keepalive;
mod logo;
pub mod meter;
pub mod overlay;
pub mod places;
pub mod plan;
pub mod present;
pub mod route;
pub mod scene;
pub mod shapes;
pub mod sky_watch;
pub mod tally;
pub mod vrr;

/// Tells the logo on the start screen that the title took a press of A,
/// which leaves that screen.
pub fn start_screen_left() {
    logo::pressed();
}

/// Whether the start screen, or a first screen of the game's menus taken
/// for it, was seen, as the logo's look finds it; never with the logo off.
pub fn start_screen_seen() -> bool {
    logo::seen()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod draw_tests;

#[cfg(test)]
mod present_tests;

#[cfg(test)]
mod display_check;
