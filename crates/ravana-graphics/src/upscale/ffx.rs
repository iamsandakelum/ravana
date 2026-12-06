//! AMD's FidelityFX API on the PC, for FSR in place of the game's own
//! upscaler: the three libraries `ravana get fsr` fetches, each checked for
//! AMD's signature without going online, the upscaler's and frame
//! generation's loaded by their full paths before the loader, so the loader
//! takes those and no copy of the same name beside the program; the
//! loader's five calls; the descriptions Ravana hands them, each opening
//! with a 64-bit type and the next one's address, laid out as AMD's SDK
//! 2.4.0 lays them out; and the tables from the card's formats and states
//! to the API's. AMD's warnings and errors are logged.

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE1D,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_A8_UNORM, DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_D24_UNORM_S8_UINT,
    DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_R8_SNORM,
    DXGI_FORMAT_R8_TYPELESS, DXGI_FORMAT_R8_UINT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_TYPELESS,
    DXGI_FORMAT_R8G8_UINT, DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R8G8B8A8_SNORM,
    DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_R9G9B9E5_SHAREDEXP, DXGI_FORMAT_R10G10B10A2_TYPELESS,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16_FLOAT,
    DXGI_FORMAT_R16_SNORM, DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R16_UNORM,
    DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16_TYPELESS, DXGI_FORMAT_R16G16_UINT,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16B16A16_TYPELESS,
    DXGI_FORMAT_R24_UNORM_X8_TYPELESS, DXGI_FORMAT_R24G8_TYPELESS, DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT,
    DXGI_FORMAT_R32G8X24_TYPELESS, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32_TYPELESS,
    DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_TYPELESS,
    DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_X24_TYPELESS_G8_UINT,
    DXGI_FORMAT_X32_TYPELESS_G8X24_UINT,
};
use windows::core::Interface;

#[cfg(test)]
mod tests;

/// The folder of AMD's release under Ravana's data folder.
const FOLDER: &str = "amd-fidelityfx-v2.4.0";

/// The loader, whose five calls Ravana makes.
const LOADER: &str = "amd_fidelityfx_loader_dx12.dll";

/// The upscalers' library.
const UPSCALER: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// Frame generation's library.
const FRAMES: &str = "amd_fidelityfx_framegeneration_dx12.dll";

/// What AMD's signature names its signer as, at the start.
const SIGNER: &str = "Advanced Micro Devices";

/// Why FSR does not run when AMD's files are not fetched.
pub const NOT_FETCHED: &str = "its files are not fetched (ravana get fsr)";

/// Why FSR does not run when a library lacks AMD's valid signature.
pub const NOT_SIGNED: &str = "a FidelityFX library is not signed by AMD";

/// Why FSR does not run when a library does not load or lacks a call.
pub const NOT_LOADED: &str = "AMD's FidelityFX libraries did not load";

/// The API's success.
pub const OK: u32 = 0;

/// The type of the DX12 backend's part of a creation.
const BACKEND_DX12: u64 = 0x2;

/// The type of an upscaler's creation.
pub const MAKE_UPSCALER: u64 = 0x1_0000;

/// The type of an upscale dispatch.
pub const UPSCALE: u64 = 0x1_0001;

/// The type of the query of a jitter sequence's length.
pub const JITTER_PHASES: u64 = 0x1_0004;

/// The type of the version part of an upscaler's creation.
const UPSCALER_VERSION_PART: u64 = 0x1_000B;

/// The type of the query of the versions an effect offers.
const GET_VERSIONS: u64 = 4;

/// The type of the query of the version a context runs.
const PROVIDER_VERSION: u64 = 6;

/// The type of the configuration of the API's messages.
const GLOBAL_DEBUG: u64 = 7;

/// The type of frame generation's creation, for its versions.
const MAKE_FRAMES: u64 = 0x2_0001;

/// The type of frame generation's swap chain's creation for a window, for
/// its versions.
const MAKE_SWAP_CHAIN: u64 = 0x3_0006;

/// The upscaler API's version Ravana is built against, SDK 2.4.0's 4.1.2.
pub const UPSCALER_VERSION: u32 = (4 << 22) | (1 << 12) | 2;

