//! The `[graphics]` settings of `ravana.toml`: how much of the card's
//! memory Ravana plans for, how much texture detail lives on the card, how
//! much of the estimate of indirect light dark areas get while ray tracing
//! is off, and spec 15's three: how the game's ray tracing is made, how the
//! picture is brought to the output's size, with how much NVIDIA's NIS
//! sharpens the picture DLSS makes, and the frames made between the game's
//! own. The game's process takes them as environment variables, which a
//! variable already set in Ravana's own environment overrides.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

/// The fewest gigabytes [`VramLimit::Gigabytes`] takes.
pub(crate) const VRAM_LIMIT_LEAST: u32 = 6;

/// The most gigabytes [`VramLimit::Gigabytes`] takes.
pub(crate) const VRAM_LIMIT_MOST: u32 = 24;

/// The most of the indirect-light estimate [`Graphics::dark_areas`] takes.
pub(crate) const DARK_AREAS_MOST: f32 = 4.0;

/// The share of the indirect-light estimate dark areas get when
/// [`Graphics::dark_areas`] is not set.
pub const DARK_AREAS_UNSET: f32 = 0.8;

/// The strength [`Sharpening::Auto`] comes to while the upscaling that runs
/// is DLSS: NVIDIA's middle one.
pub(crate) const SHARPENING_AUTO: f32 = 0.5;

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
    /// This many gigabytes, from `VRAM_LIMIT_LEAST` to `VRAM_LIMIT_MOST`,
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

/// How much NVIDIA's NIS sharpens the picture DLSS makes.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(try_from = "SharpeningText")]
pub enum Sharpening {
    /// Ravana's choice: 0.5, `SHARPENING_AUTO`, while the upscaling that runs
    /// is DLSS, in any mode, and none with any other.
    #[default]
    Auto,
    /// This strength, from 0, none, which `off` writes, to 1, whatever the
    /// upscaling.
    Strength(f32),
}

/// A sharpening as `ravana.toml` writes it: `"auto"`, `"off"` or a
/// strength.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SharpeningText {
    /// A strength.
    Number(f64),
    /// `"auto"`, `"off"`, or a strength written as text.
    Text(String),
}

impl TryFrom<SharpeningText> for Sharpening {
    type Error = String;

    /// The sharpening `text` names.
    fn try_from(text: SharpeningText) -> Result<Self, Self::Error> {
        match text {
            SharpeningText::Number(strength) => Self::of_strength(strength),
            SharpeningText::Text(text) => text.parse(),
        }
    }
}

impl Sharpening {
    /// The sharpening of `strength`, if it lies from 0 to 1.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a strength from 0 to 1 keeps its value as a float of 32 bits"
    )]
    fn of_strength(strength: f64) -> Result<Self, String> {
        if (0.0..=1.0).contains(&strength) {
            Ok(Self::Strength(strength as f32))
        } else {
            Err(format!(
                "a sharpening of {strength}: use auto, off or 0 to 1"
            ))
        }
    }
}

impl FromStr for Sharpening {
    type Err = String;

    /// Parses `auto`, `off` or a strength from 0 to 1.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        if text.eq_ignore_ascii_case("off") {
            return Ok(Self::Strength(0.0));
        }
        text.parse::<f64>()
            .map_err(|_| format!("unknown sharpening `{text}`: use auto, off or 0 to 1"))
            .and_then(Self::of_strength)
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

/// How the game's traced light, reflections and shadows are made, spec 15
/// 3.1.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum RayTracing {
    /// Not traced, the default: the game told through its own settings to
    /// leave its traced shadows off and its structures, global illumination
    /// and reflections at their lowest quality, its structures not built,
    /// the fill light lighting what its rays would have reached.
    #[default]
    Off,
    /// The game's own tracing, wholly on the shader cores: its walks, and
    /// the node tests the console makes on its ray accelerators.
    Software,
    /// The same rays on the card's ray-tracing hardware, through DXR 1.1.
    Hardware,
}

impl RayTracing {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Off, Self::Software, Self::Hardware];

    /// The name used in `ravana.toml` and the game's environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Software => "software",
            Self::Hardware => "hardware",
        }
    }
}

impl FromStr for RayTracing {
    type Err = String;

