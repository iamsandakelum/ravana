//! AMD FSR frame generation on Ravana's presents, through AMD's frame
//! generation swap chain: with `frame_generation` set to FSR's and DLSS or
//! FSR upscaling running, the swap chain is made by AMD's FidelityFX for the
//! window on the host's direct queue, its pacing tuned so a core is not
//! kept spinning, and no proxy of Streamline's stands between Ravana's
//! presents and it. Each upscaling notes its depth and motion vectors as
//! for DLSS's frame generation; AMD's frame generation is made on the
//! first present after one, for the swap chain's size and the scene's,
//! made again when either grows, and every present configures it over the
//! part of the back buffer the picture fills: on, with the newest upscaling
//! submitted since the last present prepared with its camera in the
//! present's list, or off for a present with none, which is shown alone;
//! a generation handed over for a frame whose inputs were not prepared
//! makes none. The frames AMD's frame generation makes are counted apart
//! from the game's, which are what Ravana paces. Frame generation let go,
//! before the swap chain is resized or when it is made again, is switched
//! off and every present AMD's swap chain holds waited for first, so none
//! calls it after. `RAVANA_FSR_FG_VERSION` pins the version of frame
//! generation and of its swap chain among those AMD offers, by any part of
//! the name, as `3.1`; where AMD refuses the newest frame generation, the
//! older ones it offers of the swap chain's major version are tried in
//! turn.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use ravana_core::graphics::FrameGeneration;
use ravana_core::switches::Text;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12GraphicsCommandList};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain1, IDXGISwapChain3, IDXGISwapChain4,
};
use windows::core::Interface;

use super::ffx::{self, Rect};
use crate::host::Host;

#[cfg(test)]
mod tests;

/// AMD's swap chain context's address; 0 while there is none.
static SWAP_CHAIN: Mutex<usize> = Mutex::new(0);

/// The frame generation version asked for, by any part of its name.
static FG_VERSION: Text = Text::new("RAVANA_FSR_FG_VERSION");

/// The version AMD's swap chain runs, as it names it; empty before one.
static CHAIN_VERSION: Mutex<String> = Mutex::new(String::new());

/// AMD's frame generation, once made.
static FRAMES: Mutex<Option<Made>> = Mutex::new(None);

/// The number of the frame the last present configured.
static FRAME: AtomicU64 = AtomicU64::new(0);

/// The number of the last frame whose inputs were prepared.
static PREPARED: AtomicU64 = AtomicU64::new(0);

/// When the last present was configured.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether AMD's refusal of a frame's inputs was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// Presents with fresh inputs and without since the last line, and the
/// frames AMD's frame generation made.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`COUNTS`] counts presents with fresh inputs.
const FRESH: usize = 0;

/// Where it counts presents without.
const ALONE: usize = 1;

/// Where it counts the frames made.
const MADE: usize = 2;

/// The frames shown for each the game presented over the last line, as
/// f64 bits; 0 before a line.
static PER_FRAME: AtomicU64 = AtomicU64::new(0);

/// AMD's frame generation as made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Made {
    /// Its context's address.
    context: usize,
    /// The back buffer's width and height it was made for.
    display: [u32; 2],
    /// The largest width and height of the scene it was made for.
    render: [u32; 2],
    /// The back buffer's format, as the API numbers formats.
    format: u32,
    /// Its creation flags.
    flags: u32,
}

/// Whether FSR's frame generation was asked and runs: AMD's libraries
/// loaded and the frame generation that runs FSR's.
pub fn asked() -> bool {
    ffx::api().is_some()
        && crate::effective::effective().frame_generation.runs == FrameGeneration::Fsr2x
}

/// Whether AMD's swap chain was made, on whose presents frames are
/// generated.
pub fn running() -> bool {
    *SWAP_CHAIN.lock().unwrap_or_else(PoisonError::into_inner) != 0
}

/// The frames shown for each the game presented, over the last second
/// told, the game's own and those AMD's frame generation made: only while
/// it runs and made frames of its own that second.
pub fn shown_per_frame() -> Option<f64> {
    let per_frame = f64::from_bits(PER_FRAME.load(Ordering::Relaxed));
    (running() && per_frame > 1.0).then_some(per_frame)
}

