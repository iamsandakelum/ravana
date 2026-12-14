//! The game's path through its upscaler, for DLSS and AMD FSR, spec 15
//! 3.6.2: on a Series X running either, the known build's changes that
//! make it draw its scene at the mode's share of the output through its
//! FidelityFX path are written over its mapped image after the output's,
//! once every place has been checked to hold what that build has there. A
//! Series S takes that path already, at two thirds of its 1920x1080. The
//! same changes give it a smaller mode's share, unless `RAVANA_S_SCENE=0`,
//! but never a larger scene: its render targets have no room for one.
//! Where neither DLSS nor AMD FSR answers a Series S's own upscaling, its
//! renderer becomes the game's own temporal upscaler, as on a Series X,
//! unless `RAVANA_S_TEMPORAL=0` or `RAVANA_CONSOLE_FSR4` asks for the
//! console's network. Unless
//! `RAVANA_RENDER_GRID=0`, Ravana's code then follows the upscaler's sizing
//! function for a mode whose scene goes on 16-pixel lines, writing the size
//! [`Upscaling::render_size_on`] puts there over the one the game worked
//! out, so the game's targets of a half, a quarter and a sixteenth of the
//! scene come out whole and of one size: 1472x832 for DLSS Balanced at
//! 2560x1440 in place of 1484x835, whose odd rows made half-size targets of
//! 417 and of 418 rows. Unless `RAVANA_RENDER_GRID_ALL=0`, DLSS
//! Performance's scene goes up to its next line, 960x544 at a 1920x1080
//! output in place of 960x540, whose sixteenth is no whole number of rows,
//! and DLSS takes it with Balanced's feature, from Performance's size up to
//! Balanced's own. Unless `RAVANA_RENDER_TILES=0`, Ravana's code follows
//! the sizing in every mode, and a scene with a side past the 4096 pixels
//! the game's tiled lighting lists, DLAA's at 5120x1440, is drawn at the
//! largest size of its shape within them, 4096x1152, where the lighting
//! left all past x = 4096 dark. With DLSS, on either console, the level-of-detail
//! bias the FidelityFX path gives the game's samplers becomes the one DLSS
//! asks for, the log2 of the scene's width over the output's, where the
//! game takes one more off it, as FSR asks: -0.8 in place of -1.8 for DLSS
//! Balanced, 0 in place of -1 for DLAA.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ravana_core::Console;
use ravana_core::graphics::{self, Grid, Upscaling};
use ravana_core::switches::Text;
use ravana_sys::patch::detour;
use ravana_title::upscaler::{Check, SIZING_FUNCTION, changes, dlss_bias, holds, temporal_pass};

use crate::image::LoadedImage;

/// The build the launcher found, by its BLAKE3 hash.
static BUILD: Text = Text::new("RAVANA_BUILD");

/// The sizing function as it was, once Ravana's code follows it.
static SIZING_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The upscaling whose scene the sizing function's sizes are put on the
/// grid for, and the grid.
static LINED: OnceLock<(Upscaling, Grid)> = OnceLock::new();

/// The output last told with its size, packed by [`packed`]; nothing told
/// yet at 0.
static TOLD: AtomicU64 = AtomicU64::new(0);

/// The upscaler's sizing function: the upscaler, the addresses of the
/// width and the height it writes, the output's width and height; it
/// returns the height.
type Sizing = extern "system" fn(u64, u64, u64, i32, i32) -> i32;

/// Changes the game in `image` to upscale through DLSS or FSR where one
/// runs, on `console`, and logs the result. On a Series S where nothing
/// answers the game's own upscaling, it switches to the game's own
/// temporal upscaler.
pub(crate) fn apply(image: LoadedImage, console: Console) {
    let upscaling = ravana_graphics::effective::effective().upscaling.runs;
    let known = BUILD
        .get()
        .and_then(ravana_title::identity::identify)
        .is_some();
    let mode = match upscaling {
        Upscaling::Dlss(mode) => format!("DLSS {}", mode.name()),
        Upscaling::Fsr(mode) => format!("FSR {}", mode.name()),
        Upscaling::Game => {
            if console == Console::SeriesS && ravana_graphics::upscale::own_temporal() {
                temporal(image, known);
            }
            return;
        }
    };
    if console != Console::SeriesX {
        series_s(image, upscaling, &mode, known);
        return;
    }
    if !share(image, upscaling, &mode, known) {
        return;
    }
    if takes_dlss_bias(upscaling) {
        unbias(image, known);
    }
    let grid = graphics::render_grid();
    if upscaling.on_grid_lines(grid) || graphics::tiles_held() {
        follow_sizing(image, upscaling, grid);
    }
}

