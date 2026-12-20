//! The `[graphics]` settings of `ravana.toml`: how much of the card's
//! memory Ravana plans for, how much texture detail lives on the card, how
//! much of the estimate of indirect light dark areas get while ray tracing
//! is off, spec 15's three: how the game's ray tracing is made, how the
//! picture is brought to the output's size, with the model DLSS rebuilds it
//! with and how much NVIDIA's NIS sharpens the picture DLSS makes, and the
//! frames made between the game's own, held to what the card makes; and
//! which of the game's screen effects are drawn. The game's process takes
//! them as environment variables, which a variable already set in Ravana's
//! own environment overrides.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

use crate::switches::{Flag, Rule};

/// The lines the scene's size is put on for DLSS and FSR, in pixels each
/// way: on them the game's targets of a half, a quarter and a sixteenth of
/// the scene come out whole and all of one size.
pub const GRID: u32 = 16;

/// `RAVANA_RENDER_GRID`, on unless 0: the scene DLSS and FSR take is drawn
/// at a size on [`GRID`]'s lines.
static RENDER_GRID: Flag = Flag::new("RAVANA_RENDER_GRID", Rule::OnUnlessZero);

/// `RAVANA_RENDER_GRID_ALL`, on unless 0: with the grid, DLSS
/// Performance's scene goes up to [`GRID`]'s next line too.
static RENDER_GRID_ALL: Flag = Flag::new("RAVANA_RENDER_GRID_ALL", Rule::OnUnlessZero);

/// Which modes draw their scene on [`GRID`]'s lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grid {
    /// None: every mode draws the game's own size.
    Off,
    /// FSR's modes below native and DLSS Quality and Balanced, each down
    /// to the last line at or below its size.
    Lines,
    /// Those, and DLSS Performance up to the next line at or above its
    /// size.
    All,
}

/// Which modes draw their scene on [`GRID`]'s lines: none with
/// `RAVANA_RENDER_GRID=0`, DLSS Performance too unless
/// `RAVANA_RENDER_GRID_ALL=0`.
pub fn render_grid() -> Grid {
    if !RENDER_GRID.on() {
        Grid::Off
    } else if RENDER_GRID_ALL.on() {
        Grid::All
    } else {
        Grid::Lines
    }
}

/// `side` down to the last line of [`GRID`] at or below it; a side shorter
/// than the grid as it is.
const fn on_grid(side: u32) -> u32 {
    if side >= GRID {
        side / GRID * GRID
    } else {
        side
    }
}

/// `side` up to the first line of [`GRID`] at or above it, no further than
/// the last line within `output`; a side shorter than the grid as it is.
const fn up_on_grid(side: u32, output: u32) -> u32 {
    if side < GRID {
        return side;
    }
    let up = side.div_ceil(GRID) * GRID;
    let most = on_grid(output);
    if up <= most { up } else { most }
}

/// The most tiles of [`GRID`] pixels a side of the scene the game's
/// lighting lists: it holds a tile's place in a byte each way.
const MOST_TILES: u32 = 256;

/// The longest side of a scene the game's lighting reaches, 4096 pixels.
pub const MOST_SIDE: u32 = MOST_TILES * GRID;

/// `RAVANA_RENDER_TILES`, on unless 0: a scene DLSS or FSR takes is held
/// to [`MOST_SIDE`] a side.
static RENDER_TILES: Flag = Flag::new("RAVANA_RENDER_TILES", Rule::OnUnlessZero);

/// Whether a scene DLSS or FSR takes is held to [`MOST_SIDE`] a side:
/// unless `RAVANA_RENDER_TILES=0`.
pub fn tiles_held() -> bool {
    RENDER_TILES.on()
}

/// `size` held to [`MOST_SIDE`] a side, its shape kept: where its longest
/// side is past it, each side scaled by the same share, truncated, and
/// down to [`GRID`]'s last line at or below it, so the longest is
/// [`MOST_SIDE`]; a size within it as it is.
fn within_tiles(size: (u32, u32)) -> (u32, u32) {
    let longest = size.0.max(size.1);
    if longest <= MOST_SIDE {
        return size;
    }
    let held = |side: u32| {
        let scaled = u64::from(side) * u64::from(MOST_SIDE) / u64::from(longest);
        on_grid(u32::try_from(scaled).unwrap_or(MOST_SIDE))
    };
    (held(size.0), held(size.1))
}

/// `RAVANA_SCENE_CAP`, on unless 0: on an output of more pixels than the
/// console's scene, the game's own upscaler draws no more than it.
static SCENE_CAP: Flag = Flag::new("RAVANA_SCENE_CAP", Rule::OnUnlessZero);

/// Whether the game's own upscaler draws no more pixels than the console's
/// scene on a larger output: unless `RAVANA_SCENE_CAP=0`.
pub fn scene_capped() -> bool {
    SCENE_CAP.on()
}

/// The scene a Series X draws behind its own 2160p output, 2560 by 1440.
pub const CONSOLE_SCENE: (u32, u32) = (2560, 1440);

/// The Series S's own output, 1920x1080. A start does not change it.
pub const SERIES_S_OUTPUT: (u32, u32) = (1920, 1080);

/// The largest scene a Series S draws, 1280x720. The game's render
/// targets have no room for more, and a larger scene stops the game
/// while it loads.
pub const SERIES_S_MOST: (u32, u32) = (1280, 720);

/// `RAVANA_S_SCENE`, on unless 0: on a Series S the scene is the DLSS or
/// AMD FSR mode's share of the output, at most [`SERIES_S_MOST`].
static S_SCENE: Flag = Flag::new("RAVANA_S_SCENE", Rule::OnUnlessZero);

/// Whether a Series S scene is the mode's share of the output: unless
/// `RAVANA_S_SCENE=0`.
pub fn s_scene_shared() -> bool {
    S_SCENE.on()
}

/// The Series X's own output, 3840 by 2160, whose scene the game draws at
/// two thirds of each side.
const CONSOLE_OUTPUT: (u32, u32) = (3840, 2160);

/// The scene the game's own upscaler draws on a Series X for an output of
/// `output` pixels, where it is smaller than the output: at 2160p the
/// console's own, and, while `capped`, on any output of more pixels than
/// the console's scene, each side times the share that keeps the console's
/// pixel count, in 32-bit floats and truncated as the game works its scene
/// out; none where it draws all of the output.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a share from 0 to 1 keeps its value as a float of 32 bits, and a side times it truncates to a side no longer"
)]
pub fn own_scene(output: (u32, u32), capped: bool) -> Option<(u32, u32)> {
    let console = f64::from(CONSOLE_SCENE.0) * f64::from(CONSOLE_SCENE.1);
    let pixels = f64::from(output.0) * f64::from(output.1);
    if pixels <= console || !(capped || output == CONSOLE_OUTPUT) {
        return None;
    }
    let share = (console / pixels).sqrt() as f32;
    let side = |length: u32| (f32::from(u16::try_from(length).unwrap_or(u16::MAX)) * share) as u32;
    Some((side(output.0), side(output.1)))
}

/// The fewest gigabytes [`VramLimit::Gigabytes`] takes.
pub(crate) const VRAM_LIMIT_LEAST: u32 = 6;

/// The most gigabytes [`VramLimit::Gigabytes`] takes.
pub(crate) const VRAM_LIMIT_MOST: u32 = 24;

/// The most of the indirect-light estimate [`Graphics::dark_areas`] takes.
pub(crate) const DARK_AREAS_MOST: f32 = 4.0;

/// The share of the indirect-light estimate dark areas get when
/// [`Graphics::dark_areas`] is not set.
pub const DARK_AREAS_UNSET: f32 = 0.8;

/// The strength [`Sharpening::Auto`] comes to whatever the upscaling: none,
/// as the console's upscaler sharpens nothing.
pub(crate) const SHARPENING_AUTO: f32 = 0.0;

