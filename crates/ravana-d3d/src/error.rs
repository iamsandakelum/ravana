//! Errors of the graphics wrappers.

/// The result type of this crate.
pub type D3dResult<T> = Result<T, D3dError>;

/// A DXGI or Direct3D 12 call that failed.
#[derive(Debug, thiserror::Error)]
#[error("{call} failed: {source}")]
pub struct D3dError {
    /// The API that was called.
    pub call: &'static str,
    /// What the runtime reported.
    #[source]
    pub source: windows::core::Error,
}

impl D3dError {
    /// Wraps the error the runtime reported for `call`.
    pub(crate) fn new(call: &'static str, source: windows::core::Error) -> Self {
        Self { call, source }
    }
}
