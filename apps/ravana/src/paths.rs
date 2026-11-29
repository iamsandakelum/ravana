//! `ravana paths`: where Ravana reads and writes.

use std::fmt::Write as _;
use std::path::Path;

use ravana_core::Config;

/// The locations as text, one per line.
pub(crate) fn render(config: &Config) -> String {
    let mut out = String::new();
    let shown = |path: Option<&Path>| {
        path.map_or_else(
            || String::from("(not configured)"),
            |path| path.display().to_string(),
        )
    };
    let _ = writeln!(
        out,
        "game (read-only)  {}",
        shown(config.game_dir.as_deref())
    );
    let _ = writeln!(out, "home              {}", config.home.display());
    let _ = writeln!(out, "  cache           {}", config.cache_dir().display());
    let _ = writeln!(out, "  data            {}", config.data_dir().display());
    let _ = writeln!(out, "  logs            {}", config.logs_dir().display());
    let _ = writeln!(out, "configuration     {}", shown(config.source.as_deref()));
    out
}
