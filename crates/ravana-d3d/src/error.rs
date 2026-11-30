//! Errors of the graphics wrappers.

/// The result type of this crate.
pub type D3dResult<T> = Result<T, D3dError>;

/// A graphics operation that failed.
#[derive(Debug, thiserror::Error)]
pub enum D3dError {
    /// A DXGI or Direct3D 12 call failed.
    #[error("{call} failed: {source}")]
    Api {
        /// The API that was called.
        call: &'static str,
        /// What the runtime reported.
        #[source]
        source: windows::core::Error,
    },
    /// HLSL source did not compile.
    #[error("shader compilation failed: {0}")]
    Compile(String),
    /// A size or count does not fit the runtime's types.
    #[error("{0} is out of range")]
    Range(&'static str),
    /// The GPU did not finish the work within the given seconds.
    #[error("the GPU did not finish within {0} seconds")]
    Timeout(u32),
}

impl D3dError {
    /// Wraps the error the runtime reported for `call`.
    pub(crate) fn new(call: &'static str, source: windows::core::Error) -> Self {
        Self::Api { call, source }
    }
}

/// Maps a runtime result to a [`D3dError`] naming `call`.
pub(crate) fn check<T>(call: &'static str, result: windows::core::Result<T>) -> D3dResult<T> {
    result.map_err(|source| D3dError::new(call, source))
}
