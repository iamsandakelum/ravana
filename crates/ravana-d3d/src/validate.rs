//! Microsoft's DXIL validator, where a Windows SDK installed it: a check of
//! the programs Ravana writes while it is developed. Ravana never needs it
//! to run.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Dxc::{
    CLSID_DxcUtils, CLSID_DxcValidator, DXC_CP_ACP, DxcValidatorFlags_Default, IDxcBlob, IDxcUtils,
    IDxcValidator,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, s};

/// The signature of `DxcCreateInstance`.
type CreateInstance =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Where Windows SDKs install their tools.
const SDK_BINARIES: &str = r"C:\Program Files (x86)\Windows Kits\10\bin";

/// The newest Windows SDK folder holding the validator and the compiler
/// library.
fn sdk_folder() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(SDK_BINARIES)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("x64"))
        .filter(|folder| folder.join("dxil.dll").exists() && folder.join("dxcompiler.dll").exists())
        .collect();
    found.sort();
    found.pop()
}

/// Loads the library at `path`.
fn load(path: &Path) -> Option<HMODULE> {
    let wide = HSTRING::from(path.as_os_str());
    unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()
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

/// The text a blob holds.
fn text(blob: &IDxcBlob) -> String {
    let pointer = unsafe { blob.GetBufferPointer() };
    let size = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) };
    String::from_utf8_lossy(bytes)
        .trim_end_matches('\0')
        .trim()
        .to_owned()
}

/// Validates the DXIL container `code`: `None` when no Windows SDK
/// validator is installed, else whether it passed, with the validator's
/// messages when not.
pub fn validate_dxil(code: &[u8]) -> Option<Result<(), String>> {
    let folder = sdk_folder()?;
    let compiler = load(&folder.join("dxcompiler.dll"))?;
    let library = load(&folder.join("dxil.dll"))?;
    let utils: IDxcUtils = create(compiler, &CLSID_DxcUtils)?;
    let validator: IDxcValidator = create(library, &CLSID_DxcValidator)?;
    let size = u32::try_from(code.len()).ok()?;
    let blob = unsafe { utils.CreateBlob(code.as_ptr().cast(), size, DXC_CP_ACP) }.ok()?;
    let blob: IDxcBlob = blob.cast().ok()?;
    let result = unsafe { validator.Validate(&blob, DxcValidatorFlags_Default) }.ok()?;
    let status = unsafe { result.GetStatus() }.ok()?;
    if status.is_ok() {
        return Some(Ok(()));
    }
    let errors = unsafe { result.GetErrorBuffer() }.ok()?;
    let errors: IDxcBlob = errors.cast().ok()?;
    Some(Err(text(&errors)))
}
