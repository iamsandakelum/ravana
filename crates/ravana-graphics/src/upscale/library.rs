//! NVIDIA Streamline itself, spec 09 3.20 and 3.21: loaded from the folder
//! `ravana get dlss` fills, once NVIDIA's signature on it checks out
//! without going online, started with manual hooking and no downloads,
//! asked whether the chosen card runs DLSS, then handed the host device as
//! it is made, when DLSS's own functions are fetched. Anything missing
//! leaves the game's own upscaler, with the reason. While Streamline takes
//! the device, its driver reserves tens of gigabytes of address space,
//! which landed between 4 GiB and 2^37, where the game's memory must lie
//! for its programs to read it by address; the free gaps there are held
//! meanwhile, the game's own requests waiting, so the driver's land
//! above. With frame generation asked, DLSS Frame Generation, Reflex and
//! the latency markers are loaded too, Reflex's low latency is turned on,
//! with its boost unless `RAVANA_REFLEX=0` (`crate::reflex`), and the
//! direct queue is made through Streamline's proxy of the device, which
//! frame generation watches.

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, PoisonError};

use ravana_core::switches::Text;
use ravana_sys::vm;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, ID3D12CommandQueue, ID3D12Device,
};
use windows::core::Interface;

use super::abi;

/// The folder of the Streamline release under Ravana's data folder.
const FOLDER: &str = "nvidia-streamline-v2.14.16";

/// Streamline's own library, which loads its plugins.
const LOADER: &str = "sl.interposer.dll";

/// The start of the name NVIDIA signs its libraries with.
const SIGNER: &str = "NVIDIA";

/// The project id NGX is given, a GUID of Ravana's own.
const PROJECT: &CStr = c"a51f3c8e-7d20-4b96-8e4a-1c0b9f62d7e5";

/// The engine's version NGX is given.
const ENGINE: &CStr = c"Ravana 1";

/// The game's address window, `[4 GiB, 2^37)`, held while Streamline takes
/// the device.
const WINDOW: (usize, usize) = (1 << 32, 1 << 37);

/// The folder of Streamline's files, when not Ravana's own:
/// `RAVANA_STREAMLINE_DIR`.
static FOLDER_SWITCH: Text = Text::new("RAVANA_STREAMLINE_DIR");

/// The folder Streamline writes its own log into, verbose:
/// `RAVANA_STREAMLINE_LOG`.
static LOG_SWITCH: Text = Text::new("RAVANA_STREAMLINE_LOG");

/// Why DLSS does not run when its files are not there.
pub const NOT_FETCHED: &str = "its files are not fetched (ravana get dlss)";

/// Why DLSS does not run when NVIDIA's signature does not check out.
pub const NOT_SIGNED: &str = "Streamline's library is not signed by NVIDIA";

/// Why DLSS does not run when Streamline does not load or start.
pub const NOT_STARTED: &str = "Streamline did not start";

/// Why DLSS does not run on a card without it.
pub const NOT_HERE: &str = "this card does not run DLSS";

/// Why frame generation does not run on a card without it.
pub const NO_GENERATION: &str = "this card does not run DLSS Frame Generation";

/// `slInit(preferences, sdk version)`.
type Init = unsafe extern "C" fn(*const abi::Preferences, u64) -> i32;