/// Writes the changes that make the game in `image` draw its scene at
/// `upscaling`'s share of the output through its FidelityFX path (`mode`
/// in words). It writes only when the image is the known build (`known`)
/// and every place holds that build's bytes. Returns whether it wrote
/// them, and logs either way.
fn share(image: LoadedImage, upscaling: Upscaling, mode: &str, known: bool) -> bool {
    let (Some(quality), Some(scale)) = (upscaling.quality_mode(), upscaling.scale()) else {
        return false;
    };
    let (checks, writes) = changes(quality, scale);
    let differs = checks.iter().find(|check| !holds_at(image, check));
    if !known || differs.is_some() {
        let rva = differs.map(|check| check.rva);
        tracing::warn!(target: "display", known, ?rva, "the game's image is not the known build here; its own upscaler runs");
        return false;
    }
    for write in &writes {
        if let Err(error) = crate::output::write_bytes(image, write.rva, &write.bytes) {
            tracing::error!(target: "display", rva = format_args!("{:#x}", write.rva), %error, "a change for Ravana's upscaler could not be written");
            return false;
        }
    }
    tracing::info!(target: "display", mode, scale, "the game draws its scene for Ravana's upscaler at this share of the output");
    true
}

/// The Series S path with `upscaling` running (`mode` in words). The game
/// takes its FidelityFX path at two thirds of the output. A mode with a
/// smaller share draws its scene at that share, on the grid as on a
/// Series X, unless `RAVANA_S_SCENE=0`. A larger scene is never drawn:
/// the render targets have no room for it. With DLSS, the DLSS bias
/// applies either way.
fn series_s(image: LoadedImage, upscaling: Upscaling, mode: &str, known: bool) {
    let grid = graphics::render_grid();
    let drawn = upscaling.series_s_size_on(grid, graphics::s_scene_shared());
    let smaller = drawn.is_some_and(|size| size != graphics::SERIES_S_MOST);
    if smaller && share(image, upscaling, mode, known) {
        if upscaling.on_grid_lines(grid) {
            follow_sizing(image, upscaling, grid);
        }
    } else {
        tracing::info!(target: "display", "the Series S upscales through its own path at two thirds of its output, which Ravana's upscaler takes as it is");
    }
    if takes_dlss_bias(upscaling) {
        unbias(image, known);
    }
}

/// Switches a Series S game in `image` to its own temporal upscaler, as
/// on a Series X, when neither DLSS nor AMD FSR answers its upscaling.
/// This replaces the FidelityFX path, whose network would run translated
/// on the GPU. It writes only when the image is the known build (`known`)
/// and the place holds that build's bytes, and logs either way. A refusal
/// leaves the network.
fn temporal(image: LoadedImage, known: bool) {
    let (check, write) = temporal_pass();
    if !known || !holds_at(image, &check) {
        tracing::warn!(target: "display", known, "the game's choice of upscaler is not the known build's here; the console's network upscales on the card");
        return;
    }
    if let Err(error) = crate::output::write_bytes(image, write.rva, &write.bytes) {
        tracing::error!(target: "display", rva = format_args!("{:#x}", write.rva), %error, "the change to the game's own temporal upscaler could not be written");
        return;
    }
    tracing::info!(target: "display", "the Series S's own upscaling runs the game's temporal upscaler, as a Series X does, in place of the console's network (RAVANA_S_TEMPORAL)");
}

/// Whether `image` holds at `check`'s place what it asks.
fn holds_at(image: LoadedImage, check: &Check) -> bool {
    let at = std::ptr::with_exposed_provenance::<u8>(image.address(check.rva));
    let found = unsafe { std::slice::from_raw_parts(at, check.length) };
    holds(found, &check.stock)
}

/// Whether the game's samplers take the bias DLSS asks for while
/// `upscaling` runs: with DLSS in any mode, DLAA too; FSR keeps the game's,
/// which is the one FSR asks for.
const fn takes_dlss_bias(upscaling: Upscaling) -> bool {
    matches!(upscaling, Upscaling::Dlss(_))
}

