//! What can go wrong on the card's side.

/// A failure of the card's device or of a call to it.
#[derive(Debug, thiserror::Error)]
pub enum GraphicsError {
    /// A call to Direct3D 12 or DXGI failed.
    #[error("{call} failed: {source}")]
    Call {
        /// The call.
        call: &'static str,
        /// What Windows said.
        #[source]
        source: windows::core::Error,
    },
    /// A wait for the card took too long.
    #[error("{what} took longer than {seconds} s")]
    Timeout {
        /// What was waited for.
        what: &'static str,
        /// How long it was given.
        seconds: u64,
    },
    /// The card cannot run the translated programs: its shader model, or
    /// root signatures over directly indexed heaps, fall short.
    #[error(
        "the card's highest shader model is {model}, and a root signature over directly indexed heaps {indexed}"
    )]
    Unfit {
        /// The highest shader model, `major.minor`, or `unknown`.
        model: String,
        /// Whether a root signature over directly indexed heaps was made,
        /// as words.
        indexed: &'static str,
    },
}

/// `result`, its error named for `call`.
///
/// # Errors
///
/// [`GraphicsError::Call`] with `call` and Windows' error.
pub(crate) fn check<T>(
    call: &'static str,
    result: windows::core::Result<T>,
) -> Result<T, GraphicsError> {
    result.map_err(|source| GraphicsError::Call { call, source })
}
