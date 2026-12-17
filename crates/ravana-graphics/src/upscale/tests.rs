//! DLSS's tests: the Streamline structures laid out as the SDK asserts,
//! the modes the game's render sizes call for, the states, the camera's
//! constants, the game's dispatch read back, and, where Streamline's files
//! and an NVIDIA card are on the PC, DLSS started, handed a device and run
//! on textures of its own; what answers the game's own upscaling on each
//! console, and, where AMD's files are, FSR answering a Series S's
//! FidelityFX calls on the card.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};

use ravana_core::graphics::DlssMode;

use super::abi::{
    self, Adapter, Constants, DlssOptions, DlssSizes, GenerationOptions, GenerationState, Head,
    Needs, Preferences, ReflexOptions,
};
use super::abi::{Resource, Tag, Versions, Viewport};
use super::plan::{self, Lens, View};

/// The offsets Streamline's own source asserts, which may only grow at the
/// end, and those its headers give the rest.
#[test]
fn structures_lay_out_as_the_sdk() {
    assert_eq!(size_of::<Head>(), 32);
    assert_eq!(offset_of!(Preferences, plugins), 40);
    assert_eq!(offset_of!(Preferences, log_folder), 56);
    assert_eq!(offset_of!(Preferences, flags), 88);
    assert_eq!(offset_of!(Preferences, load), 96);
    assert_eq!(offset_of!(Preferences, engine_version), 120);
    assert_eq!(offset_of!(Preferences, render_api), 136);
    assert_eq!(offset_of!(Tag, extent), 48);
    assert_eq!(size_of::<Tag>(), 64);
    assert_eq!(offset_of!(Resource, state), 64);
    assert_eq!(offset_of!(Resource, address), 88);
    assert_eq!(offset_of!(Resource, own), 104);
    assert_eq!(size_of::<Resource>(), 112);
    assert_eq!(offset_of!(Constants, offsets), 352);
    assert_eq!(offset_of!(Constants, axes), 376);
    assert_eq!(offset_of!(Constants, planes), 424);
    assert_eq!(offset_of!(Constants, switches), 444);
    assert_eq!(offset_of!(Constants, switches) + abi::JITTERED, 450);
    assert_eq!(offset_of!(Constants, separation), 452);
    assert_eq!(size_of::<Constants>(), 456);
    assert_eq!(offset_of!(Versions, pair) + size_of::<abi::Version>(), 44);
    assert_eq!(offset_of!(Adapter, vulkan), 48);
    assert_eq!(offset_of!(Needs, versions), 56);
    assert_eq!(offset_of!(Needs, vulkan), 104);
    assert_eq!(size_of::<Needs>(), 184);
    assert_eq!(size_of::<Viewport>(), 40);
    assert_eq!(offset_of!(DlssOptions, hdr), 56);
    assert_eq!(offset_of!(DlssOptions, models), 60);
    assert_eq!(offset_of!(DlssOptions, own_exposure), 84);
    assert_eq!(size_of::<DlssOptions>(), 88);
    assert_eq!(offset_of!(DlssSizes, most), 52);
    assert_eq!(size_of::<DlssSizes>(), 64);
    assert_eq!(offset_of!(GenerationOptions, back_buffers), 52);
    assert_eq!(offset_of!(GenerationOptions, colour), 64);
    assert_eq!(offset_of!(GenerationOptions, formats), 72);
    assert_eq!(offset_of!(GenerationOptions, failed), 96);
    assert_eq!(offset_of!(GenerationOptions, reflex_matrices), 104);
    assert_eq!(offset_of!(GenerationOptions, parallelism), 108);
    assert_eq!(offset_of!(GenerationOptions, recompose), 112);
    assert_eq!(offset_of!(GenerationOptions, target_rate), 116);
    assert_eq!(size_of::<GenerationOptions>(), 120);
    assert_eq!(offset_of!(GenerationState, status), 40);
    assert_eq!(offset_of!(GenerationState, presented), 48);
    assert_eq!(offset_of!(GenerationState, most_generated), 52);
    assert_eq!(offset_of!(GenerationState, inputs_fence), 64);
    assert_eq!(offset_of!(GenerationState, dynamic), 80);
    assert_eq!(size_of::<GenerationState>(), 88);
    assert_eq!(offset_of!(ReflexOptions, tune_by_markers), 40);
    assert_eq!(offset_of!(ReflexOptions, key), 42);
    assert_eq!(offset_of!(ReflexOptions, thread), 44);
    assert_eq!(size_of::<ReflexOptions>(), 48);
    assert_eq!(abi::KIND_GENERATION_OPTIONS.first, 0xFAC5_F1CB);
    assert_eq!(
        abi::KIND_GENERATION_STATE.last,
        [0x97, 0xFA, 0xE7, 0x41, 0x12, 0xF9, 0xBC, 0x61]
    );
    assert_eq!(abi::KIND_TAG.first, 0x4C6A_5AAD);
    assert_eq!(
        abi::KIND_TAG.last,
        [0x87, 0xFF, 0x1A, 0xF3, 0x84, 0x5B, 0xE6, 0x53]
    );
    assert_eq!(abi::SDK >> 48, 2);
    assert_eq!((abi::SDK >> 32) & 0xFFFF, 14);
    assert_eq!((abi::SDK >> 16) & 0xFFFF, 16);
    assert_eq!(abi::result(0), "eOk");
    assert_eq!(abi::result(26), "eErrorMissingConstants");
    assert_eq!(abi::result(-3), "an unknown result");
}

