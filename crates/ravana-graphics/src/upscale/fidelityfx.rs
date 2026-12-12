//! The game's FidelityFX calls, spec 14 3.34 and spec 15 3.6.3: with DLSS
//! or AMD FSR running, the executable's imports of `ffxCreateContext`,
//! `ffxDestroyContext`, `ffxConfigure`, `ffxQuery` and `ffxDispatch` from
//! `amd_fidelityfx_loader_xbox.dll` are bound to the functions here, which
//! call the game's own for everything but an upscale dispatch the upscaler
//! that runs takes: it then records the upscaling at that place of the
//! game's list, from the same textures into the same output. With FSR,
//! each upscaler the game makes gets one of AMD's on the PC, which also
//! answers how long the jitter sequence runs. The API is chains of
//! descriptions, each opening with a 64-bit type and the next one's
//! address; the layouts are the FidelityFX SDK's.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::graphics::Upscaling;

use super::plan::View;
use super::record::{self, Outcome, Request};
use super::{ffx, fsr};

/// The library the game imports the API from.
pub const LOADER: &str = "amd_fidelityfx_loader_xbox.dll";

/// The API's success.
const OK: u32 = 0;

/// The API's answer to a bad parameter.
const BAD_PARAMETER: u32 = 6;

/// The type of an upscaler's creation.
const MAKE_UPSCALER: u64 = 0x1_0000;

/// The type of an upscale dispatch.
const UPSCALE: u64 = 0x1_0001;

/// The functions wrapped, in the order of [`THEIRS`].
const WRAPPED: [&str; 5] = [
    "ffxCreateContext",
    "ffxDestroyContext",
    "ffxConfigure",
    "ffxQuery",
    "ffxDispatch",
];

/// The game's own functions, by [`WRAPPED`]'s order; 0 until bound.
static THEIRS: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// The render size the game's own upscaler takes at most, the shipping
/// one carrying only the Series S's tables.
const SHIPPED_RENDER: [u32; 2] = [1280, 720];

/// The output size it takes.
const SHIPPED_OUTPUT: [u32; 2] = [1920, 1080];

/// In an upscaler's creation: its flags.
const MAKE_FLAGS: usize = 0x10;

/// Its largest render size.
const MAKE_RENDER: usize = 0x14;

/// Its largest output size.
const MAKE_OUTPUT: usize = 0x1C;

/// In an upscale dispatch: the list.
const CALL_LIST: usize = 0x10;

/// The first of its seven textures, each [`TEXTURE_BYTES`] long: colour,
/// depth, motion vectors, exposure, reactive mask, transparency mask,
/// output.
const CALL_TEXTURES: usize = 0x18;

/// The bytes of a texture's part: the resource, its description, its
/// state.
const TEXTURE_BYTES: usize = 0x30;

/// In a texture's part: its state.
const TEXTURE_STATE: usize = 0x28;

/// The jitter.
const CALL_JITTER: usize = 0x168;

/// The motion vectors' scale.
const CALL_MOTION: usize = 0x170;

/// The render size.
const CALL_RENDER: usize = 0x178;

/// The output size, 0 by 0 for the context's largest.
const CALL_OUTPUT: usize = 0x180;

/// The frame's time in milliseconds.
const CALL_FRAME_MS: usize = 0x190;

/// The exposure the colour was drawn with.
const CALL_EXPOSURE: usize = 0x194;

/// Whether the history starts again, a byte.
const CALL_RESET: usize = 0x198;

/// The near plane, then the far plane and the vertical field of view.
const CALL_NEAR: usize = 0x19C;

/// The vertical field of view, in radians.
const CALL_FOV: usize = 0x1A4;

/// How far the vertical field of view may move from one upscaling to the
/// next, in radians, before the history starts again: the rule of the
/// Series X console's own temporal upscaler, which its FidelityFX path
/// lacks.
const FOV_JUMP: f32 = 0.2;

/// An upscaler the game made.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Made {
    /// Its creation flags.
    flags: u32,
    /// The largest render size asked.
    render: [u32; 2],
    /// The largest output size asked.
    output: [u32; 2],
    /// Made at the shipped sizes instead, for DLSS: the game's own must
    /// not run on it at the sizes asked.
    fitted: bool,
    /// The vertical field of view of its last upscaling, 0 before the
    /// first, as the console's temporal upscaler starts.
    fov: f32,
}

/// Upscalings whose history the console's field-of-view rule started
/// again, the game asking for no reset, since the last time asked.
static FOV_RESETS: AtomicU64 = AtomicU64::new(0);

/// Whether the history starts again by the console's own rule on a Series
/// X: the vertical field of view moved from `last` to `fov` by more than
/// [`FOV_JUMP`]; a move to or from NaN never does, as the console's
/// unordered compare.
pub(super) fn fov_jumped(last: f32, fov: f32) -> bool {
    (last - fov).abs() > FOV_JUMP
}