/// Streamline's exports Ravana calls, each with its arguments as
/// `sl_core_api.h` declares them, C++ references taken as pointers and
/// `sl::Result` as an `int`.
#[derive(Debug)]
pub struct Library {
    /// `slShutdown()`.
    pub shutdown: unsafe extern "C" fn() -> i32,
    /// `slIsFeatureSupported(feature, adapter)`.
    pub supported: unsafe extern "C" fn(u32, *const abi::Adapter) -> i32,
    /// `slEvaluateFeature(feature, token, inputs, input count, list)`.
    pub evaluate: unsafe extern "C" fn(
        u32,
        *const abi::Token,
        *const *const abi::Head,
        u32,
        *mut c_void,
    ) -> i32,
    /// `slFreeResources(feature, viewport)`.
    pub free: unsafe extern "C" fn(u32, *const abi::Viewport) -> i32,
    /// `slGetFeatureRequirements(feature, requirements)`.
    pub requirements: unsafe extern "C" fn(u32, *mut abi::Needs) -> i32,
    /// `slGetFeatureVersion(feature, versions)`.
    pub version: unsafe extern "C" fn(u32, *mut abi::Versions) -> i32,
    /// `slSetConstants(constants, token, viewport)`.
    pub set_constants:
        unsafe extern "C" fn(*const abi::Constants, *const abi::Token, *const abi::Viewport) -> i32,
    /// `slGetFeatureFunction(feature, name, function)`.
    pub feature_function: unsafe extern "C" fn(u32, *const c_char, *mut *mut c_void) -> i32,
    /// `slGetNewFrameToken(token, frame index)`.
    pub new_token: unsafe extern "C" fn(*mut *mut abi::Token, *const u32) -> i32,
    /// `slSetD3DDevice(device)`.
    pub set_device: unsafe extern "C" fn(*mut c_void) -> i32,
    /// `slUpgradeInterface(interface)`.
    pub upgrade: unsafe extern "C" fn(*mut *mut c_void) -> i32,
    /// `slSetTagForFrame(token, viewport, tags, tag count, list)`.
    pub set_tags: unsafe extern "C" fn(
        *const abi::Token,
        *const abi::Viewport,
        *const abi::Tag,
        u32,
        *mut c_void,
    ) -> i32,
    /// `slGetNativeInterface(proxy, native)`.
    pub native: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32,
}

/// DLSS's own functions, fetched once the device is handed over.
#[derive(Debug, Clone, Copy)]
pub struct Dlss {
    /// `slDLSSGetOptimalSettings(options, sizes)`.
    pub sizes: unsafe extern "C" fn(*const abi::DlssOptions, *mut abi::DlssSizes) -> i32,
    /// `slDLSSSetOptions(viewport, options)`.
    pub set_options: unsafe extern "C" fn(*const abi::Viewport, *const abi::DlssOptions) -> i32,
}

/// DLSS Frame Generation's, Reflex's and the markers' own functions,
/// fetched once the device is handed over.
#[derive(Debug, Clone, Copy)]
pub struct Generation {
    /// `slDLSSGSetOptions(viewport, options)`.
    pub set_options:
        unsafe extern "C" fn(*const abi::Viewport, *const abi::GenerationOptions) -> i32,
    /// `slDLSSGGetState(viewport, state, options)`.
    pub state: unsafe extern "C" fn(
        *const abi::Viewport,
        *mut abi::GenerationState,
        *const abi::GenerationOptions,
    ) -> i32,
    /// `slReflexSetOptions(options)`.
    pub reflex: unsafe extern "C" fn(*const abi::ReflexOptions) -> i32,
    /// `slPCLSetMarker(marker, token)`.
    pub marker: unsafe extern "C" fn(u32, *const abi::Token) -> i32,
}

/// Streamline's proxies of the device and of the direct queue made by it.
#[derive(Debug)]
pub struct Proxies {
    /// The device's proxy, kept alive with the queue it made.
    pub device: ID3D12Device,
    /// The direct queue's proxy, the queue the swap chain is made on.
    pub queue: ID3D12CommandQueue,
}

/// The library, once loaded and started.
static LIBRARY: OnceLock<Library> = OnceLock::new();

/// Frame generation's functions, once the device is handed over.
static GENERATION: OnceLock<Generation> = OnceLock::new();

/// Whether frame generation was asked and the card runs it.
static GENERATION_HERE: AtomicBool = AtomicBool::new(false);

/// Streamline's proxies of the device and the direct queue, once made.
static PROXIES: OnceLock<Proxies> = OnceLock::new();

/// DLSS's functions, once the device is handed over.
static DLSS: OnceLock<Dlss> = OnceLock::new();

/// Whether Streamline was shut down: nothing of it is called after.
static SHUT: AtomicBool = AtomicBool::new(false);

/// The library, when loaded and started and not shut down.
pub fn library() -> Option<&'static Library> {
    LIBRARY.get().filter(|_| !SHUT.load(Ordering::Acquire))
}

