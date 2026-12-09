//! The output the game makes its picture at, as a console's display output
//! would set it: 2160p, 1440p or 1080p, a size of its own, or the
//! display's own; and where the menus and HUD go on an output of another
//! shape than 16:9.
//!
//! Auto is the display's own size and shape while `RAVANA_OUTPUT_SHAPE` is
//! not 0: its sides rounded down to whole multiples of 8, brought within
//! 2160 lines and 3840x2160's pixels in the display's own shape, for
//! shapes from 4:3 to 32:9 and at least 720 lines. A portrait display, a
//! wider or a smaller one, and every display with the switch at 0, get the
//! largest of 2160p, 1440p and 1080p that fits, shown with bars on other
//! shapes.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer};

use crate::switches::{Flag, Rule};

/// Whether auto follows the display's own shape: `RAVANA_OUTPUT_SHAPE`,
/// on unless 0.
static SHAPE: Flag = Flag::new("RAVANA_OUTPUT_SHAPE", Rule::OnUnlessZero);

/// The most lines an output may have.
const MOST_LINES: u32 = 2160;

/// The fewest lines an output of the display's own shape may have.
const FEWEST_LINES: u32 = 720;

/// The most pixels an output may have: 3840x2160's.
const MOST_PIXELS: u64 = 3840 * 2160;

/// The output the game makes its picture at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Output {
    /// The one the display takes: its own size and shape, or the largest
    /// of the console's sizes that fits it (see the module).
    #[default]
    Auto,
    /// 3840 by 2160, the Series X's own.
    P2160,
    /// 2560 by 1440.
    P1440,
    /// 1920 by 1080.
    P1080,
    /// A size of its own, width by height, written `WxH`: sides on whole
    /// multiples of 8, 720 to 2160 lines, no more pixels than 3840x2160 and
    /// a shape from 4:3 to 32:9, the sizes the game can be made to take.
    Size(u32, u32),
}

impl Output {
    /// Every named setting, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::Auto, Self::P2160, Self::P1440, Self::P1080];

    /// The name used in `ravana.toml` and in the environment: a named
    /// setting's, or `WxH`.
    pub fn key(self) -> String {
        match self {
            Self::Auto => String::from("auto"),
            Self::P2160 => String::from("2160p"),
            Self::P1440 => String::from("1440p"),
            Self::P1080 => String::from("1080p"),
            Self::Size(width, height) => format!("{width}x{height}"),
        }
    }

    /// The picture's size in pixels; `None` for [`Output::Auto`].
    pub const fn size(self) -> Option<(u32, u32)> {
        match self {
            Self::Auto => None,
            Self::P2160 => Some((3840, 2160)),
            Self::P1440 => Some((2560, 1440)),
            Self::P1080 => Some((1920, 1080)),
            Self::Size(width, height) => Some((width, height)),
        }
    }

    /// The output of `width` by `height` pixels: the named setting of that
    /// size where there is one, else a size of its own.
    pub fn of((width, height): (u32, u32)) -> Self {
        [Self::P2160, Self::P1440, Self::P1080]
            .into_iter()
            .find(|named| named.size() == Some((width, height)))
            .unwrap_or(Self::Size(width, height))
    }

    /// The largest of the console's sizes that fits a display of `width`
    /// by `height` pixels, 1080p when none does.
    pub const fn for_display(width: u32, height: u32) -> Self {
        if width >= 3840 && height >= 2160 {
            Self::P2160
        } else if width >= 2560 && height >= 1440 {
            Self::P1440
        } else {
            Self::P1080
        }
    }

    /// The output of the display's own shape for a display of `width` by
    /// `height` pixels (see the module); the largest of the console's sizes
    /// that fits when its shape or size has none.
    pub fn own(width: u32, height: u32) -> Self {
        let (across, down) = (u64::from(width), u64::from(height));
        if down == 0 || 3 * across < 4 * down || 9 * across > 32 * down {
            return Self::for_display(width, height);
        }
        let whole = (width / 8 * 8, height / 8 * 8);
        let size = if height <= MOST_LINES && u64::from(whole.0) * u64::from(whole.1) <= MOST_PIXELS
        {
            Some(whole)
        } else {
            within(across, down)
        };
        match size {
            Some(size) if shaped(size) => Self::of(size),
            _ => Self::for_display(width, height),
        }
    }

