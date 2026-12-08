//! The game's output size, as the launcher asks for it (`RAVANA_OUTPUT`):
//! on a Series X, the known build's changes for an output of that size and
//! shape are written over its mapped image before any of its code runs,
//! once every place has been checked to hold what that build has there. A
//! Series S keeps its own 1080p output, and 2160p is the Series X's own.
//!
//! The changes follow three things read here. The game's saved settings
//! say whether it makes three buffers of UI targets and stage surfaces, as
//! triple buffering asks, or two, which sizes its UI pool. The upscaler
//! that runs decides the scene: Ravana's DLSS and FSR check for a scene
//! scale of one before they write their own share, so only the game's own
//! upscaler gets its scene capped at the console's pixel count, and only
//! while `RAVANA_SCENE_CAP` is not 0. At shapes other than 16:9 the game's
//! view class follows the stage's shape unless `RAVANA_VIEW_SHAPE` is 0.
//! For a size the game's table of display modes does not list, the
//! console's display then lists that size as its mode.

use std::ffi::c_void;

use ravana_core::graphics::Upscaling;
use ravana_core::switches::{Flag, Rule, Text};
use ravana_core::{Console, Output};
use ravana_platform::process::record;
use ravana_title::output::{
    Patch, Request, Scene, buffers, listed, patches, pool, scene_scale, stage,
};
use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows::Win32::System::Memory::{
    PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS, VirtualProtect,
};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::image::LoadedImage;

/// The output size the launcher asks for, by its key.
static OUTPUT: Text = Text::new("RAVANA_OUTPUT");

/// Whether the game's view class follows the stage's shape at shapes
/// other than 16:9: `RAVANA_VIEW_SHAPE`, on unless 0.
static VIEW_SHAPE: Flag = Flag::new("RAVANA_VIEW_SHAPE", Rule::OnUnlessZero);

/// Whether the game's own upscaler draws no more pixels than the console's
/// scene on a larger output: `RAVANA_SCENE_CAP`, on unless 0.
static SCENE_CAP: Flag = Flag::new("RAVANA_SCENE_CAP", Rule::OnUnlessZero);

/// Gives the game in `image` the output the launcher asked for, on
/// `console`, and logs what it makes.
pub(crate) fn apply(image: LoadedImage, console: Console) {
    let Some(output) = OUTPUT.get().and_then(|value| value.parse::<Output>().ok()) else {
        return;
    };
    let Some(size) = output.size() else {
        return;
    };
    if console != Console::SeriesX {
        tracing::info!(target: "display", "the game makes the Series S's own output");
        return;
    }
    let saved = saved_settings();
    let request = Request {
        size,
        buffers: buffers(saved.as_deref()),
        scene: scene(
            ravana_graphics::effective::effective().upscaling.runs,
            SCENE_CAP.on(),
        ),
        view_shape: VIEW_SHAPE.on(),
    };
    let (width, height) = size;
    let Some(changes) = patches(&request) else {
        tracing::warn!(target: "display", width, height, "the game has no layout for this output; it makes its own");
        return;
    };
    if let Some(differs) = changes.iter().find(|patch| !holds(image, patch)) {
        tracing::warn!(target: "display", rva = format_args!("{:#x}", differs.rva), place = differs.what, "the game's image is not the known build here; it makes its own output");
        return;
    }
    for patch in &changes {
        if let Err(error) = write(image, patch) {
            tracing::error!(target: "display", rva = format_args!("{:#x}", patch.rva), place = patch.what, %error, "a change for the output could not be written");
            return;
        }
    }
    if !listed(size) {
        ravana_graphics::dxgi::list_output(size);
    }
    let (stage_width, stage_height) = stage(size);
    let places: Vec<&str> = changes.iter().map(|patch| patch.what).collect();
    let pool_mib = if changes.is_empty() {
        None
    } else {
        pool(size, request.buffers).map(|bytes| bytes >> 20)
    };
    tracing::info!(
        target: "display",
        width,
        height,
        stage = format_args!("{stage_width}x{stage_height}"),
        buffers = request.buffers,
        pool_mib = ?pool_mib,
        scene_scale = scene_scale(size, request.scene),
        saved_settings = saved.is_some(),
        places = ?places,
        "the game makes an output of this size"
    );
}

/// The scene the game's temporal pass draws while `upscaling` runs: capped
/// at the console's pixel count for the game's own upscaler while `cap`
/// holds, else whole, the scale of one Ravana's DLSS and FSR check for
/// before they write their own.
const fn scene(upscaling: Upscaling, cap: bool) -> Scene {
    match upscaling {
        Upscaling::Game if cap => Scene::Capped,
        Upscaling::Game | Upscaling::Dlss(_) | Upscaling::Fsr(_) => Scene::Whole,
    }
}

/// The game's saved settings file as the game reads it at boot,
/// `settings\settings.xml` in the title's storage; none before the game
/// first saves it, or when it cannot be read.
fn saved_settings() -> Option<String> {
    let storage = record::record().storage;
    if storage.as_os_str().is_empty() {
        return None;
    }
    std::fs::read_to_string(storage.join("settings").join("settings.xml")).ok()
}