/// Frame generation's functions, when the device was handed over with the
/// direct queue made through its proxy.
pub fn generation() -> Option<Generation> {
    GENERATION
        .get()
        .copied()
        .filter(|_| !SHUT.load(Ordering::Acquire) && PROXIES.get().is_some())
}

/// Streamline's proxies of the device and the direct queue, when made.
pub fn proxies() -> Option<&'static Proxies> {
    PROXIES.get().filter(|_| !SHUT.load(Ordering::Acquire))
}

/// Whether frame generation was asked and the card runs it, as Streamline
/// answered at its start.
pub fn generation_here() -> bool {
    GENERATION_HERE.load(Ordering::Acquire)
}

/// DLSS's functions, when the device was handed over.
pub fn dlss() -> Option<Dlss> {
    DLSS.get()
        .copied()
        .filter(|_| !SHUT.load(Ordering::Acquire))
}

/// The folder Streamline's files are in: `RAVANA_STREAMLINE_DIR`, else
/// Ravana's under `home`.
pub fn folder(home: &Path) -> PathBuf {
    FOLDER_SWITCH
        .get()
        .filter(|text| !text.trim().is_empty())
        .map_or_else(
            || home.join("data").join("redist").join(FOLDER),
            PathBuf::from,
        )
}

/// Whether Streamline's loader is in `folder`, found without a word in
/// the log: where DLSS would only answer the game's own upscaling, its
/// absence is no fault.
pub fn fetched(folder: &Path) -> bool {
    folder.join(LOADER).is_file()
}

/// `path` as a wide string ending in a zero.
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Loads Streamline from `folder`, starts it for DLSS, and with
/// `generation` for frame generation too, and asks whether the chosen card
/// runs them, spec 09 3.20 steps 2 to 9; the reason when DLSS cannot run.
/// Streamline started on a card that does not run DLSS is shut down again,
/// so nothing of it takes the device another upscaler runs on. Called once,
/// before the host device is made.
///
/// # Errors
///
/// Why DLSS cannot run: its files missing, the signature, Streamline not
/// starting, or the card.
pub fn start(folder: &Path, generation: bool) -> Result<(), &'static str> {
    let path = folder.join(LOADER);
    if !path.is_file() {
        tracing::warn!(target: "d3d12", folder = %folder.display(), "Streamline's files are not in this folder; `ravana get dlss` fetches them");
        return Err(NOT_FETCHED);
    }
    let signer = ravana_sys::trust::signer_offline(&wide(&path));
    if !signer
        .as_deref()
        .is_some_and(|name| name.starts_with(SIGNER))
    {
        tracing::warn!(target: "d3d12", file = %path.display(), ?signer, "Streamline's library does not carry NVIDIA's valid signature, so it is not loaded");
        return Err(NOT_SIGNED);
    }
    let Some(module) = ravana_sys::library::load_from(&path) else {
        tracing::warn!(target: "d3d12", file = %path.display(), error = %std::io::Error::last_os_error(), "Streamline's library did not load");
        return Err(NOT_STARTED);
    };
    let Some((init, library)) = exports(module) else {
        tracing::warn!(target: "d3d12", file = %path.display(), "Streamline's library lacks a function Ravana calls");
        return Err(NOT_STARTED);
    };
    let code = initialise(init, folder, generation);
    if code != 0 {
        tracing::warn!(target: "d3d12", result = abi::result(code), "Streamline refused to start");
        return Err(NOT_STARTED);
    }
    let library = LIBRARY.get_or_init(|| library);
    let supported = card_runs(library, abi::DLSS, "DLSS Super Resolution");
    tell_needs(library, supported.is_ok());
    if let Err(why) = supported {
        shut_down();
        return Err(why);
    }
    if generation {
        let runs = card_runs(library, abi::GENERATION, "DLSS Frame Generation").is_ok()
            && card_runs(library, abi::REFLEX, "Reflex").is_ok();
        GENERATION_HERE.store(runs, Ordering::Release);
    }
    tracing::info!(target: "d3d12", file = %path.display(), "Streamline started for DLSS: manual hooking, nothing downloaded");
    Ok(())
}

