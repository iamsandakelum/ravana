//! NVIDIA DLSS Super Resolution in place of the game's own upscaler,
//! through NVIDIA Streamline, spec 09 3.20 to 3.24 and spec 15 3.6: with
//! `upscaling` set to a DLSS mode, Streamline is loaded at the start from
//! the files `ravana get dlss` fetched, the game is changed to draw its
//! scene at the mode's share of the output through its FidelityFX path,
//! and each upscale dispatch it makes there is recorded by DLSS at that
//! place of its list instead, from the same textures into the same output.
//! Anything missing (the files, NVIDIA's signature, a card that runs it)
//! leaves the game's own upscaler, with the reason. With `frame_generation`
//! set to one of DLSS's, its frame generation runs on Ravana's presents
//! from the inputs of those upscalings, [`generation`]; with `sharpening`
//! above 0, NVIDIA's NIS sharpens the picture each one makes, [`sharpen`].
//! DLSS is given only finite values: its jitter, motion scale and exposure,
//! and copies of its colour, depth and motion vectors, [`finite`]. It keeps
//! its history through a run of the game's resets while each upscaling
//! follows the one before, [`history`].
//! With an AMD FSR mode, AMD's FidelityFX libraries `ravana get fsr`
//! fetched are loaded instead and the same upscale dispatches are recorded
//! by AMD's FSR upscaler, [`fsr`]. With `frame_generation` set to FSR's,
//! AMD's libraries are loaded beside DLSS's too, and AMD's frame generation
//! runs on its own swap chain from the inputs of either's upscalings,
//! [`fsr_frames`]. With the game's own upscaler asked on a Series S, whose
//! game takes its FidelityFX path, DLSS answers those dispatches in place
//! of the console's network where its files are here and the card runs it,
//! else AMD's FSR where AMD's files are, both at the console's own sizes.
//! Where neither answers, the game's own temporal upscaler runs, as on a
//! Series X, unless `RAVANA_S_TEMPORAL=0`. `RAVANA_CONSOLE_FSR4=1` puts the
//! console's network ahead of AMD's FSR, and `2` keeps it where DLSS would
//! answer too.

pub mod generation;

pub mod abi;
pub mod camera;
pub mod ffx;
pub mod fidelityfx;
pub mod finite;
pub mod fsr;
pub mod fsr_frames;
pub mod history;
pub mod hudless;
pub(crate) mod kept;
pub mod library;
pub(crate) mod markers;
pub mod plan;
pub mod record;
pub mod scale;
pub mod sharpen;

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::OnceLock;

use ravana_core::Console;
use ravana_core::graphics::{DlssMode, FrameGeneration, FrameKind, FsrMode, Upscaling};
use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::core::Interface;

/// Why DLSS does not run when its start was never asked for.
pub const NOT_ASKED: &str = "Streamline was not started";

/// Why DLSS's frame generation does not run when it was not asked for.
pub const NOT_ASKED_FRAMES: &str = "DLSS frame generation was not asked for";

/// Why DLSS's frame generation does not run without a DLSS upscaling,
/// whose depth and motion vectors it reads.
pub const NEEDS_DLSS: &str =
    "it needs a DLSS upscaling mode, whose depth and motion vectors it reads";

/// Why FSR's frame generation does not run without a DLSS or FSR
/// upscaling, whose depth and motion vectors it reads.
pub const NEEDS_UPSCALER: &str =
    "it needs a DLSS or AMD FSR upscaling mode, whose depth and motion vectors it reads";

/// What starting the upscaler asked for, DLSS or FSR, came to: nothing in
/// the way, or the reason.
static STARTED: OnceLock<Result<(), &'static str>> = OnceLock::new();

/// What starting the frame generation asked for, DLSS's or FSR's, came
/// to: nothing in the way, or the reason.
static GENERATING: OnceLock<Result<(), &'static str>> = OnceLock::new();

/// `RAVANA_CONSOLE_FSR4`: where the console's own FidelityFX upscaling, its
/// network run on the card, answers on a Series S: unset, last; 1, where
/// DLSS does not run, ahead of AMD FSR; 2, always.
static CONSOLE_NETWORK: Number = Number::new("RAVANA_CONSOLE_FSR4");

/// `RAVANA_S_TEMPORAL`, on unless 0: on a Series S where neither DLSS
/// nor AMD FSR answers the game's own upscaling, the game's own temporal
/// upscaler runs, as on a Series X, instead of the console's network.
static S_TEMPORAL: Flag = Flag::new("RAVANA_S_TEMPORAL", Rule::OnUnlessZero);

