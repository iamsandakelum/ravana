//! NVIDIA Nsight Aftermath's crash dumps, behind `RAVANA_AFTERMATH` and off
//! by default: the card driver's own record of a lost card, with the kind
//! of fault, the faulting address, the resources it lay in, alive or
//! destroyed, by the names [`crate::removal::name`] gave them, and the
//! shaders at work. NVIDIA's library, [`LIBRARY`] of the Nsight Aftermath
//! SDK, is never shipped with Ravana: it is loaded from the folder
//! `RAVANA_AFTERMATH_PATH` names, which `ravana.exe` sets to its own when
//! the library lies beside it, else from the folder of Ravana's extras
//! `ravana get aftermath` fills, and only with NVIDIA's valid signature.
//! Nothing is loaded without the switch, and a library missing or refusing
//! is said once. Crash dumps are turned on before the host device is made,
//! watching Direct3D, the shaders' debug information kept until a dump and
//! handed over then for its shaders alone; the device is asked for
//! resource tracking and the shaders' debug information, and every
//! resource named after is told to the tracking by its name. At a loss the
//! failure waits for the driver's dump, at most 10 s for it to say it saw
//! a fault of the card and 30 s more for the dump, which goes into the
//! folder as `ravana-<pid>-<date>_<time>.nv-gpudmp` with its decode as JSON
//! beside it and the shaders' line tables as `shader-<id>.nvdbg`, as Nsight
//! Graphics reads them; the removal report names the files and the
//! decoded fault in one line, [`told`].

pub mod abi;
mod words;

#[cfg(test)]
mod tests;

use std::ffi::{CStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ravana_core::switches::Text;
use ravana_sys::clock::Local;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Object, ID3D12Resource};
use windows::core::Interface;

use words::line;

/// The dumps' folder: `RAVANA_AFTERMATH`, a relative one in Ravana's home;
/// off when unset or blank.
static FOLDER: Text = Text::new("RAVANA_AFTERMATH");

/// The folder NVIDIA's library is loaded from: `RAVANA_AFTERMATH_PATH`.
static LIBRARY_FOLDER: Text = Text::new("RAVANA_AFTERMATH_PATH");

/// NVIDIA's library.
pub const LIBRARY: &str = "GFSDK_Aftermath_Lib.x64.dll";

/// The folder of Ravana's extras `ravana get aftermath` fills, in its
/// home's `data\redist`.
pub const FETCHED: &str = "nvidia-aftermath-2026.3.0";

/// What the library's signature must name first.
const SIGNER: &str = "NVIDIA";

/// What the host device is asked for.
const FEATURES: u32 = abi::RESOURCE_TRACKING | abi::SHADER_DEBUG_INFO;

/// What the decode as JSON holds: all a dump has but shader addresses
/// mapped to lines, which needs the shaders' code.
const DECODED: u32 = abi::ALL_INFO & !abi::SHADER_MAPPING_INFO;

/// How long the driver has to say it saw a fault of the card, how long it
/// has from then for the dump, and how often its state is asked.
const BOUNDS: Bounds = Bounds {
    notice: Duration::from_secs(10),
    collection: Duration::from_secs(30),
    poll: Duration::from_millis(50),
};

/// How long after a dump the run is ended from the driver's side when no
/// part of it found the card lost.
const UNFOUND: Duration = Duration::from_secs(15);

/// Resources and shaders the report's line names at most, the rest
/// counted.
const NAMED: usize = 3;

/// Resource and shader records read from a dump at most; a dump that
/// counts more is read without them.
const READ_MOST: u32 = 4_096;

/// Ravana's version, as the dump's description takes it.
const VERSION: &CStr =
    match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
        Ok(text) => text,
        Err(_) => c"",
    };