/// The function at `address` as the function pointer type `F`.
///
/// # Safety
///
/// `address` is a function of `F`'s signature and calling convention.
unsafe fn function<F: Copy>(address: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    unsafe { std::mem::transmute_copy(&address) }
}

/// The library's functions at `module`: `slInit` apart, as it runs once;
/// none when one is missing.
fn exports(module: usize) -> Option<(Init, Library)> {
    let find = |name: &str| ravana_sys::library::procedure(module, name);
    let init = find("slInit")?;
    let addresses = [
        find("slShutdown")?,
        find("slIsFeatureSupported")?,
        find("slEvaluateFeature")?,
        find("slFreeResources")?,
        find("slGetFeatureRequirements")?,
        find("slGetFeatureVersion")?,
        find("slSetConstants")?,
        find("slGetFeatureFunction")?,
        find("slGetNewFrameToken")?,
        find("slSetD3DDevice")?,
        find("slUpgradeInterface")?,
        find("slSetTagForFrame")?,
        find("slGetNativeInterface")?,
    ];
    let [
        shutdown,
        supported,
        evaluate,
        free,
        requirements,
        version,
        set_constants,
        feature_function,
        new_token,
        set_device,
        upgrade,
        set_tags,
        native,
    ] = addresses;
    let library = Library {
        shutdown: unsafe { function(shutdown) },
        supported: unsafe { function(supported) },
        evaluate: unsafe { function(evaluate) },
        free: unsafe { function(free) },
        requirements: unsafe { function(requirements) },
        version: unsafe { function(version) },
        set_constants: unsafe { function(set_constants) },
        feature_function: unsafe { function(feature_function) },
        new_token: unsafe { function(new_token) },
        set_device: unsafe { function(set_device) },
        upgrade: unsafe { function(upgrade) },
        set_tags: unsafe { function(set_tags) },
        native: unsafe { function(native) },
    };
    let init: Init = unsafe { function(init) };
    Some((init, library))
}

/// Calls `slInit` with Ravana's preferences, spec 09 3.20 step 5: no
/// console, plugins from `folder`, the log callback, a log file only with
/// `RAVANA_STREAMLINE_LOG`, manual hooking, the factory proxy, tags by
/// frame and no state tracking of lists, DLSS, and with `generation` DLSS
/// Frame Generation, Reflex and the latency markers too; the result.
fn initialise(init: Init, folder: &Path, generation: bool) -> i32 {
    let plugins = wide(folder);
    let folders = [plugins.as_ptr()];
    let log = LOG_SWITCH
        .get()
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "0")
        .map(|text| wide(Path::new(text)));
    let features = [abi::DLSS, abi::GENERATION, abi::REFLEX, abi::MARKERS];
    let count = if generation { features.len() } else { 1 };
    let preferences = abi::Preferences {
        head: abi::Head::of(abi::KIND_PREFERENCES, 1),
        console: false,
        level: if log.is_some() {
            abi::LEVEL_VERBOSE
        } else {
            abi::LEVEL_DEFAULT
        },
        plugins: abi::Folders {
            names: folders.as_ptr(),
            count: 1,
        },
        log_folder: log.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
        memory: [std::ptr::null(); 2],
        log_line: Some(log_line),
        flags: abi::NO_STATE_TRACKING
            | abi::NO_DEBUG_TEXT
            | abi::MANUAL_HOOKS
            | abi::FACTORY_PROXY
            | abi::TAGS_BY_FRAME,
        load: abi::Loaded {
            features: features.as_ptr(),
            count: u32::try_from(count).unwrap_or(1),
            application: 0,
        },
        engine: abi::ENGINE_OWN,
        engine_version: ENGINE.as_ptr(),
        project: PROJECT.as_ptr(),
        render_api: abi::D3D12,
    };
    unsafe { init(&raw const preferences, abi::SDK) }
}