/// Makes the level-of-detail bias the FidelityFX path in `image` gives the
/// game's samplers the one DLSS asks for, once the image is the known
/// build, `known`, and the place holds that build's bytes; said either way,
/// a refusal leaving the game's own, a level sharper.
fn unbias(image: LoadedImage, known: bool) {
    let (check, write) = dlss_bias();
    if !known || !holds_at(image, &check) {
        tracing::warn!(target: "display", known, "the game's texture bias is not the known build's here; textures keep the one its upscaler works out for FSR, a level sharper than DLSS asks");
        return;
    }
    if let Err(error) = crate::output::write_bytes(image, write.rva, &write.bytes) {
        tracing::error!(target: "display", rva = format_args!("{:#x}", write.rva), %error, "the change of the game's texture bias for DLSS could not be written");
        return;
    }
    tracing::info!(target: "display", "the game's textures take the level-of-detail bias DLSS asks for, the log2 of the scene's width over the output's");
}

/// Puts Ravana's code after the upscaler's sizing function in `image`, so
/// the scene `upscaling` draws lies on `grid`'s lines, within the tiles
/// the game's lighting lists; said either way, a refusal leaving the
/// game's own size.
fn follow_sizing(image: LoadedImage, upscaling: Upscaling, grid: Grid) {
    let _ = LINED.set((upscaling, grid));
    let Ok(offset) = u32::try_from(SIZING_FUNCTION.offset) else {
        return;
    };
    let placed = unsafe {
        detour::detour(
            image.address(offset),
            SIZING_FUNCTION.start,
            SIZING_FUNCTION.moved,
            sizing as *const () as usize,
            &SIZING_ORIGINAL,
        )
    };
    match placed {
        Ok(()) => {
            tracing::info!(target: "display", grid = graphics::GRID, ?upscaling, all = grid == Grid::All, most_side = ?graphics::tiles_held().then_some(graphics::MOST_SIDE), "the game's scene for Ravana's upscaler goes on lines of this many pixels where its mode has them (RAVANA_RENDER_GRID, and DLSS Performance's up to its next line, RAVANA_RENDER_GRID_ALL), and no side past the most the game's lighting lists (RAVANA_RENDER_TILES)");
        }
        Err(error) => {
            tracing::warn!(target: "display", %error, "the upscaler's sizing could not be followed; the scene keeps the game's size");
        }
    }
}

/// An output and the size drawn for it, as one number for [`TOLD`].
fn packed(output: (u32, u32), drawn: (u32, u32)) -> u64 {
    let short = |side: u32| u64::from(side & 0xFFFF);
    short(output.0) << 48 | short(output.1) << 32 | short(drawn.0) << 16 | short(drawn.1)
}

/// The size to write over `wrote`, what the game's sizing wrote for an
/// output of `output`, for `upscaling`: its size on `grid`'s lines, held
/// to the tiles the game's lighting lists, when the game's matches the
/// size Ravana works out for it; none otherwise, or when they are one.
fn lined_size(
    (upscaling, grid): (Upscaling, Grid),
    output: (u32, u32),
    wrote: (u32, u32),
) -> Option<(u32, u32)> {
    let game = upscaling.game_size_on(output)?;
    let drawn = upscaling.render_size_on(output, grid)?;
    (game == wrote && drawn != wrote).then_some(drawn)
}

/// The 32-bit side at `address`, as the game wrote it.
fn side_at(address: u64) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    let address = usize::try_from(address).ok()?;
    ravana_sys::safe::read(address, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// Writes `side` at `address`; whether it was written.
fn put_side(address: u64, side: u32) -> bool {
    usize::try_from(address)
        .is_ok_and(|address| ravana_sys::safe::write(address, &side.to_le_bytes()))
}

/// In place of the upscaler's sizing function: the game's own, then, where
/// it wrote the size Ravana works out for the output, that size on the
/// grid written over it, said once for each output; the height returned is
/// the one left.
extern "system" fn sizing(upscaler: u64, width: u64, height: u64, across: i32, down: i32) -> i32 {
    let at = SIZING_ORIGINAL.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Sizing>(at) };
    let asked = original(upscaler, width, height, across, down);
    let (Some(&lined), Ok(across), Ok(down)) =
        (LINED.get(), u32::try_from(across), u32::try_from(down))
    else {
        return asked;
    };
    let (Some(wrote_width), Some(wrote_height)) = (side_at(width), side_at(height)) else {
        return asked;
    };
    let wrote = (wrote_width, wrote_height);
    let Some(drawn) = lined_size(lined, (across, down), wrote) else {
        return asked;
    };
    if !(put_side(width, drawn.0) && put_side(height, drawn.1)) {
        return asked;
    }
    let told = packed((across, down), drawn);
    if TOLD.swap(told, Ordering::Relaxed) != told {
        tracing::info!(target: "display", output = ?[across, down], game = ?[wrote.0, wrote.1], drawn = ?[drawn.0, drawn.1], "the game's scene is drawn on the grid's lines and within the lighting's tiles (RAVANA_RENDER_GRID, RAVANA_RENDER_GRID_ALL, RAVANA_RENDER_TILES)");
    }
    i32::try_from(drawn.1).unwrap_or(asked)
}