/// The level of the API's messages Ravana asks for: errors and warnings.
const WARNINGS: u32 = 2;

/// The API's message type of an error.
const MESSAGE_ERROR: u32 = 0;

/// The API's resource state of the common state.
pub const STATE_COMMON: u32 = 1;

/// The API's resource usage of unordered access.
const USAGE_UNORDERED: u32 = 1 << 1;

/// The API's resource usage of a depth target.
const USAGE_DEPTH: u32 = 1 << 2;

/// The API's resource usage of a stencil target.
const USAGE_STENCIL: u32 = 1 << 5;

/// The bytes of an upscale dispatch, the game's and the PC's alike.
pub const UPSCALE_BYTES: usize = 0x1B0;

/// In an upscale dispatch: the list.
const UPSCALE_LIST: usize = 0x10;

/// The first of its seven textures, each a [`Resource`].
const UPSCALE_TEXTURES: usize = 0x18;

/// Whether it sharpens, a byte.
const UPSCALE_SHARPENING: usize = 0x188;

/// How much it sharpens.
const UPSCALE_SHARPNESS: usize = 0x18C;

/// Errors AMD's runtime said since the last time asked.
static ERRORS: AtomicU64 = AtomicU64::new(0);

/// The loader's calls, once loaded.
static API: OnceLock<Api> = OnceLock::new();

/// Every description's head: its type and the next part's address.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Header {
    /// The description's type.
    pub kind: u64,
    /// The next part of the chain; null for none.
    pub next: *mut Header,
}

impl Header {
    /// A head of `kind` with no part after it.
    pub const fn of(kind: u64) -> Self {
        Self {
            kind,
            next: std::ptr::null_mut(),
        }
    }
}

/// The DX12 backend's part of a creation: the device the effect runs on.
#[repr(C)]
#[derive(Debug)]
pub struct Backend {
    /// The head.
    pub header: Header,
    /// The device.
    pub device: *mut c_void,
}

/// A function the API's messages go to: the type, then the text, wide and
/// ending in a zero.
pub type Message = unsafe extern "C" fn(u32, *const u16);

/// An upscaler's creation.
#[repr(C)]
#[derive(Debug)]
pub struct MakeUpscaler {
    /// The head.
    pub header: Header,
    /// The game's creation flags.
    pub flags: u32,
    /// The largest render size.
    pub render: [u32; 2],
    /// The largest output size.
    pub output: [u32; 2],
    /// Where the effect's messages go; none for the API's own.
    pub message: Option<Message>,
}

/// The version part of an upscaler's creation.
#[repr(C)]
#[derive(Debug)]
pub struct UpscalerVersion {
    /// The head.
    pub header: Header,
    /// The API's version Ravana is built against.
    pub version: u32,
}

/// A resource's description, as the API reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Description {
    /// Its kind: buffer, 1D, 2D, cube or 3D texture.
    pub kind: u32,
    /// Its format, as the API numbers formats.
    pub format: u32,
    /// Its width, or a buffer's size.
    pub width: u32,
    /// Its height, or a buffer's stride.
    pub height: u32,
    /// Its depth or array size.
    pub depth: u32,
    /// Its mip levels.
    pub mips: u32,
    /// Its flags.
    pub flags: u32,
    /// How it is used: depth, stencil, unordered access.
    pub usage: u32,
}

/// A resource handed to the API: the resource, its description and the
/// state it is in.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Resource {
    /// The resource.
    pub object: *mut c_void,
    /// Its description.
    pub description: Description,
    /// The state it is in, as the API numbers states.
    pub state: u32,
}

/// The query of a jitter sequence's length for a scale.
#[repr(C)]
#[derive(Debug)]
pub struct JitterPhases {
    /// The head.
    pub header: Header,
    /// The render width.
    pub render_width: u32,
    /// The output width.
    pub display_width: u32,
    /// Where the length goes.
    pub phases: *mut i32,
}