/// Streamline's log lines into Ravana's log under target `streamline`:
/// errors as errors, warnings as warnings but the one about tags the host
/// never asked for, the rest at debug.
unsafe extern "C" fn log_line(kind: u32, text: *const c_char) {
    if text.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let text = text.trim_end();
    match kind {
        abi::LINE_ERRS => tracing::error!(target: "streamline", "{text}"),
        abi::LINE_WARNS if !text.contains("not requested by the host") => {
            tracing::warn!(target: "streamline", "{text}");
        }
        _ => tracing::debug!(target: "streamline", "{text}"),
    }
}

/// Whether the chosen card, the one the host device is made on, runs
/// `feature`, named `name` in the log, asked by its locally unique id.
///
/// # Errors
///
/// [`NOT_HERE`] when there is no card or it does not.
fn card_runs(library: &Library, feature: u32, name: &str) -> Result<(), &'static str> {
    let Some(card) = crate::adapter::chosen() else {
        tracing::warn!(target: "d3d12", "{name} has no card to run on");
        return Err(NOT_HERE);
    };
    let Ok(description) = (unsafe { card.adapter.GetDesc1() }) else {
        return Err(NOT_HERE);
    };
    let luid = description.AdapterLuid;
    let adapter = abi::Adapter {
        head: abi::Head::of(abi::KIND_ADAPTER, 1),
        luid: std::ptr::from_ref(&luid).cast(),
        luid_bytes: u32::try_from(size_of_val(&luid)).unwrap_or(0),
        vulkan: std::ptr::null_mut(),
    };
    let code = unsafe { (library.supported)(feature, &raw const adapter) };
    if code == 0 {
        tracing::info!(target: "d3d12", card = card.name, "{name} runs on this card");
        Ok(())
    } else {
        tracing::warn!(target: "d3d12", card = card.name, result = abi::result(code), "{name} does not run on this card");
        Err(NOT_HERE)
    }
}

/// Logs what DLSS's upscaling needs of Windows and the driver, and what
/// was found: whether it needs hardware-accelerated GPU scheduling, not
/// whether scheduling is on, which the host's line about the card says.
fn tell_needs(library: &Library, supported: bool) {
    let mut needs = abi::Needs::empty();
    let code = unsafe { (library.requirements)(abi::DLSS, &raw mut needs) };
    if code != 0 {
        return;
    }
    let scheduling_needed = needs.flags & abi::NEEDS_SCHEDULING != 0;
    let no_vsync = needs.flags & abi::NEEDS_NO_VSYNC != 0;
    tracing::info!(
        target: "d3d12",
        supported,
        windows = %needs.versions[0],
        windows_needed = %needs.versions[1],
        driver = %needs.versions[2],
        driver_needed = %needs.versions[3],
        scheduling_needed,
        no_vsync,
        "what DLSS needs of this PC"
    );
}