/// Whether the game's own temporal upscaler runs on a Series S when
/// neither DLSS nor AMD FSR answers: unless `RAVANA_S_TEMPORAL=0` or
/// `RAVANA_CONSOLE_FSR4` asks for the console's network.
pub fn own_temporal() -> bool {
    takes_temporal(S_TEMPORAL.on(), Network::of(CONSOLE_NETWORK.get()))
}

/// Whether the game's own temporal upscaler runs, given the switch
/// (`on`) and the console network's place (`network`): only with the
/// switch on and the network last.
fn takes_temporal(on: bool, network: Network) -> bool {
    on && network == Network::Last
}

/// Where the console's own network stands among the answers to a Series
/// S's own upscaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Network {
    /// Only where neither DLSS nor AMD FSR starts.
    Last,
    /// Where DLSS does not run, ahead of AMD FSR.
    BeforeFsr,
    /// Always, where DLSS would answer too, for comparing the two.
    Always,
}

impl Network {
    /// The place `RAVANA_CONSOLE_FSR4` set to `value` asks for: 1 ahead of
    /// AMD FSR, 2 always, anything else last.
    const fn of(value: Option<i64>) -> Self {
        match value {
            Some(1) => Self::BeforeFsr,
            Some(2) => Self::Always,
            _ => Self::Last,
        }
    }
}

/// What answers the game's own upscaling in place of the console's
/// network, once started.
static ANSWERED: OnceLock<Upscaling> = OnceLock::new();

/// Starts DLSS when `asked` names one of its modes, from the files under
/// Ravana's `home` (or `RAVANA_STREAMLINE_DIR`), with its frame generation
/// when `frames` names one of DLSS's, or AMD's FidelityFX when `asked`
/// names an FSR mode; AMD's FidelityFX beside DLSS too when `frames` names
/// FSR's; with the game's own asked, the upscaler that answers it on a
/// Series S, [`answered`]; once, before the host device is made. What they
/// came to is what [`started`] and [`generating`] answer.
pub fn start(home: &Path, asked: Upscaling, frames: FrameGeneration) {
    let wanted = frames.kind();
    let (runs, outcome) = match asked {
        Upscaling::Dlss(_) => (
            asked,
            library::start(&library::folder(home), wanted == Some(FrameKind::Dlss)),
        ),
        Upscaling::Fsr(_) => (asked, ffx::start(&ffx::folder(home))),
        Upscaling::Game => game_answered(home, wanted),
    };
    let _ = STARTED.set(outcome);
    let generation = match (wanted, runs, outcome) {
        (None, _, _) => Err(NOT_ASKED_FRAMES),
        (Some(FrameKind::Dlss), Upscaling::Game | Upscaling::Fsr(_), _) => Err(NEEDS_DLSS),
        (Some(FrameKind::Fsr), Upscaling::Game, _) => Err(NEEDS_UPSCALER),
        (_, _, Err(why)) => Err(why),
        (Some(FrameKind::Dlss), Upscaling::Dlss(_), Ok(())) if library::generation_here() => Ok(()),
        (Some(FrameKind::Dlss), Upscaling::Dlss(_), Ok(())) => Err(library::NO_GENERATION),
        (Some(FrameKind::Fsr), Upscaling::Fsr(_), Ok(())) => Ok(()),
        (Some(FrameKind::Fsr), Upscaling::Dlss(_), Ok(())) => ffx::start(&ffx::folder(home)),
    };
    let _ = GENERATING.set(generation);
}

/// The game's own upscaling asked: what answers it on this console, from
/// the files under `home`, DLSS with its frame generation when `wanted`
/// names it, and how its start went, with a line on a Series S saying why
/// DLSS did not answer where something else does; the game's own with
/// [`NOT_ASKED`] where nothing does.
fn game_answered(home: &Path, wanted: Option<FrameKind>) -> (Upscaling, Result<(), &'static str>) {
    let amd = ffx::folder(home);
    let nvidia = library::folder(home);
    let console = crate::console();
    let network = Network::of(CONSOLE_NETWORK.get());
    let passed = std::cell::Cell::new(None);
    let answer = answer(
        console,
        network,
        || {
            let started = if library::fetched(&nvidia) {
                library::start(&nvidia, wanted == Some(FrameKind::Dlss))
            } else {
                Err(library::NOT_FETCHED)
            };
            passed.set(started.err());
            started.is_ok()
        },
        || ffx::fetched(&amd) && ffx::start(&amd).is_ok(),
    );
    if console == Console::SeriesS {
        tell_answer(answer, network, passed.get());
    }
    match answer {
        Some(upscaling) => {
            let _ = ANSWERED.set(upscaling);
            (upscaling, Ok(()))
        }
        None => (Upscaling::Game, Err(NOT_ASKED)),
    }
}