/// The query of the versions an effect offers.
#[repr(C)]
#[derive(Debug)]
struct GetVersions {
    /// The head.
    header: Header,
    /// The effect's creation type.
    create_kind: u64,
    /// The device asked about.
    device: *mut c_void,
    /// The room of the lists, then the versions written.
    count: *mut u64,
    /// The versions' identities; null for the count alone.
    ids: *mut u64,
    /// The versions' names; null for the count alone.
    names: *mut *const c_char,
}

/// The query of the version a context runs.
#[repr(C)]
#[derive(Debug)]
struct ProviderVersion {
    /// The head.
    header: Header,
    /// The version's identity.
    id: u64,
    /// Its name.
    name: *const c_char,
}

/// The configuration of the API's messages.
#[repr(C)]
#[derive(Debug)]
struct GlobalDebug {
    /// The head.
    header: Header,
    /// The effect, 0 for all.
    effect: u64,
    /// Where the messages go.
    message: Option<Message>,
    /// Which messages go there.
    level: u32,
}

/// An upscale dispatch, the game's copied whole: its list and resources
/// swapped for the PC's, every other byte as the game wrote it.
#[derive(Debug, Clone, Copy)]
pub struct UpscaleCall {
    /// The bytes, in eights.
    words: [u64; UPSCALE_BYTES / 8],
}

impl UpscaleCall {
    /// The game's dispatch at `at`, its next part's address cleared, as
    /// the PC's chain has nothing after it.
    ///
    /// # Safety
    ///
    /// `at` is a live upscale dispatch, [`UPSCALE_BYTES`] long.
    pub unsafe fn of_game(at: *const u64) -> Self {
        let mut words = [0_u64; UPSCALE_BYTES / 8];
        for (index, word) in words.iter_mut().enumerate() {
            *word = unsafe { at.wrapping_add(index).read_unaligned() };
        }
        words[1] = 0;
        Self { words }
    }

    /// The bytes as written.
    pub fn bytes(&self) -> Vec<u8> {
        self.words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect()
    }

    /// Writes `value`'s bytes at `offset`; nothing where they would not lie
    /// within the dispatch.
    fn put<T: Copy>(&mut self, offset: usize, value: T) {
        if !fits::<T>(offset) {
            return;
        }
        let place = self.words.as_mut_ptr().cast::<u8>().wrapping_add(offset);
        unsafe { place.cast::<T>().write_unaligned(value) };
    }

    /// The value of type `T` at `offset`; its default where it would not
    /// lie within the dispatch.
    fn get<T: Copy + Default>(&self, offset: usize) -> T {
        if !fits::<T>(offset) {
            return T::default();
        }
        let place = self.words.as_ptr().cast::<u8>().wrapping_add(offset);
        unsafe { place.cast::<T>().read_unaligned() }
    }

    /// The list the upscaling is recorded into set to `list`.
    pub fn set_list(&mut self, list: *mut c_void) {
        self.put(UPSCALE_LIST, list);
    }

    /// Texture `index` of the seven, colour first and output last, set to
    /// `resource`.
    pub fn set_texture(&mut self, index: usize, resource: Resource) {
        self.put(UPSCALE_TEXTURES + index * size_of::<Resource>(), resource);
    }

    /// Whether the game asks its own sharpening, and how much.
    pub fn sharpening(&self) -> (bool, f32) {
        (
            self.get::<u8>(UPSCALE_SHARPENING) != 0,
            self.get::<f32>(UPSCALE_SHARPNESS),
        )
    }

    /// The dispatch's head, for the API's call.
    pub fn header(&mut self) -> *mut Header {
        self.words.as_mut_ptr().cast()
    }
}

/// Whether a `T` at `offset` lies within an upscale dispatch.
const fn fits<T>(offset: usize) -> bool {
    offset + size_of::<T>() <= UPSCALE_BYTES
}

/// `ffxCreateContext(context, description, memory)`.
type Create = unsafe extern "C" fn(*mut *mut c_void, *mut Header, *const c_void) -> u32;

/// `ffxDestroyContext(context, memory)`.
type Destroy = unsafe extern "C" fn(*mut *mut c_void, *const c_void) -> u32;

/// `ffxConfigure`, `ffxQuery` and `ffxDispatch(context, description)`.
type Call = unsafe extern "C" fn(*mut *mut c_void, *mut Header) -> u32;