/// Upscalings whose history the console's field-of-view rule started again
/// since the last time asked.
pub fn fov_resets_since() -> u64 {
    FOV_RESETS.swap(0, Ordering::Relaxed)
}

/// The upscalers the game made, by context.
static MADE: Mutex<Option<HashMap<usize, Made>>> = Mutex::new(None);

/// The kinds of query the game asked its upscaler, each said once.
static QUERIES_SEEN: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Upscalings the game's own ran since the last line, DLSS refusing them.
static LEFT: AtomicU64 = AtomicU64::new(0);

/// The exposure the game's last upscale call said its colour was drawn
/// with, its bits in the low half and the high half 1 once one was seen.
static PRE_EXPOSURE: AtomicU64 = AtomicU64::new(0);

/// The exposure the game's last upscale call said its colour was drawn
/// with; none before the first.
pub fn pre_exposure() -> Option<f32> {
    let held = PRE_EXPOSURE.load(Ordering::Relaxed);
    let bits = u32::try_from(held & u64::from(u32::MAX)).unwrap_or_default();
    (held >> 32 != 0).then(|| f32::from_bits(bits))
}

/// `ffxCreateContext(context, description, memory)`.
type Create = unsafe extern "C" fn(*mut *mut c_void, *mut u64, *const c_void) -> u32;

/// `ffxDestroyContext(context, memory)`.
type Destroy = unsafe extern "C" fn(*mut *mut c_void, *const c_void) -> u32;

/// `ffxConfigure`, `ffxQuery` and `ffxDispatch(context, description)`.
type Call = unsafe extern "C" fn(*mut *mut c_void, *mut u64) -> u32;

/// Ravana's function for the game's import `name` from [`LOADER`], the
/// game's own at `theirs` kept for it to call; none for a name not
/// wrapped.
pub fn wrap(name: &str, theirs: usize) -> Option<usize> {
    let index = WRAPPED.iter().position(|wrapped| *wrapped == name)?;
    THEIRS.get(index)?.store(theirs, Ordering::Release);
    let ours: [usize; 5] = [
        create as Create as usize,
        destroy as Destroy as usize,
        configure as Call as usize,
        query as Call as usize,
        dispatch as Call as usize,
    ];
    tracing::info!(target: "d3d12", name, "the game's FidelityFX call goes through Ravana for its upscaler");
    ours.get(index).copied()
}

/// The game's own function `index` of [`WRAPPED`], when bound.
fn theirs(index: usize) -> Option<usize> {
    THEIRS
        .get(index)
        .map(|slot| slot.load(Ordering::Acquire))
        .filter(|&address| address != 0)
}

/// The upscalers made, locked.
fn made<T>(work: impl FnOnce(&mut HashMap<usize, Made>) -> T) -> T {
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    work(made.get_or_insert_with(HashMap::new))
}

/// Upscalings left to the game's own since the last time asked.
pub fn left_since() -> u64 {
    LEFT.swap(0, Ordering::Relaxed)
}

/// Whether FSR is the upscaler that runs, whose own upscalers stand in for
/// the game's.
fn fsr_runs() -> bool {
    matches!(
        crate::effective::effective().upscaling.runs,
        Upscaling::Fsr(_)
    )
}

/// The `u32` at `offset` in the description at `at`.
///
/// # Safety
///
/// `at` is a live description at least `offset` + 4 bytes long.
unsafe fn word(at: *const u64, offset: usize) -> u32 {
    let place = at.cast::<u8>().wrapping_add(offset).cast::<[u8; 4]>();
    u32::from_le_bytes(unsafe { place.read_unaligned() })
}

/// Two `u32`s at `offset`.
///
/// # Safety
///
/// As [`word`], 8 bytes.
unsafe fn words(at: *const u64, offset: usize) -> [u32; 2] {
    let first = unsafe { word(at, offset) };
    let second = unsafe { word(at, offset + 4) };
    [first, second]
}

/// The `f32` at `offset`.
///
/// # Safety
///
/// As [`word`].
unsafe fn real(at: *const u64, offset: usize) -> f32 {
    f32::from_bits(unsafe { word(at, offset) })
}

/// Two `f32`s at `offset`.
///
/// # Safety
///
/// As [`word`], 8 bytes.
unsafe fn reals(at: *const u64, offset: usize) -> [f32; 2] {
    unsafe { words(at, offset) }.map(f32::from_bits)
}

/// The address at `offset`.
///
/// # Safety
///
/// As [`word`], 8 bytes.
unsafe fn address(at: *const u64, offset: usize) -> usize {
    let low = unsafe { word(at, offset) };
    let high = unsafe { word(at, offset + 4) };
    usize::try_from(u64::from(low) | (u64::from(high) << 32)).unwrap_or(0)
}