    /// This setting made definite: [`Output::Auto`] follows `display`, the
    /// display's size, by its own shape unless `RAVANA_OUTPUT_SHAPE` is 0,
    /// and is 2160p when that is not known.
    #[must_use]
    pub fn resolve(self, display: Option<(u32, u32)>) -> Self {
        self.resolve_shaped(display, SHAPE.on())
    }

    /// This setting made definite, [`Output::Auto`] following `display` by
    /// its own shape when `shape` holds, else by the console's sizes.
    #[must_use]
    pub(crate) fn resolve_shaped(self, display: Option<(u32, u32)>, shape: bool) -> Self {
        match (self, display) {
            (Self::Auto, Some((width, height))) if shape => Self::own(width, height),
            (Self::Auto, Some((width, height))) => Self::for_display(width, height),
            (Self::Auto, None) => Self::P2160,
            (output, _) => output,
        }
    }

    /// Whether auto follows the display's own shape: unless
    /// `RAVANA_OUTPUT_SHAPE=0`.
    pub(crate) fn by_shape() -> bool {
        SHAPE.on()
    }

    /// Whether the game can be made to take an output of `size`: sides on
    /// whole multiples of 8, 720 to 2160 lines, no more pixels than
    /// 3840x2160 and a shape from 4:3 to 32:9.
    pub fn takes(size: (u32, u32)) -> bool {
        shaped(size)
    }
}

/// Whether pictures of `one` and `other` pixels have one shape: widths over
/// heights within a hundredth of each other, as a display's own size and
/// the same size on whole multiples of 8 are, and 21:9's 3440x1440 and
/// 2560x1080.
pub fn same_shape(one: (u32, u32), other: (u32, u32)) -> bool {
    let across = u64::from(one.0) * u64::from(other.1);
    let down = u64::from(other.0) * u64::from(one.1);
    across.abs_diff(down) * 100 <= across.max(down)
}

/// The largest size of an `across` by `down` display's shape within 2160
/// lines and 3840x2160's pixels: the most lines on a multiple of 8 whose
/// width, the lines in the display's shape rounded down to a multiple of
/// 8, keeps within the pixels; none under 720 lines.
fn within(across: u64, down: u64) -> Option<(u32, u32)> {
    let mut lines = down.min(u64::from(MOST_LINES)) / 8 * 8;
    while lines >= u64::from(FEWEST_LINES) {
        let columns = lines * across / down / 8 * 8;
        if columns * lines <= MOST_PIXELS {
            return Some((u32::try_from(columns).ok()?, u32::try_from(lines).ok()?));
        }
        lines -= 8;
    }
    None
}

/// Whether `width` by `height` keeps the shapes a size of its own may
/// have: sides on whole multiples of 8, 720 to 2160 lines, no more pixels
/// than 3840x2160, from 4:3 to 32:9.
fn shaped((width, height): (u32, u32)) -> bool {
    let (across, down) = (u64::from(width), u64::from(height));
    width % 8 == 0
        && height % 8 == 0
        && (FEWEST_LINES..=MOST_LINES).contains(&height)
        && across * down <= MOST_PIXELS
        && 3 * across >= 4 * down
        && 9 * across <= 32 * down
}

/// The size in `text`, `WxH` with either case of x and spaces trimmed,
/// when it keeps the shapes a size of its own may have.
fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.trim().split_once(['x', 'X'])?;
    let size: (u32, u32) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
    shaped(size).then_some(size)
}

impl FromStr for Output {
    type Err = String;

