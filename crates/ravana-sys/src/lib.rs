//! Windows system API wrappers.

pub mod cpu;
mod error;
pub mod memory;
pub mod os;
pub mod power;
pub mod registry;
mod wide;

pub use error::{SysError, SysResult};