/// Writes two `u32`s at `offset`.
///
/// # Safety
///
/// `at` is a live, writable description at least `offset` + 8 bytes long.
unsafe fn put_words(at: *mut u64, offset: usize, value: [u32; 2]) {
    let [first, second] = value.map(u32::to_le_bytes);
    let mut bytes = [0_u8; 8];
    bytes[..4].copy_from_slice(&first);
    bytes[4..].copy_from_slice(&second);
    let place = at.cast::<u8>().wrapping_add(offset).cast::<[u8; 8]>();
    unsafe { place.write_unaligned(bytes) };
}

/// The game's `ffxCreateContext`: an upscaler asked at sizes the shipped
/// one refuses is made at its sizes while DLSS or FSR runs, so the game,
/// which does not look at the answer, never upscales through a context
/// that was not made, and Ravana's upscaler upscales to the sizes asked;
/// with FSR, AMD's is made for it at the sizes asked.
unsafe extern "C" fn create(
    context: *mut *mut c_void,
    description: *mut u64,
    memory: *const c_void,
) -> u32 {
    let Some(theirs) = theirs(0) else {
        return BAD_PARAMETER;
    };
    let theirs = unsafe { std::mem::transmute::<usize, Create>(theirs) };
    if description.is_null() || unsafe { description.read_unaligned() } != MAKE_UPSCALER {
        return unsafe { theirs(context, description, memory) };
    }
    let flags = unsafe { word(description, MAKE_FLAGS) };
    let render = unsafe { words(description, MAKE_RENDER) };
    let output = unsafe { words(description, MAKE_OUTPUT) };
    let fitted = (render, output) != (SHIPPED_RENDER, SHIPPED_OUTPUT);
    if fitted {
        unsafe { put_words(description, MAKE_RENDER, SHIPPED_RENDER) };
        unsafe { put_words(description, MAKE_OUTPUT, SHIPPED_OUTPUT) };
    }
    let code = unsafe { theirs(context, description, memory) };
    if fitted {
        unsafe { put_words(description, MAKE_RENDER, render) };
        unsafe { put_words(description, MAKE_OUTPUT, output) };
    }
    tracing::info!(target: "d3d12", ?render, ?output, fitted, code, "the game made its upscaler; Ravana's upscales to the sizes it asked");
    if code != OK || context.is_null() {
        return code;
    }
    let handle = unsafe { context.read() }.addr();
    if fsr_runs() {
        fsr::upscaler_made(handle, (flags, render, output));
    }
    made(|made| {
        made.insert(
            handle,
            Made {
                flags,
                render,
                output,
                fitted,
                fov: 0.0,
            },
        )
    });
    code
}

/// The game's `ffxDestroyContext`: an upscaler of its goes, and what DLSS
/// or FSR made for it goes once the card is past its last upscaling.
unsafe extern "C" fn destroy(context: *mut *mut c_void, memory: *const c_void) -> u32 {
    let Some(theirs) = theirs(1) else {
        return BAD_PARAMETER;
    };
    let theirs = unsafe { std::mem::transmute::<usize, Destroy>(theirs) };
    if !context.is_null() {
        let handle = unsafe { context.read() }.addr();
        if made(|made| made.remove(&handle)).is_some() {
            if fsr_runs() {
                fsr::upscaler_gone(handle);
            } else {
                record::upscaler_gone();
            }
        }
    }
    unsafe { theirs(context, memory) }
}

/// The game's `ffxConfigure`, as it is.
unsafe extern "C" fn configure(context: *mut *mut c_void, description: *mut u64) -> u32 {
    let Some(theirs) = theirs(2) else {
        return BAD_PARAMETER;
    };
    let theirs = unsafe { std::mem::transmute::<usize, Call>(theirs) };
    unsafe { theirs(context, description) }
}

/// The game's `ffxQuery`, each new kind of query said once: with FSR, how
/// long the jitter sequence runs answered by AMD's upscaler made for the
/// game's, else as it is.
unsafe extern "C" fn query(context: *mut *mut c_void, description: *mut u64) -> u32 {
    let Some(theirs) = theirs(3) else {
        return BAD_PARAMETER;
    };
    let theirs = unsafe { std::mem::transmute::<usize, Call>(theirs) };
    if !description.is_null() {
        let kind = unsafe { description.read_unaligned() };
        if kind == ffx::JITTER_PHASES && !context.is_null() && fsr_runs() {
            let handle = unsafe { context.read() }.addr();
            if let Some(code) = unsafe { fsr::jitter_phases(handle, description) } {
                return code;
            }
        }
        let mut seen = QUERIES_SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() < 32 && !seen.contains(&kind) {
            seen.push(kind);
            tracing::info!(target: "d3d12", kind = format_args!("{kind:#x}"), "the game asks its upscaler a query of this kind");
        }
    }
    unsafe { theirs(context, description) }
}

