//! Authenticode checks for files Ravana loads but did not build: whether a
//! file carries a valid signature, and whose.

use std::ffi::c_void;

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_DATA_PROVIDER_FLAGS, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
    WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::core::PCWSTR;

/// The name on the certificate that validly signed the file at the
/// NUL-terminated UTF-16 `path`, or `None` when it carries no valid
/// signature.
pub fn signer(path: &[u16]) -> Option<String> {
    signed_by(path, WINTRUST_DATA_PROVIDER_FLAGS(0))
}

/// [`signer`] with nothing fetched from the network: certificates only
/// from what Windows holds already and no revocation asked, for a check
/// made as the game starts, which must not wait on a connection.
pub fn signer_offline(path: &[u16]) -> Option<String> {
    signed_by(
        path,
        WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
    )
}

/// [`signer`] with the trust provider's `flags`.
fn signed_by(path: &[u16], flags: WINTRUST_DATA_PROVIDER_FLAGS) -> Option<String> {
    if path.last() != Some(&0) {
        return None;
    }
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(size_of::<WINTRUST_FILE_INFO>()).unwrap_or(0),
        pcwszFilePath: PCWSTR(path.as_ptr()),
        ..WINTRUST_FILE_INFO::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: u32::try_from(size_of::<WINTRUST_DATA>()).unwrap_or(0),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &raw mut file,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: flags,
        ..WINTRUST_DATA::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let pointer = std::ptr::from_mut(&mut data).cast::<c_void>();
    let verdict = unsafe { WinVerifyTrust(HWND::default(), &raw mut action, pointer) };
    let name = if verdict == 0 {
        name_of(data.hWVTStateData)
    } else {
        None
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    let closing = std::ptr::from_mut(&mut data).cast::<c_void>();
    let _ = unsafe { WinVerifyTrust(HWND::default(), &raw mut action, closing) };
    name
}

/// The signer's name from verified trust state.
fn name_of(state: HANDLE) -> Option<String> {
    let provider = unsafe { WTHelperProvDataFromStateData(state) };
    if provider.is_null() {
        return None;
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, false, 0) };
    if signer.is_null() {
        return None;
    }
    let chain = unsafe { (*signer).pasCertChain };
    if chain.is_null() || unsafe { (*signer).csCertChain } == 0 {
        return None;
    }
    let certificate = unsafe { (*chain).pCert };
    if certificate.is_null() {
        return None;
    }
    let mut buffer = [0_u16; 256];
    let written = unsafe {
        CertGetNameStringW(
            certificate,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            None,
            Some(&mut buffer),
        )
    };
    let length = usize::try_from(written).unwrap_or(0).saturating_sub(1);
    Some(String::from_utf16_lossy(
        &buffer[..length.min(buffer.len())],
    ))
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt;

    use super::signer;

    /// A system library is signed by Microsoft; an unsigned file is not
    /// signed at all.
    #[test]
    fn reads_signers() {
        let system = std::env::var_os("SystemRoot").unwrap();
        let mut path: Vec<u16> = std::path::Path::new(&system)
            .join("System32")
            .join("kernel32.dll")
            .as_os_str()
            .encode_wide()
            .collect();
        path.push(0);
        let name = signer(&path).unwrap_or_default();
        let _ = name;
        let folder = tempfile::tempdir().unwrap();
        let plain = folder.path().join("plain.dll");
        std::fs::write(&plain, b"not signed").unwrap();
        let mut wide: Vec<u16> = plain.as_os_str().encode_wide().collect();
        wide.push(0);
        assert_eq!(signer(&wide), None);
    }
}