    /// Parses an [`Output::key`]: a named setting's name in any case, or a
    /// size `WxH` of the shapes [`Output::Size`] may have.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|output| output.key().eq_ignore_ascii_case(text.trim()))
            .or_else(|| parse_size(text).map(Self::of))
            .ok_or_else(|| {
                format!(
                    "unknown output `{text}`: use auto, 2160p, 1440p, 1080p or a size such as 3440x1440 with sides on multiples of 8, 720 to 2160 lines, no more pixels than 3840x2160 and a shape from 4:3 to 32:9"
                )
            })
    }
}

impl<'de> Deserialize<'de> for Output {
    /// Reads an [`Output::key`] from text.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Output {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.key())
    }
}

/// Where the menus and HUD go on an output of another shape than 16:9;
/// on a 16:9 output both are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hud {
    /// Out to the picture's own edges, laid out by the game for its shape.
    #[default]
    Wide,
    /// At the console's 16:9 in the middle, unstretched, the view still the
    /// output's own shape: `RAVANA_HUD_SHAPE=0`.
    Console,
}

impl Hud {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 2] = [Self::Wide, Self::Console];

    /// The name used in `ravana.toml`.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Console => "16:9",
        }
    }
}

impl FromStr for Hud {
    type Err = String;

    /// Parses a [`Hud::key`] in any case, spaces trimmed.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|hud| hud.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown HUD `{text}`: use wide or 16:9"))
    }
}

impl<'de> Deserialize<'de> for Hud {
    /// Reads a [`Hud::key`] from text.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Hud {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

#[cfg(test)]
mod tests {
    use super::{Hud, Output, same_shape, shaped};

    /// Keys parse back to their setting, in any case, and sizes as `WxH`
    /// with either x and spaces about it; a size of a named setting reads
    /// as that setting, and sizes of other shapes are refused.
    #[test]
    fn keys_round_trip() {
        for output in Output::ALL {
            assert_eq!(output.key().parse::<Output>(), Ok(output));
        }
        assert_eq!("1440P".parse::<Output>(), Ok(Output::P1440));
        assert!("720p".parse::<Output>().is_err());
        assert_eq!("3440x1440".parse::<Output>(), Ok(Output::Size(3440, 1440)));
        assert_eq!(
            " 2560 X 1600 ".parse::<Output>(),
            Ok(Output::Size(2560, 1600))
        );
        assert_eq!("2560x1440".parse::<Output>(), Ok(Output::P1440));
        assert_eq!(Output::Size(3440, 1440).key(), "3440x1440");
        assert_eq!(Output::Size(3440, 1440).to_string(), "3440x1440");
        assert_eq!(Output::Size(3440, 1440).size(), Some((3440, 1440)));
        assert_eq!("2560x1080".parse::<Output>(), Ok(Output::Size(2560, 1080)));
        assert_eq!("1280x720".parse::<Output>(), Ok(Output::Size(1280, 720)));
        assert!("1366x768".parse::<Output>().is_err());
        assert!("1280x712".parse::<Output>().is_err());
        assert!("3840x2400".parse::<Output>().is_err());
        assert!("7680x2160".parse::<Output>().is_err());
        assert!("1080x1920".parse::<Output>().is_err());
        assert!("5760x1080".parse::<Output>().is_err());
        assert!("wide".parse::<Output>().is_err());
    }

    /// The game takes the sizes a setting may name and no other, and two
    /// sizes share a shape within a hundredth: a display's own size and
    /// the size auto rounds it to, 21:9's sizes among themselves, but not
    /// 16:10 and 16:9, 21:9 and 16:9, or a portrait display and 16:9.
    #[test]
    fn takes_sizes_and_reads_shapes() {
        assert!(Output::takes((3440, 1440)));
        assert!(Output::takes((1920, 1200)));
        assert!(!Output::takes((1680, 1050)));
        assert!(!Output::takes((3840, 2400)));
        assert!(same_shape((2560, 1600), (1920, 1200)));
        assert!(same_shape((5120, 1440), (3840, 1080)));
        assert!(same_shape((5120, 2160), (4416, 1864)));
        assert!(same_shape((1366, 768), (1360, 768)));
        assert!(same_shape((3440, 1440), (2560, 1080)));
        assert!(!same_shape((2560, 1600), (2560, 1440)));
        assert!(!same_shape((3440, 1440), (2560, 1440)));
        assert!(!same_shape((1080, 1920), (1920, 1080)));
    }

