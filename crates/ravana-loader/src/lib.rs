//! Prepares the game's executable to run as its own process with Ravana's
//! runtime bound underneath, and describes what the runtime needs to finish
//! the job.

mod boot;
mod bytes;
mod error;
mod prepare;

pub use boot::{BOOT_MAGIC, BootRecord};
pub use error::{LoaderError, LoaderResult};
pub use prepare::{
    FORMAT_VERSION, RUNTIME_DLL, RUNTIME_ENTRY, prepare_executable, prepare_library,
};