/// What DLSS answers for a 2560x1440 output, Ultra Quality having no
/// size there.
fn answered(mode: u32) -> Option<[u32; 2]> {
    match mode {
        abi::MODE_DLAA => Some([2560, 1440]),
        abi::MODE_QUALITY => Some([1707, 960]),
        abi::MODE_BALANCED => Some([1485, 835]),
        abi::MODE_PERFORMANCE => Some([1280, 720]),
        abi::MODE_ULTRA_PERFORMANCE => Some([853, 480]),
        _ => None,
    }
}

/// The render each mode makes the game draw at, as it truncates, calls
/// for that mode, by DLSS's sizes and by the published ones alike; a
/// render past the output or empty calls for none; a driver answering
/// one size for every mode still leaves the right one.
#[test]
fn the_game_s_renders_call_for_their_modes() {
    let output = [2560, 1440];
    for (mode, render, value) in [
        (DlssMode::Dlaa, [2560, 1440], abi::MODE_DLAA),
        (DlssMode::Quality, [1706, 960], abi::MODE_QUALITY),
        (DlssMode::Balanced, [1484, 835], abi::MODE_BALANCED),
        (DlssMode::Performance, [1280, 720], abi::MODE_PERFORMANCE),
        (
            DlssMode::UltraPerformance,
            [853, 480],
            abi::MODE_ULTRA_PERFORMANCE,
        ),
    ] {
        assert_eq!(plan::dlss_value(mode), value);
        assert_eq!(
            plan::mode_for(render, output, &answered),
            Some(value),
            "{mode:?}"
        );
        assert_eq!(
            plan::mode_for(render, output, &|_| None),
            Some(value),
            "{mode:?}"
        );
    }
    assert_eq!(plan::mode_for([2561, 1440], output, &answered), None);
    assert_eq!(plan::mode_for([0, 1440], output, &answered), None);
    assert_eq!(plan::mode_among([1706, 960], output, &|_| None), None);
    assert_eq!(
        plan::mode_for([1706, 960], output, &|_| Some([853, 480])),
        Some(abi::MODE_QUALITY)
    );
    assert_eq!(
        plan::published_size(abi::MODE_BALANCED, output),
        Some([1485, 836])
    );
    assert_eq!(
        plan::published_size(abi::MODE_QUALITY, output),
        Some([1707, 960])
    );
    assert_eq!(
        plan::mode_name(abi::MODE_ULTRA_PERFORMANCE),
        "Ultra Performance"
    );
    assert_eq!(plan::preset_value(" K "), Some(11));
    assert_eq!(plan::preset_value("default"), Some(0));
    assert_eq!(plan::preset_value("z"), None);
}

/// The game's FidelityFX states read as the PC's: the reads it names
/// kept, a copy's or the common state read as the shader-resource states,
/// and the output always written as unordered access.
#[test]
fn states_read_as_the_pc_s() {
    assert_eq!(plan::meant_state(0xC), Some(0xC0));
    assert_eq!(plan::meant_state(0x200), Some(0x10));
    assert_eq!(plan::meant_state(0x14), None);
    assert_eq!(plan::read_state(0x4), 0x40);
    assert_eq!(plan::read_state(0x10), 0xC0);
    assert_eq!(plan::read_state(0x1), 0xC0);
    assert_eq!(plan::read_state(0x14), 0xC0);
    assert_eq!(plan::write_state(0x2), 0x8);
    assert_eq!(plan::write_state(0x100), 0x8);
}

/// A dispatch's camera with these flags.
fn view(flags: u32) -> View {
    View {
        jitter: [0.25, -0.5],
        motion: [1484.0, 835.0],
        render: [1484, 835],
        output: [2560, 1440],
        near: 0.15,
        far: 10_000.0,
        fov_y: 0.9,
        reset: true,
        flags,
    }
}

/// The constants follow the dispatch: jitter and motion as it names them,
/// the motion scale divided by the size the vectors cover, the flags as
/// the library's, and multipliers on each side.
#[test]
fn constants_follow_the_dispatch() {
    let constants = view(plan::HDR | plan::INVERTED_DEPTH).constants([1.0; 2], [1.0; 2]);
    assert_eq!(constants.offsets[0], [0.25, -0.5]);
    assert_eq!(constants.offsets[1], [1.0, 1.0]);
    assert_eq!(constants.switches[abi::INVERTED], abi::YES);
    assert_eq!(constants.switches[abi::RESET], abi::YES);
    assert_eq!(constants.switches[abi::CAMERA_IN_VECTORS], abi::YES);
    assert_eq!(constants.switches[abi::JITTERED], abi::NO);
    assert_eq!((constants.planes[0], constants.planes[1]), (0.15, 10_000.0));
    let turned = view(plan::JITTER_CANCELLED).constants([-1.0, 1.0], [1.0, -2.0]);
    assert_eq!(turned.offsets[0], [-0.25, -0.5]);
    assert_eq!(turned.offsets[1], [1.0, -2.0]);
    assert_eq!(turned.switches[abi::INVERTED], abi::NO);
    assert_eq!(turned.switches[abi::JITTERED], abi::YES);
    let display = view(plan::DISPLAY_MOTION);
    assert_eq!(display.motion_covers(), [2560, 1440]);
    assert_eq!(
        display.motion_scale([1.0; 2]),
        [1484.0 / 2560.0, 835.0 / 1440.0]
    );
    assert_eq!(plan::multipliers(Some("-1, 1")), [-1.0, 1.0]);
    assert_eq!(plan::multipliers(Some("1")), [1.0, 1.0]);
    assert_eq!(plan::multipliers(Some("1,x")), [1.0, 1.0]);
    assert_eq!(plan::multipliers(None), [1.0, 1.0]);
}

