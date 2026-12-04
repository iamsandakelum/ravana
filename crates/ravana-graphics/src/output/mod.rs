//! The picture on the display (spec 03 3.16, spec 04 3.11, PLAN step
//! D10): where a picture goes on the screen, the formats it is shown in,
//! how frames are paced to the display, what each present does, the
//! frame meter and the window's caption that follows it.

pub mod caption;
pub mod draw;
pub mod fit;
pub mod formats;
pub mod meter;
pub mod pacing;
pub mod plan;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod draw_tests;
