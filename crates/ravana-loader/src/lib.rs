//! Prepares the game's executable to run as its own process with Ravana's
//! runtime bound underneath, and describes what the runtime needs to finish
//! the job.

mod boot;
mod bytes;
mod error;
mod icon;
pub mod patch;
mod prepare;

pub use boot::{BOOT_MAGIC, BootRecord};
pub use error::{LoaderError, LoaderResult};
pub use icon::ICON_GROUP;
pub use prepare::{
    IMAGE_FORMAT, RUNTIME_ENTRY, RUNTIME_LIBRARY, prepare_executable, prepare_library,
};