/// A Series S scene of DLSS Performance on the whole grid, 960x544 at a
/// 1920x1080 output, runs at its own size throughout: Balanced is the
/// first mode whose size holds it, as Performance's 960x540 does not, the
/// motion vectors cover 960x544, the motion scale the game gives for that
/// size divides to one, the jitter passes as the game gives it, and the
/// lens takes the scene's aspect, not the mode's own.
#[test]
fn a_scene_up_to_a_line_runs_at_its_own_size() {
    let view = View {
        jitter: [0.375, -0.125],
        motion: [960.0, 544.0],
        render: [960, 544],
        output: [1920, 1080],
        near: 0.15,
        far: 10_000.0,
        fov_y: 0.9,
        reset: false,
        flags: plan::HDR,
    };
    let published = |mode: u32| plan::published_size(mode, view.output);
    assert_eq!(
        plan::mode_for(view.render, view.output, &published),
        Some(abi::MODE_BALANCED)
    );
    assert_eq!(published(abi::MODE_PERFORMANCE), Some([960, 540]));
    assert_eq!(view.motion_covers(), [960, 544]);
    let constants = view.constants([1.0; 2], [1.0; 2]);
    assert_eq!(constants.offsets[0], [0.375, -0.125]);
    assert_eq!(constants.offsets[1], [1.0, 1.0]);
    assert!((constants.planes[3] - 960.0 / 544.0).abs() < 1e-6);
}

/// Where a point at `depth` metres lands in clip depth through `matrix`.
fn clip_depth(matrix: &abi::Matrix, depth: f32) -> f32 {
    (depth * matrix[2][2] + matrix[3][2]) / (depth * matrix[2][3] + matrix[3][3])
}

/// The projection puts the near and far planes at the depths each
/// convention says, an endless one sends far points to 0, its inverse
/// undoes it, and inputs that make no projection make none.
#[test]
fn lenses_place_their_planes() {
    let lens = Lens::of(0.5, 100.0, 1.2, 16.0 / 9.0, false).unwrap();
    assert!(clip_depth(&lens.matrix(), 0.5).abs() < 1e-5);
    assert!((clip_depth(&lens.matrix(), 100.0) - 1.0).abs() < 1e-5);
    let inverted = Lens::of(0.5, 100.0, 1.2, 16.0 / 9.0, true).unwrap();
    assert!((clip_depth(&inverted.matrix(), 0.5) - 1.0).abs() < 1e-5);
    assert!(clip_depth(&inverted.matrix(), 100.0).abs() < 1e-5);
    let endless = Lens::of(0.5, f32::MAX, 1.2, 1.0, true).unwrap();
    assert!((clip_depth(&endless.matrix(), 0.5) - 1.0).abs() < 1e-5);
    assert!(clip_depth(&endless.matrix(), 1e7) < 1e-6);
    for lens in [lens, inverted, endless] {
        let (matrix, inverse) = (lens.matrix(), lens.inverse());
        let columns: [[f32; 4]; 4] =
            std::array::from_fn(|column| std::array::from_fn(|row| inverse[row][column]));
        for (row, line) in matrix.iter().enumerate() {
            for (column, down) in columns.iter().enumerate() {
                let product: f32 = line.iter().zip(down).map(|(a, b)| a * b).sum();
                let identity = if row == column { 1.0 } else { 0.0 };
                assert!(
                    (product - identity).abs() < 1e-4,
                    "{row} {column} {product}"
                );
            }
        }
    }
    assert_eq!(Lens::of(0.0, 100.0, 1.2, 1.0, false), None);
    assert_eq!(Lens::of(0.5, 100.0, 4.0, 1.0, false), None);
}

/// The plain scale's views take typed formats: typeless ones made typed,
/// sRGB written through its plain twin, and an unknown format refused.
#[test]
fn the_plain_scale_takes_typed_formats() {
    assert_eq!(super::scale::typed(9, false), Some(10));
    assert_eq!(super::scale::typed(29, false), Some(29));
    assert_eq!(super::scale::typed(29, true), Some(28));
    assert_eq!(super::scale::typed(91, true), Some(87));
    assert_eq!(super::scale::typed(40, false), None);
}

/// The library's warning that the card is over its budget is its own
/// result, told apart from every refusal.
#[test]
fn the_budget_warning_is_named() {
    assert_eq!(abi::result(abi::WARN_OUT_OF_VRAM), "eWarnOutOfVRAM");
    assert!((0..abi::WARN_OUT_OF_VRAM).all(|code| abi::result(code) != "eWarnOutOfVRAM"));
}

