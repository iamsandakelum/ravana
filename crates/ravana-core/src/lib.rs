//! Configuration, path guard, errors and logging shared by all crates.

pub mod choices;
pub mod config;
pub mod console;
pub mod display;
mod error;
pub mod graphics;
pub mod guard;
pub mod held;
pub mod logging;
pub mod mods;
pub mod monitor;
pub mod output;
pub mod overlay;
pub mod panel;
pub mod pgo;
pub mod pipelines;
pub mod progress;
pub mod recording;
pub mod refresh;
pub mod relay;
pub mod routes;
pub mod settings;
pub mod sheet;
pub mod stats;
pub mod struck;
pub mod switches;
pub mod vitals;

pub use config::{Config, ConfigOverrides};
pub use console::Console;
pub use error::{CoreError, CoreResult};
pub use output::Output;
