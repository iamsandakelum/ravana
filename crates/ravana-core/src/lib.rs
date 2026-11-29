//! Configuration, path guard, errors and logging shared by all crates.

pub mod config;
mod error;
pub mod guard;
pub mod logging;

pub use config::{Config, ConfigOverrides};
pub use error::{CoreError, CoreResult};
