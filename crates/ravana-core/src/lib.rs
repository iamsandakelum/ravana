//! Configuration, path guard, errors and logging shared by all crates.

pub mod config;
pub mod console;
mod error;
pub mod guard;
pub mod logging;
pub mod memory;
pub mod progress;
pub mod screen;

pub use config::{Config, ConfigOverrides};
pub use console::Console;
pub use error::{CoreError, CoreResult};
pub use screen::Screen;