    /// The HUD's keys parse back to their setting in any case, and nothing
    /// else does.
    #[test]
    fn hud_keys_round_trip() {
        for hud in Hud::ALL {
            assert_eq!(hud.key().parse::<Hud>(), Ok(hud));
            assert_eq!(hud.to_string(), hud.key());
        }
        assert_eq!(" WIDE ".parse::<Hud>(), Ok(Hud::Wide));
        assert_eq!(Hud::default(), Hud::Wide);
        assert!("16:10".parse::<Hud>().is_err());
        assert!("console".parse::<Hud>().is_err());
    }

    /// With the display's own shape off, a display gets the largest of the
    /// console's sizes that fits it, and a setting other than auto stays as
    /// it is.
    #[test]
    fn follows_the_display() {
        let console = |display| Output::Auto.resolve_shaped(display, false);
        assert_eq!(console(Some((3840, 2160))), Output::P2160);
        assert_eq!(console(Some((2560, 1600))), Output::P1440);
        assert_eq!(console(Some((3440, 1440))), Output::P1440);
        assert_eq!(console(Some((1920, 1200))), Output::P1080);
        assert_eq!(console(Some((1366, 768))), Output::P1080);
        assert_eq!(console(None), Output::P2160);
        assert_eq!(
            Output::P1080.resolve_shaped(Some((3840, 2160)), true),
            Output::P1080
        );
        assert_eq!(Output::P1440.size(), Some((2560, 1440)));
        assert_eq!(Output::Auto.size(), None);
    }

    /// With the display's own shape on, auto is the display's own size on
    /// whole multiples of 8; a display past 3840x2160's pixels gets the
    /// largest size of its own shape within them; a portrait display, one
    /// wider than 32:9 and one under 720 lines get the console's sizes.
    #[test]
    fn auto_takes_the_displays_own_shape() {
        let own = |display| Output::Auto.resolve_shaped(Some(display), true);
        assert_eq!(own((2560, 1600)), Output::Size(2560, 1600));
        assert_eq!(own((3440, 1440)), Output::Size(3440, 1440));
        assert_eq!(own((5120, 1440)), Output::Size(5120, 1440));
        assert_eq!(own((1920, 1200)), Output::Size(1920, 1200));
        assert_eq!(own((1366, 768)), Output::Size(1360, 768));
        assert_eq!(own((1600, 900)), Output::Size(1600, 896));
        assert_eq!(own((2560, 1440)), Output::P1440);
        assert_eq!(own((3840, 2160)), Output::P2160);
        assert_eq!(own((5120, 2160)), Output::Size(4416, 1864));
        assert_eq!(own((7680, 2160)), Output::Size(5400, 1520));
        assert_eq!(own((3840, 2400)), Output::Size(3456, 2160));
        assert_eq!(own((1080, 1920)), Output::P1080);
        assert_eq!(own((5760, 1080)), Output::P1080);
        assert_eq!(own((800, 600)), Output::P1080);
        assert_eq!(Output::Auto.resolve_shaped(None, true), Output::P2160);
    }

    /// Every size auto takes for a display of its own shape keeps the
    /// shapes an output may have, over displays from 640x480 to 7680x4320.
    #[test]
    fn auto_sizes_keep_the_shapes_allowed() {
        for height in (480..=4320).step_by(24) {
            for width in (640..=7680).step_by(40) {
                if let Output::Size(across, down) = Output::own(width, height) {
                    assert!(shaped((across, down)), "{width}x{height}");
                }
            }
        }
    }
}
