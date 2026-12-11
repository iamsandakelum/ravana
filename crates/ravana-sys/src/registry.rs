//! Read-only access to values under `HKEY_LOCAL_MACHINE`, and to when a
//! key there was last written.

use std::ffi::c_void;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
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

/// The strings of multi-string value `name` under
/// `HKEY_LOCAL_MACHINE\<subkey>`, or `None` when the key or value is
/// missing or of another type.
pub fn read_strings(subkey: &str, name: &str) -> Option<Vec<String>> {
    let subkey = to_wide(subkey);
    let name = to_wide(name);
    let mut size = 0_u32;
    let probe = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_MULTI_SZ,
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
            RRF_RT_REG_MULTI_SZ,
            None,
            Some(data),
            Some(&raw mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let units = usize::try_from(size / 2).ok()?.min(buffer.len());
    Some(
        buffer
            .get(..units)
            .unwrap_or_default()
            .split(|&unit| unit == 0)
            .filter(|text| !text.is_empty())
            .map(String::from_utf16_lossy)
            .collect(),
    )
}

/// The bytes of binary value `name` under `HKEY_LOCAL_MACHINE\<subkey>`, or
/// `None` when the key or value is missing or of another type.
pub(crate) fn read_binary(subkey: &str, name: &str) -> Option<Vec<u8>> {
    let subkey = to_wide(subkey);
    let name = to_wide(name);
    let mut size = 0_u32;
    let probe = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&raw mut size),
        )
    };
    if probe.is_err() {
        return None;
    }
    let mut buffer = vec![0_u8; usize::try_from(size).ok()?];
    let data = buffer.as_mut_ptr().cast::<c_void>();
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(data),
            Some(&raw mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    buffer.truncate(usize::try_from(size).ok()?);
    Some(buffer)
}

/// When the key `HKEY_LOCAL_MACHINE\<subkey>` or a value of it was last
/// written, in hundreds of nanoseconds from 1601 as Windows' clock counts;
/// `None` when the key is missing or does not open.
pub fn written(subkey: &str) -> Option<u64> {
    let subkey = to_wide(subkey);
    let mut key = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &raw mut key,
        )
    };
    if opened.is_err() {
        return None;
    }
    let mut time = FILETIME::default();
    let asked = unsafe {
        RegQueryInfoKeyW(
            key,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&raw mut time),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    asked
        .is_ok()
        .then(|| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime))
}

#[cfg(test)]
mod tests {
    use super::{read_dword, read_string, read_strings, written};

    /// The key every Windows installation has, for the tests.
    const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    /// The key that lists the machine's pagefiles.
    const MEMORY_MANAGEMENT: &str =
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";

    /// The pagefile list reads as strings; a plain string is not one.
    #[test]
    fn reads_multi_strings() {
        assert!(read_strings(MEMORY_MANAGEMENT, "PagingFiles").is_some());
        assert_eq!(read_strings(CURRENT_VERSION, "CurrentBuildNumber"), None);
    }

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

    /// A key every Windows installation has was written once, after 2000
    /// and not after now; a key that is not there gives `None`.
    #[test]
    fn reads_when_a_key_was_written() {
        let from_2000 = 125_911_584_000_000_000_u64;
        let now = crate::clock::now();
        let when = written(CURRENT_VERSION).unwrap();
        assert!((from_2000..=now).contains(&when), "{when}");
        assert_eq!(written(r"SOFTWARE\RavanaDoesNotExist"), None);
    }
}