/// Hands the host `device` to Streamline as it is made, before its queue,
/// and fetches DLSS's own functions, spec 09 3.21, and frame generation's
/// when it runs here; the direct queue made through Streamline's proxy of
/// the device for frame generation, the native one behind the proxy, for
/// Ravana's own use. Nothing when Streamline was not started.
pub fn device_made(device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    let library = library()?;
    let code = {
        let _gate = vm::WINDOW_GATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let held = vm::hold_free(WINDOW.0, WINDOW.1);
        let code = unsafe { (library.set_device)(device.as_raw()) };
        let (gaps, bytes) = held.held();
        drop(held);
        tracing::info!(target: "d3d12", gaps, gib = bytes >> 30, "the game's address window was held while Streamline took the device");
        code
    };
    if code != 0 {
        tracing::warn!(target: "d3d12", result = abi::result(code), "Streamline refused the device; the game's own upscaler runs");
        return None;
    }
    let fetch = |feature: u32, name: &CStr| -> Option<usize> {
        let mut found: *mut c_void = std::ptr::null_mut();
        let code = unsafe { (library.feature_function)(feature, name.as_ptr(), &raw mut found) };
        if code != 0 || found.is_null() {
            tracing::warn!(target: "d3d12", function = %name.to_string_lossy(), result = abi::result(code), "Streamline lacks a function");
            return None;
        }
        Some(found.addr())
    };
    let (Some(sizes), Some(set_options)) = (
        fetch(abi::DLSS, c"slDLSSGetOptimalSettings"),
        fetch(abi::DLSS, c"slDLSSSetOptions"),
    ) else {
        return None;
    };
    let _ = DLSS.set(Dlss {
        sizes: unsafe { function(sizes) },
        set_options: unsafe { function(set_options) },
    });
    let mut versions = abi::Versions {
        head: abi::Head::of(abi::KIND_VERSIONS, 1),
        pair: [abi::Version::default(); 2],
    };
    let code = unsafe { (library.version)(abi::DLSS, &raw mut versions) };
    if code == 0 {
        tracing::info!(target: "d3d12", plugin = %versions.pair[0], ngx = %versions.pair[1], "DLSS is ready on the device");
    } else {
        tracing::info!(target: "d3d12", "DLSS is ready on the device");
    }
    if !GENERATION_HERE.load(Ordering::Acquire) {
        return None;
    }
    let (Some(set_options), Some(state), Some(reflex), Some(marker)) = (
        fetch(abi::GENERATION, c"slDLSSGSetOptions"),
        fetch(abi::GENERATION, c"slDLSSGGetState"),
        fetch(abi::REFLEX, c"slReflexSetOptions"),
        fetch(abi::MARKERS, c"slPCLSetMarker"),
    ) else {
        tracing::warn!(target: "d3d12", "DLSS Frame Generation stays off: a function of it is missing");
        return None;
    };
    let generation = Generation {
        set_options: unsafe { function(set_options) },
        state: unsafe { function(state) },
        reflex: unsafe { function(reflex) },
        marker: unsafe { function(marker) },
    };
    let mode = crate::reflex::streamline_mode();
    let low = abi::ReflexOptions::of(mode);
    let code = unsafe { (generation.reflex)(&raw const low) };
    let boost = mode == abi::REFLEX_LOW_LATENCY_BOOST;
    tracing::info!(target: "d3d12", result = abi::result(code), boost, "Reflex's low latency is on, as frame generation needs, with the boost unless RAVANA_REFLEX=0");
    let native = proxied_queue(library, device)?;
    let _ = GENERATION.set(generation);
    Some(native)
}

/// The direct queue made through Streamline's proxy of `device`, whose
/// queue creation frame generation watches: the proxy kept for the swap
/// chain, the native queue behind it handed back for Ravana's own lists;
/// none, said, where the device or the queue has no proxy.
fn proxied_queue(library: &Library, device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    let mut raw = device.as_raw();
    let code = unsafe { (library.upgrade)(&raw mut raw) };
    if code != 0 || raw.is_null() || raw == device.as_raw() {
        tracing::warn!(target: "d3d12", result = abi::result(code), "DLSS Frame Generation stays off: Streamline made no proxy of the device");
        return None;
    }
    let proxy = unsafe { ID3D12Device::from_raw(raw) };
    let direct = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue = match unsafe { proxy.CreateCommandQueue(&raw const direct) } {
        Ok(queue) => queue,
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "DLSS Frame Generation stays off: the device's proxy made no queue");
            return None;
        }
    };
    let mut native: *mut c_void = std::ptr::null_mut();
    let code = unsafe { (library.native)(queue.as_raw(), &raw mut native) };
    if code != 0 || native.is_null() {
        tracing::warn!(target: "d3d12", result = abi::result(code), "DLSS Frame Generation stays off: no native queue behind the proxy");
        return None;
    }
    let native = unsafe { ID3D12CommandQueue::from_raw(native) };
    tracing::info!(target: "d3d12", "the direct queue is made through Streamline's proxy of the device, for frame generation");
    let _ = PROXIES.set(Proxies {
        device: proxy,
        queue,
    });
    Some(native)
}

/// Shuts Streamline down once, before the devices go, spec 15 3.6.4:
/// without it the process failed fast at its exit; nothing of it is called
/// after.
pub fn shut_down() {
    let Some(library) = LIBRARY.get() else {
        return;
    };
    if SHUT.swap(true, Ordering::AcqRel) {
        return;
    }
    let code = unsafe { (library.shutdown)() };
    tracing::info!(target: "d3d12", result = abi::result(code), "Streamline shut down");
}