/// NVIDIA's library with crash dumps on: the functions Ravana calls and
/// the dumps' folder.
struct Library {
    /// Where the dumps go.
    folder: PathBuf,
    /// `GFSDK_Aftermath_DX12_Initialize`.
    initialize: abi::Initialize,
    /// `GFSDK_Aftermath_DX12_UpdateResourceInfo`.
    update: abi::UpdateResourceInfo,
    /// `GFSDK_Aftermath_GetCrashDumpStatus`.
    status: abi::GetCrashDumpStatus,
    /// `GFSDK_Aftermath_GetShaderDebugInfoIdentifier`.
    identifier: abi::GetShaderDebugInfoIdentifier,
    /// `GFSDK_Aftermath_GpuCrashDump_CreateDecoder`.
    create: abi::CreateDecoder,
    /// `GFSDK_Aftermath_GpuCrashDump_DestroyDecoder`.
    destroy: abi::DestroyDecoder,
    /// `GFSDK_Aftermath_GpuCrashDump_GetDeviceInfo`.
    device: abi::GetDeviceInfo,
    /// `GFSDK_Aftermath_GpuCrashDump_GetPageFaultInfo`.
    page: abi::GetPageFaultInfo,
    /// `GFSDK_Aftermath_GpuCrashDump_GetPageFaultResourceInfo`.
    resources: abi::GetPageFaultResourceInfo,
    /// `GFSDK_Aftermath_GpuCrashDump_GetActiveShadersInfoCount`.
    shader_count: abi::GetActiveShadersInfoCount,
    /// `GFSDK_Aftermath_GpuCrashDump_GetActiveShadersInfo`.
    shaders: abi::GetActiveShadersInfo,
    /// `GFSDK_Aftermath_GpuCrashDump_GenerateJSON`.
    generate: abi::GenerateJson,
    /// `GFSDK_Aftermath_GpuCrashDump_GetJSON`.
    json: abi::GetJson,
}

/// What was written of a dump, and what it decodes to.
#[derive(Debug, Clone)]
struct Written {
    /// The dump's file, or why it could not be written.
    dump: Result<PathBuf, String>,
    /// The decode's file, when written.
    json: Option<PathBuf>,
    /// The fault the dump decodes to, or why it was not decoded.
    fault: Result<Fault, String>,
}

/// What a dump says of the fault.
#[derive(Debug, Clone, Default)]
struct Fault {
    /// The device's state, a `GFSDK_Aftermath_Device_Status`, when said.
    state: Option<u32>,
    /// The page fault, when there was one.
    page: Option<abi::PageFaultInfo>,
    /// The resources the tracking found at the faulting address, the most
    /// likely first.
    resources: Vec<abi::ResourceInfo>,
    /// The shaders at work on the card.
    shaders: Vec<abi::ShaderInfo>,
}

/// A decoded dump: its fault, and its decode as JSON text or why there is
/// none.
#[derive(Debug)]
struct Decoded {
    /// The fault.
    fault: Fault,
    /// The decode as JSON.
    json: Result<Vec<u8>, String>,
}

/// How waiting for the driver's dump ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Settled {
    /// The driver handed the dump over, and the hand-over returned.
    Finished,
    /// The driver could not collect it.
    Failed,
    /// The driver named no fault of the card in time.
    Unseen,
    /// The dump was still coming when the time ran out, in this state.
    Unfinished(u32),
    /// The library would not say the dump's state.
    Unsaid(String),
    /// The host device is not on an NVIDIA card, whose driver alone writes
    /// dumps: nothing was waited for.
    Unwatched,
}

/// How long a wait for the dump lasts at most, and how often it asks.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    /// For the driver to say it saw a fault of the card.
    notice: Duration,
    /// For the dump, from when the driver began collecting it.
    collection: Duration,
    /// Between two asks of its state.
    poll: Duration,
}

/// The library, once crash dumps are on.
static ON: OnceLock<Library> = OnceLock::new();

/// What turning crash dumps on came to: on, or why not; set once, when
/// they were asked for.
static ENABLED: OnceLock<Result<(), String>> = OnceLock::new();

/// Whether the host device took the features asked for.
static INITIALISED: AtomicBool = AtomicBool::new(false);

/// Whether the library refused the host device as not on an NVIDIA card,
/// so no dump will come.
static UNWATCHED: AtomicBool = AtomicBool::new(false);

/// The dump written, once the driver handed one over.
static WRITTEN: Mutex<Option<Written>> = Mutex::new(None);

