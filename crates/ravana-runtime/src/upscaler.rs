//! The game's path through its upscaler, for DLSS and AMD FSR, spec 15
//! 3.6.2: on a Series X running either, the known build's changes that
//! make it draw its scene at the mode's share of the output through its
//! FidelityFX path are written over its mapped image after the output's,
//! once every place has been checked to hold what that build has there. A
//! Series S takes that path already, at its own sizes.

use ravana_core::Console;
use ravana_core::graphics::Upscaling;
use ravana_core::switches::Text;
use ravana_title::upscaler::{changes, holds};

use crate::image::LoadedImage;

/// The build the launcher found, by its BLAKE3 hash.
static BUILD: Text = Text::new("RAVANA_BUILD");

/// Changes the game in `image` to upscale through DLSS or FSR where one
/// runs, on `console`, and logs what it made of it.
pub(crate) fn apply(image: LoadedImage, console: Console) {
    let upscaling = ravana_graphics::effective::effective().upscaling.runs;
    let mode = match upscaling {
        Upscaling::Dlss(mode) => format!("DLSS {}", mode.name()),
        Upscaling::Fsr(mode) => format!("FSR {}", mode.name()),
        Upscaling::Game => return,
    };
    if console != Console::SeriesX {
        tracing::info!(target: "display", "the Series S upscales through its own path, which Ravana's upscaler takes as it is");
        return;
    }
    let known = BUILD
        .get()
        .and_then(ravana_title::identity::identify)
        .is_some();
    let (Some(quality), Some(scale)) = (upscaling.quality_mode(), upscaling.scale()) else {
        return;
    };
    let (checks, writes) = changes(quality, scale);
    let differs = checks.iter().find(|check| {
        let at = std::ptr::with_exposed_provenance::<u8>(image.address(check.rva));
        let found = unsafe { std::slice::from_raw_parts(at, check.length) };
        !holds(found, &check.stock)
    });
    if !known || differs.is_some() {
        let rva = differs.map(|check| check.rva);
        tracing::warn!(target: "display", known, ?rva, "the game's image is not the known build here; its own upscaler runs");
        return;
    }
    for write in &writes {
        if let Err(error) = crate::output::write_bytes(image, write.rva, &write.bytes) {
            tracing::error!(target: "display", rva = format_args!("{:#x}", write.rva), %error, "a change for Ravana's upscaler could not be written");
            return;
        }
    }
    tracing::info!(target: "display", mode, scale, "the game draws its scene for Ravana's upscaler at this share of the output");
}