/// The card memory from which [`TextureDetail::Auto`] keeps every texture
/// whole, in bytes.
pub const ALL_DETAIL_FROM: u64 = 12 << 30;

/// The most whole gigabytes of a card whose streamed textures
/// [`TextureDetail::ByCard`] asks two levels below the game's choice.
const TWO_DOWN_UPTO: u64 = 6;

/// The levels below the game's choice [`TextureDetail::ByCard`] asks
/// streamed textures for on a card with `card_bytes` of memory of its own,
/// counted in whole gigabytes as cards are sold: two on 6 GB or less, one
/// under 12 GB, none from 12 GB or where the memory is not known, 0.
pub(crate) const fn card_levels(card_bytes: u64) -> u32 {
    if card_bytes == 0 {
        return 0;
    }
    let gigabytes = card_bytes.div_ceil(1 << 30);
    if gigabytes <= TWO_DOWN_UPTO {
        2
    } else if gigabytes < ALL_DETAIL_FROM >> 30 {
        1
    } else {
        0
    }
}

/// What a texture detail comes to on a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DetailRuns {
    /// The levels below the game's choice every streamed texture is asked
    /// for from the start.
    pub below: u32,
    /// Whether more levels are taken while the card's memory stands over
    /// its target, given back down to `below` once it has room.
    pub on_demand: bool,
}

impl DetailRuns {
    /// Whether the game's band choice of streamed textures is Ravana's:
    /// levels are taken off from the start or on demand.
    pub const fn asks(self) -> bool {
        self.below > 0 || self.on_demand
    }
}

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
    /// Ravana's choice, `SHARPENING_AUTO`: none, as the console's upscaler
    /// sharpens nothing.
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

/// How many levels of each streamed texture come onto the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum TextureDetail {
    /// Every texture whole on a card of [`ALL_DETAIL_FROM`] or more, else
    /// on demand.
    #[default]
    Auto,
    /// Every texture whole, as soon as it is first shown: the sharpest
    /// picture, for cards with the memory for it.
    All,
    /// Textures as there is room for them: less card memory, and a texture
    /// can show blurred or plain grey until its detail arrives.
    OnDemand,
    /// The choice `larp mode`: texture quality reduced by the card's
    /// memory, as other builds reduce it, every streamed texture asked for
    /// levels below the game's choice at every distance: two on a card of
    /// 6 GB or less, one under 12 GB and none from 12 GB.
    ByCard,
}

impl TextureDetail {
    /// Every setting, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::Auto, Self::All, Self::OnDemand, Self::ByCard];

    /// The name used in `ravana.toml` and in the environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::All => "all",
            Self::OnDemand => "on-demand",
            Self::ByCard => "larp mode",
        }
    }

    /// What this setting comes to on a card with `card_bytes` of memory of
    /// its own, 0 when not known: the levels every streamed texture is
    /// asked below the game's choice, the card's levels by its memory and
    /// none with any other, and whether more are taken while the card is
    /// short, always on demand and with auto on a known card of under
    /// 12 GiB.
    pub const fn runs(self, card_bytes: u64) -> DetailRuns {
        match self {
            Self::Auto => DetailRuns {
                below: 0,
                on_demand: card_bytes > 0 && card_bytes < ALL_DETAIL_FROM,
            },
            Self::All => DetailRuns {
                below: 0,
                on_demand: false,
            },
            Self::OnDemand => DetailRuns {
                below: 0,
                on_demand: true,
            },
            Self::ByCard => DetailRuns {
                below: card_levels(card_bytes),
                on_demand: false,
            },
        }
    }
}

impl FromStr for TextureDetail {
    type Err = String;

    /// Parses a [`TextureDetail::key`] in any case, hyphens or underscores
    /// standing for its spaces.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let words = |text: &str| {
            text.to_ascii_lowercase()
                .replace(['-', '_'], " ")
                .split_whitespace()
                .collect::<Vec<&str>>()
                .join(" ")
        };
        let asked = words(text);
        Self::ALL
            .into_iter()
            .find(|detail| words(detail.key()) == asked)
            .ok_or_else(|| {
                format!(
                    "unknown texture detail `{text}`: use {}",
                    one_of(&Self::ALL.map(Self::key))
                )
            })
    }
}

impl TryFrom<String> for TextureDetail {
    type Error = String;

    /// The setting `text` names.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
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
    /// Not traced: the game told through its own settings to leave its
    /// traced shadows off and its structures and reflections at their
    /// lowest quality, its global illumination at its own, its structures
    /// not built, the fill light lighting what its rays would have reached.
    /// What the launcher picks when nothing chose and the card answers no
    /// ray queries.
    Off,
    /// The game's own tracing, wholly on the shader cores: its walks, and
    /// the node tests the console makes on its ray accelerators.
    Software,
    /// The same rays on the card's ray-tracing hardware, through DXR 1.1:
    /// the default, which the launcher keeps when nothing chose and the
    /// card answers ray queries.
    #[default]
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

    /// Whether the scene the mode draws is put on [`GRID`]'s lines under
    /// `grid`: with any grid, every FSR mode below native, as AMD's context
    /// is made at the size the game asks, and DLSS Quality and Balanced,
    /// which DLSS takes at any size from Performance's up to the mode's
    /// own; with [`Grid::All`], DLSS Performance too, whose size DLSS takes
    /// up to Balanced's own. Ultra Performance, which DLSS takes at its own
    /// size alone and no other mode at less than Performance's, keeps it,
    /// and DLAA and native draw the output's.
    pub const fn on_grid_lines(self, grid: Grid) -> bool {
        match grid {
            Grid::Off => false,
            Grid::Lines => self.on_lines(),
            Grid::All => self.on_lines() || self.up_to_a_line(),
        }
    }

    /// Whether the mode's scene goes down to a line with any grid.
    const fn on_lines(self) -> bool {
        matches!(
            self,
            Self::Dlss(DlssMode::Quality | DlssMode::Balanced)
                | Self::Fsr(
                    FsrMode::Quality
                        | FsrMode::Balanced
                        | FsrMode::Performance
                        | FsrMode::UltraPerformance
                )
        )
    }

    /// Whether the mode's scene goes up to a line with [`Grid::All`]: DLSS
    /// Performance, which DLSS takes at its own size alone, so a scene
    /// down to a line would be taken by no mode, while one up to a line is
    /// taken by Balanced's, from Performance's size up to Balanced's own.
    const fn up_to_a_line(self) -> bool {
        matches!(self, Self::Dlss(DlssMode::Performance))
    }

    /// The size the game draws its scene at for an output of `output`
    /// pixels, spec 15 3.6.2, as [`Upscaling::render_size_on`] makes it, on
    /// [`GRID`]'s lines as `RAVANA_RENDER_GRID` and `RAVANA_RENDER_GRID_ALL`
    /// say.
    pub fn render_size(self, output: (u32, u32)) -> Option<(u32, u32)> {
        self.render_size_on(output, render_grid())
    }

    /// The size the game draws its scene at for an output of `output`
    /// pixels: each side times the mode's scale in 32-bit floats,
    /// truncated, as the game works it out, then, for a mode
    /// [`Upscaling::on_grid_lines`] names under `grid`, down to [`GRID`]'s
    /// last line at or below it, which keeps it within the mode's own size,
    /// or for DLSS Performance up to its first line at or above it, within
    /// the output; held to [`MOST_SIDE`] a side unless
    /// `RAVANA_RENDER_TILES=0`, its shape kept; none for the game's own.
    /// DLSS's own answer for a mode rounds instead, 1707x960 for Quality at
    /// 2560x1440, and its context takes any size within the range it
    /// answers.
    pub fn render_size_on(self, output: (u32, u32), grid: Grid) -> Option<(u32, u32)> {
        let size = self.lined_size_on(output, grid)?;
        Some(if tiles_held() {
            within_tiles(size)
        } else {
            size
        })
    }