/// The shaders' line tables written.
static TABLES: AtomicUsize = AtomicUsize::new(0);

/// What waiting for the dump came to, once waited.
static SETTLED: OnceLock<Settled> = OnceLock::new();

/// Whether the card driver's dumps are asked for: `RAVANA_AFTERMATH` names
/// a folder.
pub fn wanted() -> bool {
    FOLDER.get().is_some_and(|text| !text.trim().is_empty())
}

/// The dumps' folder `text` names: as given when whole, else in Ravana's
/// `home`; none when it is unset or blank.
fn folder_of(text: Option<&str>, home: &Path) -> Option<PathBuf> {
    let text = text.map(str::trim).filter(|text| !text.is_empty())?;
    let folder = PathBuf::from(text);
    Some(if folder.is_absolute() {
        folder
    } else {
        home.join(folder)
    })
}

/// Where NVIDIA's library is loaded from: the folder `named` when set,
/// else the folder of the extras `ravana get aftermath` fills in Ravana's
/// `home`.
fn library_path(named: Option<&str>, home: &Path) -> PathBuf {
    named
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map_or_else(
            || home.join("data").join("redist").join(FETCHED),
            PathBuf::from,
        )
        .join(LIBRARY)
}

/// Turns the card driver's crash dumps on when `RAVANA_AFTERMATH` names a
/// folder, a relative one in Ravana's `home`, made unless it lies in the
/// `game`'s folder: NVIDIA's library found and checked as this module's
/// documentation says, loaded, and asked to watch Direct3D. Once, before
/// the host device is made, as the library watches only devices made
/// after it; what it came to is said once. Nothing is loaded without the
/// switch.
pub fn enable(home: &Path, game: Option<&Path>) {
    let Some(folder) = folder_of(FOLDER.get(), home) else {
        return;
    };
    let library = library_path(LIBRARY_FOLDER.get(), home);
    let _ = ENABLED.get_or_init(|| match turn_on(folder, &library, game) {
        Ok(library) => {
            tracing::info!(target: "d3d12", folder = %library.folder.display(), "NVIDIA Aftermath's crash dumps are on: a lost card's dump goes to the folder");
            let _ = ON.set(library);
            Ok(())
        }
        Err(why) => {
            tracing::warn!(target: "d3d12", "NVIDIA Aftermath's crash dumps stay off (RAVANA_AFTERMATH): {why}");
            Err(why)
        }
    });
}