    /// Parses a [`RayTracing::key`], trimmed and in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|setting| setting.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| {
                format!(
                    "unknown ray tracing `{text}`: use {}",
                    one_of(&Self::ALL.map(Self::key))
                )
            })
    }
}

/// `keys` as a sentence names them: commas between them and `or` before
/// the last, so a refusal names every value however many there are.
fn one_of(keys: &[&str]) -> String {
    match keys {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

impl TryFrom<String> for RayTracing {
    type Error = String;

    /// The setting `text` names.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for RayTracing {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// How much smaller than the output DLSS draws the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlssMode {
    /// At the output's size, for its anti-aliasing alone.
    Dlaa,
    /// Two thirds of the output's size each way.
    Quality,
    /// 58 hundredths of it.
    Balanced,
    /// Half of it.
    Performance,
    /// A third of it.
    UltraPerformance,
}

impl DlssMode {
    /// The mode's name, as NVIDIA gives it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dlaa => "DLAA",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "Ultra Performance",
        }
    }
}

/// How much smaller than the output AMD's FSR draws the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsrMode {
    /// At the output's size, for its anti-aliasing alone.
    Native,
    /// One part in 1.5 of the output's size each way.
    Quality,
    /// One part in 1.7 of it.
    Balanced,
    /// Half of it.
    Performance,
    /// A third of it.
    UltraPerformance,
}

impl FsrMode {
    /// The mode's name, as AMD gives it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Native => "Native AA",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "Ultra Performance",
        }
    }
}

/// How the picture is brought to the output's size, spec 15 3.1.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum Upscaling {
    /// The game's own upscaler, the one the console uses.
    #[default]
    Game,
    /// NVIDIA's DLSS in a mode.
    Dlss(DlssMode),
    /// AMD's FSR in a mode.
    Fsr(FsrMode),
}

impl Upscaling {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 11] = [
        Self::Game,
        Self::Dlss(DlssMode::Dlaa),
        Self::Dlss(DlssMode::Quality),
        Self::Dlss(DlssMode::Balanced),
        Self::Dlss(DlssMode::Performance),
        Self::Dlss(DlssMode::UltraPerformance),
        Self::Fsr(FsrMode::Native),
        Self::Fsr(FsrMode::Quality),
        Self::Fsr(FsrMode::Balanced),
        Self::Fsr(FsrMode::Performance),
        Self::Fsr(FsrMode::UltraPerformance),
    ];

    /// The name used in `ravana.toml` and the game's environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Dlss(DlssMode::Dlaa) => "dlaa",
            Self::Dlss(DlssMode::Quality) => "dlss-quality",
            Self::Dlss(DlssMode::Balanced) => "dlss-balanced",
            Self::Dlss(DlssMode::Performance) => "dlss-performance",
            Self::Dlss(DlssMode::UltraPerformance) => "dlss-ultra-performance",
            Self::Fsr(FsrMode::Native) => "fsr-native",
            Self::Fsr(FsrMode::Quality) => "fsr-quality",
            Self::Fsr(FsrMode::Balanced) => "fsr-balanced",
            Self::Fsr(FsrMode::Performance) => "fsr-performance",
            Self::Fsr(FsrMode::UltraPerformance) => "fsr-ultra-performance",
        }
    }
}

impl Upscaling {
    /// The FidelityFX quality mode the game is given for the mode, from
    /// native anti-aliasing's 0 to ultra performance's 4, spec 15 3.6.2;
    /// none for the game's own.
    pub const fn quality_mode(self) -> Option<u32> {
        match self {
            Self::Game => None,
            Self::Dlss(DlssMode::Dlaa) | Self::Fsr(FsrMode::Native) => Some(0),
            Self::Dlss(DlssMode::Quality) | Self::Fsr(FsrMode::Quality) => Some(1),
            Self::Dlss(DlssMode::Balanced) | Self::Fsr(FsrMode::Balanced) => Some(2),
            Self::Dlss(DlssMode::Performance) | Self::Fsr(FsrMode::Performance) => Some(3),
            Self::Dlss(DlssMode::UltraPerformance) | Self::Fsr(FsrMode::UltraPerformance) => {
                Some(4)
            }
        }
    }