    /// The size the game's own sizing works out for an output of `output`
    /// pixels, each side times the mode's scale in 32-bit floats,
    /// truncated, on no lines and held to no tiles; none for the game's
    /// own.
    pub fn game_size_on(self, output: (u32, u32)) -> Option<(u32, u32)> {
        self.lined_size_on(output, Grid::Off)
    }

    /// [`Upscaling::render_size_on`] before its scene is held to the
    /// lighting's tiles.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a side times a scale of at most 1 truncates to a side no longer"
    )]
    fn lined_size_on(self, output: (u32, u32), grid: Grid) -> Option<(u32, u32)> {
        let scale = self.scale()?;
        let lined = self.on_grid_lines(grid);
        let up = lined && self.up_to_a_line();
        let side = |length: u32| {
            let wide = f32::from(u16::try_from(length).unwrap_or(u16::MAX));
            let drawn = (wide * scale) as u32;
            match (lined, up) {
                (true, true) => up_on_grid(drawn, length),
                (true, false) => on_grid(drawn),
                (false, _) => drawn,
            }
        };
        Some((side(output.0), side(output.1)))
    }

    /// The scene a Series S draws with this upscaling for its 1920x1080
    /// output. With `shared`, it is the mode's share as
    /// [`Upscaling::render_size_on`] gives it with `grid`, at most
    /// [`SERIES_S_MOST`]. Without `shared`, it is [`SERIES_S_MOST`] in every
    /// mode. The game's own upscaler has none.
    pub fn series_s_size_on(self, grid: Grid, shared: bool) -> Option<(u32, u32)> {
        let size = self.render_size_on(SERIES_S_OUTPUT, grid)?;
        let within = size.0 <= SERIES_S_MOST.0 && size.1 <= SERIES_S_MOST.1;
        Some(if shared && within {
            size
        } else {
            SERIES_S_MOST
        })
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

/// What a graphics card runs of DLSS, by the series its name tells: none
/// on a card that is not an NVIDIA RTX card; upscaling alone on an RTX 20
/// or 30, and on an RTX card whose series its name does not tell; frame
/// generation's two frames as well on an RTX 40; and Multi Frame
/// Generation, up to six frames, on an RTX 50.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RtxSeries {
    /// Not an NVIDIA RTX card, or no card known.
    #[default]
    None,
    /// An RTX 20 or 30, or an RTX card whose series its name does not
    /// tell.
    Older,
    /// An RTX 40, Ada workstation cards among them.
    Forty,
    /// An RTX 50, Blackwell workstation cards among them.
    Fifty,
}

impl RtxSeries {
    /// The series `name`, a card's name as Windows gives it, tells: RTX
    /// and the series in the number after it, 50xx or 40xx, laptop names
    /// alike, or Blackwell or Ada in a workstation card's name; any other
    /// RTX name, a Quadro's among them, as an older one; none without RTX.
    pub fn of_name(name: &str) -> Self {
        let name = name.to_ascii_uppercase();
        let Some(at) = name.find("RTX") else {
            return Self::None;
        };
        if name.contains("BLACKWELL") {
            return Self::Fifty;
        }
        if name.contains(" ADA") {
            return Self::Forty;
        }
        if name.contains("QUADRO") {
            return Self::Older;
        }
        let number: String = name[at + 3..]
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        match (number.len(), number.get(..2)) {
            (4, Some("50")) => Self::Fifty,
            (4, Some("40")) => Self::Forty,
            _ => Self::Older,
        }
    }

    /// Whether the card is an NVIDIA RTX card, which DLSS needs.
    pub const fn rtx(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Whether the card makes DLSS's frames: an RTX 40 or 50.
    pub const fn makes_frames(self) -> bool {
        matches!(self, Self::Forty | Self::Fifty)
    }

    /// The frame generation a start offers on the card: off, DLSS's two
    /// frames on an RTX 40, and up to six on an RTX 50.
    pub const fn frames(self) -> &'static [FrameGeneration] {
        match self {
            Self::None | Self::Older => &[FrameGeneration::Off],
            Self::Forty => &[FrameGeneration::Off, FrameGeneration::Dlss2x],
            Self::Fifty => &[
                FrameGeneration::Off,
                FrameGeneration::Dlss2x,
                FrameGeneration::Dlss3x,
                FrameGeneration::Dlss4x,
                FrameGeneration::Dlss5x,
                FrameGeneration::Dlss6x,
            ],
        }
    }

    /// `asked` as the card runs it: DLSS's frames held to two on an RTX 40
    /// and off on a card that makes none; off and FSR's as they are.
    pub const fn caps(self, asked: FrameGeneration) -> FrameGeneration {
        match (asked.kind(), self) {
            (Some(FrameKind::Dlss), Self::None | Self::Older) => FrameGeneration::Off,
            (Some(FrameKind::Dlss), Self::Forty) => FrameGeneration::Dlss2x,
            _ => asked,
        }
    }
}

/// Whether `name`, a card's name as Windows gives it, is an AMD card's: it
/// says Radeon, or AMD as a word of its own, as no other maker's does.
pub fn amd_card(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.contains("RADEON")
        || name
            .split(|letter: char| !letter.is_ascii_alphanumeric())
            .any(|word| word == "AMD")
}

/// What the upscaling left to Ravana is chosen by: the card's RTX series,
/// whether it is an AMD card, its own memory in bytes, 0 when not known,
/// and whether DLSS's and AMD FSR's files are here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CardFacts {
    /// The card's RTX series, which DLSS and its frame generation follow.
    pub series: RtxSeries,
    /// Whether the card is an AMD card, which Ravana's choice takes AMD FSR
    /// on.
    pub amd: bool,
    /// The card's own memory in bytes; zero when not known.
    pub memory: u64,
    /// Whether DLSS's files are here.
    pub dlss: bool,
    /// Whether AMD FSR's files are here.
    pub fsr: bool,
}

/// The model DLSS rebuilds the picture with, one of NVIDIA's presets:
/// DLSS's own choice for each mode, or one named by its letter. M, the
/// second-generation transformer, is the sharpest; it is cheap on RTX 40
/// and 50 cards and costs far more on RTX 20 and 30.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlssModel {
    /// DLSS picks its own for each mode.
    Default,
    /// Preset E.
    E,
    /// Preset F.
    F,
    /// Preset J.
    J,
    /// Preset K.
    K,
    /// Preset L.
    L,
    /// Preset M, the second-generation transformer.
    M,
}

impl DlssModel {
    /// Every model, in the order they are offered.
    pub const ALL: [Self; 7] = [
        Self::Default,
        Self::E,
        Self::F,
        Self::J,
        Self::K,
        Self::L,
        Self::M,
    ];

    /// The name used in `ravana.toml` and the game's environment.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::E => "e",
            Self::F => "f",
            Self::J => "j",
            Self::K => "k",
            Self::L => "l",
            Self::M => "m",
        }
    }

    /// Its name on a screen: DLSS's own, or its letter.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "DLSS's own",
            Self::E => "E",
            Self::F => "F",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
        }
    }
}

impl FromStr for DlssModel {
    type Err = String;

    /// Parses a [`DlssModel::key`], trimmed and in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|model| model.key().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| {
                format!(
                    "unknown DLSS model `{text}`: use auto, {}",
                    one_of(&Self::ALL.map(Self::key))
                )
            })
    }
}