/// Whether the image holds `patch`'s stock at its place.
fn holds(image: LoadedImage, patch: &Patch) -> bool {
    let at = std::ptr::with_exposed_provenance::<u8>(image.address(patch.rva));
    let found = unsafe { std::slice::from_raw_parts(at, patch.bytes.len()) };
    patch.stock.held_by(found)
}

/// Writes `patch`'s bytes over its place in the image.
///
/// # Errors
///
/// Returns Windows' error when the place cannot be made writable.
fn write(image: LoadedImage, patch: &Patch) -> windows::core::Result<()> {
    write_bytes(image, patch.rva, &patch.bytes)
}

/// Writes `bytes` over the image at `rva`, the place opened for the write
/// and its code seen anew.
///
/// # Errors
///
/// Returns Windows' error when the place cannot be made writable.
pub(crate) fn write_bytes(image: LoadedImage, rva: u32, bytes: &[u8]) -> windows::core::Result<()> {
    let at = std::ptr::with_exposed_provenance_mut::<u8>(image.address(rva));
    let length = bytes.len();
    let mut previous = PAGE_PROTECTION_FLAGS(0);
    unsafe {
        VirtualProtect(
            at.cast::<c_void>(),
            length,
            PAGE_EXECUTE_READWRITE,
            &raw mut previous,
        )
    }?;
    unsafe { at.copy_from_nonoverlapping(bytes.as_ptr(), length) };
    let mut ignored = PAGE_PROTECTION_FLAGS(0);
    unsafe { VirtualProtect(at.cast::<c_void>(), length, previous, &raw mut ignored) }?;
    let process = unsafe { GetCurrentProcess() };
    unsafe { FlushInstructionCache(process, Some(at.cast::<c_void>().cast_const()), length) }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use ravana_core::Output;
    use ravana_core::graphics::{DlssMode, FsrMode, Upscaling};
    use ravana_title::output::{Request, Scene, patches, takes};
    use ravana_title::upscaler::{changes, dlss_bias, holds};

    use super::scene;

    /// The bytes from `rva` over `length`.
    fn span(rva: u32, length: usize) -> Range<u64> {
        let start = u64::from(rva);
        start..start + u64::try_from(length).unwrap()
    }

    /// Only the game's own upscaler has its scene capped, and only with the
    /// cap on; DLSS and FSR in every mode get a whole scene.
    #[test]
    fn the_scene_is_capped_only_under_the_games_upscaler() {
        assert_eq!(scene(Upscaling::Game, true), Scene::Capped);
        assert_eq!(scene(Upscaling::Game, false), Scene::Whole);
        assert_eq!(
            scene(Upscaling::Dlss(DlssMode::Performance), true),
            Scene::Whole
        );
        assert_eq!(scene(Upscaling::Fsr(FsrMode::Native), true), Scene::Whole);
    }

    /// For every size the game takes and every DLSS and FSR mode, the
    /// output's changes leave every place Ravana's upscaler checks as that
    /// check asks: none is written but the scene scale, and the scene scale
    /// written is one the check takes, so the upscaler's own share follows.
    #[test]
    fn every_upscaler_finds_the_scene_it_checks_for() {
        let upscalers: Vec<(u32, f32, Scene)> = Upscaling::ALL
            .into_iter()
            .filter_map(|upscaling| {
                Some((
                    upscaling.quality_mode()?,
                    upscaling.scale()?,
                    scene(upscaling, true),
                ))
            })
            .collect();
        assert_eq!(upscalers.len(), 10);
        assert!(upscalers.iter().all(|(_, _, scene)| *scene == Scene::Whole));
        let sizes = (720..=2160).step_by(8).flat_map(|height| {
            (960..=7680)
                .step_by(8)
                .map(move |width| (width, height))
                .filter(|size| takes(*size))
        });
        let mut seen = 0_usize;
        for size in sizes {
            let request = Request {
                size,
                buffers: 2,
                scene: Scene::Whole,
                view_shape: true,
            };
            let written = patches(&request).unwrap();
            for &(quality, scale, _) in &upscalers {
                let (checks, _) = changes(quality, scale);
                for check in checks.iter().chain([&dlss_bias().0]) {
                    let checked = span(check.rva, check.length);
                    for patch in &written {
                        let place = span(patch.rva, patch.bytes.len());
                        if place.start < checked.end && checked.start < place.end {
                            assert_eq!(place, checked, "{size:?} {}", patch.what);
                            assert!(holds(&patch.bytes, &check.stock), "{size:?}");
                        }
                    }
                }
            }
            seen += 1;
        }
        assert!(seen > 10_000);
    }

    /// Every size auto gives a display of its own shape, from 640x480 to
    /// 7680x4320, is one the game takes, and a size set as `WxH` reads as
    /// an output exactly when the game takes it.
    #[test]
    fn outputs_are_sizes_the_game_takes() {
        for height in (480..=4320).step_by(24) {
            for width in (640..=7680).step_by(40) {
                if let Some(size) = Output::own(width, height).size() {
                    assert!(takes(size), "{width}x{height}");
                }
            }
        }
        for height in (700..=2180).step_by(4) {
            for width in (900..=7700).step_by(4) {
                let set = format!("{width}x{height}").parse::<Output>();
                assert_eq!(
                    set.ok().and_then(Output::size),
                    takes((width, height)).then_some((width, height)),
                    "{width}x{height}"
                );
            }
        }
    }
}