/// The Series X console's own temporal upscaler starts its history again
/// when the vertical field of view moves more than 0.2 radians between two
/// upscalings, either way: from the 0 an upscaler starts with any ordinary
/// field of view does; exactly 0.2 does not, the next float above it does;
/// a step within it does not; a move to or from NaN never does.
#[test]
fn the_console_s_field_of_view_rule() {
    use super::fidelityfx::fov_jumped;
    let jump = 0.2_f32;
    let past = f32::from_bits(jump.to_bits() + 1);
    assert!(fov_jumped(0.0, 0.87));
    assert!(!fov_jumped(0.0, jump));
    assert!(fov_jumped(0.0, past));
    assert!(fov_jumped(past, 0.0));
    assert!(!fov_jumped(0.87, 0.95));
    assert!(fov_jumped(0.87, 1.2));
    assert!(fov_jumped(1.2, 0.87));
    assert!(!fov_jumped(0.87, f32::NAN));
    assert!(!fov_jumped(f32::NAN, 0.87));
}

/// The DLSS line's spread over a second's upscalings: the resets DLSS
/// took and those its history kept from it counted, the jitter's least and
/// most on each axis and the frame times' and the exposures' least and
/// most kept, a NaN leaving them as they were; nothing before the first.
#[test]
fn the_dlss_line_spreads_resets_jitter_and_frame_times() {
    use super::record::Spread;
    let none = Spread::default();
    assert_eq!(none.jitter_words(), "-");
    assert_eq!(none.frame_ms_words(), "-");
    assert_eq!(none.pre_exposure_words(), "-");
    let spread = none
        .with((true, true), [0.25, -0.5], (33.5, 0.5))
        .with((false, false), [-0.375, 0.125], (98.5, 2.25))
        .with((true, true), [0.0, 0.0], (f32::NAN, f32::NAN))
        .with((true, false), [0.125, 0.0], (40.0, 1.0));
    assert_eq!(spread.resets, 2);
    assert_eq!(spread.kept, 1);
    let bits = |pair: [f32; 2]| pair.map(f32::to_bits);
    let [least, most] = spread.jitter.unwrap();
    assert_eq!(bits(least), bits([-0.375, -0.5]));
    assert_eq!(bits(most), bits([0.25, 0.125]));
    assert_eq!(bits(spread.frame_ms.unwrap()), bits([33.5, 98.5]));
    assert_eq!(spread.jitter_words(), "x -0.375..0.250 y -0.500..0.125");
    assert_eq!(spread.frame_ms_words(), "33.5..98.5");
    assert_eq!(spread.pre_exposure_words(), "0.5000..2.2500");
}

/// The import names DLSS wraps are the FidelityFX loader's five; any other
/// name keeps its own.
#[test]
fn five_imports_are_wrapped() {
    for name in [
        "ffxCreateContext",
        "ffxDestroyContext",
        "ffxConfigure",
        "ffxQuery",
        "ffxDispatch",
    ] {
        assert!(super::fidelityfx::wrap(name, 0x1000).is_some(), "{name}");
    }
    assert_eq!(super::fidelityfx::wrap("ffxGetVersion", 0x1000), None);
}

/// What answers the game's own upscaling on `console` with the console's
/// network at `network`, where DLSS's start goes through, `dlss`, and AMD
/// FSR's, `fsr`; with which of the two were tried, DLSS first.
fn answered_with(
    console: ravana_core::Console,
    network: super::Network,
    dlss: bool,
    fsr: bool,
) -> (Option<ravana_core::graphics::Upscaling>, [bool; 2]) {
    let tried = std::cell::Cell::new([false; 2]);
    let answer = super::answer(
        console,
        network,
        || {
            tried.set([true, tried.get()[1]]);
            dlss
        },
        || {
            tried.set([tried.get()[0], true]);
            fsr
        },
    );
    (answer, tried.get())
}

/// On a Series S the game's own upscaling is answered by DLSS where the
/// card runs it, AMD FSR left unstarted; by AMD FSR where DLSS does not
/// start and FSR does; and by neither, the console's network, where
/// neither starts. With the network ahead of FSR, DLSS still answers where
/// it starts and the network runs where it does not, FSR never started;
/// with the network always, on a Series X, nothing is started and nothing
/// answers.
#[test]
fn the_series_s_upscaling_is_answered_dlss_first() {
    use super::Network;
    use ravana_core::Console;
    use ravana_core::graphics::{FsrMode, Upscaling};
    let fsr = Some(Upscaling::Fsr(FsrMode::Quality));
    let dlss = Some(Upscaling::Dlss(DlssMode::Quality));
    let s = Console::SeriesS;
    assert_eq!(
        answered_with(s, Network::Last, true, true),
        (dlss, [true, false])
    );
    assert_eq!(
        answered_with(s, Network::Last, false, true),
        (fsr, [true, true])
    );
    assert_eq!(
        answered_with(s, Network::Last, false, false),
        (None, [true, true])
    );
    assert_eq!(
        answered_with(s, Network::BeforeFsr, true, true),
        (dlss, [true, false])
    );
    assert_eq!(
        answered_with(s, Network::BeforeFsr, false, true),
        (None, [true, false])
    );
    assert_eq!(
        answered_with(s, Network::Always, true, true),
        (None, [false, false])
    );
    assert_eq!(
        answered_with(Console::SeriesX, Network::Last, true, true),
        (None, [false, false])
    );
}

