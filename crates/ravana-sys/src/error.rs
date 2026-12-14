//! Errors of the system wrappers.

/// The result type of this crate.
pub type SysResult<T> = Result<T, SysError>;

/// A Windows API call that failed.
#[derive(Debug, thiserror::Error)]
#[error("{call} failed: {source}")]
pub struct SysError {
    /// The API that was called.
    pub call: &'static str,
    /// What Windows reported.
    #[source]
    pub source: windows::core::Error,
}

impl SysError {
    /// Wraps the error Windows reported for `call`.
    pub(crate) fn new(call: &'static str, source: windows::core::Error) -> Self {
        Self { call, source }
    }

    /// `call`, not made: under the compatibility layer it is left to
    /// Linux, as Windows' "not supported" error tells.
    pub(crate) fn left_to_linux(call: &'static str) -> Self {
        let code = windows::Win32::Foundation::ERROR_CALL_NOT_IMPLEMENTED;
        Self {
            call,
            source: windows::core::Error::from_hresult(code.to_hresult()),
        }
    }
}