/// The loader's five calls.
#[derive(Debug, Clone, Copy)]
pub struct Api {
    /// `ffxCreateContext`.
    pub create: Create,
    /// `ffxDestroyContext`.
    pub destroy: Destroy,
    /// `ffxConfigure`.
    pub configure: Call,
    /// `ffxQuery`.
    pub query: Call,
    /// `ffxDispatch`.
    pub dispatch: Call,
}

/// The loader's calls, once [`start`] loaded them.
pub fn api() -> Option<&'static Api> {
    API.get()
}

/// The folder AMD's files are in under Ravana's `home`, where `ravana get
/// fsr` puts them.
pub fn folder(home: &Path) -> PathBuf {
    home.join("data").join("redist").join(FOLDER)
}

/// `path` as a wide string ending in a zero.
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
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

/// Loads AMD's libraries from `folder`: each of the three
/// checked for AMD's signature without going online, the upscalers' and
/// frame generation's loaded by their full paths, then the loader, whose
/// calls are kept and whose messages, warnings and errors, are logged;
/// the reason FSR cannot run otherwise. Called once, before the host
/// device is made.
///
/// # Errors
///
/// Why FSR cannot run: a file missing, its signature, or a library not
/// loading.
pub fn start(folder: &Path) -> Result<(), &'static str> {
    let paths = [UPSCALER, FRAMES, LOADER].map(|name| folder.join(name));
    if let Some(missing) = paths.iter().find(|path| !path.is_file()) {
        tracing::warn!(target: "d3d12", file = %missing.display(), "AMD's FidelityFX files are not all here; `ravana get fsr` fetches them");
        return Err(NOT_FETCHED);
    }
    for path in &paths {
        let signer = ravana_sys::trust::signer_offline(&wide(path));
        if !signer
            .as_deref()
            .is_some_and(|name| name.starts_with(SIGNER))
        {
            tracing::warn!(target: "d3d12", file = %path.display(), ?signer, "a FidelityFX library does not carry AMD's valid signature, so none is loaded");
            return Err(NOT_SIGNED);
        }
    }
    let mut module = 0;
    for path in &paths {
        let Some(loaded) = ravana_sys::library::load_from(path) else {
            tracing::warn!(target: "d3d12", file = %path.display(), error = %std::io::Error::last_os_error(), "a FidelityFX library did not load");
            return Err(NOT_LOADED);
        };
        module = loaded;
    }
    let Some(api) = exports(module) else {
        tracing::warn!(target: "d3d12", "AMD's FidelityFX loader lacks a call Ravana makes");
        return Err(NOT_LOADED);
    };
    let api = API.get_or_init(|| api);
    listen(api);
    tracing::info!(target: "d3d12", folder = %folder.display(), "AMD's FidelityFX libraries loaded, each signed by AMD, the upscalers and frame generation by their own paths");
    Ok(())
}

/// The loader's calls at `module`; none when one is missing.
fn exports(module: usize) -> Option<Api> {
    let find = |name: &str| ravana_sys::library::procedure(module, name);
    let [create, destroy, configure, query, dispatch] = [
        find("ffxCreateContext")?,
        find("ffxDestroyContext")?,
        find("ffxConfigure")?,
        find("ffxQuery")?,
        find("ffxDispatch")?,
    ];
    Some(Api {
        create: unsafe { function(create) },
        destroy: unsafe { function(destroy) },
        configure: unsafe { function(configure) },
        query: unsafe { function(query) },
        dispatch: unsafe { function(dispatch) },
    })
}

/// Asks `api` for every effect's warnings and errors, which go to
/// [`said`].
fn listen(api: &Api) {
    let mut debug = GlobalDebug {
        header: Header::of(GLOBAL_DEBUG),
        effect: 0,
        message: Some(said),
        level: WARNINGS,
    };
    let code =
        unsafe { (api.configure)(std::ptr::null_mut(), std::ptr::from_mut(&mut debug).cast()) };
    if code != OK {
        tracing::info!(target: "d3d12", code, "AMD's FidelityFX does not pass its messages on");
    }
}