/// The game's own temporal upscaler runs only with `RAVANA_S_TEMPORAL`
/// on and nothing asking for the console's network. `RAVANA_CONSOLE_FSR4`
/// at 1 or 2 keeps the network, and so does the switch at 0.
#[test]
fn the_temporal_upscaler_takes_what_nothing_answers() {
    use super::{Network, takes_temporal};
    assert!(takes_temporal(true, Network::of(None)));
    assert!(takes_temporal(true, Network::of(Some(0))));
    assert!(!takes_temporal(true, Network::of(Some(1))));
    assert!(!takes_temporal(true, Network::of(Some(2))));
    assert!(!takes_temporal(false, Network::of(None)));
}

/// `RAVANA_CONSOLE_FSR4` reads 1 as the network ahead of AMD FSR, 2 as the
/// network always, and anything else, unset included, as the network last.
#[test]
fn the_network_switch_reads_its_place() {
    use super::Network;
    assert_eq!(Network::of(Some(1)), Network::BeforeFsr);
    assert_eq!(Network::of(Some(2)), Network::Always);
    assert_eq!(Network::of(None), Network::Last);
    assert_eq!(Network::of(Some(0)), Network::Last);
    assert_eq!(Network::of(Some(7)), Network::Last);
}

/// Ravana's home for this PC's user.
fn ravana_home() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Ravana"))
}

/// The variable that tells [`answered_child`] it runs in the process
/// [`fsr_answers_a_series_s_where_it_can`] made for it.
const ANSWERED_CHILD: &str = "RAVANA_TEST_ANSWERED_CHILD";

/// The address the stand-in for the game's own upscaler names.
const GAME_UPSCALER: usize = 0x5EED_0000;

/// What the stand-in for the game's own answers to a query: a code no
/// answer of AMD's gives.
const UNANSWERED: u32 = 0xBAD;

/// `ffxCreateContext`'s shape.
type Create = unsafe extern "C" fn(*mut *mut c_void, *mut u64, *const c_void) -> u32;

/// `ffxDestroyContext`'s shape.
type Destroy = unsafe extern "C" fn(*mut *mut c_void, *const c_void) -> u32;

/// `ffxQuery`'s shape.
type Call = unsafe extern "C" fn(*mut *mut c_void, *mut u64) -> u32;

/// The game's own upscaler made, as a stand-in: it names one at
/// [`GAME_UPSCALER`] and succeeds.
unsafe extern "C" fn made_here(context: *mut *mut c_void, _: *mut u64, _: *const c_void) -> u32 {
    unsafe { context.write(std::ptr::without_provenance_mut(GAME_UPSCALER)) };
    0
}

/// The game's own upscaler let go of, as a stand-in: it succeeds.
unsafe extern "C" fn gone_here(_: *mut *mut c_void, _: *const c_void) -> u32 {
    0
}

/// The game's own upscaler asked, as a stand-in: it answers nothing.
unsafe extern "C" fn asked_here(_: *mut *mut c_void, _: *mut u64) -> u32 {
    UNANSWERED
}