#[cfg(test)]
mod tests {
    use ravana_core::graphics::{DlssMode, FsrMode, Grid, Upscaling};

    use super::{lined_size, packed, takes_dlss_bias};

    /// The bias DLSS asks for is taken with DLSS in every mode, DLAA too,
    /// and never with FSR, whose bias the game's is, or the game's own
    /// upscaler, which sets none.
    #[test]
    fn dlss_takes_its_own_bias() {
        let taking: Vec<Upscaling> = Upscaling::ALL
            .into_iter()
            .filter(|&upscaling| takes_dlss_bias(upscaling))
            .collect();
        assert_eq!(
            taking,
            [
                Upscaling::Dlss(DlssMode::Dlaa),
                Upscaling::Dlss(DlssMode::Quality),
                Upscaling::Dlss(DlssMode::Balanced),
                Upscaling::Dlss(DlssMode::Performance),
                Upscaling::Dlss(DlssMode::UltraPerformance),
            ]
        );
        assert!(!takes_dlss_bias(Upscaling::Fsr(FsrMode::Native)));
    }

    /// The game's 1484x835 for DLSS Balanced at 2560x1440 is written over
    /// with 1472x832, and FSR Balanced's 1505x847 with 1504x832; DLSS
    /// Performance's 960x540 at 1920x1080 with 960x544 on the whole grid
    /// and not with the lines alone; a size the game wrote that is not the
    /// one Ravana works out, or one already on the grid, is left as it is.
    #[test]
    fn the_sizing_is_followed_onto_the_grid() {
        let output = (2560, 1440);
        let balanced = (Upscaling::Dlss(DlssMode::Balanced), Grid::All);
        assert_eq!(lined_size(balanced, output, (1484, 835)), Some((1472, 832)));
        assert_eq!(
            lined_size(
                (Upscaling::Fsr(FsrMode::Balanced), Grid::All),
                output,
                (1505, 847)
            ),
            Some((1504, 832))
        );
        assert_eq!(lined_size(balanced, output, (1280, 720)), None);
        let performance = Upscaling::Dlss(DlssMode::Performance);
        assert_eq!(
            lined_size((performance, Grid::All), output, (1280, 720)),
            None
        );
        let series_s = (1920, 1080);
        assert_eq!(
            lined_size((performance, Grid::All), series_s, (960, 540)),
            Some((960, 544))
        );
        assert_eq!(
            lined_size((performance, Grid::Lines), series_s, (960, 540)),
            None
        );
        assert_ne!(
            packed((2560, 1440), (1472, 832)),
            packed((1920, 1080), (1472, 832))
        );
    }

    /// DLAA's scene at 5120x1440, which the game sizes as the whole output,
    /// is written over with 4096x1152, the largest of its shape within the
    /// tiles the game's lighting lists, and so is DLSS Quality's 5120x1440
    /// at 7680x2160; DLAA at 3840x2160, within them, is left as it is.
    #[test]
    fn the_sizing_is_held_to_the_lightings_tiles() {
        let dlaa = (Upscaling::Dlss(DlssMode::Dlaa), Grid::All);
        assert_eq!(
            lined_size(dlaa, (5120, 1440), (5120, 1440)),
            Some((4096, 1152))
        );
        assert_eq!(
            lined_size(
                (Upscaling::Dlss(DlssMode::Quality), Grid::All),
                (7680, 2160),
                (5120, 1440)
            ),
            Some((4096, 1152))
        );
        assert_eq!(lined_size(dlaa, (3840, 2160), (3840, 2160)), None);
        assert_eq!(
            lined_size(
                (Upscaling::Fsr(FsrMode::Native), Grid::Off),
                (1440, 5120),
                (1440, 5120)
            ),
            Some((1152, 4096))
        );
    }
}
