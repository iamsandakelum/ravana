//! The `[graphics]` settings of `ravana.toml`: how much of the card's
//! memory Ravana plans for, how much texture detail lives on the card, and
//! how much of the estimate of indirect light dark areas get while ray
//! tracing is off. The game's process takes them as environment variables,
//! which a variable already set in Ravana's own environment overrides.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// The fewest gigabytes [`VramLimit::Gigabytes`] takes.
pub const VRAM_LIMIT_LEAST: u32 = 6;

/// The most gigabytes [`VramLimit::Gigabytes`] takes.
pub const VRAM_LIMIT_MOST: u32 = 24;

/// The most of the indirect-light estimate [`Graphics::dark_areas`] takes.
pub const DARK_AREAS_MOST: f32 = 4.0;

/// The card memory from which [`TextureDetail::Auto`] keeps every texture
/// whole, in bytes.
pub const ALL_DETAIL_FROM: u64 = 12 << 30;

/// How much of the card's memory Ravana plans for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "LimitText")]
pub enum VramLimit {
    /// What Windows reports for the card.
    #[default]
    Auto,
    /// This many gigabytes, from [`VRAM_LIMIT_LEAST`] to [`VRAM_LIMIT_MOST`],
    /// or less when Windows grants less.
    Gigabytes(u32),
}

/// A VRAM limit as `ravana.toml` writes it: `"auto"` or a number.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum LimitText {
    /// A number of gigabytes.
    Number(u32),
    /// `"auto"`, or a number written as text.
    Text(String),
}

impl TryFrom<LimitText> for VramLimit {
    type Error = String;

    /// The limit `text` names.
    fn try_from(text: LimitText) -> Result<Self, Self::Error> {
        match text {
            LimitText::Number(gigabytes) => Self::of_gigabytes(gigabytes),
            LimitText::Text(text) => text.parse(),
        }
    }
}

impl VramLimit {
    /// The limit of `gigabytes`, if it lies in the range taken.
    fn of_gigabytes(gigabytes: u32) -> Result<Self, String> {
        if (VRAM_LIMIT_LEAST..=VRAM_LIMIT_MOST).contains(&gigabytes) {
            Ok(Self::Gigabytes(gigabytes))
        } else {
            Err(format!(
                "a VRAM limit of {gigabytes} GB: use auto or {VRAM_LIMIT_LEAST} to {VRAM_LIMIT_MOST}"
            ))
        }
    }

    /// The limit in mebibytes; `None` for [`VramLimit::Auto`].
    pub const fn mebibytes(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::Gigabytes(gigabytes) => Some(gigabytes * 1024),
        }
    }
}

impl FromStr for VramLimit {
    type Err = String;

    /// Parses `auto` or a number of gigabytes, with or without `GB`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        let number = text
            .strip_suffix("GB")
            .or_else(|| text.strip_suffix("gb"))
            .unwrap_or(text)
            .trim();
        number
            .parse()
            .map_err(|_| {
                format!(
                    "unknown VRAM limit `{text}`: use auto or {VRAM_LIMIT_LEAST} to {VRAM_LIMIT_MOST}"
                )
            })
            .and_then(Self::of_gigabytes)
    }
}

impl fmt::Display for VramLimit {
    /// Writes the setting as `ravana.toml` takes it.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => formatter.write_str("auto"),
            Self::Gigabytes(gigabytes) => write!(formatter, "{gigabytes} GB"),
        }
    }
}

/// How textures come onto the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum TextureDetail {
    /// Every texture whole on a card of [`ALL_DETAIL_FROM`] or more, else
    /// on demand.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// Every texture whole, as soon as it is first shown: the sharpest
    /// picture, for cards with the memory for it.
    #[serde(rename = "all")]
    All,
    /// Textures as there is room for them: less card memory, and a texture
    /// can show blurred or plain grey until its detail arrives.
    #[serde(rename = "on-demand")]
    OnDemand,
}

impl TextureDetail {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Auto, Self::All, Self::OnDemand];

    /// The name used in `ravana.toml` and in the environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::All => "all",
            Self::OnDemand => "on-demand",
        }
    }

    /// Whether textures wait for room on the card with this setting, on a
    /// card with `card_bytes` of memory of its own.
    pub const fn on_demand(self, card_bytes: u64) -> bool {
        match self {
            Self::Auto => card_bytes < ALL_DETAIL_FROM,
            Self::All => false,
            Self::OnDemand => true,
        }
    }
}

impl FromStr for TextureDetail {
    type Err = String;

    /// Parses a [`TextureDetail::key`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|detail| detail.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| format!("unknown texture detail `{text}`: use auto, all or on-demand"))
    }
}