/// The swap chain of `description` for `window`, made by AMD's FidelityFX
/// from `factory`, presenting on `queue`, its pacing tuned, while FSR's
/// frame generation is asked; none, said, to make it as before.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    window: HWND,
    description: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain1> {
    if !asked() {
        return None;
    }
    let api = ffx::api()?;
    let pin = crate::host::made().and_then(|host| {
        let offered = ffx::offered(api, host.device(), ffx::MAKE_SWAP_CHAIN);
        ffx::pinned(&offered, FG_VERSION.get(), false)
    });
    let made = ffx::make_swap_chain(
        api,
        (factory.as_raw(), queue.as_raw()),
        window.0,
        std::ptr::from_ref(description).cast(),
        pin.as_ref().map(|&(id, _)| id),
    );
    let (mut context, chain) = match made {
        Ok(made) => made,
        Err(code) => {
            tracing::warn!(target: "d3d12", code, "FSR frame generation stays off: AMD made no swap chain for the window");
            return None;
        }
    };
    let version = ffx::provider(api, &mut context).unwrap_or_default();
    tracing::info!(target: "d3d12", %version, pinned = pin.is_some(), "AMD's swap chain is made");
    *CHAIN_VERSION.lock().unwrap_or_else(PoisonError::into_inner) = version;
    let tuned = ffx::tune_pacing(api, &mut context, ffx::RAVANA_PACING);
    *SWAP_CHAIN.lock().unwrap_or_else(PoisonError::into_inner) = context.expose_provenance();
    let chain = unsafe { IDXGISwapChain4::from_raw(chain) };
    tracing::info!(target: "d3d12", tuned, "the swap chain is AMD's: FSR frame generation runs on its presents");
    chain.cast().ok()
}

/// AMD's swap chain context, as the calls on it take it; none while there
/// is none.
fn swap_chain_context() -> Option<*mut c_void> {
    let address = *SWAP_CHAIN.lock().unwrap_or_else(PoisonError::into_inner);
    (address != 0).then(|| std::ptr::with_exposed_provenance_mut(address))
}

/// Lets the frame generation `made` go with `api` from AMD's swap chain
/// `chain`: switched off for the next frame, every present the swap chain
/// holds waited for, so none calls it after, and destroyed, the next one
/// made starting its history again; the API's answer to the last.
fn retire(api: &ffx::Api, chain: &IDXGISwapChain3, made: Made) -> u32 {
    let mut context = std::ptr::with_exposed_provenance_mut::<c_void>(made.context);
    let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    let mut off = ffx::configuration(
        chain.as_raw(),
        (None, context),
        false,
        Rect::default(),
        frame,
    );
    let _ = ffx::configure_frames(api, &mut context, &mut off);
    if let Some(mut swap_chain) = swap_chain_context() {
        let _ = ffx::wait_for_presents(api, &mut swap_chain);
    }
    PREPARED.store(0, Ordering::Release);
    ffx::destroy(api, &mut context)
}

