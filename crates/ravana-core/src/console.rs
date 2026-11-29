//! The console a run imitates, and what the game is told about it.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// Bytes in a gibibyte.
const GIB: usize = 1 << 30;

/// Bytes in a mebibyte.
const MIB: usize = 1 << 20;

/// Which console the game believes it runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Console {
    /// Xbox Series X, the main target.
    #[default]
    SeriesX,
    /// Xbox Series S.
    SeriesS,
}

impl Console {
    /// Every console, in the order they are offered.
    pub const ALL: [Self; 2] = [Self::SeriesX, Self::SeriesS];

    /// The game's memory budget as GPU-optimal bytes and standard bytes.
    pub const fn title_memory(self) -> (usize, usize) {
        match self {
            Self::SeriesX => (10 * GIB, 7 * GIB / 2),
            Self::SeriesS => (0, 7_776 * MIB),
        }
    }

    /// The name used in `ravana.toml`, on the command line and in the
    /// environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::SeriesX => "series-x",
            Self::SeriesS => "series-s",
        }
    }

    /// The console's marketing name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SeriesX => "Xbox Series X",
            Self::SeriesS => "Xbox Series S",
        }
    }
}

impl FromStr for Console {
    type Err = String;

    /// Parses a [`Console::key`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|console| console.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown console `{text}`: use series-x or series-s"))
    }
}

impl fmt::Display for Console {
    /// Writes the console's marketing name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::Console;

    /// Keys parse back to their console, in any case.
    #[test]
    fn keys_round_trip() {
        for console in Console::ALL {
            assert_eq!(console.key().parse::<Console>(), Ok(console));
        }
        assert_eq!("Series-S".parse::<Console>(), Ok(Console::SeriesS));
        assert!("one-x".parse::<Console>().is_err());
    }

    /// The Series X budget is the documented 13.5 GiB.
    #[test]
    fn series_x_budget() {
        let (optimal, standard) = Console::SeriesX.title_memory();
        assert_eq!(optimal + standard, 27 << 29);
    }
}
