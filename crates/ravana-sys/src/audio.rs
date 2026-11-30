//! The PC's sound output: the playback device Windows plays through by
//! default, which the game asks for and cannot do without.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToBSTR};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, STGM_READ,
};
use windows::core::HRESULT;

use crate::{SysError, SysResult};

/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`: no device plays for the role.
const NOT_FOUND: HRESULT = HRESULT(0x8007_0490_u32.cast_signed());

/// The name of the playback device Windows plays through by default, empty
/// when it has none to give; `None` when there is no playback device at
/// all (every output unplugged, turned off or missing). Asked on a thread
/// of its own, so the caller's COM setup stays as it is.
///
/// # Errors
///
/// Returns an error when Windows cannot be asked.
pub fn default_playback() -> SysResult<Option<String>> {
    std::thread::spawn(ask).join().unwrap_or_else(|_| {
        Err(SysError::new(
            "asking for the playback device",
            E_FAIL.into(),
        ))
    })
}

/// [`default_playback`] on the calling thread, set up for COM while it
/// asks.
fn ask() -> SysResult<Option<String>> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|source| SysError::new("CoInitializeEx", source))?;
    let answer = playback_name();
    unsafe { CoUninitialize() };
    answer
}

/// The default playback device's name, with COM set up.
fn playback_name() -> SysResult<Option<String>> {
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|source| SysError::new("CoCreateInstance", source))?;
    let device = match unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) } {
        Ok(device) => device,
        Err(error) if error.code() == NOT_FOUND => return Ok(None),
        Err(source) => return Err(SysError::new("GetDefaultAudioEndpoint", source)),
    };
    let Ok(properties) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return Ok(Some(String::new()));
    };
    let key = PKEY_Device_FriendlyName;
    let Ok(mut value) = (unsafe { properties.GetValue(&raw const key) }) else {
        return Ok(Some(String::new()));
    };
    let name = unsafe { PropVariantToBSTR(&raw const value) }.map(|text| text.to_string());
    let _ = unsafe { PropVariantClear(&raw mut value) };
    Ok(Some(name.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::default_playback;

    /// Windows answers, and a device's name is plain text.
    #[test]
    fn asks_for_the_playback_device() {
        if let Some(name) = default_playback().unwrap() {
            assert!(!name.contains('\0'));
        }
    }
}
