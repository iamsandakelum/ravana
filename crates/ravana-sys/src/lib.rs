//! Windows system API wrappers.

pub mod console;
pub mod cpu;
mod error;
pub mod memory;
pub mod os;
pub mod power;
pub mod registry;
pub mod section;
mod wide;

pub use error::{SysError, SysResult};