/// The `[graphics]` table of `ravana.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct Graphics {
    /// How much of the card's memory Ravana plans for.
    #[serde(default)]
    pub vram_limit: VramLimit,
    /// How many levels of each streamed texture come onto the card.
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
    /// The model DLSS rebuilds the picture with; none, as by default or
    /// written `auto`, leaves it to Ravana, see [`Graphics::model_runs`].
    #[serde(default, deserialize_with = "dlss_preset_set")]
    pub dlss_preset: Option<DlssModel>,
    /// How much NVIDIA's NIS sharpens the picture DLSS makes, see
    /// [`Graphics::sharpening_runs`].
    #[serde(default)]
    pub sharpening: Sharpening,
    /// The frames made between the game's own.
    #[serde(default)]
    pub frame_generation: FrameGeneration,
    /// Whether the game draws its vignette: `false` leaves it out; none,
    /// as by default, keeps it, as `true` does.
    #[serde(default)]
    pub vignette: Option<bool>,
    /// Whether the game draws its depth of field, as for the vignette.
    #[serde(default)]
    pub depth_of_field: Option<bool>,
    /// Whether the game draws its heat haze, as for the vignette.
    #[serde(default)]
    pub heat_haze: Option<bool>,
    /// Whether the game darkens the picture's edges, as for the vignette.
    #[serde(default)]
    pub dark_edges: Option<bool>,
    /// How many times the game's distance trees keep their detail out to,
    /// 1 to [`TREE_DISTANCE_MOST`]; none, as by default, keeps the game's,
    /// as 1 does.
    #[serde(default, deserialize_with = "tree_multiple")]
    pub tree_distance: Option<u8>,
}

/// The most [`Graphics::tree_distance`] multiplies the game's distance by.
pub const TREE_DISTANCE_MOST: u8 = 10;

/// The upscaling Ravana chooses on `card` where none is set: DLSS on an
/// NVIDIA RTX card whose DLSS files are here and AMD FSR on an AMD card
/// whose FSR files are here, each in Performance where the card has under
/// 12 GB of its own and in Balanced from 12 GB on or where its memory is
/// not known, 0; else the game's own.
pub(crate) const fn auto_upscaling(card: CardFacts) -> Upscaling {
    let small = small_card(card.memory);
    if card.series.rtx() && card.dlss {
        Upscaling::Dlss(if small {
            DlssMode::Performance
        } else {
            DlssMode::Balanced
        })
    } else if card.amd && card.fsr {
        Upscaling::Fsr(if small {
            FsrMode::Performance
        } else {
            FsrMode::Balanced
        })
    } else {
        Upscaling::Game
    }
}

/// Whether a card with `card_bytes` of its own has under 12 GB, the line
/// from which [`TextureDetail::Auto`] keeps every texture whole, counted
/// in whole gigabytes as cards are sold; not when its memory is not
/// known, 0.
const fn small_card(card_bytes: u64) -> bool {
    card_bytes > 0 && card_bytes.div_ceil(1 << 30) < ALL_DETAIL_FROM >> 30
}

/// The model Ravana chooses for DLSS where none is set, by the card's
/// `series`: M on an RTX 40 or 50, cheap there; DLSS's own on any other
/// card, as M costs far more on an RTX 20 or 30.
pub(crate) const fn auto_model(series: RtxSeries) -> DlssModel {
    match series {
        RtxSeries::Forty | RtxSeries::Fifty => DlssModel::M,
        RtxSeries::None | RtxSeries::Older => DlssModel::Default,
    }
}

