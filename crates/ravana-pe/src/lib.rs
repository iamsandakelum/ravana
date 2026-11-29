//! Read-only parsing of PE32+ images.

mod error;
mod image;

pub use error::{PeError, PeResult};
pub use image::{
    Export, ExportTarget, Headers, Image, ImportModule, ImportSymbol, Section, Symbol, Tls,
};
