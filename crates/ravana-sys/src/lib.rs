//! Windows system API wrappers.

pub mod accessibility;
pub mod console;
pub mod cpu;
mod error;
pub mod file;
pub mod memory;
pub mod net;
pub mod os;
pub mod power;
pub mod probe;
pub mod process;
pub mod registry;
pub mod section;
pub mod trust;
pub mod vm;
mod wide;

pub use error::{SysError, SysResult};