/// Reads [`Graphics::dlss_preset`]: `auto` leaves it to Ravana, any other
/// value is a [`DlssModel::key`].
fn dlss_preset_set<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Option<DlssModel>, D::Error> {
    let text = String::deserialize(reader)?;
    if text.trim().eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    text.parse().map(Some).map_err(serde::de::Error::custom)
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

/// Reads [`Graphics::tree_distance`], refusing a multiple out of range.
fn tree_multiple<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Option<u8>, D::Error> {
    let multiple = Option::<i64>::deserialize(reader)?;
    match multiple {
        Some(value) => u8::try_from(value)
            .ok()
            .filter(|value| (1..=TREE_DISTANCE_MOST).contains(value))
            .map(Some)
            .ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "tree_distance {value}: use 1 to {TREE_DISTANCE_MOST}"
                ))
            }),
        None => Ok(None),
    }
}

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
    /// The upscaling a start runs with these settings on `card`: the one
    /// set, else Ravana's choice, DLSS on an NVIDIA RTX card whose DLSS
    /// files are here and AMD FSR on an AMD card whose FSR files are here,
    /// in Performance under 12 GB and Balanced from 12 GB on or with its
    /// memory not known, and the game's own otherwise.
    pub const fn upscaling_runs(&self, card: CardFacts) -> Upscaling {
        match self.upscaling {
            Some(upscaling) => upscaling,
            None => auto_upscaling(card),
        }
    }

    /// The DLSS model a start runs with these settings on a card of
    /// `series`: the one set, else Ravana's choice, M on an RTX 40 or 50 and
    /// DLSS's own on any other card.
    pub const fn model_runs(&self, series: RtxSeries) -> DlssModel {
        match self.dlss_preset {
            Some(model) => model,
            None => auto_model(series),
        }
    }

    /// The strength NVIDIA's NIS sharpens DLSS's picture at with these
    /// settings: the strength set, 0 when off; else Ravana's choice,
    /// `SHARPENING_AUTO`, none, as the console's upscaler sharpens nothing.
    pub const fn sharpening_runs(&self) -> f32 {
        match self.sharpening {
            Sharpening::Strength(strength) => strength,
            Sharpening::Auto => SHARPENING_AUTO,
        }
    }

    /// The frame generation a start runs with these settings on a card of
    /// `series`: the one set, held to what the card makes, as
    /// [`RtxSeries::caps`] holds it.
    pub const fn frames_runs(&self, series: RtxSeries) -> FrameGeneration {
        series.caps(self.frame_generation)
    }

    /// The environment variables the game's process takes for these
    /// settings, with their values: the card's memory when it is limited,
    /// and spec 15's three, the sharpening and the dark areas' share always,
    /// so the game never falls back on a default of its own, the upscaling,
    /// DLSS's model, the sharpening and frame generation as `card` runs
    /// them; `0` for each screen effect left out; and the trees' distance
    /// where it is above 1.
    pub fn environment(&self, card: CardFacts) -> Vec<(&'static str, String)> {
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
                self.upscaling_runs(card).key().to_owned(),
            ),
            ("RAVANA_SHARPENING", self.sharpening_runs().to_string()),
            (
                "RAVANA_FRAME_GENERATION",
                self.frames_runs(card.series).key().to_owned(),
            ),
            (
                "RAVANA_DLSS_PRESET",
                self.model_runs(card.series).key().to_owned(),
            ),
            (
                "RAVANA_TEXTURE_DETAIL",
                self.texture_detail.key().to_owned(),
            ),
            ("RAVANA_AMBIENT", self.dark_areas_value()),
        ]);
        variables.extend(
            [
                ("RAVANA_VIGNETTE", self.vignette),
                ("RAVANA_DEPTH_OF_FIELD", self.depth_of_field),
                ("RAVANA_HEAT_HAZE", self.heat_haze),
                ("RAVANA_DARK_EDGES", self.dark_edges),
            ]
            .into_iter()
            .filter(|&(_, drawn)| drawn == Some(false))
            .map(|(variable, _)| (variable, String::from("0"))),
        );
        variables.extend(
            self.tree_distance
                .filter(|&multiple| multiple > 1)
                .map(|multiple| ("RAVANA_TREE_DISTANCE", multiple.to_string())),
        );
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
        CONSOLE_SCENE, CardFacts, DetailRuns, DlssMode, DlssModel, FrameGeneration, FrameKind,
        FsrMode, GRID, Graphics, Grid, MOST_TILES, RayTracing, RtxSeries, SERIES_S_MOST,
        Sharpening, TextureDetail, Upscaling, VramLimit, amd_card, auto_upscaling, card_levels,
        on_grid, own_scene, small_card, up_on_grid, within_tiles,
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

    /// Texture detail keys round trip in any case, hyphens or underscores
    /// for their spaces, and anything else is refused with the keys.
    #[test]
    fn texture_detail_keys_read_back() {
        for detail in TextureDetail::ALL {
            assert_eq!(detail.key().parse::<TextureDetail>(), Ok(detail));
            assert_eq!(detail.to_string(), detail.key());
        }
        assert_eq!(" ALL ".parse(), Ok(TextureDetail::All));
        assert_eq!("on demand".parse(), Ok(TextureDetail::OnDemand));
        assert_eq!("larp-mode".parse(), Ok(TextureDetail::ByCard));
        assert_eq!("Larp_Mode".parse(), Ok(TextureDetail::ByCard));
        let refused = "full".parse::<TextureDetail>().unwrap_err();
        assert!(
            refused.contains("auto, all, on-demand or larp mode"),
            "{refused}"
        );
    }

    /// A card's levels follow its memory as drivers report it, in whole
    /// gigabytes as cards are sold: two levels on 6 GB or less, one on 8
    /// and 10 GB and on any other under 12 GB, none from 12 GB or on a card
    /// of unknown memory.
    #[test]
    fn card_levels_follow_the_cards_memory() {
        let mib = |mib: u64| mib << 20;
        for (bytes, levels) in [
            (0, 0),
            (mib(4096), 2),
            (mib(5980), 2),
            (6 << 30, 2),
            (mib(6200), 1),
            (mib(8031), 1),
            (8 << 30, 1),
            (mib(10053), 1),
            (mib(11264), 1),
            (mib(12282), 0),
            (12 << 30, 0),
            (16 << 30, 0),
            (24 << 30, 0),
        ] {
            assert_eq!(card_levels(bytes), levels, "{} MiB", bytes >> 20);
        }
    }

    /// Each setting comes to what it did before on every card, auto taking
    /// levels on demand on a known card of under 12 GiB; by the card's
    /// memory asks the card's levels from the start and none on demand.
    #[test]
    fn texture_detail_runs_on_a_card() {
        let runs = |below: u32, on_demand: bool| DetailRuns { below, on_demand };
        let eight = (8 << 30) - (100 << 20);
        let twelve = 12_282 << 20;
        for (detail, card, expected) in [
            (TextureDetail::Auto, eight, runs(0, true)),
            (TextureDetail::Auto, twelve, runs(0, true)),
            (TextureDetail::Auto, 12 << 30, runs(0, false)),
            (TextureDetail::Auto, 0, runs(0, false)),
            (TextureDetail::All, 4 << 30, runs(0, false)),
            (TextureDetail::OnDemand, 24 << 30, runs(0, true)),
            (TextureDetail::OnDemand, 0, runs(0, true)),
            (TextureDetail::ByCard, 6 << 30, runs(2, false)),
            (TextureDetail::ByCard, eight, runs(1, false)),
            (TextureDetail::ByCard, 10 << 30, runs(1, false)),
            (TextureDetail::ByCard, twelve, runs(0, false)),
            (TextureDetail::ByCard, 0, runs(0, false)),
        ] {
            assert_eq!(
                detail.runs(card),
                expected,
                "{detail} on {} MiB",
                card >> 20
            );
        }
        assert!(!TextureDetail::All.runs(eight).asks());
        assert!(!TextureDetail::ByCard.runs(16 << 30).asks());
        assert!(TextureDetail::ByCard.runs(eight).asks());
        assert!(TextureDetail::OnDemand.runs(16 << 30).asks());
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
        assert_eq!(
            read("texture_detail = \"larp mode\"")
                .unwrap()
                .texture_detail,
            TextureDetail::ByCard
        );
        assert!(read("texture_detail = \"some\"").is_err());
        assert!(read("vram_limit = 64").is_err());
        assert!(read("dark_areas = 9.0").is_err());
        assert!(read("sharpness = 1").is_err());
        let effects = read("vignette = false\ndepth_of_field = true\nheat_haze = false\n").unwrap();
        assert_eq!(
            (
                effects.vignette,
                effects.depth_of_field,
                effects.heat_haze,
                effects.dark_edges
            ),
            (Some(false), Some(true), Some(false), None)
        );
        assert!(read("dark_edges = \"off\"").is_err());
        assert_eq!(read("tree_distance = 4").unwrap().tree_distance, Some(4));
        assert_eq!(read("").unwrap().tree_distance, None);
        assert!(read("tree_distance = 0").is_err());
        assert!(read("tree_distance = 11").is_err());
        assert!(read("tree_distance = 2.5").is_err());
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

    /// Left to Ravana, the sharpening is none whatever the upscaling, DLSS
    /// in every mode and DLAA as the game's own and FSR, on every card, as
    /// the console's upscaler sharpens nothing; one saved wins on every
    /// upscaling, and the game's process is told the strength that runs.
    #[test]
    fn sharpening_left_to_ravana() {
        let with = |upscaling: Option<Upscaling>, sharpening: Sharpening| Graphics {
            upscaling,
            sharpening,
            ..Graphics::default()
        };
        for upscaling in Upscaling::ALL.into_iter().map(Some).chain([None]) {
            let left = with(upscaling, Sharpening::Auto);
            assert!(left.sharpening_runs().abs() < f32::EPSILON);
            let off = with(upscaling, Sharpening::Strength(0.0));
            assert!(off.sharpening_runs().abs() < f32::EPSILON);
            let kept = with(upscaling, Sharpening::Strength(0.25));
            assert!((kept.sharpening_runs() - 0.25).abs() < f32::EPSILON);
        }
        let auto = Graphics::default();
        let saved = with(Some(Upscaling::Game), Sharpening::Strength(0.75));
        assert!((saved.sharpening_runs() - 0.75).abs() < f32::EPSILON);
        let told = |graphics: &Graphics, series: RtxSeries, dlss: bool| {
            graphics
                .environment(CardFacts {
                    series,
                    dlss,
                    ..CardFacts::default()
                })
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_SHARPENING")
                .map(|(_, value)| value)
        };
        for (series, dlss) in [
            (RtxSeries::Fifty, true),
            (RtxSeries::Fifty, false),
            (RtxSeries::Older, true),
            (RtxSeries::None, false),
        ] {
            assert_eq!(told(&auto, series, dlss).as_deref(), Some("0"));
        }
        assert_eq!(
            told(&saved, RtxSeries::Fifty, true).as_deref(),
            Some("0.75")
        );
        let off = with(None, Sharpening::Strength(0.0));
        assert_eq!(told(&off, RtxSeries::Fifty, true).as_deref(), Some("0"));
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

    /// Left to Ravana, the upscaling on an NVIDIA RTX card whose DLSS files
    /// are here is DLSS Performance on an 8 GB laptop card and an 11 GB one,
    /// and DLSS Balanced on a 12 GB card, one whose memory reads a little
    /// under 12 GB, a larger one or one whose memory is not known; the
    /// game's own on one whose files are not, AMD FSR's changing nothing,
    /// or on a card that is not an RTX card; one set wins on every card, and
    /// the game's process is told what runs.
    #[test]
    fn upscaling_left_to_ravana() {
        let performance = Upscaling::Dlss(DlssMode::Performance);
        let balanced = Upscaling::Dlss(DlssMode::Balanced);
        let rtx = |dlss: bool, memory: u64| CardFacts {
            series: RtxSeries::Fifty,
            memory,
            dlss,
            ..CardFacts::default()
        };
        assert_eq!(auto_upscaling(rtx(true, 8 << 30)), performance);
        assert_eq!(auto_upscaling(rtx(true, 11 << 30)), performance);
        assert_eq!(auto_upscaling(rtx(true, 12 << 30)), balanced);
        assert_eq!(auto_upscaling(rtx(true, (12 << 30) - (6 << 20))), balanced);
        assert_eq!(auto_upscaling(rtx(true, 16 << 30)), balanced);
        assert_eq!(auto_upscaling(rtx(true, 0)), balanced);
        assert_eq!(auto_upscaling(rtx(false, 8 << 30)), Upscaling::Game);
        assert_eq!(
            auto_upscaling(CardFacts {
                fsr: true,
                ..rtx(false, 8 << 30)
            }),
            Upscaling::Game
        );
        assert!(small_card(8 << 30) && !small_card(12 << 30) && !small_card(0));
        let left = Graphics::default();
        let told = |graphics: &Graphics, series: RtxSeries, dlss: bool, card_bytes: u64| {
            graphics
                .environment(CardFacts {
                    series,
                    memory: card_bytes,
                    dlss,
                    ..CardFacts::default()
                })
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_UPSCALING")
                .map(|(_, value)| value)
        };
        assert_eq!(
            told(&left, RtxSeries::Fifty, true, 8 << 30).as_deref(),
            Some("dlss-performance")
        );
        assert_eq!(
            told(&left, RtxSeries::Older, true, 12 << 30).as_deref(),
            Some("dlss-balanced")
        );
        assert_eq!(
            told(&left, RtxSeries::Forty, true, 0).as_deref(),
            Some("dlss-balanced")
        );
        assert_eq!(
            told(&left, RtxSeries::Fifty, false, 8 << 30).as_deref(),
            Some("game")
        );
        assert_eq!(
            told(&left, RtxSeries::None, true, 8 << 30).as_deref(),
            Some("game")
        );
        let game = Graphics {
            upscaling: Some(Upscaling::Game),
            ..Graphics::default()
        };
        assert_eq!(game.upscaling_runs(rtx(true, 8 << 30)), Upscaling::Game);
        let quality = Graphics {
            upscaling: Some(Upscaling::Dlss(DlssMode::Quality)),
            ..Graphics::default()
        };
        assert_eq!(
            told(&quality, RtxSeries::Fifty, true, 8 << 30).as_deref(),
            Some("dlss-quality")
        );
        assert_eq!(
            told(&quality, RtxSeries::None, false, 0).as_deref(),
            Some("dlss-quality")
        );
    }

    /// Left to Ravana, the upscaling on an AMD card whose FSR files are here
    /// is AMD FSR by DLSS's sizes, Performance on an 8 GB card and an 11 GB
    /// one and Balanced on a 12 GB card, one whose memory reads a little
    /// under 12 GB, a larger one or one whose memory is not known; the
    /// game's own on one whose FSR files are not here, DLSS's changing
    /// nothing, and on a card of another maker whatever files are here; one
    /// set wins, and the game's process is told what runs.
    #[test]
    fn upscaling_left_to_ravana_on_an_amd_card() {
        let amd = |fsr: bool, memory: u64| CardFacts {
            amd: true,
            memory,
            fsr,
            ..CardFacts::default()
        };
        let performance = Upscaling::Fsr(FsrMode::Performance);
        let balanced = Upscaling::Fsr(FsrMode::Balanced);
        assert_eq!(auto_upscaling(amd(true, 8 << 30)), performance);
        assert_eq!(auto_upscaling(amd(true, 11 << 30)), performance);
        assert_eq!(auto_upscaling(amd(true, 12 << 30)), balanced);
        assert_eq!(auto_upscaling(amd(true, (12 << 30) - (6 << 20))), balanced);
        assert_eq!(auto_upscaling(amd(true, 16 << 30)), balanced);
        assert_eq!(auto_upscaling(amd(true, 0)), balanced);
        assert_eq!(auto_upscaling(amd(false, 8 << 30)), Upscaling::Game);
        assert_eq!(
            auto_upscaling(CardFacts {
                dlss: true,
                ..amd(false, 16 << 30)
            }),
            Upscaling::Game
        );
        let other = CardFacts {
            memory: 16 << 30,
            dlss: true,
            fsr: true,
            ..CardFacts::default()
        };
        assert_eq!(auto_upscaling(other), Upscaling::Game);
        let left = Graphics::default();
        for (memory, key) in [(8 << 30, "fsr-performance"), (16 << 30, "fsr-balanced")] {
            assert!(
                left.environment(amd(true, memory))
                    .contains(&("RAVANA_UPSCALING", String::from(key)))
            );
        }
        let game = Graphics {
            upscaling: Some(Upscaling::Game),
            ..Graphics::default()
        };
        assert_eq!(game.upscaling_runs(amd(true, 8 << 30)), Upscaling::Game);
    }

    /// A card's name tells its series, desktop and laptop alike: RTX 50 and
    /// 40 by the number after RTX, Blackwell and Ada workstation cards by
    /// their names; RTX 20 and 30, a Quadro and an RTX name without a
    /// series as an older one; any other card none.
    #[test]
    fn cards_tell_their_series() {
        for (name, series) in [
            ("NVIDIA GeForce RTX 5090", RtxSeries::Fifty),
            ("NVIDIA GeForce RTX 5070 Laptop GPU", RtxSeries::Fifty),
            ("nvidia geforce rtx 5060 ti", RtxSeries::Fifty),
            (
                "NVIDIA RTX PRO 6000 Blackwell Workstation Edition",
                RtxSeries::Fifty,
            ),
            ("NVIDIA GeForce RTX 4090", RtxSeries::Forty),
            ("NVIDIA GeForce RTX 4060 Laptop GPU", RtxSeries::Forty),
            ("NVIDIA RTX 2000 Ada Generation", RtxSeries::Forty),
            ("NVIDIA GeForce RTX 3080 Ti Laptop GPU", RtxSeries::Older),
            ("NVIDIA GeForce RTX 2060", RtxSeries::Older),
            ("Quadro RTX 4000", RtxSeries::Older),
            ("NVIDIA RTX A4000", RtxSeries::Older),
            ("NVIDIA GeForce GTX 1660 SUPER", RtxSeries::None),
            ("AMD Radeon RX 7900 XTX", RtxSeries::None),
        ] {
            assert_eq!(RtxSeries::of_name(name), series, "{name}");
        }
        assert!(RtxSeries::Older.rtx() && !RtxSeries::None.rtx());
    }

    /// An AMD card is told by its name, Radeon or AMD as a word of its own,
    /// desktop, laptop and workstation cards alike, in any case; NVIDIA's
    /// and Intel's names, and a word that only holds the letters, are not.
    #[test]
    fn amd_cards_by_name() {
        for name in [
            "AMD Radeon RX 9070 XT",
            "AMD Radeon RX 7900 XTX",
            "AMD Radeon(TM) RX 6800M",
            "Radeon RX 580 Series",
            "amd radeon pro w7900",
            "AMD FirePro W9100",
        ] {
            assert!(amd_card(name), "{name}");
        }
        for name in [
            "NVIDIA GeForce RTX 5070 Laptop GPU",
            "Intel(R) Arc(TM) A770 Graphics",
            "CAMDEN Display Adapter",
            "",
        ] {
            assert!(!amd_card(name), "{name}");
        }
    }

    /// Left to Ravana, DLSS's model is M on an RTX 40 or 50 and DLSS's own
    /// on an RTX 20 or 30 and any other card, and the game is told it; a
    /// model set wins on every card; `auto` leaves it to Ravana, letters
    /// read in any case, and any other value refuses the file with the
    /// models named.
    #[test]
    fn dlss_model_follows_the_card() {
        let read = |text: &str| toml::from_str::<Graphics>(text);
        let left = Graphics::default();
        assert_eq!(left.dlss_preset, None);
        assert_eq!(left.model_runs(RtxSeries::Fifty), DlssModel::M);
        assert_eq!(left.model_runs(RtxSeries::Forty), DlssModel::M);
        assert_eq!(left.model_runs(RtxSeries::Older), DlssModel::Default);
        assert_eq!(left.model_runs(RtxSeries::None), DlssModel::Default);
        let told = |graphics: &Graphics, series: RtxSeries| {
            graphics
                .environment(CardFacts {
                    series,
                    dlss: true,
                    ..CardFacts::default()
                })
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_DLSS_PRESET")
                .map(|(_, value)| value)
        };
        assert_eq!(told(&left, RtxSeries::Forty).as_deref(), Some("m"));
        assert_eq!(told(&left, RtxSeries::Older).as_deref(), Some("default"));
        let k = read("dlss_preset = \" K \"").unwrap();
        assert_eq!(k.dlss_preset, Some(DlssModel::K));
        assert_eq!(told(&k, RtxSeries::Fifty).as_deref(), Some("k"));
        assert_eq!(told(&k, RtxSeries::Older).as_deref(), Some("k"));
        assert_eq!(read("dlss_preset = \"auto\"").unwrap().dlss_preset, None);
        let refused = read("dlss_preset = \"n\"").unwrap_err().to_string();
        for model in DlssModel::ALL {
            assert!(refused.contains(model.key()), "{refused}");
        }
        assert_eq!(DlssModel::Default.name(), "DLSS's own");
        assert_eq!(DlssModel::M.name(), "M");
    }

    /// Each series offers its frames, off on every card, two on an RTX 40
    /// and up to six on an RTX 50, which alone make DLSS's frames; a choice
    /// the card cannot make is held to what it makes, and the game is told
    /// so: six on an RTX 40 as two, two on an RTX 30 as off; off and FSR's
    /// stay as they are.
    #[test]
    fn frames_held_to_the_card() {
        assert!(RtxSeries::Forty.makes_frames() && RtxSeries::Fifty.makes_frames());
        assert!(!RtxSeries::Older.makes_frames() && !RtxSeries::None.makes_frames());
        assert_eq!(RtxSeries::None.frames(), [FrameGeneration::Off]);
        assert_eq!(RtxSeries::Older.frames(), [FrameGeneration::Off]);
        assert_eq!(
            RtxSeries::Forty.frames(),
            [FrameGeneration::Off, FrameGeneration::Dlss2x]
        );
        assert_eq!(RtxSeries::Fifty.frames().len(), 6);
        assert_eq!(
            RtxSeries::Forty.caps(FrameGeneration::Dlss6x),
            FrameGeneration::Dlss2x
        );
        assert_eq!(
            RtxSeries::Forty.caps(FrameGeneration::DlssDynamic),
            FrameGeneration::Dlss2x
        );
        assert_eq!(
            RtxSeries::Older.caps(FrameGeneration::Dlss2x),
            FrameGeneration::Off
        );
        assert_eq!(
            RtxSeries::Fifty.caps(FrameGeneration::Dlss6x),
            FrameGeneration::Dlss6x
        );
        assert_eq!(
            RtxSeries::None.caps(FrameGeneration::Fsr2x),
            FrameGeneration::Fsr2x
        );
        let six = Graphics {
            frame_generation: FrameGeneration::Dlss6x,
            ..Graphics::default()
        };
        let told = |series: RtxSeries| {
            six.environment(CardFacts {
                series,
                dlss: true,
                ..CardFacts::default()
            })
            .into_iter()
            .find(|(variable, _)| *variable == "RAVANA_FRAME_GENERATION")
            .map(|(_, value)| value)
        };
        assert_eq!(told(RtxSeries::Forty).as_deref(), Some("dlss-2x"));
        assert_eq!(told(RtxSeries::Fifty).as_deref(), Some("dlss-6x"));
        assert_eq!(told(RtxSeries::Older).as_deref(), Some("off"));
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
    /// `"on"` refuses the file; the default is the RT cores through DXR,
    /// which the launcher turns off on a card without ray queries.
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
        assert_eq!(Graphics::default().ray_tracing, RayTracing::Hardware);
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
            .map(|setting| setting.render_size_on(at, Grid::Off))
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
            Upscaling::Fsr(FsrMode::Balanced).render_size_on((1920, 1080), Grid::Off),
            Some((1129, 635))
        );
        assert_eq!(
            Upscaling::Dlss(DlssMode::Balanced).render_size_on((3840, 2160), Grid::Off),
            Some((2227, 1252))
        );
    }

    /// The scene on the grid's lines: DLSS Quality and Balanced and FSR's
    /// modes below native come down to 16-pixel lines, so Balanced's
    /// 1484x835 at 2560x1440, whose odd rows gave the game's half-size
    /// targets two heights, is 1472x832; DLSS Performance goes up to a line
    /// with the whole grid, 960x544 at 1920x1080, and keeps 960x540 with
    /// the lines alone; Ultra Performance keeps the one size DLSS takes for
    /// it, and DLAA and native the output's, at 1920x1080 too.
    #[test]
    fn render_sizes_on_the_grid() {
        let at = (2560, 1440);
        let sizes: Vec<Option<(u32, u32)>> = Upscaling::ALL
            .iter()
            .map(|setting| setting.render_size_on(at, Grid::All))
            .collect();
        assert_eq!(
            sizes,
            [
                None,
                Some((2560, 1440)),
                Some((1696, 960)),
                Some((1472, 832)),
                Some((1280, 720)),
                Some((853, 480)),
                Some((2560, 1440)),
                Some((1696, 960)),
                Some((1504, 832)),
                Some((1280, 720)),
                Some((848, 480)),
            ]
        );
        let at = (1920, 1080);
        let performance = Upscaling::Dlss(DlssMode::Performance);
        assert_eq!(performance.render_size_on(at, Grid::All), Some((960, 544)));
        assert_eq!(
            performance.render_size_on(at, Grid::Lines),
            Some((960, 540))
        );
        assert_eq!(performance.render_size_on(at, Grid::Off), Some((960, 540)));
        assert_eq!(
            Upscaling::Dlss(DlssMode::UltraPerformance).render_size_on(at, Grid::All),
            Some((640, 360))
        );
        assert_eq!(
            Upscaling::Dlss(DlssMode::Balanced).render_size_on(at, Grid::All),
            Some((1104, 624))
        );
        assert_eq!(
            Upscaling::Fsr(FsrMode::Performance).render_size_on(at, Grid::All),
            Some((960, 528))
        );
        assert_eq!(
            Upscaling::Dlss(DlssMode::Dlaa).render_size_on(at, Grid::All),
            Some((1920, 1080))
        );
        assert_eq!(
            performance.render_size_on((2560, 1600), Grid::All),
            Some((1280, 800))
        );
        assert_eq!(
            performance.render_size_on((3440, 1440), Grid::All),
            Some((1728, 720))
        );
        assert_eq!(on_grid(835), 832);
        assert_eq!(on_grid(848), 848);
        assert_eq!(on_grid(9), 9);
        assert_eq!(up_on_grid(540, 1080), 544);
        assert_eq!(up_on_grid(544, 1080), 544);
        assert_eq!(up_on_grid(1075, 1080), 1072);
        assert_eq!(up_on_grid(9, 1080), 9);
    }

    /// Every scene on the whole grid, of every mode that goes on its lines,
    /// at each output the tests know, lies on 16-pixel lines, so the game's
    /// targets of a half, a quarter and a sixteenth of it are whole; DLSS
    /// Performance's lies from its own size to less than a line past it.
    #[test]
    fn scenes_on_the_whole_grid_divide_into_sixteenths() {
        let outputs = [
            (1920, 1080),
            (2560, 1440),
            (2560, 1600),
            (3440, 1440),
            (3840, 2160),
            (5120, 1440),
        ];
        for output in outputs {
            for setting in Upscaling::ALL
                .into_iter()
                .filter(|setting| setting.on_grid_lines(Grid::All))
            {
                let (width, height) = setting.render_size_on(output, Grid::All).unwrap();
                for part in [2, 4, GRID] {
                    assert_eq!(
                        (width % part, height % part),
                        (0, 0),
                        "{setting} at {output:?}"
                    );
                }
            }
            let performance = Upscaling::Dlss(DlssMode::Performance);
            let own = performance.render_size_on(output, Grid::Off).unwrap();
            let lined = performance.render_size_on(output, Grid::All).unwrap();
            assert!(lined.0 >= own.0 && lined.0 < own.0 + GRID, "{output:?}");
            assert!(lined.1 >= own.1 && lined.1 < own.1 + GRID, "{output:?}");
        }
    }

    /// A scene with a side past the 4096 pixels the game's lighting lists
    /// is drawn at the largest size of its shape within them, on the grid's
    /// lines: DLAA's at 5120x1440 at 4096x1152 and at 1440x5120 at
    /// 1152x4096, DLSS Quality's at 7680x2160 at 4096x1152; a scene within
    /// them, DLAA's at 3840x2160, is drawn as before. At every output up to
    /// 7680x4320 and in every mode, no tile of the scene lies past the
    /// 256th of a side, and the game's own sizing is left as it works it
    /// out.
    #[test]
    fn scenes_are_held_to_the_lightings_tiles() {
        let dlaa = Upscaling::Dlss(DlssMode::Dlaa);
        assert_eq!(
            dlaa.render_size_on((5120, 1440), Grid::All),
            Some((4096, 1152))
        );
        assert_eq!(
            dlaa.render_size_on((1440, 5120), Grid::Off),
            Some((1152, 4096))
        );
        assert_eq!(
            Upscaling::Dlss(DlssMode::Quality).render_size_on((7680, 2160), Grid::All),
            Some((4096, 1152))
        );
        assert_eq!(
            dlaa.render_size_on((3840, 2160), Grid::All),
            Some((3840, 2160))
        );
        assert_eq!(dlaa.game_size_on((5120, 1440)), Some((5120, 1440)));
        assert_eq!(within_tiles((4096, 4096)), (4096, 4096));
        assert_eq!(within_tiles((4097, 100)), (4096, 96));
        for output in [
            (5120, 1440),
            (5120, 2160),
            (5120, 2880),
            (7680, 2160),
            (7680, 4320),
            (2160, 5120),
            (4500, 1900),
        ] {
            for setting in Upscaling::ALL {
                for grid in [Grid::Off, Grid::Lines, Grid::All] {
                    let Some((width, height)) = setting.render_size_on(output, grid) else {
                        continue;
                    };
                    let tiles = [width.div_ceil(GRID), height.div_ceil(GRID)];
                    assert!(
                        tiles.iter().all(|&tile| tile <= MOST_TILES),
                        "{setting} at {output:?}: {width}x{height}"
                    );
                    assert!(width <= output.0 && height <= output.1);
                }
            }
        }
    }

    /// The game's own upscaler draws the console's 2560x1440 at 2160p
    /// whether capped or not, and while capped no more pixels than that on
    /// a larger output: 2428x1517 on the laptop's 2560x1600, 2967x1242 at
    /// 3440x1440 and 3620x1018 at 5120x1440; uncapped, or on an output no
    /// larger than the console's scene, it draws all of the output.
    #[test]
    fn the_game_draws_its_own_scene() {
        assert_eq!(own_scene((3840, 2160), false), Some(CONSOLE_SCENE));
        assert_eq!(own_scene((3840, 2160), true), Some(CONSOLE_SCENE));
        assert_eq!(own_scene((2560, 1600), true), Some((2428, 1517)));
        assert_eq!(own_scene((3440, 1440), true), Some((2967, 1242)));
        assert_eq!(own_scene((5120, 1440), true), Some((3620, 1018)));
        assert_eq!(own_scene((2560, 1600), false), None);
        assert_eq!(own_scene((2560, 1440), true), None);
        assert_eq!(own_scene((2560, 1080), true), None);
    }

    /// A Series S draws each mode's share of 1920x1080, on the grid where
    /// the mode uses it: 960x544 for DLSS Performance, 960x540 with the
    /// lines alone, 1104x624 for Balanced. No mode draws more than
    /// 1280x720, which Quality, DLAA and native AA draw. Unshared, every
    /// mode draws 1280x720. The game's own upscaler has no share.
    #[test]
    fn a_series_s_draws_its_share() {
        let sizes: Vec<Option<(u32, u32)>> = Upscaling::ALL
            .iter()
            .map(|setting| setting.series_s_size_on(Grid::All, true))
            .collect();
        assert_eq!(
            sizes,
            [
                None,
                Some(SERIES_S_MOST),
                Some((1280, 720)),
                Some((1104, 624)),
                Some((960, 544)),
                Some((640, 360)),
                Some(SERIES_S_MOST),
                Some((1280, 720)),
                Some((1120, 624)),
                Some((960, 528)),
                Some((640, 352)),
            ]
        );
        assert_eq!(
            Upscaling::Dlss(DlssMode::Performance).series_s_size_on(Grid::Lines, true),
            Some((960, 540))
        );
        assert!(
            Upscaling::ALL[1..]
                .iter()
                .all(|setting| setting.series_s_size_on(Grid::All, false) == Some(SERIES_S_MOST))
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
    /// estimate off, and none set gives 0.8. A screen effect is told only
    /// where `false` leaves it out, and the trees' distance only above 1.
    #[test]
    fn tells_the_game() {
        let graphics = Graphics {
            vram_limit: VramLimit::Gigabytes(6),
            texture_detail: TextureDetail::ByCard,
            dark_areas: Some(0.0),
            ray_tracing: RayTracing::Hardware,
            upscaling: Some(Upscaling::Dlss(DlssMode::Quality)),
            dlss_preset: None,
            sharpening: Sharpening::Strength(0.25),
            frame_generation: FrameGeneration::Dlss2x,
            vignette: Some(false),
            depth_of_field: Some(true),
            heat_haze: None,
            dark_edges: Some(false),
            tree_distance: Some(3),
        };
        assert_eq!(
            graphics.environment(CardFacts {
                series: RtxSeries::Forty,
                dlss: true,
                ..CardFacts::default()
            }),
            vec![
                ("RAVANA_VRAM_BUDGET_MB", String::from("6144")),
                ("RAVANA_RAY_TRACING", String::from("hardware")),
                ("RAVANA_UPSCALING", String::from("dlss-quality")),
                ("RAVANA_SHARPENING", String::from("0.25")),
                ("RAVANA_FRAME_GENERATION", String::from("dlss-2x")),
                ("RAVANA_DLSS_PRESET", String::from("m")),
                ("RAVANA_TEXTURE_DETAIL", String::from("larp mode")),
                ("RAVANA_AMBIENT", String::from("off")),
                ("RAVANA_VIGNETTE", String::from("0")),
                ("RAVANA_DARK_EDGES", String::from("0")),
                ("RAVANA_TREE_DISTANCE", String::from("3")),
            ]
        );
        assert_eq!(
            Graphics::default().environment(CardFacts::default()),
            vec![
                ("RAVANA_RAY_TRACING", String::from("hardware")),
                ("RAVANA_UPSCALING", String::from("game")),
                ("RAVANA_SHARPENING", String::from("0")),
                ("RAVANA_FRAME_GENERATION", String::from("off")),
                ("RAVANA_DLSS_PRESET", String::from("default")),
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
                .environment(CardFacts::default())
                .contains(&("RAVANA_AMBIENT", String::from("1.3")))
        );
    }
}