/// Where AMD's FidelityFX files are in the home of this PC's user,
/// [`answered_child`] in a process of its own, Streamline's folder named
/// where DLSS's files are not, so FSR answers as on a card without DLSS:
/// AMD's runtime loads into the whole process and works the device there.
/// It passes.
#[test]
fn fsr_answers_a_series_s_where_it_can() {
    if !ravana_home().is_some_and(|home| super::ffx::fetched(&super::ffx::folder(&home))) {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "upscale::tests::answered_child",
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(ANSWERED_CHILD, "1")
        .env(
            "RAVANA_STREAMLINE_DIR",
            std::env::temp_dir().join("ravana-test-no-streamline"),
        )
        .env_remove("RAVANA_CONSOLE_FSR4")
        .env_remove("RAVANA_UPSCALING")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Run by [`fsr_answers_a_series_s_where_it_can`] alone, where AMD's
/// files are here and the card runs FSR: on a Series S with the game's own
/// upscaling asked and DLSS's files not found, the start passes DLSS over,
/// loads AMD's libraries and FSR answers it,
/// running with nothing in the way, and the game's FidelityFX calls go
/// through Ravana's functions: an upscaler made at the console's sizes,
/// 1280x720 to 1920x1080, gets one of AMD's on the card, whose jitter
/// sequence, 8 times the scale squared, 18 long, answers the game's
/// question in place of the game's own, and which goes with the game's,
/// with no error from AMD's runtime. Elsewhere, and in any other run,
/// nothing runs.
#[test]
fn answered_child() {
    use ravana_core::Console;
    use ravana_core::graphics::{FrameGeneration, FsrMode, Upscaling};
    if std::env::var_os(ANSWERED_CHILD).is_none() {
        return;
    }
    let Some(home) = ravana_home() else {
        return;
    };
    assert!(crate::set_console(Console::SeriesS));
    super::start(&home, Upscaling::Game, FrameGeneration::Off);
    let fsr = Upscaling::Fsr(FsrMode::Quality);
    assert_eq!(super::answered(), Some(fsr));
    assert_eq!(super::started(), Ok(()));
    assert_eq!(crate::effective::effective().upscaling.runs, fsr);
    assert!(crate::host::host().is_some());
    let ours = |name: &str, theirs: usize| {
        super::interposed(super::fidelityfx::LOADER, name, theirs).unwrap()
    };
    let create = unsafe {
        std::mem::transmute::<usize, Create>(ours("ffxCreateContext", made_here as Create as usize))
    };
    let query = unsafe {
        std::mem::transmute::<usize, Call>(ours("ffxQuery", asked_here as Call as usize))
    };
    let destroy = unsafe {
        std::mem::transmute::<usize, Destroy>(ours(
            "ffxDestroyContext",
            gone_here as Destroy as usize,
        ))
    };
    let flags = u64::from(plan::HDR | plan::INVERTED_DEPTH | plan::OWN_EXPOSURE);
    let mut making = [
        super::ffx::MAKE_UPSCALER,
        0,
        flags | (0x500 << 32),
        0x2D0 | (0x780 << 32),
        0x438,
        0,
    ];
    let _ = super::ffx::errors_since();
    let mut context = std::ptr::null_mut();
    let made = unsafe { create(&raw mut context, making.as_mut_ptr(), std::ptr::null()) };
    assert_eq!(made, super::ffx::OK);
    assert_eq!(context.addr(), GAME_UPSCALER);
    let mut phases = 0_i32;
    let mut asking = super::ffx::JitterPhases {
        header: super::ffx::Header::of(super::ffx::JITTER_PHASES),
        render_width: 1280,
        display_width: 1920,
        phases: &raw mut phases,
    };
    let answered = unsafe { query(&raw mut context, (&raw mut asking).cast()) };
    assert_eq!((answered, phases), (super::ffx::OK, 18));
    assert_eq!(unsafe { destroy(&raw mut context, std::ptr::null()) }, 0);
    assert_eq!(super::ffx::errors_since(), 0);
}

/// Streamline's folder under the home of this PC's user, where `ravana
/// get dlss` puts it; none when it is not there.
fn fetched() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Ravana");
    let folder = super::library::folder(&home);
    folder.join("sl.interposer.dll").is_file().then_some(folder)
}

/// The variable that tells [`dlss_child`] it runs in the process
/// [`dlss_runs_where_it_can`] made for it.
const DLSS_CHILD: &str = "RAVANA_TEST_DLSS_CHILD";

/// Where Streamline's files are, [`dlss_child`] in a process of its own:
/// Streamline hooks the graphics calls of the whole process, so the card
/// tests running beside it in the same process could end it. It passes.
#[test]
fn dlss_runs_where_it_can() {
    if fetched().is_none() {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "upscale::tests::dlss_child",
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(DLSS_CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Run by [`dlss_runs_where_it_can`] alone, where Streamline's files and a
/// card that runs DLSS are on this PC: Streamline starts, takes a device
/// made after it, answers DLSS's sizes for a 2560x1440 output, and runs
/// DLSS Balanced on textures of its own without the device going; then it
/// shuts down. Elsewhere, and in any other run, nothing runs.
#[test]
fn dlss_child() {
    if std::env::var_os(DLSS_CHILD).is_none() {
        return;
    }
    let Some(folder) = fetched() else {
        return;
    };
    match super::library::start(&folder, false) {
        Ok(()) => {}
        Err(why) if why == super::library::NOT_HERE => return,
        Err(why) => panic!("Streamline did not start: {why}"),
    }
    let card = crate::adapter::chosen().unwrap();
    let mut device: Option<windows::Win32::Graphics::Direct3D12::ID3D12Device> = None;
    unsafe {
        windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(
            &card.adapter,
            windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0,
            &raw mut device,
        )
    }
    .unwrap();
    let device = device.unwrap();
    super::library::device_made(&device);
    let dlss = super::library::dlss().unwrap();
    let options = DlssOptions::at(abi::MODE_BALANCED, [2560, 1440], 0);
    let mut sizes = DlssSizes::empty();
    assert_eq!(
        unsafe { (dlss.sizes)(&raw const options, &raw mut sizes) },
        0
    );
    assert_eq!(sizes.best, [1485, 835]);
    takes_every_render_size(dlss);
    for frame in 1..=3 {
        run_on_stand_ins(&device, dlss, frame);
    }
    super::library::shut_down();
}

/// Every DLSS mode's scene, on the whole grid as the game is made to draw
/// it at 2560x1440, 1920x1080, 2560x1600 and 3840x2160, lies within what
/// DLSS takes for the mode Ravana gives it, for the model DLSS picks and
/// for M: no larger than that mode's own size, which Streamline makes the
/// feature at, and no smaller than the least it takes. DLSS Performance's
/// 960x544 at 1920x1080, a line past its own 960x540, goes to Balanced's
/// feature, which takes it.
fn takes_every_render_size(dlss: super::library::Dlss) {
    use ravana_core::graphics::{DlssMode, Grid, Upscaling};
    for output in [[2560, 1440], [1920, 1080], [2560, 1600], [3840, 2160]] {
        for model in [0, 13] {
            let answer = |mode: u32| {
                let options = DlssOptions::at(mode, output, model);
                let mut sizes = DlssSizes::empty();
                let code = unsafe { (dlss.sizes)(&raw const options, &raw mut sizes) };
                (code == 0 && sizes.best[0] > 0).then_some(sizes)
            };
            let modes = Upscaling::ALL
                .into_iter()
                .filter(|setting| matches!(setting, Upscaling::Dlss(_)));
            for setting in modes {
                let (width, height) = setting
                    .render_size_on((output[0], output[1]), Grid::All)
                    .unwrap();
                let render = [width, height];
                let chosen = plan::mode_for(render, output, &|tried| {
                    answer(tried).map(|sizes| sizes.best)
                })
                .unwrap_or_else(|| panic!("{setting} at {output:?}: no mode holds {render:?}"));
                let sizes = answer(chosen).unwrap();
                assert!(
                    render[0] >= sizes.least[0] && render[1] >= sizes.least[1],
                    "{setting} at {output:?} draws {render:?}, under the least {:?} of {}",
                    sizes.least,
                    plan::mode_name(chosen)
                );
                assert!(
                    render[0] <= sizes.best[0] && render[1] <= sizes.best[1],
                    "{setting} at {output:?} draws {render:?}, past {}'s own {:?}",
                    plan::mode_name(chosen),
                    sizes.best
                );
                if setting == Upscaling::Dlss(DlssMode::Performance) && output == [1920, 1080] {
                    assert_eq!((render, chosen), ([960, 544], abi::MODE_BALANCED));
                }
            }
        }
    }
}

/// A texture of the test's own: `size`, DXGI `format`, `flags`, made in
/// `state`.
pub(super) fn stand_in(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    size: [u32; 2],
    format: i32,
    flags: i32,
    state: i32,
) -> windows::Win32::Graphics::Direct3D12::ID3D12Resource {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATES,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAGS(flags),
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATES(state),
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// DLSS Balanced from a 1485x835 colour, depth and motion of the test's
/// own into a 2560x1440 output, as frame `frame`, run on the card and
/// waited for: Streamline takes every call and the device stays.
fn run_on_stand_ins(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    dlss: super::library::Dlss,
    frame: u32,
) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12CommandAllocator, ID3D12GraphicsCommandList,
    };
    use windows::core::Interface;
    let library = super::library::library().unwrap();
    let render = [1485, 835];
    let output = [2560, 1440];
    let textures = [
        (
            stand_in(device, render, 10, 0, 0xC0),
            abi::COLOUR_IN_BUFFER,
            render,
            0xC0,
        ),
        (
            stand_in(device, render, 41, 0, 0xC0),
            abi::DEPTH_BUFFER,
            render,
            0xC0,
        ),
        (
            stand_in(device, render, 34, 0, 0xC0),
            abi::MOTION_BUFFER,
            render,
            0xC0,
        ),
        (
            stand_in(device, output, 10, 0x4, 0x8),
            abi::COLOUR_OUT_BUFFER,
            output,
            0x8,
        ),
    ];
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    let viewport = Viewport::numbered(1);
    let mut options = DlssOptions::at(abi::MODE_BALANCED, output, 0);
    options.own_exposure = abi::YES;
    assert_eq!(
        unsafe { (dlss.set_options)(&raw const viewport, &raw const options) },
        0
    );
    let mut token: *mut abi::Token = std::ptr::null_mut();
    assert_eq!(
        unsafe { (library.new_token)(&raw mut token, &raw const frame) },
        0
    );
    let camera = View {
        render,
        output,
        motion: [1485.0, 835.0],
        flags: plan::HDR | plan::INVERTED_DEPTH,
        ..view(0)
    };
    let constants = camera.constants([1.0; 2], [1.0; 2]);
    assert_eq!(
        unsafe { (library.set_constants)(&raw const constants, token, &raw const viewport) },
        0
    );
    let mut resources: Vec<(Resource, u32, [u32; 2])> = textures
        .iter()
        .map(|(texture, buffer, size, state)| {
            (Resource::texture(texture.as_raw(), *state), *buffer, *size)
        })
        .collect();
    let tags: Vec<Tag> = resources
        .iter_mut()
        .map(|(resource, buffer, size)| Tag {
            head: Head::of(abi::KIND_TAG, 1),
            resource: std::ptr::from_mut(resource),
            buffer: *buffer,
            lifecycle: abi::UNTIL_EVALUATE,
            extent: [0, 0, size[0], size[1]],
        })
        .collect();
    let mut inputs: Vec<*const Head> = vec![std::ptr::from_ref(&viewport.head)];
    inputs.extend(tags.iter().map(|tag| std::ptr::from_ref(&tag.head)));
    let count = u32::try_from(inputs.len()).unwrap();
    let code =
        unsafe { (library.evaluate)(abi::DLSS, token, inputs.as_ptr(), count, list.as_raw()) };
    assert_eq!(code, 0, "{}", abi::result(code));
    run_and_wait(device, &list);
}

/// Closes `list`, runs it on a queue of its own and waits for the card,
/// at most 30 seconds, the device still there after.
pub(super) fn run_and_wait(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList,
) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
        ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence,
    };
    use windows::core::Interface;
    let direct = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&raw const direct) }.unwrap();
    unsafe { list.Close() }.unwrap();
    let lists = [Some(list.cast::<ID3D12CommandList>().unwrap())];
    unsafe { queue.ExecuteCommandLists(&lists) };
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    let started = std::time::Instant::now();
    while unsafe { fence.GetCompletedValue() } < 1 {
        assert!(
            started.elapsed().as_secs() < 30,
            "the card never finished DLSS"
        );
        std::thread::yield_now();
    }
    assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok());
}