    /// The share of the output's size each way the scene is drawn at, as
    /// the game holds it in a 32-bit float, spec 15 3.6.2; none for the
    /// game's own.
    pub const fn scale(self) -> Option<f32> {
        match self {
            Self::Game => None,
            Self::Dlss(DlssMode::Dlaa) | Self::Fsr(FsrMode::Native) => Some(1.0),
            Self::Dlss(DlssMode::Quality) | Self::Fsr(FsrMode::Quality) => Some(2.0 / 3.0),
            Self::Dlss(DlssMode::Balanced) => Some(0.58),
            Self::Fsr(FsrMode::Balanced) => Some(1.0 / 1.7),
            Self::Dlss(DlssMode::Performance) | Self::Fsr(FsrMode::Performance) => Some(0.5),
            Self::Dlss(DlssMode::UltraPerformance) | Self::Fsr(FsrMode::UltraPerformance) => {
                Some(1.0 / 3.0)
            }
        }
    }

    /// The size the game draws its scene at for an output of `output`
    /// pixels, spec 15 3.6.2: each side times the mode's scale in 32-bit
    /// floats, truncated, as the game works it out; none for the game's
    /// own. DLSS's own answer for a mode rounds instead, 1707x960 for
    /// Quality at 2560x1440, and its context takes any size within the
    /// range it answers.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a side times a scale of at most 1 truncates to a side no longer"
    )]
    pub fn render_size(self, output: (u32, u32)) -> Option<(u32, u32)> {
        let scale = self.scale()?;
        let side = |length: u32| {
            let length = f32::from(u16::try_from(length).unwrap_or(u16::MAX));
            (length * scale) as u32
        };
        Some((side(output.0), side(output.1)))
    }
}

impl FromStr for Upscaling {
    type Err = String;

    /// Parses an [`Upscaling::key`], trimmed and in any case; `auto`, which
    /// the settings file reads as Ravana's choice and a start resolves
    /// before the game is told, reads here as the game's own.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.trim().eq_ignore_ascii_case("auto") {
            return Ok(Self::Game);
        }
        Self::ALL
            .into_iter()
            .find(|setting| setting.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| {
                format!(
                    "unknown upscaling `{text}`: use {}",
                    one_of(&Self::ALL.map(Self::key))
                )
            })
    }
}

impl TryFrom<String> for Upscaling {
    type Error = String;

    /// The setting `text` names.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for Upscaling {
    /// Writes the setting's name.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

/// Whose frame generation makes frames between the game's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// NVIDIA's DLSS frame generation.
    Dlss,
    /// AMD's FSR frame generation.
    Fsr,
}

/// Frames made between the game's own, spec 15 3.1.1: none, or a kind and
/// how many frames are shown for each the game draws. DLSS shows two on
/// RTX 40 and 50 cards, three to six and a number of its own choosing
/// only on RTX 50, each capped by what the card answers; FSR shows two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "FramesText")]
pub enum FrameGeneration {
    /// None made: every frame shown is one the game drew.
    #[default]
    Off,
    /// DLSS shows two for each drawn.
    Dlss2x,
    /// DLSS shows three for each drawn.
    Dlss3x,
    /// DLSS shows four for each drawn.
    Dlss4x,
    /// DLSS shows five for each drawn.
    Dlss5x,
    /// DLSS shows six for each drawn.
    Dlss6x,
    /// DLSS chooses how many to show for each drawn, up to six, as the
    /// display's refresh calls for.
    DlssDynamic,
    /// FSR shows two for each drawn.
    Fsr2x,
}

/// A frame generation setting as `ravana.toml` writes it: a key, or, as
/// files did before the kinds, the frames shown for each drawn as a number
/// or as text.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FramesText {
    /// Frames shown for each drawn.
    Number(u32),
    /// A key, or a number written as text.
    Text(String),
}

impl TryFrom<FramesText> for FrameGeneration {
    type Error = String;

    /// The setting `text` names.
    fn try_from(text: FramesText) -> Result<Self, Self::Error> {
        match text {
            FramesText::Number(frames) => frames.to_string().parse(),
            FramesText::Text(text) => text.parse(),
        }
    }
}