/// AMD's frame generation for AMD's swap chain `chain`, its back buffer
/// `back` wide and high in DXGI format `format`, and a scene drawn at
/// `render` by an upscaler made with `flags`, made on `host`'s device when
/// there is none for them: for a scene at most the larger of the two on
/// each side, a back buffer of half floats told as linear colour of high
/// dynamic range, the one before let go once the card is past it; none
/// when AMD refused, said once and not asked again for them.
fn frames_for(
    host: &Host,
    chain: &IDXGISwapChain3,
    (back, render): ([u32; 2], [u32; 2]),
    (format, flags): (u32, u32),
) -> Option<usize> {
    let api = ffx::api()?;
    let format_read = DXGI_FORMAT(format.cast_signed());
    let hdr = if format_read == DXGI_FORMAT_R16G16B16A16_FLOAT {
        ffx::FRAMES_HDR
    } else {
        0
    };
    let flags = (flags & ffx::FRAMES_FLAGS_SHARED) | hdr;
    let mut frames = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let fits = |made: &Made| {
        (made.display, made.format, made.flags) == (back, format, flags)
            && render[0] <= made.render[0]
            && render[1] <= made.render[1]
    };
    if let Some(made) = frames.as_ref().filter(|made| fits(made)) {
        return (made.context != 0).then_some(made.context);
    }
    if let Some(old) = frames.take().filter(|old| old.context != 0) {
        let _ = host.run_now(&[]);
        let code = retire(api, chain, old);
        tracing::info!(target: "d3d12", code, ?back, ?render, format, "AMD's FSR frame generation is let go to be made for a new shape");
    }
    let render = [render[0].max(back[0]), render[1].max(back[1])];
    let surface = ffx::surface_format(format_read);
    let mut context = 0;
    for pin in tries(api, host) {
        let named = pin.as_ref().map_or("the newest", |(_, name)| name.as_str());
        let id = pin.as_ref().map(|&(id, _)| id);
        match ffx::make_frames(api, host.device(), (flags, surface), (back, render), id) {
            Ok(mut made) => {
                let version = ffx::provider(api, &mut made).unwrap_or_default();
                tracing::info!(target: "d3d12", ?back, format, flags, version, "AMD's FSR frame generation is made");
                context = made.expose_provenance();
                break;
            }
            Err(code) => {
                tracing::warn!(target: "d3d12", code, ?back, format, version = named, "AMD refused to make FSR frame generation of this version");
            }
        }
    }
    if context == 0 {
        tracing::warn!(target: "d3d12", ?back, format, "AMD refused to make FSR frame generation; frames are shown alone");
    }
    *frames = Some(Made {
        context,
        display: back,
        render,
        format,
        flags,
    });
    (context != 0).then_some(context)
}

/// The frame generation versions to try in turn on `host`'s card, each by
/// its identity and name, `None` for AMD's own pick, the newest: the one
/// `RAVANA_FSR_FG_VERSION` names first where it names one offered, then the
/// newest, then each older one offered whose major version is the swap
/// chain's.
fn tries(api: &ffx::Api, host: &Host) -> Vec<Option<(u64, String)>> {
    let offered = ffx::offered(api, host.device(), ffx::MAKE_FRAMES);
    let chain = CHAIN_VERSION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let major = |name: &str| name.split('.').next().unwrap_or_default().to_owned();
    let pinned = ffx::pinned(&offered, FG_VERSION.get(), false);
    let mut tries: Vec<Option<(u64, String)>> = Vec::new();
    tries.extend(pinned.clone().map(Some));
    tries.push(None);
    tries.extend(
        offered
            .iter()
            .skip(1)
            .filter(|(_, name)| !chain.is_empty() && major(name) == major(&chain))
            .filter(|version| pinned.as_ref() != Some(version))
            .cloned()
            .map(Some),
    );
    tries
}

/// The milliseconds since the last present configured, and now noted.
fn frame_ms() -> f32 {
    let now = Instant::now();
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let since = last.map_or(33.3, |then| {
        u16::try_from(
            now.duration_since(then)
                .as_micros()
                .min(u128::from(u16::MAX)),
        )
        .map_or(33.3, |micros| f32::from(micros) / 1000.0)
    });
    *last = Some(now);
    since
}

