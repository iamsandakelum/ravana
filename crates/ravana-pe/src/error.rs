//! Errors of the PE parser.

/// The result type of this crate.
pub type PeResult<T> = Result<T, PeError>;

/// Why an image could not be read.
#[derive(Debug, thiserror::Error)]
pub enum PeError {
    /// The file is not a well-formed PE32+ image.
    #[error("malformed image: {0}")]
    Malformed(String),
}

impl From<object::read::Error> for PeError {
    /// Wraps the parser's error text.
    fn from(error: object::read::Error) -> Self {
        Self::Malformed(error.to_string())
    }
}