impl FrameGeneration {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 8] = [
        Self::Off,
        Self::Dlss2x,
        Self::Dlss3x,
        Self::Dlss4x,
        Self::Dlss5x,
        Self::Dlss6x,
        Self::DlssDynamic,
        Self::Fsr2x,
    ];

    /// The name used in `ravana.toml` and the game's environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Dlss2x => "dlss-2x",
            Self::Dlss3x => "dlss-3x",
            Self::Dlss4x => "dlss-4x",
            Self::Dlss5x => "dlss-5x",
            Self::Dlss6x => "dlss-6x",
            Self::DlssDynamic => "dlss-dynamic",
            Self::Fsr2x => "fsr-2x",
        }
    }

    /// Whose frame generation it is; none when off.
    pub const fn kind(self) -> Option<FrameKind> {
        match self {
            Self::Off => None,
            Self::Dlss2x
            | Self::Dlss3x
            | Self::Dlss4x
            | Self::Dlss5x
            | Self::Dlss6x
            | Self::DlssDynamic => Some(FrameKind::Dlss),
            Self::Fsr2x => Some(FrameKind::Fsr),
        }
    }

    /// The frames shown for each the game draws: 1 when off, and the most
    /// DLSS may show when it chooses.
    pub const fn count(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::Dlss2x | Self::Fsr2x => 2,
            Self::Dlss3x => 3,
            Self::Dlss4x => 4,
            Self::Dlss5x => 5,
            Self::Dlss6x | Self::DlssDynamic => 6,
        }
    }

    /// Whether DLSS chooses how many frames to show for each drawn.
    pub const fn dynamic(self) -> bool {
        matches!(self, Self::DlssDynamic)
    }
}

impl FromStr for FrameGeneration {
    type Err = String;

    /// Parses a [`FrameGeneration::key`], trimmed and in any case; 2, 3 and
    /// 4, as files wrote DLSS's counts before the kinds, read as DLSS.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        let older = match text {
            "2" => Some(Self::Dlss2x),
            "3" => Some(Self::Dlss3x),
            "4" => Some(Self::Dlss4x),
            _ => None,
        };
        older
            .or_else(|| {
                Self::ALL
                    .into_iter()
                    .find(|setting| setting.key().eq_ignore_ascii_case(text))
            })
            .ok_or_else(|| {
                format!(
                    "unknown frame generation `{text}`: use {}",
                    one_of(&Self::ALL.map(Self::key))
                )
            })
    }
}

impl fmt::Display for FrameGeneration {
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
    /// (the game's own light alone) to `DARK_AREAS_MOST`; `None` keeps
    /// Ravana's default.
    #[serde(default, deserialize_with = "dark_share")]
    pub dark_areas: Option<f32>,
    /// How the game's traced light, reflections and shadows are made.
    #[serde(default)]
    pub ray_tracing: RayTracing,
    /// How the picture is brought to the output's size; none, as by
    /// default or written `auto`, leaves it to Ravana, see
    /// [`Graphics::upscaling_runs`].
    #[serde(default, deserialize_with = "upscaling_set")]
    pub upscaling: Option<Upscaling>,
    /// How much NVIDIA's NIS sharpens the picture DLSS makes, see
    /// [`Graphics::sharpening_runs`].
    #[serde(default)]
    pub sharpening: Sharpening,
    /// The frames made between the game's own.
    #[serde(default)]
    pub frame_generation: FrameGeneration,
}

/// The upscaling Ravana chooses where none is set: DLSS Balanced on an
/// NVIDIA RTX card, `rtx`, whose DLSS files are here, `dlss`; else the
/// game's own.
pub(crate) const fn auto_upscaling(rtx: bool, dlss: bool) -> Upscaling {
    if rtx && dlss {
        Upscaling::Dlss(DlssMode::Balanced)
    } else {
        Upscaling::Game
    }
}

/// Reads [`Graphics::upscaling`]: `auto` leaves it to Ravana, any other
/// value is an [`Upscaling::key`].
fn upscaling_set<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Option<Upscaling>, D::Error> {
    let text = String::deserialize(reader)?;
    if text.trim().eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    text.parse().map(Some).map_err(serde::de::Error::custom)
}

