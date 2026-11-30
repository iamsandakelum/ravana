//! The output the game makes its picture at, as a console's display output
//! would set it: 2160p, 1440p or 1080p, or the display's own.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// The output the game makes its picture at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum Output {
    /// The one the display takes: 2160p on a 4K display, 1440p on one of at
    /// least 2560 by 1440, 1080p on a smaller one.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// 3840 by 2160, the Series X's own.
    #[serde(rename = "2160p")]
    P2160,
    /// 2560 by 1440.
    #[serde(rename = "1440p")]
    P1440,
    /// 1920 by 1080.
    #[serde(rename = "1080p")]
    P1080,
}

impl Output {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::Auto, Self::P2160, Self::P1440, Self::P1080];

    /// The name used in `ravana.toml` and in the environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::P2160 => "2160p",
            Self::P1440 => "1440p",
            Self::P1080 => "1080p",
        }
    }

    /// The picture's size in pixels; `None` for [`Output::Auto`].
    pub const fn size(self) -> Option<(u32, u32)> {
        match self {
            Self::Auto => None,
            Self::P2160 => Some((3840, 2160)),
            Self::P1440 => Some((2560, 1440)),
            Self::P1080 => Some((1920, 1080)),
        }
    }

    /// The output for a display of `width` by `height` pixels: the largest
    /// that fits it, 1080p when none does.
    pub const fn for_display(width: u32, height: u32) -> Self {
        if width >= 3840 && height >= 2160 {
            Self::P2160
        } else if width >= 2560 && height >= 1440 {
            Self::P1440
        } else {
            Self::P1080
        }
    }

    /// This setting made definite: [`Output::Auto`] follows `display`, the
    /// display's size, and is 2160p when that is not known.
    #[must_use]
    pub fn resolve(self, display: Option<(u32, u32)>) -> Self {
        match (self, display) {
            (Self::Auto, Some((width, height))) => Self::for_display(width, height),
            (Self::Auto, None) => Self::P2160,
            (output, _) => output,
        }
    }
}

impl FromStr for Output {
    type Err = String;

    /// Parses an [`Output::key`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|output| output.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown output `{text}`: use auto, 2160p, 1440p or 1080p"))
    }
}

impl fmt::Display for Output {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

#[cfg(test)]
mod tests {
    use super::Output;

    /// Keys parse back to their setting, in any case.
    #[test]
    fn keys_round_trip() {
        for output in Output::ALL {
            assert_eq!(output.key().parse::<Output>(), Ok(output));
        }
        assert_eq!("1440P".parse::<Output>(), Ok(Output::P1440));
        assert!("720p".parse::<Output>().is_err());
    }

    /// A display gets the largest output that fits it, and a setting other
    /// than auto stays as it is.
    #[test]
    fn follows_the_display() {
        assert_eq!(Output::Auto.resolve(Some((3840, 2160))), Output::P2160);
        assert_eq!(Output::Auto.resolve(Some((2560, 1600))), Output::P1440);
        assert_eq!(Output::Auto.resolve(Some((3440, 1440))), Output::P1440);
        assert_eq!(Output::Auto.resolve(Some((1920, 1200))), Output::P1080);
        assert_eq!(Output::Auto.resolve(Some((1366, 768))), Output::P1080);
        assert_eq!(Output::Auto.resolve(None), Output::P2160);
        assert_eq!(Output::P1080.resolve(Some((3840, 2160))), Output::P1080);
        assert_eq!(Output::P1440.size(), Some((2560, 1440)));
        assert_eq!(Output::Auto.size(), None);
    }
}
