//! Windows system API wrappers.

pub mod accessibility;
pub mod audio;
pub mod card_memory;
pub mod clock;
pub mod console;
pub mod cpu;
pub mod display;
pub mod engines;
mod error;
pub mod fault;
pub mod file;
pub mod folders;
pub mod font;
pub mod keys;
pub mod launch;
pub mod library;
pub mod machine;
pub mod memory;
pub mod named;
pub mod net;
pub mod nvapi;
pub mod nvml;
pub mod os;
pub mod patch;
pub mod power;
pub mod probe;
pub mod process;
pub mod raw;
pub mod registry;
pub mod safe;
pub mod section;
pub mod trust;
pub mod vm;
mod wide;
pub mod window;

pub use error::{SysError, SysResult};