/// Before the present of the back buffer `back` wide and high in DXGI
/// format `format` through AMD's swap chain `chain`, the picture filling
/// `place` (top, left, width, height) of it, recorded into the present's
/// `list` on `host`: frame generation configured for the frame over the
/// place, on with the newest upscaling submitted since the last present
/// prepared with its camera, its history started again where the frame
/// before was not prepared, frame generation made first when there is none
/// for them; with none submitted, off, the frame shown alone.
pub(crate) fn present_begins(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    chain: &IDXGISwapChain3,
    (back, format, place): ([u32; 2], u32, [u32; 4]),
) {
    if !running() {
        return;
    }
    let Some(api) = ffx::api() else {
        return;
    };
    let frame_ms = frame_ms();
    let fresh = super::generation::take_fresh();
    let asked = fresh
        .as_ref()
        .map(|fresh| (fresh.view.flags, fresh.view.render));
    let made = FRAMES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|made| (made.flags, made.render));
    let Some(context) = asked
        .or(made)
        .and_then(|(flags, render)| frames_for(host, chain, (back, render), (format, flags)))
    else {
        COUNTS[ALONE].fetch_add(1, Ordering::Relaxed);
        return;
    };
    let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    let was_on = PREPARED.load(Ordering::Acquire) + 1 == frame;
    let mut context = std::ptr::with_exposed_provenance_mut::<c_void>(context);
    let rect = Rect {
        left: i32::try_from(place[1]).unwrap_or(0),
        top: i32::try_from(place[0]).unwrap_or(0),
        width: i32::try_from(place[2]).unwrap_or(0),
        height: i32::try_from(place[3]).unwrap_or(0),
    };
    let generate: ffx::Generate = generate;
    let on = fresh.is_some();
    let mut configuration =
        ffx::configuration(chain.as_raw(), (Some(generate), context), on, rect, frame);
    let configured = ffx::configure_frames(api, &mut context, &mut configuration);
    let Some(fresh) = fresh.filter(|_| configured == ffx::OK) else {
        COUNTS[ALONE].fetch_add(1, Ordering::Relaxed);
        return;
    };
    let mut preparation = ffx::preparation(list.as_raw(), frame);
    let view = fresh.view;
    preparation.render = view.render;
    preparation.jitter = view.jitter;
    preparation.motion_scale = view.motion;
    preparation.frame_ms = frame_ms;
    preparation.reset = view.reset || !was_on;
    preparation.near = view.near;
    preparation.far = view.far;
    preparation.fov = view.fov_y;
    preparation.depth = ffx::resource(&fresh.depth.0, fresh.depth.1);
    preparation.motion = ffx::resource(&fresh.motion.0, fresh.motion.1);
    let prepared = ffx::prepare_frames(api, &mut context, &mut preparation);
    if prepared == ffx::OK {
        PREPARED.store(frame, Ordering::Release);
        COUNTS[FRESH].fetch_add(1, Ordering::Relaxed);
    } else {
        if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", code = prepared, "AMD's frame generation refused a frame's inputs; such frames are shown alone");
        }
        COUNTS[ALONE].fetch_add(1, Ordering::Relaxed);
    }
}

/// The generation AMD's swap chain hands over for a frame, `dispatch`, for
/// the frame generation at `user`: recorded where that frame's inputs were
/// prepared, the frames it makes counted, else none made, the frame shown
/// alone.
unsafe extern "C" fn generate(dispatch: *mut ffx::DispatchFrames, user: *mut c_void) -> u32 {
    if dispatch.is_null() {
        return ffx::OK;
    }
    let frame = unsafe { (*dispatch).frame };
    let asked = unsafe { (*dispatch).generated };
    let api = ffx::api();
    match api {
        Some(api) if PREPARED.load(Ordering::Acquire) == frame => {
            let mut context = user;
            let code = unsafe { ffx::generate_frames(api, &mut context, dispatch) };
            if code == ffx::OK {
                COUNTS[MADE].fetch_add(u64::from(asked), Ordering::Relaxed);
            }
            code
        }
        _ => {
            unsafe { (*dispatch).generated = 0 };
            ffx::OK
        }
    }
}

/// Before AMD's swap chain `chain` is resized, the card past every frame:
/// frame generation let go, made again at the next present with an
/// upscaling.
pub(crate) fn resizing(chain: &IDXGISwapChain3) {
    let Some(api) = ffx::api() else {
        return;
    };
    let made = FRAMES.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(made) = made.filter(|made| made.context != 0) else {
        return;
    };
    let code = retire(api, chain, made);
    tracing::info!(target: "d3d12", code, "AMD's FSR frame generation is let go for the swap chain's resize");
}

/// Tells, over `frames` frames, the presents with fresh inputs and those
/// shown alone, the frames AMD's frame generation made, and the frames
/// shown for each the game presented; nothing while it does not run.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of presents a few seconds long are exact in a float"
)]
pub fn line(frames: u64) {
    if !running() {
        return;
    }
    let [fresh, alone, made] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let presents = (fresh + alone).max(1);
    let per_frame = (presents + made) as f64 / presents as f64;
    PER_FRAME.store(per_frame.to_bits(), Ordering::Relaxed);
    let per = |count: u64| count as f64 / frames.max(1) as f64;
    tracing::info!(
        target: "d3d12",
        generating = format_args!("{:.2}", per(fresh)),
        alone = format_args!("{:.2}", per(alone)),
        made = format_args!("{:.2}", per(made)),
        shown_per_frame = format_args!("{per_frame:.2}"),
        amd_errors = ffx::errors_since(),
        "FSR frame generation per frame"
    );
}
