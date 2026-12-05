//! How the game's window is shown, how often the game makes a frame and
//! whether its frames go at a variable refresh: the `display`, `frame_rate`
//! and `vrr` keys of `[game]` in `ravana.toml`.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// How the game's window is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DisplayMode {
    /// The whole display: on a laptop with a MUX, the graphics card drives
    /// the panel itself.
    #[default]
    Fullscreen,
    /// A window without a frame covering the display.
    Borderless,
    /// An ordinary window.
    Windowed,
}

impl DisplayMode {
    /// Every mode, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Fullscreen, Self::Borderless, Self::Windowed];

    /// The name used in `ravana.toml` and in the environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Fullscreen => "fullscreen",
            Self::Borderless => "borderless",
            Self::Windowed => "windowed",
        }
    }
}

impl FromStr for DisplayMode {
    type Err = String;

    /// Parses a [`DisplayMode::key`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| {
                format!("unknown display `{text}`: use fullscreen, borderless or windowed")
            })
    }
}

impl fmt::Display for DisplayMode {
    /// Writes the mode's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// How often the game makes a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "RateText")]
pub enum FrameRate {
    /// 30 a second, as on the console.
    #[default]
    Thirty,
    /// 40 a second.
    Forty,
    /// 60 a second.
    Sixty,
    /// As many as the PC makes.
    Unlimited,
}

/// A frame rate as `ravana.toml` writes it: a number, or `"unlimited"`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RateText {
    /// Frames a second.
    Number(u32),
    /// `"unlimited"`, or a number written as text.
    Text(String),
}

impl TryFrom<RateText> for FrameRate {
    type Error = String;

    /// The rate `text` names.
    fn try_from(text: RateText) -> Result<Self, Self::Error> {
        match text {
            RateText::Number(rate) => rate.to_string().parse(),
            RateText::Text(text) => text.parse(),
        }
    }
}

impl FrameRate {
    /// Every rate, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::Thirty, Self::Forty, Self::Sixty, Self::Unlimited];

    /// The name used in `ravana.toml`.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Thirty => "30",
            Self::Forty => "40",
            Self::Sixty => "60",
            Self::Unlimited => "unlimited",
        }
    }

    /// The rate as `ravana.toml` writes it: a number, or `"unlimited"`.
    pub fn toml(self) -> String {
        match self {
            Self::Unlimited => String::from("\"unlimited\""),
            rate => rate.key().to_owned(),
        }
    }

    /// The interval in milliseconds the game's process keeps instead of the
    /// game's own, zero for no wait; `None` at 30, the game's own pace.
    pub const fn interval_ms(self) -> Option<&'static str> {
        match self {
            Self::Thirty => None,
            Self::Forty => Some("25"),
            Self::Sixty => Some("16.667"),
            Self::Unlimited => Some("0"),
        }
    }
}

impl FromStr for FrameRate {
    type Err = String;

    /// Parses a [`FrameRate::key`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|rate| rate.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown frame rate `{text}`: use 30, 40, 60 or unlimited"))
    }
}

impl fmt::Display for FrameRate {
    /// Writes the rate's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// Whether frames go to the display at a variable refresh, spec 15 3.8.4:
/// the `vrr` key of `[game]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum Vrr {
    /// Only where the display's refresh rate is not a whole multiple of
    /// the frame rate.
    #[default]
    Auto,
    /// Wherever the display has it.
    On,
    /// Never presented between refreshes: each frame waits for one. Where
    /// the driver has variable refresh on, frames waiting for the refresh
    /// still go out at a variable refresh; a fixed refresh needs it off
    /// in the driver as well.
    Off,
}

impl Vrr {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    /// The name used in `ravana.toml` and the game's environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

impl FromStr for Vrr {
    type Err = String;

    /// Parses a [`Vrr::key`], trimmed and in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|setting| setting.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown variable refresh `{text}`: use auto, on or off"))
    }
}

impl TryFrom<String> for Vrr {
    type Error = String;

    /// The setting `text` names.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for Vrr {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::{DisplayMode, FrameRate, Vrr};

    /// A table holding the two settings.
    #[derive(Debug, Deserialize)]
    struct Both {
        /// The display mode.
        display: Option<DisplayMode>,
        /// The frame rate.
        frame_rate: Option<FrameRate>,
    }

    /// Keys round trip, and the file takes numbers and text alike.
    #[test]
    fn reads_both() {
        for mode in DisplayMode::ALL {
            assert_eq!(mode.key().parse::<DisplayMode>(), Ok(mode));
        }
        for rate in FrameRate::ALL {
            assert_eq!(rate.key().parse::<FrameRate>(), Ok(rate));
            let read: Both = toml::from_str(&format!("frame_rate = {}", rate.toml())).unwrap();
            assert_eq!(read.frame_rate, Some(rate));
        }
        let read: Both = toml::from_str("display = \"borderless\"\nframe_rate = \"60\"").unwrap();
        assert_eq!(read.display, Some(DisplayMode::Borderless));
        assert_eq!(read.frame_rate, Some(FrameRate::Sixty));
        assert!(toml::from_str::<Both>("frame_rate = 45").is_err());
        assert!(toml::from_str::<Both>("display = \"tiny\"").is_err());
    }

    /// The variable refresh setting reads back from its keys, trimmed and
    /// in any case, auto by default, and refuses what is not one.
    #[test]
    fn reads_vrr() {
        for setting in Vrr::ALL {
            assert_eq!(setting.key().parse::<Vrr>(), Ok(setting));
        }
        assert_eq!(" OFF ".parse::<Vrr>(), Ok(Vrr::Off));
        assert_eq!(Vrr::default(), Vrr::Auto);
        let refused = "maybe".parse::<Vrr>().unwrap_err();
        assert!(refused.contains("auto, on or off"), "{refused}");
    }

    /// The game keeps its own pace at 30; other rates name an interval.
    #[test]
    fn paces() {
        assert_eq!(FrameRate::Thirty.interval_ms(), None);
        assert_eq!(FrameRate::Sixty.interval_ms(), Some("16.667"));
        assert_eq!(FrameRate::Unlimited.interval_ms(), Some("0"));
    }
}
