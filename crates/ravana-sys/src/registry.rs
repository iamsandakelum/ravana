//! Read-only access to values under `HKEY_LOCAL_MACHINE`.

use std::ffi::c_void;

use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::PCWSTR;

use crate::wide::{from_wide, to_wide};

/// The DWORD value `name` under `HKEY_LOCAL_MACHINE\<subkey>`, or `None` when
/// the key or value is missing or not a DWORD.
pub fn read_dword(subkey: &str, name: &str) -> Option<u32> {
    let subkey = to_wide(subkey);
    let name = to_wide(name);
    let mut value = 0_u32;
    let mut size = u32::try_from(size_of::<u32>()).unwrap_or(4);
    let data = (&raw mut value).cast::<c_void>();
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(data),
            Some(&raw mut size),
        )
    };
    status.is_ok().then_some(value)
}

/// The string value `name` under `HKEY_LOCAL_MACHINE\<subkey>`, or `None`
/// when the key or value is missing or not a string.
pub fn read_string(subkey: &str, name: &str) -> Option<String> {
    let subkey = to_wide(subkey);
    let name = to_wide(name);
    let mut size = 0_u32;
    let probe = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&raw mut size),
        )
    };
    if probe.is_err() {
        return None;
    }
    let mut buffer = vec![0_u16; usize::try_from(size).ok()?.div_ceil(2)];
    let data = buffer.as_mut_ptr().cast::<c_void>();
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(data),
            Some(&raw mut size),
        )
    };
    status.is_ok().then(|| from_wide(&buffer))
}

#[cfg(test)]
mod tests {
    use super::{read_dword, read_string};

    /// The key every Windows installation has, for the tests.
    const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    /// A value every Windows installation has reads back.
    #[test]
    fn reads_known_values() {
        assert!(read_string(CURRENT_VERSION, "CurrentBuildNumber").is_some());
        assert!(read_dword(CURRENT_VERSION, "UBR").is_some());
    }

    /// Missing values and type mismatches give `None`.
    #[test]
    fn missing_values_are_none() {
        assert_eq!(read_dword(CURRENT_VERSION, "RavanaDoesNotExist"), None);
        assert_eq!(read_dword(CURRENT_VERSION, "CurrentBuildNumber"), None);
    }
}
