//! Microsoft's DXIL validator: a check of the programs Ravana writes while
//! it is developed, and the signature it puts on those that pass. Ravana
//! never needs it to run, as it gives its programs the same digest itself.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Dxc::{
    CLSID_DxcValidator, DxcValidatorFlags_InPlaceEdit, IDxcBlob, IDxcValidator,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, s};

/// The signature of `DxcCreateInstance`.
type CreateInstance =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// The switch naming the validator library to load first.
const LIBRARY_SWITCH: &str = "RAVANA_DXIL";

/// The validator library's file name.
const LIBRARY: &str = "dxil.dll";

/// Where Windows SDKs install their tools.
const SDK_BINARIES: &str = r"C:\Program Files (x86)\Windows Kits\10\bin";

/// Keeps one call in the validator at a time.
static VALIDATING: Mutex<()> = Mutex::new(());

/// The switch naming the PC shader compiler, `dxc.exe`, for tests and
/// tools.
const COMPILER_SWITCH: &str = "RAVANA_PC_DXC";

/// The PC shader compiler's file name.
const COMPILER: &str = "dxc.exe";

/// The newest Windows SDK's validator library.
fn sdk_library() -> Option<PathBuf> {
    sdk_tool(LIBRARY)
}

/// The newest Windows SDK's tool `name`.
fn sdk_tool(name: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(SDK_BINARIES)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("x64").join(name))
        .filter(|path| path.exists())
        .collect();
    found.sort();
    found.pop()
}

/// The PC shader compiler tests and tools compile HLSL with: the one
/// `RAVANA_PC_DXC` names, else the newest Windows SDK's, beside its
/// validator; none when neither is there.
pub fn pc_compiler() -> Option<PathBuf> {
    std::env::var_os(COMPILER_SWITCH)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .or_else(|| sdk_tool(COMPILER))
}

/// Loads the library at `path`.
fn load(path: &Path) -> Option<HMODULE> {
    let wide = HSTRING::from(path.as_os_str());
    unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()
}

/// The validator library, loaded once: the first that loads of the one
/// `RAVANA_DXIL` names, the newest Windows SDK's and whichever the search
/// path finds.
fn library() -> Option<HMODULE> {
    static LOADED: OnceLock<Option<usize>> = OnceLock::new();
    let address = LOADED.get_or_init(|| {
        let named = std::env::var_os(LIBRARY_SWITCH)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        [named, sdk_library(), Some(PathBuf::from(LIBRARY))]
            .into_iter()
            .flatten()
            .find_map(|path| load(&path))
            .map(|module| module.0.expose_provenance())
    });
    address.map(|address| HMODULE(std::ptr::with_exposed_provenance_mut(address)))
}

/// An instance of class `class` from `library`'s `DxcCreateInstance`.
fn create<T: Interface>(library: HMODULE, class: &GUID) -> Option<T> {
    let entry = unsafe { GetProcAddress(library, s!("DxcCreateInstance")) }?;
    let entry: CreateInstance = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateInstance>(entry)
    };
    let mut instance: *mut c_void = std::ptr::null_mut();
    let result = unsafe { entry(class, &T::IID, &raw mut instance) };
    if result.is_err() || instance.is_null() {
        return None;
    }
    Some(unsafe { T::from_raw(instance) })
}

/// The blob the validator reads a program from.
#[expect(
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "the COM object the implement macro writes"
)]
mod blob {
    use std::cell::UnsafeCell;
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D::Dxc::{IDxcBlob, IDxcBlob_Impl};

    /// A program's bytes, as the validator reads them and writes its
    /// signature into them.
    #[windows_core::implement(IDxcBlob)]
    pub(super) struct Program(pub(super) UnsafeCell<Vec<u8>>);

    impl IDxcBlob_Impl for Program_Impl {
        fn GetBufferPointer(&self) -> *mut c_void {
            unsafe { (*self.0.get()).as_mut_ptr().cast() }
        }

        fn GetBufferSize(&self) -> usize {
            unsafe { (*self.0.get()).len() }
        }
    }
}

/// The bytes a blob holds.
fn bytes(blob: &IDxcBlob) -> Vec<u8> {
    let pointer = unsafe { blob.GetBufferPointer() };
    let size = unsafe { blob.GetBufferSize() };
    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec()
}

/// Validates the DXIL container `code` and signs it: `None` when no
/// validator loads, else the signed container, or the validator's
/// messages when it refuses the program.
pub fn sign_dxil(code: &[u8]) -> Option<Result<Vec<u8>, String>> {
    let library = library()?;
    let _turn = VALIDATING.lock().unwrap_or_else(PoisonError::into_inner);
    let validator: IDxcValidator = create(library, &CLSID_DxcValidator)?;
    let blob: IDxcBlob = blob::Program(UnsafeCell::new(code.to_vec())).into();
    let result = unsafe { validator.Validate(&blob, DxcValidatorFlags_InPlaceEdit) }.ok()?;
    let status = unsafe { result.GetStatus() }.ok()?;
    if status.is_ok() {
        return Some(Ok(bytes(&blob)));
    }
    let messages = unsafe { result.GetErrorBuffer() }
        .ok()
        .and_then(|errors| errors.cast::<IDxcBlob>().ok())
        .map_or_default(|errors| {
            String::from_utf8_lossy(&bytes(&errors))
                .trim_end_matches('\0')
                .trim()
                .to_owned()
        });
    Some(Err(if messages.is_empty() {
        format!("rejected ({:#010X})", status.0)
    } else {
        messages
    }))
}

/// Validates the DXIL container `code`: `None` when no validator loads,
/// else whether it passed, with the validator's messages when not.
pub fn validate_dxil(code: &[u8]) -> Option<Result<(), String>> {
    sign_dxil(code).map(|verdict| verdict.map(drop))
}