/// A message of AMD's runtime of `kind`, `text` wide and ending in a zero:
/// logged, an error warned of and counted.
unsafe extern "C" fn said(kind: u32, text: *const u16) {
    let text = unsafe { wide_text(text) };
    if kind == MESSAGE_ERROR {
        ERRORS.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(target: "d3d12", "AMD's FidelityFX: {text}");
    } else {
        tracing::info!(target: "d3d12", "AMD's FidelityFX: {text}");
    }
}

/// The wide text at `text`, ending in a zero; empty for none.
///
/// # Safety
///
/// `text` is null or a live wide string ending in a zero.
unsafe fn wide_text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let length = (0..4096)
        .find(|&index| unsafe { text.wrapping_add(index).read() } == 0)
        .unwrap_or(0);
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

/// The errors AMD's runtime said since the last time asked.
pub fn errors_since() -> u64 {
    ERRORS.swap(0, Ordering::Relaxed)
}

/// The text at `name`, ending in a zero; a question mark for none.
///
/// # Safety
///
/// `name` is null or a live string ending in a zero.
unsafe fn named(name: *const c_char) -> String {
    if name.is_null() {
        return String::from("?");
    }
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

/// The versions `api` offers on `device` of the effect made by
/// `create_kind`, as it names them, newest first.
pub fn versions(api: &Api, device: &ID3D12Device, create_kind: u64) -> Vec<String> {
    let mut count = 0_u64;
    let mut query = GetVersions {
        header: Header::of(GET_VERSIONS),
        create_kind,
        device: device.as_raw(),
        count: &raw mut count,
        ids: std::ptr::null_mut(),
        names: std::ptr::null_mut(),
    };
    let asked = |query: &mut GetVersions| unsafe {
        (api.query)(std::ptr::null_mut(), std::ptr::from_mut(query).cast())
    };
    if asked(&mut query) != OK || count == 0 {
        return Vec::new();
    }
    let room = usize::try_from(count).unwrap_or(0).min(64);
    let mut ids = vec![0_u64; room];
    let mut names = vec![std::ptr::null::<c_char>(); room];
    count = u64::try_from(room).unwrap_or(0);
    query.count = &raw mut count;
    query.ids = ids.as_mut_ptr();
    query.names = names.as_mut_ptr();
    if asked(&mut query) != OK {
        return Vec::new();
    }
    let written = usize::try_from(count).unwrap_or(0).min(room);
    names[..written]
        .iter()
        .map(|&name| unsafe { named(name) })
        .collect()
}

/// The version the context at `context` runs, as `api` names it.
pub fn provider(api: &Api, context: &mut *mut c_void) -> Option<String> {
    let mut query = ProviderVersion {
        header: Header::of(PROVIDER_VERSION),
        id: 0,
        name: std::ptr::null(),
    };
    let code = unsafe {
        (api.query)(
            std::ptr::from_mut(context),
            std::ptr::from_mut(&mut query).cast(),
        )
    };
    (code == OK && !query.name.is_null()).then(|| unsafe { named(query.name) })
}

/// Logs the upscalers, frame generation and swap chains `api` offers on
/// `device`.
pub fn tell_versions(api: &Api, device: &ID3D12Device) {
    let listed = |kind| {
        let names = versions(api, device, kind);
        if names.is_empty() {
            String::from("none")
        } else {
            names.join(", ")
        }
    };
    tracing::info!(
        target: "d3d12",
        upscalers = %listed(MAKE_UPSCALER),
        frame_generation = %listed(MAKE_FRAMES),
        swap_chains = %listed(MAKE_SWAP_CHAIN),
        "AMD's FidelityFX offers these versions on the card"
    );
}

/// DXGI's formats, each with the API's number for it, as AMD's DX12
/// header pairs them: a depth format as the colour format its depth reads
/// as.
const FORMATS: [(DXGI_FORMAT, u32); 47] = [
    (DXGI_FORMAT_R32G32B32A32_TYPELESS, 1),
    (DXGI_FORMAT_R32G32B32A32_FLOAT, 3),
    (DXGI_FORMAT_R32G32B32A32_UINT, 2),
    (DXGI_FORMAT_R16G16B16A16_TYPELESS, 30),
    (DXGI_FORMAT_R16G16B16A16_FLOAT, 4),
    (DXGI_FORMAT_R32G32_TYPELESS, 31),
    (DXGI_FORMAT_R32G32_FLOAT, 6),
    (DXGI_FORMAT_R32G8X24_TYPELESS, 28),
    (DXGI_FORMAT_D32_FLOAT_S8X24_UINT, 28),
    (DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, 28),
    (DXGI_FORMAT_R24G8_TYPELESS, 8),
    (DXGI_FORMAT_D24_UNORM_S8_UINT, 8),
    (DXGI_FORMAT_R24_UNORM_X8_TYPELESS, 8),
    (DXGI_FORMAT_X32_TYPELESS_G8X24_UINT, 7),
    (DXGI_FORMAT_X24_TYPELESS_G8_UINT, 7),
    (DXGI_FORMAT_R10G10B10A2_TYPELESS, 32),
    (DXGI_FORMAT_R10G10B10A2_UNORM, 17),
    (DXGI_FORMAT_R11G11B10_FLOAT, 16),
    (DXGI_FORMAT_R8G8B8A8_TYPELESS, 9),
    (DXGI_FORMAT_R8G8B8A8_UNORM, 10),
    (DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 12),
    (DXGI_FORMAT_R8G8B8A8_SNORM, 11),
    (DXGI_FORMAT_B8G8R8A8_TYPELESS, 13),
    (DXGI_FORMAT_B8G8R8A8_UNORM, 14),
    (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, 15),
    (DXGI_FORMAT_R16G16_TYPELESS, 33),
    (DXGI_FORMAT_R16G16_FLOAT, 18),
    (DXGI_FORMAT_R16G16_UINT, 19),
    (DXGI_FORMAT_R32_UINT, 8),
    (DXGI_FORMAT_R32_TYPELESS, 37),
    (DXGI_FORMAT_D32_FLOAT, 28),
    (DXGI_FORMAT_R32_FLOAT, 28),
    (DXGI_FORMAT_R8G8_UINT, 27),
    (DXGI_FORMAT_R8G8_TYPELESS, 36),
    (DXGI_FORMAT_R8G8_UNORM, 26),
    (DXGI_FORMAT_R16_TYPELESS, 34),
    (DXGI_FORMAT_R16_FLOAT, 21),
    (DXGI_FORMAT_R16_UINT, 22),
    (DXGI_FORMAT_D16_UNORM, 23),
    (DXGI_FORMAT_R16_UNORM, 23),
    (DXGI_FORMAT_R16_SNORM, 24),
    (DXGI_FORMAT_R8_TYPELESS, 35),
    (DXGI_FORMAT_R8_UNORM, 25),
    (DXGI_FORMAT_A8_UNORM, 25),
    (DXGI_FORMAT_R8_SNORM, 39),
    (DXGI_FORMAT_R8_UINT, 7),
    (DXGI_FORMAT_R9G9B9E5_SHAREDEXP, 29),
];

/// The API's number for DXGI format `format`; 0, unknown, for one AMD's
/// header leaves out.
pub fn surface_format(format: DXGI_FORMAT) -> u32 {
    FORMATS
        .iter()
        .find(|(dxgi, _)| *dxgi == format)
        .map_or(0, |&(_, ours)| ours)
}

/// The card's resource states Ravana puts a texture in, each with the
/// API's number for it.
const STATES: [(u32, u32); 9] = [
    (0, 0x1),
    (0x8, 0x2),
    (0x40, 0x4),
    (0x80, 0x8),
    (0xC0, 0xC),
    (0x800, 0x10),
    (0x400, 0x20),
    (0x4, 0x100),
    (0x10, 0x200),
];

/// The API's state for the card's state `state`; the common state for one
/// the API does not name.
pub fn api_state(state: u32) -> u32 {
    STATES
        .iter()
        .find(|&&(card, _)| card == state)
        .map_or(STATE_COMMON, |&(_, api)| api)
}

/// `texture` as the API reads a resource, in the card's state `state`, as
/// AMD's DX12 header describes one: its kind, format, size and mips, and
/// how it is used.
pub fn resource(texture: &ID3D12Resource, state: u32) -> Resource {
    let description = unsafe { texture.GetDesc() };
    let usage = match description.Format {
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D32_FLOAT => USAGE_DEPTH,
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => {
            USAGE_DEPTH | USAGE_STENCIL
        }
        _ => 0,
    };
    let unordered = description.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0;
    let kind = match description.Dimension {
        D3D12_RESOURCE_DIMENSION_BUFFER => 0,
        D3D12_RESOURCE_DIMENSION_TEXTURE1D => 1,
        D3D12_RESOURCE_DIMENSION_TEXTURE2D if description.DepthOrArraySize == 6 => 3,
        D3D12_RESOURCE_DIMENSION_TEXTURE3D => 4,
        _ => 2,
    };
    Resource {
        object: texture.as_raw(),
        description: Description {
            kind,
            format: surface_format(description.Format),
            width: u32::try_from(description.Width).unwrap_or(u32::MAX),
            height: description.Height,
            depth: u32::from(description.DepthOrArraySize),
            mips: u32::from(description.MipLevels),
            flags: 0,
            usage: usage | if unordered { USAGE_UNORDERED } else { 0 },
        },
        state: api_state(state),
    }
}

/// No resource: what the API reads an optional texture left out as.
pub const fn no_resource() -> Resource {
    Resource {
        object: std::ptr::null_mut(),
        description: Description {
            kind: 0,
            format: 0,
            width: 0,
            height: 0,
            depth: 0,
            mips: 0,
            flags: 0,
            usage: 0,
        },
        state: STATE_COMMON,
    }
}

/// Makes an upscaler with `api` on `device`: the game's creation `flags`,
/// at most `render` drawn and `output` made, with the API's version Ravana
/// is built against and its messages logged; the context, or the API's
/// answer when it refuses.
///
/// # Errors
///
/// The API's answer when it makes no upscaler.
pub fn make_upscaler(
    api: &Api,
    device: &ID3D12Device,
    flags: u32,
    render: [u32; 2],
    output: [u32; 2],
) -> Result<*mut c_void, u32> {
    let mut backend = Backend {
        header: Header::of(BACKEND_DX12),
        device: device.as_raw(),
    };
    let mut version = UpscalerVersion {
        header: Header {
            kind: UPSCALER_VERSION_PART,
            next: std::ptr::from_mut(&mut backend).cast(),
        },
        version: UPSCALER_VERSION,
    };
    let mut make = MakeUpscaler {
        header: Header {
            kind: MAKE_UPSCALER,
            next: std::ptr::from_mut(&mut version).cast(),
        },
        flags,
        render,
        output,
        message: Some(said),
    };
    let mut context: *mut c_void = std::ptr::null_mut();
    let code = unsafe {
        (api.create)(
            &raw mut context,
            std::ptr::from_mut(&mut make).cast(),
            std::ptr::null(),
        )
    };
    if code != OK || context.is_null() {
        return Err(code);
    }
    Ok(context)
}

/// Lets go of the context at `context` with `api`: the API's answer.
pub fn destroy(api: &Api, context: &mut *mut c_void) -> u32 {
    unsafe { (api.destroy)(std::ptr::from_mut(context), std::ptr::null()) }
}

/// The length of the jitter sequence the upscaler at `context` gives for
/// `render_width` drawn and `display_width` made; none when it does not
/// answer.
pub fn jitter_phases(
    api: &Api,
    context: &mut *mut c_void,
    render_width: u32,
    display_width: u32,
) -> Option<i32> {
    let mut phases = 0_i32;
    let mut query = JitterPhases {
        header: Header::of(JITTER_PHASES),
        render_width,
        display_width,
        phases: &raw mut phases,
    };
    let code = unsafe {
        (api.query)(
            std::ptr::from_mut(context),
            std::ptr::from_mut(&mut query).cast(),
        )
    };
    (code == OK && phases > 0).then_some(phases)
}

/// Records `call` with `api` on the upscaler at `context`: the API's
/// answer.
pub fn dispatch(api: &Api, context: &mut *mut c_void, call: &mut UpscaleCall) -> u32 {
    unsafe { (api.dispatch)(std::ptr::from_mut(context), call.header()) }
}
