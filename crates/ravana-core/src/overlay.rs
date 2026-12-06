//! The in-game panels' settings: how large they are drawn, `size` in the
//! `[overlay]` table of `ravana.toml`. Medium sets the panels' text at the
//! size of text at the display's own scale; small and large draw it a
//! little smaller or larger.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::Deserialize;

use crate::config::FileConfig;

/// How large the in-game panels are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PanelSize {
    /// A little smaller than text at the display's scale.
    Small,
    /// The size of text at the display's scale.
    #[default]
    Medium,
    /// A little larger.
    Large,
}

impl PanelSize {
    /// Every size, smallest first.
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// The name used in `ravana.toml` and in the environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    /// How much larger than medium it is drawn, as a fraction: twentieths.
    pub const fn twentieths(self) -> u32 {
        match self {
            Self::Small => 17,
            Self::Medium => 20,
            Self::Large => 24,
        }
    }
}

impl FromStr for PanelSize {
    type Err = String;

    /// Parses a [`PanelSize::key`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|size| size.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown panel size `{text}`: use small, medium or large"))
    }
}

impl fmt::Display for PanelSize {
    /// Writes the size's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// The `[overlay]` table of `ravana.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileOverlay {
    /// How large the panels are drawn.
    pub size: Option<PanelSize>,
}

/// The panels' size the settings file at `path` sets; none when it sets
/// none, or cannot be read as Ravana's settings.
pub fn size_in(path: &Path) -> Option<PanelSize> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str::<FileConfig>(&text).ok()?.overlay.size
}

#[cfg(test)]
mod tests {
    use super::{PanelSize, size_in};

    /// Each size reads back from its name, any case; others are refused
    /// with the names to use.
    #[test]
    fn parses_sizes() {
        for size in PanelSize::ALL {
            assert_eq!(size.key().parse::<PanelSize>(), Ok(size));
        }
        assert_eq!(" Large ".parse::<PanelSize>(), Ok(PanelSize::Large));
        let refused = "huge".parse::<PanelSize>().unwrap_err();
        assert!(refused.contains("small, medium or large"), "{refused}");
        assert_eq!(PanelSize::default(), PanelSize::Medium);
        assert!(PanelSize::Small.twentieths() < 20 && PanelSize::Large.twentieths() > 20);
    }

    /// The size is read from the `[overlay]` table; a file without one, a
    /// file Ravana cannot read as its settings and a missing file give
    /// none.
    #[test]
    fn reads_the_size_from_the_file() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("ravana.toml");
        std::fs::write(&file, "[overlay]\nsize = \"large\"\n").unwrap();
        assert_eq!(size_in(&file), Some(PanelSize::Large));
        std::fs::write(&file, "[play]\nwarm = false\n").unwrap();
        assert_eq!(size_in(&file), None);
        std::fs::write(&file, "[overlay]\nsize = \"huge\"\n").unwrap();
        assert_eq!(size_in(&file), None);
        assert_eq!(size_in(&home.path().join("missing.toml")), None);
    }
}