/// Turns crash dumps on with the library at `path`, the dumps going to
/// `folder`, made first unless it lies in the `game`'s folder; the library
/// must carry NVIDIA's valid signature, checked without going online.
///
/// # Errors
///
/// Why they stay off, in words.
fn turn_on(folder: PathBuf, path: &Path, game: Option<&Path>) -> Result<Library, String> {
    ravana_core::guard::create_dir_guarded(&folder, game)
        .map_err(|error| format!("the dumps' folder cannot be made: {error}"))?;
    if !path.is_file() {
        return Err(format!(
            "{} is not there: `ravana get aftermath` fetches it from NVIDIA, or RAVANA_AFTERMATH_PATH names its folder",
            path.display()
        ));
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let signer = ravana_sys::trust::signer_offline(&wide);
    if !signer
        .as_deref()
        .is_some_and(|name| name.starts_with(SIGNER))
    {
        return Err(format!(
            "{} does not carry NVIDIA's valid signature ({}), so it is not loaded",
            path.display(),
            signer.as_deref().unwrap_or("none")
        ));
    }
    let module = ravana_sys::library::load_from(path).ok_or_else(|| {
        format!(
            "{} did not load: {}",
            path.display(),
            std::io::Error::last_os_error()
        )
    })?;
    let (library, enable) = unsafe { Library::of(module, folder) }?;
    let result = unsafe {
        enable(
            abi::API,
            abi::WATCH_DX,
            abi::DEFER_DEBUG_INFO,
            Some(on_dump),
            Some(on_debug_info),
            Some(on_description),
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    if failed(result) {
        return Err(format!(
            "the library did not turn crash dumps on: {}",
            said(result)
        ));
    }
    Ok(library)
}

/// Asks the host `device`, just made, for resource tracking and the
/// shaders' debug information, when crash dumps are on; what it answered
/// is said, and a device not on an NVIDIA card is not waited for at a
/// loss.
pub fn initialize(device: &ID3D12Device) {
    let Some(library) = ON.get() else {
        return;
    };
    let result = unsafe { (library.initialize)(abi::API, FEATURES, device.as_raw()) };
    if result == abi::FAIL_ADAPTER {
        UNWATCHED.store(true, Ordering::Release);
    }
    if failed(result) {
        tracing::warn!(target: "d3d12", "the host device did not take NVIDIA Aftermath's features: {}; a dump, if one comes, has the fault alone", said(result));
        return;
    }
    INITIALISED.store(true, Ordering::Release);
    tracing::info!(target: "d3d12", "the card driver tracks resources and keeps the shaders' debug information for NVIDIA Aftermath");
}

/// Tells the driver's resource tracking the name just given `object`,
/// when it is a resource and the host device took the features.
pub fn named(object: &ID3D12Object) {
    if !INITIALISED.load(Ordering::Acquire) {
        return;
    }
    let Some(library) = ON.get() else {
        return;
    };
    if let Ok(resource) = object.cast::<ID3D12Resource>() {
        let _ = unsafe { (library.update)(resource.as_raw()) };
    }
}

/// Waits after a loss for the card driver's dump, when crash dumps are
/// on, so the run does not end under the driver's thread writing it: at
/// most 10 s for the driver to say it saw a fault of the card, then 30 s
/// for the dump. Once: a call meanwhile waits for the same end, and calls
/// after it return at once.
pub fn settle() {
    let _ = settled();
}

/// How waiting for the dump ended, waited for the first time; none when
/// crash dumps are off.
fn settled() -> Option<&'static Settled> {
    let library = ON.get()?;
    Some(SETTLED.get_or_init(|| {
        if UNWATCHED.load(Ordering::Acquire) {
            return Settled::Unwatched;
        }
        let state = || {
            let mut state = abi::STATUS_UNKNOWN;
            let result = unsafe { (library.status)(&raw mut state) };
            if failed(result) {
                Err(said(result))
            } else {
                Ok(state)
            }
        };
        let came = || {
            WRITTEN
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
        };
        wait(state, came, BOUNDS)
    }))
}

/// Asks `state` until the dump is handed over or given up: the driver has
/// `bounds`' notice to say it saw a fault, then its collection's time from
/// when it began collecting; a driver that cannot say is waited for until
/// a dump `came`, within both together.
fn wait(
    mut state: impl FnMut() -> Result<u32, String>,
    came: impl Fn() -> bool,
    bounds: Bounds,
) -> Settled {
    let began = Instant::now();
    let mut collecting = None;
    loop {
        match state() {
            Err(why) => return Settled::Unsaid(why),
            Ok(abi::FINISHED) => return Settled::Finished,
            Ok(abi::COLLECTING_FAILED) => return Settled::Failed,
            Ok(abi::STATUS_UNKNOWN) if came() => return Settled::Finished,
            Ok(abi::NOT_STARTED) if began.elapsed() >= bounds.notice => return Settled::Unseen,
            Ok(abi::STATUS_UNKNOWN) if began.elapsed() >= bounds.notice + bounds.collection => {
                return Settled::Unseen;
            }
            Ok(abi::NOT_STARTED | abi::STATUS_UNKNOWN) => {}
            Ok(other) => {
                let since: Instant = *collecting.get_or_insert_with(Instant::now);
                if since.elapsed() >= bounds.collection {
                    return Settled::Unfinished(other);
                }
            }
        }
        std::thread::sleep(bounds.poll);
    }
}

/// The removal report's line of the card driver's dump, waited for as
/// [`settle`] waits: its files and the fault it decodes to, the kind, the
/// address, the resources there by name, alive or destroyed, and the
/// shaders at work by the driver's hash; or why there is none. None when
/// the dumps were not asked for.
pub fn told() -> Option<String> {
    if !wanted() {
        return None;
    }
    let Some(settled) = settled() else {
        let why = ENABLED
            .get()
            .and_then(|outcome| outcome.as_ref().err().cloned())
            .unwrap_or_else(|| String::from("they were never turned on"));
        return Some(format!(
            "NVIDIA Aftermath's dumps were asked for but stayed off: {why}"
        ));
    };
    let written = WRITTEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    Some(line(
        settled,
        written.as_ref(),
        TABLES.load(Ordering::Acquire),
    ))
}

/// The dump's file name for process `pid` at the local moment `at`:
/// `ravana-<pid>-<date>_<time>.nv-gpudmp`, all zeros for a clock that
/// could not be read.
fn dump_name(pid: u32, at: Option<Local>) -> String {
    let at = at.unwrap_or(Local {
        year: 0,
        month: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
    });
    format!(
        "ravana-{pid}-{:04}{:02}{:02}_{:02}{:02}{:02}.nv-gpudmp",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    )
}

/// The file name of the line tables a dump names by `id`:
/// `shader-<id>.nvdbg`, the identifier's halves in hexadecimal.
fn tables_name(id: abi::Identifier) -> String {
    format!("shader-{:016x}-{:016x}.nvdbg", id[0], id[1])
}

/// Whether `result` is a failure, as `GFSDK_Aftermath_SUCCEED` tells.
const fn failed(result: u32) -> bool {
    result & abi::FAIL_BITS == abi::FAIL
}

/// A result in words: the failures Ravana can meet by name, with the
/// number.
fn said(result: u32) -> String {
    let words = match result {
        abi::FAIL_VERSION => "the library is of another version than 2.27",
        abi::FAIL_NOT_INITIALISED => "not on the device",
        abi::FAIL_ADAPTER => "not an NVIDIA card",
        abi::FAIL_PARAMETER => "a call it refused",
        abi::FAIL_API => "Direct3D failed",
        abi::FAIL_NVAPI => "the driver's NvAPI is too old",
        abi::FAIL_ALREADY => "it was turned on already",
        abi::FAIL_DRIVER_START => "the driver could not start it",
        abi::FAIL_DRIVER_VERSION => "the driver is too old",
        abi::FAIL_MEMORY => "out of memory",
        abi::FAIL_FEATURE => "a feature it was not asked for",
        abi::FAIL_RUNTIME => "this Direct3D runtime is not one it takes",
        abi::FAIL_INTERCEPTED => "a tool that intercepts Direct3D is in the process",
        abi::FAIL_DISABLED => {
            "it is turned off for this user (ForceOff under HKEY_CURRENT_USER\\Software\\NVIDIA Corporation\\Nsight Aftermath)"
        }
        _ => return format!("result {result:#x}"),
    };
    format!("{words} (result {result:#x})")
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

/// The function the library at `module` exports as `name`, as `F`.
///
/// # Safety
///
/// `F` is the export's signature, as the library's headers declare it.
///
/// # Errors
///
/// The export's name, when the library lacks it.
unsafe fn export<F: Copy>(module: usize, name: &str) -> Result<F, String> {
    let address = ravana_sys::library::procedure(module, name)
        .ok_or_else(|| format!("the library lacks {name}"))?;
    Ok(unsafe { function(address) })
}

impl Library {
    /// The library loaded at `module`, its dumps going to `folder`, and
    /// its function that turns crash dumps on.
    ///
    /// # Safety
    ///
    /// `module` is NVIDIA's library of API version 2.27, whose exports have
    /// the signatures [`abi`] declares.
    ///
    /// # Errors
    ///
    /// The name of an export it lacks.
    unsafe fn of(
        module: usize,
        folder: PathBuf,
    ) -> Result<(Self, abi::EnableGpuCrashDumps), String> {
        let [
            enable,
            initialize,
            update,
            status,
            identifier,
            create,
            destroy,
            device,
            page,
            resources,
            shader_count,
            shaders,
            generate,
            json,
        ] = abi::EXPORTS;
        Ok((
            Self {
                folder,
                initialize: unsafe { export(module, initialize) }?,
                update: unsafe { export(module, update) }?,
                status: unsafe { export(module, status) }?,
                identifier: unsafe { export(module, identifier) }?,
                create: unsafe { export(module, create) }?,
                destroy: unsafe { export(module, destroy) }?,
                device: unsafe { export(module, device) }?,
                page: unsafe { export(module, page) }?,
                resources: unsafe { export(module, resources) }?,
                shader_count: unsafe { export(module, shader_count) }?,
                shaders: unsafe { export(module, shaders) }?,
                generate: unsafe { export(module, generate) }?,
                json: unsafe { export(module, json) }?,
            },
            unsafe { export(module, enable) }?,
        ))
    }

    /// Writes the dump `bytes` of process `pid` into the folder, named by
    /// the local moment `at`, decodes it and writes the decode beside it
    /// as JSON; what was written and found, each said in the log.
    fn write(&self, bytes: &[u8], pid: u32, at: Option<Local>) -> Written {
        let path = self.folder.join(dump_name(pid, at));
        let dump = match std::fs::write(&path, bytes) {
            Ok(()) => {
                tracing::error!(target: "d3d12", path = %path.display(), bytes = bytes.len(), "the card driver's dump of the fault, by NVIDIA Aftermath");
                Ok(path.clone())
            }
            Err(error) => {
                tracing::error!(target: "d3d12", path = %path.display(), %error, "the card driver's dump could not be written");
                Err(error.to_string())
            }
        };
        let decoded = unsafe { self.decode(bytes) };
        let json = match decoded.as_ref().map(|decoded| &decoded.json) {
            Ok(Ok(text)) => {
                let beside = path.with_extension("json");
                match std::fs::write(&beside, text) {
                    Ok(()) => Some(beside),
                    Err(error) => {
                        tracing::error!(target: "d3d12", path = %beside.display(), %error, "the dump's decode could not be written");
                        None
                    }
                }
            }
            Ok(Err(why)) => {
                tracing::error!(target: "d3d12", "the dump was not decoded as JSON: {why}");
                None
            }
            Err(_) => None,
        };
        Written {
            dump,
            json,
            fault: decoded.map(|decoded| decoded.fault),
        }
    }

    /// The fault the dump `bytes` holds and its decode as JSON.
    ///
    /// # Safety
    ///
    /// The library's functions are those its headers declare.
    ///
    /// # Errors
    ///
    /// Why the dump was not decoded.
    unsafe fn decode(&self, bytes: &[u8]) -> Result<Decoded, String> {
        let size = u32::try_from(bytes.len()).map_err(|_| String::from("the dump is too large"))?;
        let mut decoder = std::ptr::null_mut();
        let result =
            unsafe { (self.create)(abi::API, bytes.as_ptr().cast(), size, &raw mut decoder) };
        if failed(result) || decoder.is_null() {
            return Err(said(result));
        }
        let fault = unsafe { self.fault(decoder) };
        let json = unsafe { self.json(decoder) };
        let _ = unsafe { (self.destroy)(decoder) };
        Ok(Decoded { fault, json })
    }

    /// What the dump `decoder` holds says of the fault.
    ///
    /// # Safety
    ///
    /// `decoder` is a live decoder of the library's.
    unsafe fn fault(&self, decoder: *mut c_void) -> Fault {
        let mut device = abi::DeviceInfo::default();
        let state = (unsafe { (self.device)(decoder, &raw mut device) } == abi::SUCCESS)
            .then_some(device.status);
        let mut page = abi::PageFaultInfo::default();
        let page = (unsafe { (self.page)(decoder, &raw mut page) } == abi::SUCCESS).then_some(page);
        let count = page.map_or(0, |page| page.resources);
        let mut resources = vec![abi::ResourceInfo::default(); listed(count)];
        if resources.is_empty()
            || unsafe { (self.resources)(decoder, count, resources.as_mut_ptr()) } != abi::SUCCESS
        {
            resources.clear();
        }
        let mut count = 0_u32;
        if unsafe { (self.shader_count)(decoder, &raw mut count) } != abi::SUCCESS {
            count = 0;
        }
        let mut shaders = vec![abi::ShaderInfo::default(); listed(count)];
        if shaders.is_empty()
            || unsafe { (self.shaders)(decoder, count, shaders.as_mut_ptr()) } != abi::SUCCESS
        {
            shaders.clear();
        }
        Fault {
            state,
            page,
            resources,
            shaders,
        }
    }

    /// The decode as JSON text of the dump `decoder` holds, without its
    /// ending zero.
    ///
    /// # Safety
    ///
    /// `decoder` is a live decoder of the library's.
    ///
    /// # Errors
    ///
    /// What the library answered when it would not.
    unsafe fn json(&self, decoder: *mut c_void) -> Result<Vec<u8>, String> {
        let mut length = 0_u32;
        let none = std::ptr::null();
        let result = unsafe {
            (self.generate)(
                decoder,
                DECODED,
                abi::UTF8_OUTPUT,
                none,
                none,
                none,
                std::ptr::null_mut(),
                &raw mut length,
            )
        };
        if failed(result) {
            return Err(said(result));
        }
        let mut text = vec![0_u8; usize::try_from(length).unwrap_or(0)];
        if !text.is_empty() {
            let result = unsafe { (self.json)(decoder, length, text.as_mut_ptr().cast()) };
            if failed(result) {
                return Err(said(result));
            }
        }
        while text.last() == Some(&0) {
            text.pop();
        }
        Ok(text)
    }
}

/// The records to read of the `count` a dump holds: all of them, or none
/// past [`READ_MOST`].
fn listed(count: u32) -> usize {
    if count > READ_MOST {
        0
    } else {
        usize::try_from(count).unwrap_or(0)
    }
}

/// The driver's dump of a fault, on a thread of the driver's: written
/// into the folder, decoded, its decode written beside it, and kept for
/// the report. When no part of the run has found the card lost
/// [`UNFOUND`] later, the run is ended from here.
unsafe extern "C" fn on_dump(dump: *const c_void, size: u32, _user: *mut c_void) {
    let Some(library) = ON.get() else {
        return;
    };
    if dump.is_null() {
        return;
    }
    let length = usize::try_from(size).unwrap_or(0);
    let bytes = unsafe { std::slice::from_raw_parts(dump.cast::<u8>(), length) };
    let at = ravana_sys::clock::local(SystemTime::now());
    let written = library.write(bytes, std::process::id(), at);
    *WRITTEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(written);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana dump watch"))
        .spawn(|| {
            std::thread::sleep(UNFOUND);
            if !crate::failure::loss_told() {
                crate::failure::fail(&format!(
                    "the card driver wrote its dump of a fault (NVIDIA Aftermath) {} s ago, and no part of the run found the card lost",
                    UNFOUND.as_secs()
                ));
            }
        });
}

/// The driver's line tables of one shader of a dump, on a thread of the
/// driver's: written into the folder under the identifier the dump names
/// them by.
unsafe extern "C" fn on_debug_info(data: *const c_void, size: u32, _user: *mut c_void) {
    let Some(library) = ON.get() else {
        return;
    };
    if data.is_null() {
        return;
    }
    let mut id: abi::Identifier = [0; 2];
    let result = unsafe { (library.identifier)(abi::API, data, size, &raw mut id) };
    if failed(result) {
        tracing::error!(target: "d3d12", "a shader's line tables from the card driver have no identifier: {}", said(result));
        return;
    }
    let length = usize::try_from(size).unwrap_or(0);
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
    let path = library.folder.join(tables_name(id));
    match std::fs::write(&path, bytes) {
        Ok(()) => {
            TABLES.fetch_add(1, Ordering::AcqRel);
        }
        Err(error) => {
            tracing::error!(target: "d3d12", path = %path.display(), %error, "a shader's line tables could not be written");
        }
    }
}

/// What the dump says of the program that made it: Ravana, and its
/// version.
unsafe extern "C" fn on_description(add: abi::AddDescription, _user: *mut c_void) {
    unsafe { add(abi::APPLICATION_NAME, c"Ravana".as_ptr()) };
    unsafe { add(abi::APPLICATION_VERSION, VERSION.as_ptr()) };
}
