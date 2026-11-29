//! Errors of the loader.

/// The result type of this crate.
pub type LoaderResult<T> = Result<T, LoaderError>;

/// Why an image could not be prepared.
#[derive(Debug, thiserror::Error)]
pub enum LoaderError {
    /// The image could not be parsed.
    #[error(transparent)]
    Pe(#[from] ravana_pe::PeError),
    /// The image's layout does not allow the change.
    #[error("cannot prepare the image: {0}")]
    Layout(&'static str),
}