/// Settings compare as equal only to themselves: the share of
/// [`Graphics::dark_areas`] and the strength of [`Graphics::sharpening`]
/// are never NaN, which reading refuses.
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
    /// The upscaling a start runs with these settings: the one set, else
    /// Ravana's choice, DLSS Balanced on an NVIDIA RTX card, `rtx`, whose
    /// DLSS files are here, `dlss`, and the game's own otherwise.
    pub const fn upscaling_runs(&self, rtx: bool, dlss: bool) -> Upscaling {
        match self.upscaling {
            Some(upscaling) => upscaling,
            None => auto_upscaling(rtx, dlss),
        }
    }

    /// The strength NVIDIA's NIS sharpens DLSS's picture at with these
    /// settings: the strength set, 0 when off; else Ravana's choice,
    /// 0.5, `SHARPENING_AUTO`, while the upscaling a start runs, as
    /// [`Graphics::upscaling_runs`] gives it for `rtx` and `dlss`, is DLSS
    /// in any mode, and none with the game's own or FSR.
    pub const fn sharpening_runs(&self, rtx: bool, dlss: bool) -> f32 {
        match self.sharpening {
            Sharpening::Strength(strength) => strength,
            Sharpening::Auto => match self.upscaling_runs(rtx, dlss) {
                Upscaling::Dlss(_) => SHARPENING_AUTO,
                Upscaling::Game | Upscaling::Fsr(_) => 0.0,
            },
        }
    }

    /// The environment variables the game's process takes for these
    /// settings, with their values: the card's memory when it is limited,
    /// and spec 15's three, the sharpening and the dark areas' share always,
    /// so the game never falls back on a default of its own, the upscaling
    /// and the sharpening as [`Graphics::upscaling_runs`] and
    /// [`Graphics::sharpening_runs`] give them for `rtx` and `dlss`.
    pub fn environment(&self, rtx: bool, dlss: bool) -> Vec<(&'static str, String)> {
        let mut variables: Vec<(&'static str, String)> = self
            .vram_limit
            .mebibytes()
            .map(|mebibytes| ("RAVANA_VRAM_BUDGET_MB", mebibytes.to_string()))
            .into_iter()
            .collect();
        variables.extend([
            ("RAVANA_RAY_TRACING", self.ray_tracing.key().to_owned()),
            (
                "RAVANA_UPSCALING",
                self.upscaling_runs(rtx, dlss).key().to_owned(),
            ),
            (
                "RAVANA_SHARPENING",
                self.sharpening_runs(rtx, dlss).to_string(),
            ),
            (
                "RAVANA_FRAME_GENERATION",
                self.frame_generation.key().to_owned(),
            ),
            (
                "RAVANA_TEXTURE_DETAIL",
                self.texture_detail.key().to_owned(),
            ),
            ("RAVANA_AMBIENT", self.dark_areas_value()),
        ]);
        variables
    }

    /// The share of the light estimate dark areas get as the game's
    /// process takes it: `off` at zero, Ravana's default when unset.
    fn dark_areas_value(&self) -> String {
        match self.dark_areas.unwrap_or(DARK_AREAS_UNSET) {
            share if share <= 0.0 => String::from("off"),
            share => share.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DlssMode, FrameGeneration, FrameKind, FsrMode, Graphics, RayTracing, Sharpening,
        TextureDetail, Upscaling, VramLimit, auto_upscaling,
    };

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

    /// The sharpening reads `auto`, `off` and strengths from 0 to 1,
    /// numbers and text alike, and refuses any other.
    #[test]
    fn reads_the_sharpening() {
        let read = |text: &str| {
            toml::from_str::<Graphics>(text)
                .ok()
                .map(|read| read.sharpening)
        };
        assert_eq!(Graphics::default().sharpening, Sharpening::Auto);
        assert_eq!(read("sharpening = \" Auto \""), Some(Sharpening::Auto));
        assert_eq!(
            read("sharpening = \"off\""),
            Some(Sharpening::Strength(0.0))
        );
        assert_eq!(read("sharpening = 0"), Some(Sharpening::Strength(0.0)));
        assert_eq!(read("sharpening = 0.75"), Some(Sharpening::Strength(0.75)));
        assert_eq!(read("sharpening = 1"), Some(Sharpening::Strength(1.0)));
        assert_eq!(
            read("sharpening = \"0.25\""),
            Some(Sharpening::Strength(0.25))
        );
        assert!(read("sharpening = 1.5").is_none());
        assert!(read("sharpening = -0.25").is_none());
        assert!(read("sharpening = \"crisp\"").is_none());
    }

    /// Left to Ravana, the sharpening is 0.5 whenever the upscaling that
    /// runs is DLSS, every mode and DLAA, and none with the game's own or
    /// FSR; one saved wins on every upscaling, off staying off with DLSS,
    /// and the game's process is told the strength that runs.
    #[test]
    fn sharpening_left_to_ravana() {
        let with = |upscaling: Option<Upscaling>, sharpening: Sharpening| Graphics {
            upscaling,
            sharpening,
            ..Graphics::default()
        };
        for mode in [
            DlssMode::Dlaa,
            DlssMode::Quality,
            DlssMode::Balanced,
            DlssMode::Performance,
            DlssMode::UltraPerformance,
        ] {
            let left = with(Some(Upscaling::Dlss(mode)), Sharpening::Auto);
            assert!((left.sharpening_runs(true, true) - 0.5).abs() < f32::EPSILON);
            let off = with(Some(Upscaling::Dlss(mode)), Sharpening::Strength(0.0));
            assert!(off.sharpening_runs(true, true).abs() < f32::EPSILON);
        }
        let auto = Graphics::default();
        assert!((auto.sharpening_runs(true, true) - 0.5).abs() < f32::EPSILON);
        assert!(auto.sharpening_runs(true, false).abs() < f32::EPSILON);
        assert!(auto.sharpening_runs(false, true).abs() < f32::EPSILON);
        let game = with(Some(Upscaling::Game), Sharpening::Auto);
        assert!(game.sharpening_runs(true, true).abs() < f32::EPSILON);
        let fsr = with(Some(Upscaling::Fsr(FsrMode::Quality)), Sharpening::Auto);
        assert!(fsr.sharpening_runs(true, true).abs() < f32::EPSILON);
        let saved = with(Some(Upscaling::Game), Sharpening::Strength(0.75));
        assert!((saved.sharpening_runs(false, false) - 0.75).abs() < f32::EPSILON);
        let told = |graphics: &Graphics, rtx: bool, dlss: bool| {
            graphics
                .environment(rtx, dlss)
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_SHARPENING")
                .map(|(_, value)| value)
        };
        assert_eq!(told(&auto, true, true).as_deref(), Some("0.5"));
        assert_eq!(told(&auto, true, false).as_deref(), Some("0"));
        assert_eq!(told(&saved, true, true).as_deref(), Some("0.75"));
        let off = with(None, Sharpening::Strength(0.0));
        assert_eq!(told(&off, true, true).as_deref(), Some("0"));
    }

    /// Case 1 of spec 15 and the keys: `upscaling = "auto"` leaves it to
    /// Ravana, as leaving it out does by default; every setting reads back
    /// from its key, in any case and with spaces around it, and what is not
    /// one refuses the file with the values named.
    #[test]
    fn upscaling_keys_parse() {
        let read = |text: &str| toml::from_str::<Graphics>(text);
        assert_eq!(read("upscaling = \" Auto \"\n").unwrap().upscaling, None);
        assert_eq!(Graphics::default().upscaling, None);
        assert_eq!(
            read("upscaling = \" DLAA \"").unwrap().upscaling,
            Some(Upscaling::Dlss(DlssMode::Dlaa))
        );
        assert_eq!(
            read("upscaling = \"fsr-balanced\"").unwrap().upscaling,
            Some(Upscaling::Fsr(FsrMode::Balanced))
        );
        assert_eq!(
            read("upscaling = \"game\"").unwrap().upscaling,
            Some(Upscaling::Game)
        );
        for setting in Upscaling::ALL {
            assert_eq!(setting.key().parse::<Upscaling>(), Ok(setting));
        }
        let refused = read("upscaling = \"fsr\"").unwrap_err().to_string();
        for setting in Upscaling::ALL {
            assert!(refused.contains(setting.key()), "{refused}");
        }
        assert_eq!(DlssMode::UltraPerformance.name(), "Ultra Performance");
        assert_eq!(FsrMode::Native.name(), "Native AA");
    }

    /// Left to Ravana, the upscaling is DLSS Balanced on an NVIDIA RTX card
    /// whose DLSS files are here, and the game's own on one whose files are
    /// not, or on any other card; one set wins on every card, and the game's
    /// process is told what runs.
    #[test]
    fn upscaling_left_to_ravana() {
        assert_eq!(
            auto_upscaling(true, true),
            Upscaling::Dlss(DlssMode::Balanced)
        );
        assert_eq!(auto_upscaling(true, false), Upscaling::Game);
        assert_eq!(auto_upscaling(false, true), Upscaling::Game);
        assert_eq!(auto_upscaling(false, false), Upscaling::Game);
        let left = Graphics::default();
        let told = |graphics: &Graphics, rtx: bool, dlss: bool| {
            graphics
                .environment(rtx, dlss)
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_UPSCALING")
                .map(|(_, value)| value)
        };
        assert_eq!(told(&left, true, true).as_deref(), Some("dlss-balanced"));
        assert_eq!(told(&left, true, false).as_deref(), Some("game"));
        assert_eq!(told(&left, false, true).as_deref(), Some("game"));
        let game = Graphics {
            upscaling: Some(Upscaling::Game),
            ..Graphics::default()
        };
        assert_eq!(game.upscaling_runs(true, true), Upscaling::Game);
        let quality = Graphics {
            upscaling: Some(Upscaling::Dlss(DlssMode::Quality)),
            ..Graphics::default()
        };
        assert_eq!(
            told(&quality, false, false).as_deref(),
            Some("dlss-quality")
        );
    }

    /// Case 2 of spec 15: `frame_generation = 3`, as files wrote DLSS's
    /// counts before the kinds, reads as `dlss-3x`, and `"FSR-2x"` as
    /// `fsr-2x`; 5, `"fsr-3x"` and `"dlss"` refuse the file with the values
    /// named. Each setting has its kind and count.
    #[test]
    fn reads_frame_generation() {
        let read = |text: &str| toml::from_str::<Graphics>(text);
        assert_eq!(
            read("frame_generation = 3").unwrap().frame_generation,
            FrameGeneration::Dlss3x
        );
        assert_eq!(
            read("frame_generation = \"2\"").unwrap().frame_generation,
            FrameGeneration::Dlss2x
        );
        assert_eq!(
            read("frame_generation = \"FSR-2x\"")
                .unwrap()
                .frame_generation,
            FrameGeneration::Fsr2x
        );
        for refused in ["5", "\"fsr-3x\"", "\"dlss\""] {
            let error = read(&format!("frame_generation = {refused}"))
                .unwrap_err()
                .to_string();
            for setting in FrameGeneration::ALL {
                assert!(error.contains(setting.key()), "{error}");
            }
        }
        for setting in FrameGeneration::ALL {
            assert_eq!(setting.key().parse::<FrameGeneration>(), Ok(setting));
        }
        assert_eq!(
            (FrameGeneration::Off.kind(), FrameGeneration::Off.count()),
            (None, 1)
        );
        assert_eq!(
            (
                FrameGeneration::Dlss4x.kind(),
                FrameGeneration::Dlss4x.count()
            ),
            (Some(FrameKind::Dlss), 4)
        );
        assert_eq!(
            (
                FrameGeneration::Fsr2x.kind(),
                FrameGeneration::Fsr2x.count()
            ),
            (Some(FrameKind::Fsr), 2)
        );
        assert_eq!(
            read("frame_generation = \"DLSS-6x\"")
                .unwrap()
                .frame_generation,
            FrameGeneration::Dlss6x
        );
        let dynamic = read("frame_generation = \"dlss-dynamic\"")
            .unwrap()
            .frame_generation;
        assert!(dynamic.dynamic() && !FrameGeneration::Dlss5x.dynamic());
        assert_eq!(
            (
                dynamic.kind(),
                dynamic.count(),
                FrameGeneration::Dlss5x.count()
            ),
            (Some(FrameKind::Dlss), 6, 5)
        );
        assert_eq!(Graphics::default().frame_generation, FrameGeneration::Off);
    }

    /// Case 3 of spec 15: `ray_tracing = " Hardware "` reads as hardware and
    /// `"on"` refuses the file; the default is off, the game's own light
    /// without rays.
    #[test]
    fn reads_ray_tracing() {
        let read = |text: &str| toml::from_str::<Graphics>(text);
        assert_eq!(
            read("ray_tracing = \" Hardware \"").unwrap().ray_tracing,
            RayTracing::Hardware
        );
        let refused = read("ray_tracing = \"on\"").unwrap_err().to_string();
        assert!(refused.contains("off, software or hardware"), "{refused}");
        for setting in RayTracing::ALL {
            assert_eq!(setting.key().parse::<RayTracing>(), Ok(setting));
        }
        assert_eq!(Graphics::default().ray_tracing, RayTracing::Off);
    }

    /// Case 8's sizes of spec 15: the scene the game draws for each mode at
    /// 2560x1440, and FSR Balanced at 1920x1080, each side times the
    /// mode's scale in 32-bit floats, truncated; the game's own draws no
    /// size of Ravana's.
    #[test]
    fn render_sizes() {
        let at = (2560, 1440);
        let sizes: Vec<Option<(u32, u32)>> = Upscaling::ALL
            .iter()
            .map(|setting| setting.render_size(at))
            .collect();
        assert_eq!(
            sizes,
            [
                None,
                Some((2560, 1440)),
                Some((1706, 960)),
                Some((1484, 835)),
                Some((1280, 720)),
                Some((853, 480)),
                Some((2560, 1440)),
                Some((1706, 960)),
                Some((1505, 847)),
                Some((1280, 720)),
                Some((853, 480)),
            ]
        );
        assert_eq!(
            Upscaling::Fsr(FsrMode::Balanced).render_size((1920, 1080)),
            Some((1129, 635))
        );
        assert_eq!(
            Upscaling::Dlss(DlssMode::Balanced).render_size((3840, 2160)),
            Some((2227, 1252))
        );
    }

    /// Spec 15 3.6.2's quality modes: DLAA and FSR's native anti-aliasing
    /// are 0, each smaller mode one more up to ultra performance's 4, and
    /// the game's own is given none.
    #[test]
    fn quality_modes() {
        let modes: Vec<Option<u32>> = Upscaling::ALL
            .iter()
            .map(|setting| setting.quality_mode())
            .collect();
        assert_eq!(
            modes,
            [
                None,
                Some(0),
                Some(1),
                Some(2),
                Some(3),
                Some(4),
                Some(0),
                Some(1),
                Some(2),
                Some(3),
                Some(4),
            ]
        );
    }

    /// The game's process is told the card's memory when it is limited, and
    /// the ray tracing, upscaling, sharpening, frame generation and dark
    /// areas' share asked, their defaults too: a share of 0 turns the light
    /// estimate off, and none set gives 0.8.
    #[test]
    fn tells_the_game() {
        let graphics = Graphics {
            vram_limit: VramLimit::Gigabytes(6),
            texture_detail: TextureDetail::All,
            dark_areas: Some(0.0),
            ray_tracing: RayTracing::Hardware,
            upscaling: Some(Upscaling::Dlss(DlssMode::Quality)),
            sharpening: Sharpening::Strength(0.25),
            frame_generation: FrameGeneration::Dlss2x,
        };
        assert_eq!(
            graphics.environment(true, true),
            vec![
                ("RAVANA_VRAM_BUDGET_MB", String::from("6144")),
                ("RAVANA_RAY_TRACING", String::from("hardware")),
                ("RAVANA_UPSCALING", String::from("dlss-quality")),
                ("RAVANA_SHARPENING", String::from("0.25")),
                ("RAVANA_FRAME_GENERATION", String::from("dlss-2x")),
                ("RAVANA_TEXTURE_DETAIL", String::from("all")),
                ("RAVANA_AMBIENT", String::from("off")),
            ]
        );
        assert_eq!(
            Graphics::default().environment(false, false),
            vec![
                ("RAVANA_RAY_TRACING", String::from("off")),
                ("RAVANA_UPSCALING", String::from("game")),
                ("RAVANA_SHARPENING", String::from("0")),
                ("RAVANA_FRAME_GENERATION", String::from("off")),
                ("RAVANA_TEXTURE_DETAIL", String::from("auto")),
                ("RAVANA_AMBIENT", String::from("0.8")),
            ]
        );
        let brighter = Graphics {
            dark_areas: Some(1.3),
            ..Graphics::default()
        };
        assert!(
            brighter
                .environment(false, false)
                .contains(&("RAVANA_AMBIENT", String::from("1.3")))
        );
    }
}