impl fmt::Display for TextureDetail {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// The `[graphics]` table of `ravana.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Graphics {
    /// How much of the card's memory Ravana plans for.
    #[serde(default)]
    pub vram_limit: VramLimit,
    /// How textures come onto the card.
    #[serde(default)]
    pub texture_detail: TextureDetail,
    /// How much of the estimate of indirect light dark areas get, from 0
    /// (the game's own light alone) to [`DARK_AREAS_MOST`]; `None` keeps
    /// Ravana's default.
    #[serde(default, deserialize_with = "dark_share")]
    pub dark_areas: Option<f32>,
}

/// Settings compare as equal only to themselves: the share of
/// [`Graphics::dark_areas`] is never NaN, which reading refuses.
impl Eq for Graphics {}

/// Reads [`Graphics::dark_areas`], refusing a share out of range.
fn dark_share<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Option<f32>, D::Error> {
    let share = Option::<f32>::deserialize(reader)?;
    match share {
        Some(value) if !(0.0..=DARK_AREAS_MOST).contains(&value) => Err(serde::de::Error::custom(
            format!("dark_areas {value}: use 0 to {DARK_AREAS_MOST}"),
        )),
        other => Ok(other),
    }
}

impl Graphics {
    /// The environment variables the game's process takes for these
    /// settings, with their values.
    pub fn environment(&self) -> Vec<(&'static str, String)> {
        let mut variables = Vec::new();
        if let Some(mebibytes) = self.vram_limit.mebibytes() {
            variables.push(("RAVANA_VRAM_BUDGET_MB", mebibytes.to_string()));
        }
        variables.push((
            "RAVANA_TEXTURE_DETAIL",
            self.texture_detail.key().to_owned(),
        ));
        if let Some(share) = self.dark_areas {
            let value = if share <= 0.0 {
                String::from("off")
            } else {
                share.to_string()
            };
            variables.push(("RAVANA_AMBIENT", value));
        }
        variables
    }
}

#[cfg(test)]
mod tests {
    use super::{Graphics, TextureDetail, VramLimit};

    /// Limits parse from `auto` and numbers of gigabytes in range only.
    #[test]
    fn parses_vram_limits() {
        assert_eq!("auto".parse::<VramLimit>(), Ok(VramLimit::Auto));
        assert_eq!("8".parse::<VramLimit>(), Ok(VramLimit::Gigabytes(8)));
        assert_eq!("12 GB".parse::<VramLimit>(), Ok(VramLimit::Gigabytes(12)));
        assert!("5".parse::<VramLimit>().is_err());
        assert!("25".parse::<VramLimit>().is_err());
        assert!("lots".parse::<VramLimit>().is_err());
        assert_eq!(VramLimit::Gigabytes(6).mebibytes(), Some(6144));
        assert_eq!(VramLimit::Auto.mebibytes(), None);
    }

    /// Texture detail keys round trip, and auto keeps every texture whole
    /// on a card of 12 GB or more only.
    #[test]
    fn texture_detail_follows_the_card() {
        for detail in TextureDetail::ALL {
            assert_eq!(detail.key().parse::<TextureDetail>(), Ok(detail));
        }
        assert!(TextureDetail::Auto.on_demand(8 << 30));
        assert!(!TextureDetail::Auto.on_demand(12 << 30));
        assert!(!TextureDetail::All.on_demand(4 << 30));
        assert!(TextureDetail::OnDemand.on_demand(24 << 30));
    }

    /// The table reads from TOML, numbers and text alike, and refuses
    /// what is out of range.
    #[test]
    fn reads_the_table() {
        let read = |text: &str| toml::from_str::<Graphics>(text);
        let graphics =
            read("vram_limit = 7\ntexture_detail = \"on-demand\"\ndark_areas = 1.5\n").unwrap();
        assert_eq!(graphics.vram_limit, VramLimit::Gigabytes(7));
        assert_eq!(graphics.texture_detail, TextureDetail::OnDemand);
        assert_eq!(graphics.dark_areas, Some(1.5));
        assert_eq!(
            read("vram_limit = \"auto\"").unwrap().vram_limit,
            VramLimit::Auto
        );
        assert_eq!(read("").unwrap(), Graphics::default());
        assert!(read("vram_limit = 64").is_err());
        assert!(read("dark_areas = 9.0").is_err());
        assert!(read("sharpness = 1").is_err());
    }

    /// The game's process is told each setting given, and the light
    /// estimate turned off at zero.
    #[test]
    fn tells_the_game() {
        let graphics = Graphics {
            vram_limit: VramLimit::Gigabytes(6),
            texture_detail: TextureDetail::All,
            dark_areas: Some(0.0),
        };
        assert_eq!(
            graphics.environment(),
            vec![
                ("RAVANA_VRAM_BUDGET_MB", String::from("6144")),
                ("RAVANA_TEXTURE_DETAIL", String::from("all")),
                ("RAVANA_AMBIENT", String::from("off")),
            ]
        );
        let defaults = Graphics::default().environment();
        assert_eq!(
            defaults,
            vec![("RAVANA_TEXTURE_DETAIL", String::from("auto"))]
        );
    }
}
