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
//! With `RAVANA_HUD_SHAPE` at 0 the menus and HUD keep the console's 3840
//! by 2160 stage, which the card draws centred at 16:9, while the view
//! still widens to the output's shape.
//! For a size the game's table of display modes does not list, the
//! console's display then lists that size as its mode. `auto` follows
//! the monitor the game goes on, at the size its full screen shows.

use std::ffi::c_void;

use ravana_core::graphics::Upscaling;
use ravana_core::switches::{Flag, Rule, Text};
use ravana_core::{Console, Output};
use ravana_platform::process::record;
use ravana_title::output::{
    Patch, Request, Scene, buffers, listed, patches, pool_with, scene_scale,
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

/// Whether the menus and HUD are laid out on a stage of the output's
/// shape: `RAVANA_HUD_SHAPE`, on unless 0, which keeps the console's.
static HUD_SHAPE: Flag = Flag::new("RAVANA_HUD_SHAPE", Rule::OnUnlessZero);

/// Gives the game in `image` the output the launcher asked for, on
/// `console`, and logs what it makes.
pub(crate) fn apply(image: LoadedImage, console: Console) {
    let Some(output) = OUTPUT.get().and_then(|value| value.parse::<Output>().ok()) else {
        return;
    };
    let output = output.resolve(ravana_platform::window::chosen_size());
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
            ravana_core::graphics::scene_capped(),
        ),
        view_shape: VIEW_SHAPE.on(),
        hud_shape: HUD_SHAPE.on(),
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
    let (stage_width, stage_height) = request.stage();
    if !changes.is_empty() {
        ravana_graphics::output::shapes::plan_stage(request.stage());
    }
    let places: Vec<&str> = changes.iter().map(|patch| patch.what).collect();
    let pool_mib = if changes.is_empty() {
        None
    } else {
        pool_with(request.stage(), size, request.buffers).map(|bytes| bytes >> 20)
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
    use ravana_title::identity::KNOWN_BUILDS;
    use ravana_title::output::{Request, Scene, patches, scene_scale, takes};
    use ravana_title::upscaler::{changes, dlss_bias, holds};
    use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    use super::scene;

    /// The view class's getter as the game calls it: nothing in, the class
    /// in `xmm0`.
    type Class = unsafe extern "system" fn() -> f32;

    /// The 16:9 test as the game calls it: the class in `xmm0`, the answer
    /// in `al`.
    type Wide = unsafe extern "system" fn(f32) -> u8;

    /// The span laid out as the known build's image for the class code:
    /// past its screen's size.
    const IMAGE_SPAN: usize = 0x0A00_0000;

    /// Where the known build keeps its 16/9, as an offset from the image's
    /// base.
    const SIXTEEN_NINE: usize = 0x0615_A1C0;

    /// The bytes from `rva` over `length`.
    fn span(rva: u32, length: usize) -> Range<u64> {
        let start = u64::from(rva);
        start..start + u64::try_from(length).unwrap()
    }

    /// The view class's code and the 16:9 test, as written for a 3440x1440
    /// output, run at their places in a span laid out as the known build's
    /// image: the class is the screen's width over its height, read at
    /// every call, and the game's 16/9 while the height is 0; the test
    /// holds for a class of 16/9 or wider and fails for a narrower one.
    /// With the console's stage kept, the class is the output's 3440 over
    /// 1440 whatever the screen holds, and the test is the same.
    #[test]
    fn the_class_code_runs_as_written() {
        class_code_runs(true);
        class_code_runs(false);
    }

    /// [`the_class_code_runs_as_written`] for a stage of the output's
    /// shape, `hud_shape`, or the console's.
    fn class_code_runs(hud_shape: bool) {
        let written = patches(&Request {
            size: (3440, 1440),
            buffers: 2,
            scene: Scene::Whole,
            view_shape: true,
            hud_shape,
        })
        .unwrap();
        let code: Vec<_> = written
            .iter()
            .filter(|patch| ["view class getter", "view class", "16:9 test"].contains(&patch.what))
            .collect();
        assert_eq!(code.len(), if hud_shape { 3 } else { 2 });
        let place = |what: &str| {
            let patch = code.iter().find(|patch| patch.what == what).unwrap();
            usize::try_from(patch.rva).unwrap()
        };
        let screen = ravana_title::hooks::hooks(KNOWN_BUILDS[0].blake3)
            .unwrap()
            .shape_globals
            .screen;
        let image = unsafe { VirtualAlloc(None, IMAGE_SPAN, MEM_RESERVE, PAGE_NOACCESS) };
        assert!(!image.is_null());
        let at = |offset: usize| image.cast::<u8>().wrapping_add(offset);
        let pages = code
            .iter()
            .map(|patch| (usize::try_from(patch.rva).unwrap(), patch.bytes.len()))
            .chain([(screen, 8), (SIXTEEN_NINE, 4)]);
        for (offset, length) in pages {
            let committed = unsafe {
                VirtualAlloc(
                    Some(at(offset).cast_const().cast()),
                    length,
                    MEM_COMMIT,
                    PAGE_EXECUTE_READWRITE,
                )
            };
            assert!(!committed.is_null());
        }
        for patch in &code {
            let to = at(usize::try_from(patch.rva).unwrap());
            unsafe { to.copy_from_nonoverlapping(patch.bytes.as_ptr(), patch.bytes.len()) };
        }
        let sixteen_nine = 16.0_f32 / 9.0;
        unsafe { at(SIXTEEN_NINE).cast::<f32>().write_unaligned(sixteen_nine) };
        let process = unsafe { GetCurrentProcess() };
        unsafe { FlushInstructionCache(process, Some(image.cast_const()), IMAGE_SPAN) }.unwrap();
        let class =
            unsafe { std::mem::transmute::<usize, Class>(at(place("view class getter")).addr()) };
        let wide = unsafe { std::mem::transmute::<usize, Wide>(at(place("16:9 test")).addr()) };
        let output = 3440.0_f32 / 1440.0;
        for (width, height, live) in [
            (3440_u32, 1440_u32, 3440.0_f32 / 1440.0),
            (2560, 1600, 2560.0 / 1600.0),
            (5120, 1440, 5120.0 / 1440.0),
            (2560, 0, sixteen_nine),
        ] {
            let expected = if hud_shape { live } else { output };
            let sides = [width.to_le_bytes(), height.to_le_bytes()].concat();
            unsafe { at(screen).copy_from_nonoverlapping(sides.as_ptr(), sides.len()) };
            let found = unsafe { class() };
            assert_eq!(found.to_bits(), expected.to_bits(), "{width}x{height}");
        }
        for (shown, expected) in [
            (3440.0_f32 / 1440.0, 1),
            (sixteen_nine, 1),
            (32.0 / 9.0, 1),
            (1.6, 0),
            (4.0 / 3.0, 0),
        ] {
            assert_eq!(unsafe { wide(shown) }, expected, "{shown}");
        }
        unsafe { VirtualFree(image, 0, MEM_RELEASE) }.unwrap();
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
        for (size, hud_shape) in sizes.flat_map(|size| [(size, true), (size, false)]) {
            let request = Request {
                size,
                buffers: 2,
                scene: Scene::Whole,
                view_shape: true,
                hud_shape,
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
        assert!(seen > 20_000);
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

    /// The scene the launch screen says the game's own upscaler draws is
    /// the title's share of each side, truncated, at every output it caps,
    /// and none where the title draws all of it: both work it out from the
    /// console's scene alike.
    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a side times a share of at most 1 truncates to a side no longer"
    )]
    fn the_launch_screen_and_the_title_draw_one_scene() {
        for size in [
            (2560, 1600),
            (3440, 1440),
            (5120, 1440),
            (3840, 2160),
            (3456, 2160),
            (2560, 1080),
            (2560, 1440),
        ] {
            let share = scene_scale(size, Scene::Capped);
            let drawn = (share < 1.0).then(|| {
                let side = |length: u32| (f32::from(u16::try_from(length).unwrap()) * share) as u32;
                (side(size.0), side(size.1))
            });
            assert_eq!(
                ravana_core::graphics::own_scene(size, true),
                drawn,
                "{size:?}"
            );
        }
    }
}