/// Tells on a Series S why its own upscaling is answered by `answer` rather
/// than DLSS, with the console's network at `network` and DLSS passed over
/// for `passed`: nothing where DLSS answers.
fn tell_answer(answer: Option<Upscaling>, network: Network, passed: Option<&'static str>) {
    let dlss = passed.unwrap_or("not tried");
    match (answer, network) {
        (Some(Upscaling::Dlss(_)), _) => {}
        (Some(_), _) => {
            tracing::info!(target: "d3d12", dlss, "the game's own upscaling on a Series S: DLSS does not answer it here, so AMD FSR does");
        }
        (None, Network::Always) => {
            tracing::info!(target: "d3d12", "the game's own upscaling on a Series S: the console's own network runs on the card, as RAVANA_CONSOLE_FSR4=2 asks");
        }
        (None, Network::BeforeFsr) => {
            tracing::info!(target: "d3d12", dlss, "the game's own upscaling on a Series S: DLSS does not answer it here, so the console's own network runs on the card, ahead of AMD FSR as RAVANA_CONSOLE_FSR4=1 asks");
        }
        (None, Network::Last) if own_temporal() => {
            tracing::info!(target: "d3d12", dlss, "the game's own upscaling on a Series S: neither DLSS nor AMD FSR answers it here, so the game's own temporal upscaler runs, as on a Series X (RAVANA_S_TEMPORAL)");
        }
        (None, Network::Last) => {
            tracing::info!(target: "d3d12", dlss, "the game's own upscaling on a Series S: neither DLSS nor AMD FSR answers it here, so the console's own network runs on the card");
        }
    }
}

/// What answers the game's own upscaling on `console` in place of the
/// console's network: on a Series S, whose game takes its FidelityFX path
/// at its own sizes, a render of two thirds of its output each way at
/// most, DLSS where its start, `dlss`, goes through, as the card runs it;
/// else, with the network last, AMD FSR where its start, `fsr`, does, each
/// in its mode for that share; none where the network stands ahead of AMD
/// FSR and DLSS does not start, where the network is kept always, where
/// neither starts, and on a Series X, whose game draws through its own
/// upscaler there. Nothing is started that is not needed.
fn answer(
    console: Console,
    network: Network,
    dlss: impl FnOnce() -> bool,
    fsr: impl FnOnce() -> bool,
) -> Option<Upscaling> {
    if console != Console::SeriesS || network == Network::Always {
        return None;
    }
    if dlss() {
        return Some(Upscaling::Dlss(DlssMode::Quality));
    }
    if network == Network::BeforeFsr {
        return None;
    }
    fsr().then_some(Upscaling::Fsr(FsrMode::Quality))
}

/// What answers the game's own upscaling in place of the console's
/// network, DLSS or AMD FSR at the console's own sizes; none where the
/// game's own runs as it is or another was asked.
pub fn answered() -> Option<Upscaling> {
    ANSWERED.get().copied()
}

/// Whether the frame generation asked for, DLSS's or FSR's, started, or
/// the reason it did not.
///
/// # Errors
///
/// The reason frame generation cannot run.
pub fn generating() -> Result<(), &'static str> {
    GENERATING.get().copied().unwrap_or(Err(NOT_ASKED_FRAMES))
}

/// Whether the upscaler asked for, DLSS or FSR, started, or the reason it
/// did not.
///
/// # Errors
///
/// The reason it cannot run.
pub fn started() -> Result<(), &'static str> {
    STARTED.get().copied().unwrap_or(Err(NOT_ASKED))
}

/// Ravana's function in place of the game's import `name` from `dll` at
/// `theirs`, while DLSS or FSR runs: the FidelityFX loader's five
/// functions; none for every other import, which keeps its own.
pub fn interposed(dll: &str, name: &str, theirs: usize) -> Option<usize> {
    let runs = matches!(
        crate::effective::effective().upscaling.runs,
        Upscaling::Dlss(_) | Upscaling::Fsr(_)
    );
    if !runs || !dll.eq_ignore_ascii_case(fidelityfx::LOADER) {
        return None;
    }
    fidelityfx::wrap(name, theirs)
}

/// The host device is made: the versions AMD's FidelityFX offers on it are
/// said while its libraries are loaded; Streamline is given it before its
/// queue; the direct queue for Ravana's lists when DLSS's frame generation
/// made it through Streamline's proxy, none to make it as before.
pub(crate) fn device_made(device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    if let Some(api) = ffx::api() {
        ffx::tell_versions(api, device);
    }
    started().ok()?;
    let queue = library::device_made(device);
    let dlss_frames = crate::effective::asked().2.kind() == Some(FrameKind::Dlss);
    if queue.is_none() && dlss_frames && generating().is_ok() {
        tracing::warn!(target: "d3d12", "DLSS Frame Generation stays off: the device's hand-over to Streamline did not complete");
    }
    queue
}