/// The game's `ffxDispatch`: an upscale DLSS or FSR takes is recorded by
/// it at this place of the game's list and the game's own does not run;
/// one it refuses on an upscaler made at the shipped sizes is a plain scale
/// instead, as the game's own cannot run at the sizes asked; any other
/// runs the game's own. On a Series X, whose console upscales through its
/// own temporal upscaler, that upscaler's rule is kept: the history starts
/// again when the field of view moved more than [`FOV_JUMP`] since the
/// upscaler's last upscaling, for DLSS in its constants and for FSR in the
/// copied dispatch's reset. The dispatch's depth is noted with the
/// render's size for the frame and sky watches, which find the sky in it.
unsafe extern "C" fn dispatch(context: *mut *mut c_void, description: *mut u64) -> u32 {
    let Some(theirs) = theirs(4) else {
        return BAD_PARAMETER;
    };
    let theirs = unsafe { std::mem::transmute::<usize, Call>(theirs) };
    if context.is_null()
        || description.is_null()
        || unsafe { description.read_unaligned() } != UPSCALE
    {
        return unsafe { theirs(context, description) };
    }
    let handle = unsafe { context.read() }.addr();
    let fov = unsafe { real(description, CALL_FOV) };
    let Some((upscaler, last_fov)) = made(|made| {
        made.get_mut(&handle)
            .map(|held| (*held, std::mem::replace(&mut held.fov, fov)))
    }) else {
        return unsafe { theirs(context, description) };
    };
    let mut request = unsafe { request_at(description, upscaler) };
    unsafe {
        crate::output::frame_watch::note_depth(
            request.textures[record::DEPTH].0,
            request.view.render,
        );
    }
    let jumped = crate::console() == ravana_core::Console::SeriesX
        && !request.view.reset
        && fov_jumped(last_fov, fov);
    if jumped {
        request.view.reset = true;
        FOV_RESETS.fetch_add(1, Ordering::Relaxed);
    }
    let lens = request.view.planes_in_order();
    crate::draw::fill_light::passes::note_lens(lens.near, lens.fov_y);
    PRE_EXPOSURE.store(
        (1 << 32) | u64::from(request.pre_exposure.to_bits()),
        Ordering::Relaxed,
    );
    let outcome = if fsr_runs() {
        let mut call = unsafe { ffx::UpscaleCall::of_game(description) };
        if jumped {
            call.set_reset();
        }
        let asked = (upscaler.flags, upscaler.render, upscaler.output);
        fsr::take(&request, handle, asked, &call)
    } else {
        record::take(&request)
    };
    match outcome {
        Outcome::Taken => OK,
        Outcome::Refused(why) if upscaler.fitted => {
            record::scale_instead(&request, why);
            OK
        }
        Outcome::Refused(why) => {
            record::refused(why);
            LEFT.fetch_add(1, Ordering::Relaxed);
            unsafe { theirs(context, description) }
        }
    }
}

/// The upscaling the dispatch at `call` asks of `upscaler`: the output is
/// the upscaler's largest when the dispatch names none.
///
/// # Safety
///
/// `call` is a live upscale dispatch, 0x1B0 bytes.
unsafe fn request_at(call: *const u64, upscaler: Made) -> Request {
    let mut textures = [(0_usize, 0_u32); 7];
    for (index, texture) in textures.iter_mut().enumerate() {
        let part = CALL_TEXTURES + index * TEXTURE_BYTES;
        let resource = unsafe { address(call, part) };
        let state = unsafe { word(call, part + TEXTURE_STATE) };
        *texture = (resource, state);
    }
    let output = unsafe { words(call, CALL_OUTPUT) };
    let [near, far] = unsafe { reals(call, CALL_NEAR) };
    let view = View {
        jitter: unsafe { reals(call, CALL_JITTER) },
        motion: unsafe { reals(call, CALL_MOTION) },
        render: unsafe { words(call, CALL_RENDER) },
        output: if output == [0, 0] {
            upscaler.output
        } else {
            output
        },
        near,
        far,
        fov_y: unsafe { real(call, CALL_FOV) },
        reset: unsafe { call.cast::<u8>().wrapping_add(CALL_RESET).read() } != 0,
        flags: upscaler.flags,
    };
    Request {
        list: unsafe { address(call, CALL_LIST) },
        textures,
        view,
        pre_exposure: unsafe { real(call, CALL_EXPOSURE) },
        frame_ms: unsafe { real(call, CALL_FRAME_MS) },
        camera: super::camera::read(),
    }
}