/// Work of Ravana's at a place of a game's list keeps that place among the
/// list's calls: a draw, the work, then a draw are applied in that order,
/// written down with `RAVANA_THIN`, behind a call held until all three are
/// written, as at once without it.
#[test]
fn work_keeps_its_place_in_the_list() {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;
    use windows::core::Interface;

    use crate::draw::run::draw_instanced;
    use crate::list::host::HostList;
    use crate::list::object::{List, make_list};
    use crate::object::{Object, S_OK, release};

    if crate::host::host().is_none() {
        return;
    }
    let mut list = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    assert_eq!(
        unsafe { make_list(0, false, &raw const id, &raw mut list) },
        S_OK
    );
    let calls = |list: *mut c_void| {
        let fields = unsafe { Object::<List>::state(list) }.lock();
        fields.host.as_ref().map_or(0, HostList::title_calls)
    };
    let before = calls(list);
    let seen = Arc::new(AtomicU64::new(0));
    let noted = Arc::clone(&seen);
    let (open, gate) = std::sync::mpsc::channel::<()>();
    if crate::list::thin::THIN.on() {
        let hold = move |_| {
            let _ = gate.recv();
        };
        unsafe { crate::list::thin::write(list, hold) };
    }
    unsafe { draw_instanced(list, 3, 1, 0, 0) };
    let placed = super::record::at_place(list.expose_provenance(), move |_, host| {
        noted.store(host.title_calls(), Ordering::Release);
        false
    });
    unsafe { draw_instanced(list, 3, 1, 0, 0) };
    let _ = open.send(());
    unsafe { crate::list::thin::settle(list) };
    assert!(placed);
    assert_eq!(seen.load(Ordering::Acquire), before + 2);
    assert_eq!(calls(list), before + 3);
    assert_eq!(unsafe { release::<List>(list) }, 0);
}