/// The swap chain to present `chain`'s frames through: while DLSS runs,
/// Streamline's proxy of it, so its common plugin sees every present,
/// frees what DLSS let go of and keeps its memory budget; `chain` itself
/// where it is AMD's, made for FSR's frame generation, as no proxy stands
/// between the presents and AMD's swap chain; else, or where Streamline
/// will not make the proxy, said, `chain` itself.
pub(crate) fn presenting(chain: &IDXGISwapChain3) -> IDXGISwapChain3 {
    if generation::proxied() {
        return chain.clone();
    }
    if fsr_frames::running() {
        if library::dlss().is_some() {
            tracing::info!(target: "d3d12", "presents go to AMD's swap chain itself, without Streamline's proxy between");
        }
        return chain.clone();
    }
    let Some(library) = library::library().filter(|_| library::dlss().is_some()) else {
        return chain.clone();
    };
    let mut raw = chain.as_raw();
    let code = unsafe { (library.upgrade)(&raw mut raw) };
    if code != 0 || raw.is_null() || raw == chain.as_raw() {
        tracing::warn!(target: "d3d12", result = abi::result(code), "Streamline does not see the presents: it made no proxy of the swap chain");
        return chain.clone();
    }
    tracing::info!(target: "d3d12", "presents go through Streamline's proxy of the swap chain, so DLSS's retired memory is freed");
    unsafe { IDXGISwapChain3::from_raw(raw) }
}

/// Shuts Streamline down at the game's end, before its devices go.
pub fn shut_down() {
    library::shut_down();
}

/// Tells, over `frames` frames, the upscalings DLSS recorded, those of them
/// with the scene jittered, with the card over its budget and sharpened by
/// NIS, those it failed to record and scaled plainly, and those left to the
/// game's own, with the second's resets DLSS took, those its history kept
/// from it and those it could not tell ([`history`]), the jitter's least
/// and most, the dispatches' frame times' least and most and the exposures
/// the game drew the colour at, least and most; with FSR, the upscalings
/// AMD's recorded, failed, scaled plainly and left, and the errors AMD's
/// runtime said; with either, the upscalings whose history the Series X
/// console's field-of-view rule started again; then the presents of the
/// frame generation that runs; nothing while neither runs and none were
/// left.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of upscalings a few seconds long are exact in a float"
)]
pub fn line(frames: u64) {
    let [taken, failed, scaled, over_budget, jittered] = record::counts_since();
    let spread = record::spread_since();
    let sharpened = sharpen::sharpened_since();
    let left = fidelityfx::left_since();
    let fov_resets = fidelityfx::fov_resets_since();
    if started().is_err() && left == 0 {
        return;
    }
    let per = |count: u64| count as f64 / frames.max(1) as f64;
    if matches!(
        crate::effective::effective().upscaling.runs,
        Upscaling::Fsr(_)
    ) {
        let [by_fsr, fsr_failed] = fsr::counts_since();
        tracing::info!(
            target: "d3d12",
            by_fsr = format_args!("{:.2}", per(by_fsr)),
            failed = format_args!("{:.2}", per(fsr_failed + failed)),
            scaled = format_args!("{:.2}", per(scaled)),
            left_to_the_game = format_args!("{:.2}", per(left)),
            fov_resets,
            amd_errors = ffx::errors_since(),
            "FSR upscalings per frame"
        );
    } else {
        tracing::info!(
            target: "d3d12",
            by_dlss = format_args!("{:.2}", per(taken)),
            jittered = format_args!("{:.2}", per(jittered)),
            over_budget = format_args!("{:.2}", per(over_budget)),
            sharpened = format_args!("{:.2}", per(sharpened)),
            failed = format_args!("{:.2}", per(failed)),
            scaled = format_args!("{:.2}", per(scaled)),
            left_to_the_game = format_args!("{:.2}", per(left)),
            resets = spread.resets,
            resets_kept = spread.kept,
            resets_unseen = history::unseen_since(),
            fov_resets,
            jitter = %spread.jitter_words(),
            frame_ms = %spread.frame_ms_words(),
            pre_exposure = %spread.pre_exposure_words(),
            "DLSS upscalings per frame"
        );
    }
    generation::line(frames);
    fsr_frames::line(frames);
}

/// The frames shown for each the game presented over the last second
/// told, as the frame generation that runs counted them: only while it
/// runs and made frames of its own that second.
pub fn shown_per_frame() -> Option<f64> {
    generation::shown_per_frame().or_else(fsr_frames::shown_per_frame)
}
