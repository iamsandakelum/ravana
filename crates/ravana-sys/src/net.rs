//! HTTPS downloads through Windows' own HTTP stack, for the optional
//! third-party files Ravana fetches on request. Redirects are followed;
//! byte ranges can be asked for so that single files can be taken out of a
//! large archive without downloading all of it.

use std::ffi::c_void;

use windows::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_RANGE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::{SysError, SysResult};

/// What a request brought back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The HTTP status code.
    pub status: u32,
    /// The body.
    pub body: Vec<u8>,
    /// The whole resource's length: from `Content-Range` for a part, else
    /// the body's length.
    pub total: u64,
}

/// A WinHTTP handle closed when dropped.
#[derive(Debug)]
struct Handle(*mut c_void);

impl Drop for Handle {
    /// Closes the handle.
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// Fetches `url` over HTTPS, the bytes `range` (first and last, inclusive)
/// only when given.
///
/// # Errors
///
/// Returns an error when the address is not HTTPS or the request fails.
pub fn get(url: &str, range: Option<(u64, u64)>) -> SysResult<Response> {
    get_with(url, range, &mut |_| {})
}

/// As [`get`], telling `on_bytes` how many bytes of the body each read
/// brings as they arrive, so that a download can be shown moving.
///
/// # Errors
///
/// Returns an error when the address is not HTTPS or the request fails.
pub fn get_with(
    url: &str,
    range: Option<(u64, u64)>,
    on_bytes: &mut dyn FnMut(u64),
) -> SysResult<Response> {
    let (host, port, path) = split(url)?;
    let session = Handle(unsafe {
        WinHttpOpen(
            w!("Ravana"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err(last("WinHttpOpen"));
    }
    let connection =
        Handle(unsafe { WinHttpConnect(session.0, &HSTRING::from(host.as_str()), port, 0) });
    if connection.0.is_null() {
        return Err(last("WinHttpConnect"));
    }
    let flags = WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_SECURE.0);
    let request = Handle(unsafe {
        WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path.as_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    });
    if request.0.is_null() {
        return Err(last("WinHttpOpenRequest"));
    }
    let headers: Option<Vec<u16>> = range.map(|(first, last)| {
        format!("Range: bytes={first}-{last}\r\n")
            .encode_utf16()
            .collect()
    });
    unsafe { WinHttpSendRequest(request.0, headers.as_deref(), None, 0, 0, 0) }
        .map_err(|source| SysError::new("WinHttpSendRequest", source))?;
    unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }
        .map_err(|source| SysError::new("WinHttpReceiveResponse", source))?;
    let status = number(&request, WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
    let body = read_body(&request, on_bytes)?;
    let total = text(&request, WINHTTP_QUERY_CONTENT_RANGE)
        .and_then(|value| {
            value
                .rsplit('/')
                .next()
                .and_then(|total| total.trim().parse().ok())
        })
        .or_else(|| number(&request, WINHTTP_QUERY_CONTENT_LENGTH).map(u64::from))
        .unwrap_or(u64::try_from(body.len()).unwrap_or(u64::MAX));
    Ok(Response {
        status,
        body,
        total,
    })
}

/// The host, port and path of an HTTPS address.
///
/// # Errors
///
/// Returns an error for anything but an HTTPS address.
fn split(url: &str) -> SysResult<(String, u16, String)> {
    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: u32::try_from(size_of::<URL_COMPONENTS>()).unwrap_or(0),
        dwHostNameLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        dwExtraInfoLength: u32::MAX,
        dwSchemeLength: u32::MAX,
        ..URL_COMPONENTS::default()
    };
    unsafe { WinHttpCrackUrl(&wide, 0, &raw mut parts) }
        .map_err(|source| SysError::new("WinHttpCrackUrl", source))?;
    let piece = |start: windows::core::PWSTR, length: u32| -> String {
        if start.is_null() {
            return String::new();
        }
        let units =
            unsafe { std::slice::from_raw_parts(start.0, usize::try_from(length).unwrap_or(0)) };
        String::from_utf16_lossy(units)
    };
    let scheme = piece(parts.lpszScheme, parts.dwSchemeLength);
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(SysError::new(
            "WinHttpCrackUrl",
            windows::core::Error::from_hresult(windows::core::HRESULT(
                0x8007_0057_u32.cast_signed(),
            )),
        ));
    }
    let host = piece(parts.lpszHostName, parts.dwHostNameLength);
    let path = piece(parts.lpszUrlPath, parts.dwUrlPathLength)
        + &piece(parts.lpszExtraInfo, parts.dwExtraInfoLength);
    Ok((host, parts.nPort, path))
}

/// Reads the whole response body, telling `on_bytes` how many bytes each
/// read brings.
///
/// # Errors
///
/// Returns an error when reading fails.
fn read_body(request: &Handle, on_bytes: &mut dyn FnMut(u64)) -> SysResult<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let mut available = 0_u32;
        unsafe { WinHttpQueryDataAvailable(request.0, &raw mut available) }
            .map_err(|source| SysError::new("WinHttpQueryDataAvailable", source))?;
        if available == 0 {
            return Ok(body);
        }
        let start = body.len();
        body.resize(start + usize::try_from(available).unwrap_or(0), 0);
        let mut read = 0_u32;
        let target = body[start..].as_mut_ptr().cast::<c_void>();
        unsafe { WinHttpReadData(request.0, target, available, &raw mut read) }
            .map_err(|source| SysError::new("WinHttpReadData", source))?;
        body.truncate(start + usize::try_from(read).unwrap_or(0));
        if read == 0 {
            return Ok(body);
        }
        on_bytes(u64::from(read));
    }
}

/// A numeric response header.
fn number(request: &Handle, level: u32) -> Option<u32> {
    let mut value = 0_u32;
    let mut length = u32::try_from(size_of::<u32>()).unwrap_or(4);
    let mut index = 0_u32;
    let pointer = std::ptr::from_mut(&mut value).cast::<c_void>();
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            level | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(pointer),
            &raw mut length,
            &raw mut index,
        )
    }
    .ok()
    .map(|()| value)
}

/// A text response header.
fn text(request: &Handle, level: u32) -> Option<String> {
    let mut buffer = [0_u16; 256];
    let mut length = u32::try_from(size_of_val(&buffer)).unwrap_or(0);
    let mut index = 0_u32;
    let pointer = buffer.as_mut_ptr().cast::<c_void>();
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            level,
            PCWSTR::null(),
            Some(pointer),
            &raw mut length,
            &raw mut index,
        )
    }
    .ok()?;
    let units = usize::try_from(length).unwrap_or(0) / 2;
    Some(String::from_utf16_lossy(&buffer[..units.min(buffer.len())]))
}

/// The error of the last failed WinHTTP call.
fn last(call: &'static str) -> SysError {
    SysError::new(call, windows::core::Error::from_thread())
}

#[cfg(test)]
mod tests {
    use super::split;

    /// Addresses split into host, port and path; only HTTPS is accepted.
    #[test]
    fn splits_addresses() {
        let (host, port, path) = split("https://example.org/a/b.zip?x=1").unwrap();
        assert_eq!(
            (host.as_str(), port, path.as_str()),
            ("example.org", 443, "/a/b.zip?x=1")
        );
        assert!(split("http://example.org/").is_err());
    }
}