/// The sizes DLSS was asked to upscale between pack into one word for the
/// panels and read back side for side, a side past 16 bits kept to them;
/// nothing packed reads as none.
#[test]
fn packs_the_sizes_the_panels_read() {
    let word = super::record::packed([1484, 835], [2560, 1440]);
    assert_eq!(
        super::record::unpacked(word),
        Some(([1484, 835], [2560, 1440]))
    );
    let wide = super::record::packed([70_000, 1], [2, 3]);
    assert_eq!(super::record::unpacked(wide), Some(([0xFFFF, 1], [2, 3])));
    assert_eq!(super::record::unpacked(0), None);
}

/// A present tags the frame without the interface wherever it has one; the
/// game's interface with it only where no panel of Ravana's shows, as the
/// two must make the picture, and the interface is then put back over
/// generated frames; without it, the panels' layer while they show.
#[test]
fn a_present_tags_what_makes_its_picture() {
    use super::generation::{InterfaceTag, Parts};
    let cases = [
        ((true, true, false), true, InterfaceTag::Game, true),
        ((true, true, true), true, InterfaceTag::Untagged, false),
        ((true, false, false), true, InterfaceTag::Untagged, false),
        ((true, false, true), true, InterfaceTag::Untagged, false),
        ((false, true, false), false, InterfaceTag::Untagged, false),
        ((false, false, true), false, InterfaceTag::Panels, false),
        ((false, true, true), false, InterfaceTag::Panels, false),
        ((false, false, false), false, InterfaceTag::Untagged, false),
    ];
    for ((hudless, interface, panels), tagged, laid, recompose) in cases {
        let parts = Parts::of(hudless, interface, panels);
        assert_eq!(
            (parts.hudless, parts.interface, parts.recompose()),
            (tagged, laid, recompose),
            "{hudless} {interface} {panels}"
        );
    }
}

/// The history starts again at a present where the upscaling says so,
/// where upscalings between were never presented, and where generation
/// switches on; an upscaling no present took passes its reset on to the
/// one taking its place, one presented does not.
#[test]
fn history_starts_again_where_frames_were_lost() {
    use super::generation::{carried_reset, starts_again};
    assert!(!starts_again(6, 5, true, false));
    assert!(starts_again(6, 5, true, true));
    assert!(
        starts_again(7, 5, true, false),
        "upscaling 6 never presented"
    );
    assert!(starts_again(6, 5, false, false), "generation switches on");
    assert!(carried_reset(6, 5, true));
    assert!(!carried_reset(5, 5, true), "presented already");
    assert!(!carried_reset(6, 5, false));
    assert_eq!(
        super::generation::shown_each(),
        1,
        "one frame while it does not run"
    );
}

/// The constants mark motion vectors that are not valid with the largest
/// float, as Streamline's header has it, and a far plane at infinity where
/// the game's flags say so makes the lens of an endless depth range.
#[test]
fn constants_mark_invalid_motion_and_endless_depth() {
    let camera = View {
        render: [1485, 835],
        output: [2560, 1440],
        near: 0.15,
        far: 10_000.0,
        flags: plan::INVERTED_DEPTH | plan::INFINITE_DEPTH,
        ..view(0)
    };
    let constants = camera.constants([1.0; 2], [1.0; 2]);
    assert_eq!(constants.planes[4], f32::MAX);
    assert_eq!(
        constants.planes[1], 10_000.0,
        "the far plane as the game names it"
    );
    let endless = Lens::of(0.15, f32::INFINITY, camera.fov_y, 1485.0 / 835.0, true).unwrap();
    assert_eq!(constants.matrices[0], endless.matrix());
    let bounded = View {
        flags: plan::INVERTED_DEPTH,
        ..camera
    };
    assert_ne!(
        bounded.constants([1.0; 2], [1.0; 2]).matrices[0],
        endless.matrix()
    );
}
