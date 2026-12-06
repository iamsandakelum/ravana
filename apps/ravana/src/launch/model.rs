//! What the launch screen shows and changes: the settings in the order the
//! screen lists them, the presets that set several at once, what each value
//! reads as on this PC, every value a setting offers with what it would
//! come to, what each setting does and is by default, which settings the
//! runtime honours, and the lines of `ravana.toml` a change writes. A
//! value at its default takes its key out of the file, so the file only
//! ever holds what was chosen. A setting this build cannot honour yet is
//! shown as the file holds it, and is never changed or cleared here. Under
//! the settings come the downloads `ravana get` fetches, each reading ready
//! with its release once its files are here, and its size when they are
//! not; they write nothing to the file.

use ravana_core::display::{DisplayMode, FrameRate};
use ravana_core::graphics::{
    DARK_AREAS_MOST, DARK_AREAS_UNSET, DlssMode, FrameGeneration, FrameKind, TextureDetail,
    Upscaling, VRAM_LIMIT_LEAST, VRAM_LIMIT_MOST, VramLimit,
};
use ravana_core::panel;
use ravana_core::settings::{Change, quoted};
use ravana_core::{Config, Console, Output};

use crate::get::Extra;
use crate::pc::Pc;

/// What a setting this build cannot honour yet reads, in place of what it
/// comes to.
pub(crate) const NOT_YET: &str = "not in this build yet";

/// [`NOT_YET`] made short, for the list of settings.
pub(crate) const NOT_YET_BRIEF: &str = "not yet";

/// How far one step moves the dark areas' share.
const DARK_AREAS_STEP: f32 = 0.1;

/// The values listed of a setting that offers many, around the one set.
const WINDOW: usize = 6;

/// A setting the screen lists, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    /// A preset: several settings at once.
    Preset,
    /// How the picture is brought to the output's size.
    Upscaling,
    /// Frames DLSS makes between the game's.
    FrameGeneration,
    /// How often the game makes a frame.
    FrameRate,
    /// How the window is shown.
    Display,
    /// The size of the picture the game makes.
    Output,
    /// How textures come onto the card.
    Textures,
    /// How much of the card's memory Ravana plans for.
    CardMemory,
    /// How much light estimate dark areas get.
    DarkAreas,
    /// The console the game is told it runs on.
    Console,
    /// Whether pipelines are built before the game starts.
    Warm,
    /// A download's files: whether they are here, fetched on Enter when
    /// they are not.
    Get(Extra),
}

impl Row {
    /// Every row, top to bottom.
    pub(crate) const ALL: [Self; 14] = [
        Self::Preset,
        Self::Upscaling,
        Self::FrameGeneration,
        Self::FrameRate,
        Self::Display,
        Self::Output,
        Self::Textures,
        Self::CardMemory,
        Self::DarkAreas,
        Self::Console,
        Self::Warm,
        Self::Get(Extra::Dlss),
        Self::Get(Extra::Fsr),
        Self::Get(Extra::D3d12),
    ];

    /// The row's name on the screen.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Preset => "preset",
            Self::Upscaling => "upscaling",
            Self::FrameGeneration => "frame generation",
            Self::FrameRate => "frame rate",
            Self::Display => "display",
            Self::Output => "output",
            Self::Textures => "textures",
            Self::CardMemory => "card memory",
            Self::DarkAreas => "dark areas",
            Self::Console => "console",
            Self::Warm => "pipelines",
            Self::Get(Extra::Dlss) => "get DLSS",
            Self::Get(Extra::Fsr) => "get FSR",
            Self::Get(Extra::D3d12) => "get D3D12",
        }
    }

    /// What the setting does, in a sentence or two.
    pub(crate) const fn about(self) -> &'static str {
        match self {
            Self::Preset => {
                "Sets upscaling, frame generation and textures together. Change any of them and the preset reads custom."
            }
            Self::Upscaling => {
                "DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size; the game's own upscaler is the one the console uses."
            }
            Self::FrameGeneration => {
                "DLSS shows extra frames between the ones the game draws: smoother motion, slightly later response. The window must have focus."
            }
            Self::FrameRate => {
                "How often the game makes a frame; it was made for 30. Faster rates, up to 120 and unlimited, are untested and can change how it plays."
            }
            Self::Display => {
                "Fullscreen sends frames straight to the display, so a laptop's panel can switch to the graphics card. A window keeps the desktop around the game."
            }
            Self::Output => {
                "The size of the picture the game makes. Auto takes the largest of 2160p, 1440p and 1080p that fits the display."
            }
            Self::Textures => {
                "All keeps every texture whole on the card: the sharpest, for 12 GB cards and up. On demand saves memory, and a texture can blur until its detail arrives."
            }
            Self::CardMemory => {
                "How much of the card's memory Ravana plans for. Auto takes what Windows reports; set less to leave room for other programs."
            }
            Self::DarkAreas => {
                "How much of the estimate of bounced light shaded places get while ray tracing is off. Lower is darker; 0 is the game's own light alone."
            }
            Self::Console => {
                "The console the game believes it runs on. A Series X draws at its full size; a Series S at 1920x1080 with less memory."
            }
            Self::Warm => {
                "Builds the pipelines earlier play needed before the game starts, so play does not stall while the driver builds them."
            }
            Self::Get(Extra::Dlss) => {
                "NVIDIA DLSS for any RTX card, frame generation for RTX 40 and 50 cards, from NVIDIA's GitHub and checked by NVIDIA's signature. DLSS upscaling uses it."
            }
            Self::Get(Extra::Fsr) => {
                "AMD FSR Upscaling and Frame Generation for any card, machine-learned on recent Radeon cards, checked by AMD's signature. Nothing uses it yet."
            }
            Self::Get(Extra::D3d12) => {
                "Microsoft's newer Direct3D 12 runtime, from nuget.org and checked by known hashes and Microsoft's signature. Windows 11 has a current one already."
            }
        }
    }

    /// Whether a start honours the setting: the runtime takes DLSS
    /// upscaling and DLSS's frame generation with it, but neither the
    /// presets nor the textures' setting count yet; dark areas get the
    /// share of the light estimate asked for, and pipelines are built
    /// before play from the book of those the game made. A download's row
    /// fetches in this build.
    pub(crate) const fn honoured(self) -> bool {
        match self {
            Self::Preset | Self::Textures => false,
            Self::FrameGeneration
            | Self::Upscaling
            | Self::FrameRate
            | Self::Display
            | Self::Output
            | Self::CardMemory
            | Self::DarkAreas
            | Self::Console
            | Self::Warm
            | Self::Get(_) => true,
        }
    }
}

/// Settings chosen together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preset {
    /// As the console: the game's own upscaler, what Ravana starts with.
    Console,
    /// DLSS Quality.
    Quality,
    /// DLSS Balanced.
    Balanced,
    /// DLSS Performance, textures on demand.
    Performance,
}

impl Preset {
    /// Every preset, in the order offered.
    const ALL: [Self; 4] = [
        Self::Console,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
    ];

    /// Its name on the screen.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Console => "as the console",
            Self::Quality => "quality",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
        }
    }

    /// What it sets, in parts.
    fn sets(self) -> Vec<String> {
        match self {
            Self::Console => vec![String::from("the game's own upscaler")],
            Self::Quality => vec![String::from("DLSS Quality")],
            Self::Balanced => vec![String::from("DLSS Balanced")],
            Self::Performance => vec![
                String::from("DLSS Performance"),
                String::from("textures on demand"),
            ],
        }
    }

    /// `config` with the preset's settings.
    fn set(self, config: &mut Config) {
        let (upscaling, frames, textures) = self.values();
        config.graphics.upscaling = upscaling;
        config.graphics.frame_generation = frames;
        config.graphics.texture_detail = textures;
    }

    /// Its upscaling, frame generation and textures.
    const fn values(self) -> (Upscaling, FrameGeneration, TextureDetail) {
        match self {
            Self::Console => (Upscaling::Game, FrameGeneration::Off, TextureDetail::Auto),
            Self::Quality => (
                Upscaling::Dlss(DlssMode::Quality),
                FrameGeneration::Off,
                TextureDetail::Auto,
            ),
            Self::Balanced => (
                Upscaling::Dlss(DlssMode::Balanced),
                FrameGeneration::Off,
                TextureDetail::Auto,
            ),
            Self::Performance => (
                Upscaling::Dlss(DlssMode::Performance),
                FrameGeneration::Off,
                TextureDetail::OnDemand,
            ),
        }
    }

    /// The preset `config` is set to; `None` when it is set to none.
    pub(crate) fn of(config: &Config) -> Option<Self> {
        let graphics = &config.graphics;
        let now = (
            graphics.upscaling,
            graphics.frame_generation,
            graphics.texture_detail,
        );
        Self::ALL.into_iter().find(|preset| preset.values() == now)
    }
}

/// What the settings are read against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Here<'a> {
    /// This PC.
    pub(crate) pc: &'a Pc,
    /// Whether Ravana knows the game's build; taken as known until it is
    /// read.
    pub(crate) known: bool,
    /// The downloads whose files are here.
    pub(crate) kept: &'a [Extra],
}

/// A value as the screen shows it, and a quiet note after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The value.
    pub(crate) value: String,
    /// What it comes to or why, in parts the screen joins with quiet dots,
    /// leaving out the last where they do not fit; empty for none.
    pub(crate) note: Vec<String>,
    /// The note made short, for where not even its first part fits; empty
    /// for none.
    pub(crate) brief: String,
}

impl Shown {
    /// `value` with `note` in one part, or none when it is empty, short
    /// as it is.
    fn new(value: impl Into<String>, note: impl Into<String>) -> Self {
        let note: String = note.into();
        Self {
            value: value.into(),
            brief: note.clone(),
            note: if note.is_empty() {
                Vec::new()
            } else {
                vec![note]
            },
        }
    }

    /// `value` with the note of `parts`, made short as `brief`.
    fn parts(value: impl Into<String>, parts: &[&str], brief: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            note: parts.iter().map(|part| (*part).to_owned()).collect(),
            brief: brief.into(),
        }
    }

    /// The note in one line, its parts joined by dots.
    #[cfg(test)]
    pub(crate) fn note_text(&self) -> String {
        self.note.join(" · ")
    }
}

/// A value a setting offers, as its list of choices shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    /// The value and what it would come to on this PC.
    pub(crate) shown: Shown,
    /// Whether it is the value set.
    pub(crate) current: bool,
    /// Whether a start honours it.
    pub(crate) honoured: bool,
}

/// `upscaling` in words, as spec 15 3.1.4 shows the values.
fn upscaling_words(upscaling: Upscaling) -> String {
    match upscaling {
        Upscaling::Game => String::from("the game's own"),
        Upscaling::Dlss(DlssMode::Dlaa) => String::from("DLAA"),
        Upscaling::Dlss(mode) => format!("DLSS {}", mode.name()),
        Upscaling::Fsr(mode) => format!("AMD FSR {}", mode.name()),
    }
}

/// `frames` in words: off, or the kind and how many frames are shown for
/// each the game draws, such as `DLSS 4x`, or `DLSS dynamic` where DLSS
/// chooses.
fn frames_words(frames: FrameGeneration) -> String {
    let kind = match frames.kind() {
        None => return String::from("off"),
        Some(FrameKind::Dlss) => "DLSS",
        Some(FrameKind::Fsr) => "AMD FSR",
    };
    if frames.dynamic() {
        return format!("{kind} dynamic");
    }
    format!("{kind} {}x", frames.count())
}

/// The frame generation this build offers: none, and DLSS showing two to
/// six frames for each the game draws, capped by what the card answers.
fn frame_choices() -> [FrameGeneration; 6] {
    [
        FrameGeneration::Off,
        FrameGeneration::Dlss2x,
        FrameGeneration::Dlss3x,
        FrameGeneration::Dlss4x,
        FrameGeneration::Dlss5x,
        FrameGeneration::Dlss6x,
    ]
}

/// How `row` reads in the list of settings with `config` where `here`
/// says: what this build cannot honour yet reads [`NOT_YET_BRIEF`] in place
/// of its note, FSR upscaling, FSR's frame generation, DLSS choosing its
/// frames and a borderless window among it.
pub(crate) fn shown(row: Row, config: &Config, here: Here<'_>) -> Shown {
    let mut shown = value(row, config, here);
    let fsr = row == Row::Upscaling && matches!(config.graphics.upscaling, Upscaling::Fsr(_));
    let frames =
        row == Row::FrameGeneration && !frame_choices().contains(&config.graphics.frame_generation);
    let borderless = row == Row::Display && config.display == DisplayMode::Borderless;
    if !row.honoured() || fsr || frames || borderless {
        shown.note = vec![NOT_YET_BRIEF.to_owned()];
        NOT_YET_BRIEF.clone_into(&mut shown.brief);
    }
    shown
}

/// What `row` is by default, in words, for the head of its choices; none
/// for a download, which has no default.
pub(crate) fn default_words(row: Row, config: &Config, here: Here<'_>) -> Option<String> {
    if matches!(row, Row::Get(_)) {
        return None;
    }
    let mut defaults = config.clone();
    let _ = reset(&mut defaults);
    defaults.graphics.texture_detail = TextureDetail::default();
    Some(format!("{} by default", value(row, &defaults, here).value))
}

/// The values `row` offers with `config` where `here` says, in the order
/// the arrows step through them, each with what it would come to: the value
/// set among them, marked, and added at the end when the screen does not
/// offer it, as one this build cannot honour; card memory and the dark
/// areas' share listed only around the value set. A download offers none.
pub(crate) fn choices(row: Row, config: &Config, here: Here<'_>) -> Vec<Choice> {
    let fixed = row != Row::Output || config.console != Console::SeriesS;
    let mut all: Vec<Choice> = offered(Lister { row, config, here })
        .into_iter()
        .map(|choice| Choice {
            honoured: choice.honoured && row.honoured() && fixed,
            ..choice
        })
        .collect();
    if matches!(row, Row::CardMemory | Row::DarkAreas) && all.len() > WINDOW {
        let at = all.iter().position(|choice| choice.current).unwrap_or(0);
        let start = at.saturating_sub(2).min(all.len() - WINDOW);
        all = all.split_off(start);
        all.truncate(WINDOW);
    }
    all
}

/// Every value `list`'s row offers, each read as [`choices`] reads it.
fn offered(list: Lister<'_>) -> Vec<Choice> {
    let config = list.config;
    let graphics = &config.graphics;
    match list.row {
        Row::Get(_) => Vec::new(),
        Row::Preset => Preset::ALL
            .into_iter()
            .map(|preset| {
                let mut copy = config.clone();
                preset.set(&mut copy);
                Choice {
                    shown: value(list.row, &copy, list.here),
                    current: Preset::of(config) == Some(preset),
                    honoured: false,
                }
            })
            .collect(),
        Row::Upscaling => list.of(&upscaling_choices(), graphics.upscaling, |copy, value| {
            copy.graphics.upscaling = value;
        }),
        Row::FrameGeneration => list.of(
            &frame_choices(),
            graphics.frame_generation,
            |copy, value| {
                copy.graphics.frame_generation = value;
            },
        ),
        Row::FrameRate => list.of(&FrameRate::ALL, config.frame_rate, |copy, value| {
            copy.frame_rate = value;
        }),
        Row::Display => list.of(&display_choices(), config.display, |copy, value| {
            copy.display = value;
        }),
        Row::Output => list.of(&Output::ALL, config.output, |copy, value| {
            copy.output = value;
        }),
        Row::Textures => list.of(
            &TextureDetail::ALL,
            graphics.texture_detail,
            |copy, value| {
                copy.graphics.texture_detail = value;
            },
        ),
        Row::CardMemory => list.of(
            &card_memory_choices(list.here.pc),
            graphics.vram_limit,
            |copy, value| {
                copy.graphics.vram_limit = value;
            },
        ),
        Row::DarkAreas => list.of(
            &dark_area_choices(),
            dark_areas_now(config),
            |copy, value| {
                copy.graphics.dark_areas = dark_areas_kept(value);
            },
        ),
        Row::Console => list.of(&Console::ALL, config.console, |copy, value| {
            copy.console = value;
        }),
        Row::Warm => list.of(&[true, false], config.warm, |copy, value| {
            copy.warm = value;
        }),
    }
}

/// What a setting's choices are read against.
#[derive(Debug, Clone, Copy)]
struct Lister<'a> {
    /// The setting.
    row: Row,
    /// The settings as they are.
    config: &'a Config,
    /// This PC, the game's build and the downloads here.
    here: Here<'a>,
}

impl Lister<'_> {
    /// The choices among `offered`, `now` the value set, each read from a
    /// copy of the settings that `set` gives that value: the value set
    /// added at the end when it is not offered, and honoured only when it
    /// is.
    fn of<T: Copy + PartialEq>(
        self,
        offered: &[T],
        now: T,
        set: impl Fn(&mut Config, T),
    ) -> Vec<Choice> {
        let mut values = offered.to_vec();
        if !values.contains(&now) {
            values.push(now);
        }
        values
            .into_iter()
            .map(|choice| {
                let mut copy = self.config.clone();
                set(&mut copy, choice);
                Choice {
                    shown: value(self.row, &copy, self.here),
                    current: choice == now,
                    honoured: offered.contains(&choice),
                }
            })
            .collect()
    }
}

/// The dark areas' shares offered: none to the most, a step apart.
fn dark_area_choices() -> Vec<f32> {
    (0..=u16::MAX)
        .map(|step| f32::from(step) * DARK_AREAS_STEP)
        .take_while(|share| *share <= DARK_AREAS_MOST + DARK_AREAS_STEP / 2.0)
        .collect()
}

/// The dark areas' share `config` sets, as the offered shares have it.
fn dark_areas_now(config: &Config) -> f32 {
    let now = config.graphics.dark_areas.unwrap_or(DARK_AREAS_UNSET);
    dark_area_choices()
        .into_iter()
        .find(|share| (share - now).abs() < DARK_AREAS_STEP / 2.0)
        .unwrap_or(now)
}

/// The dark areas' setting that keeps `share`: none at Ravana's default.
fn dark_areas_kept(share: f32) -> Option<f32> {
    ((share - DARK_AREAS_UNSET).abs() > f32::EPSILON).then_some(share)
}

/// The upscaling this build offers: the game's own and DLSS's modes.
fn upscaling_choices() -> Vec<Upscaling> {
    Upscaling::ALL
        .into_iter()
        .filter(|upscaling| !matches!(upscaling, Upscaling::Fsr(_)))
        .collect()
}

/// How `upscaling` reads with `config` where `here` says: the game's own as
/// the console; DLSS's mode with the size the game then draws its scene at
/// for the output and that size's share of the output's pixels, or that
/// its files are not here yet; AMD FSR as not in this build yet.
fn upscaling_shown(upscaling: Upscaling, config: &Config, here: Here<'_>) -> Shown {
    let words = upscaling_words(upscaling);
    let Upscaling::Dlss(mode) = upscaling else {
        return match upscaling {
            Upscaling::Fsr(_) => Shown::parts(words, &[NOT_YET], NOT_YET_BRIEF),
            Upscaling::Game | Upscaling::Dlss(_) => Shown::parts(words, &["as the console"], ""),
        };
    };
    if !here.kept.contains(&Extra::Dlss) {
        return Shown::parts(words, &["needs its files", "get DLSS below"], "no files");
    }
    if config.console == Console::SeriesS {
        return Shown::parts(words, &["at the Series S's own sizes"], "");
    }
    let output = config.output.resolve(here.pc.display).size();
    let Some((output, render)) =
        output.and_then(|output| upscaling.render_size(output).map(|render| (output, render)))
    else {
        return Shown::new(words, "");
    };
    let size = format!("{}x{}", render.0, render.1);
    if mode == DlssMode::Dlaa {
        return Shown::parts(words, &[&size, "every pixel"], size.as_str());
    }
    let share = format!("{}% of the pixels", pixel_share(render, output));
    Shown::parts(words, &[&size, &share], size.as_str())
}

/// The share of `output`'s pixels a picture `render` pixels in size has, in
/// whole hundredths, rounded.
fn pixel_share(render: (u32, u32), output: (u32, u32)) -> u64 {
    let drawn = u64::from(render.0) * u64::from(render.1);
    let whole = (u64::from(output.0) * u64::from(output.1)).max(1);
    (drawn * 200 + whole) / (whole * 2)
}

/// How `row`'s value reads with `config` where `here` says, and what it
/// comes to there.
fn value(row: Row, config: &Config, here: Here<'_>) -> Shown {
    let graphics = &config.graphics;
    let pc = here.pc;
    match row {
        Row::Preset => match Preset::of(config) {
            Some(preset) => Shown {
                value: preset.name().to_owned(),
                note: preset.sets(),
                brief: String::new(),
            },
            None => Shown::new("custom", "the settings below"),
        },
        Row::Upscaling => upscaling_shown(graphics.upscaling, config, here),
        Row::FrameGeneration => Shown::new(frames_words(graphics.frame_generation), ""),
        Row::FrameRate => rate_shown(config.frame_rate, here.pc.refresh),
        Row::Display => match config.display {
            DisplayMode::Fullscreen => Shown::parts("fullscreen", &["straight to the display"], ""),
            DisplayMode::Borderless => Shown::parts("borderless window", &[NOT_YET], NOT_YET_BRIEF),
            DisplayMode::Windowed => Shown::parts("window", &["the desktop around it"], ""),
        },
        Row::Output => output(config, here),
        Row::Textures => {
            let on_demand = pc.textures_on_demand(graphics.texture_detail);
            match (graphics.texture_detail, pc.card_gigabytes()) {
                (TextureDetail::Auto, Some(gigabytes)) if on_demand => {
                    Shown::new("auto", format!("on demand on this {gigabytes} GB card"))
                }
                (TextureDetail::Auto, Some(gigabytes)) => {
                    Shown::new("auto", format!("all detail on this {gigabytes} GB card"))
                }
                (TextureDetail::Auto, None) => Shown::new("auto", ""),
                (TextureDetail::All, _) => Shown::new("all detail", ""),
                (TextureDetail::OnDemand, _) => Shown::new("on demand", "less card memory"),
            }
        }
        Row::CardMemory => match (graphics.vram_limit, pc.card_gigabytes()) {
            (VramLimit::Auto, Some(gigabytes)) => {
                Shown::new("auto", format!("{gigabytes} GB on this card"))
            }
            (VramLimit::Auto, None) => Shown::new("auto", ""),
            (VramLimit::Gigabytes(gigabytes), _) => Shown::new(format!("{gigabytes} GB"), ""),
        },
        Row::DarkAreas => match graphics.dark_areas {
            None => Shown::new(format!("{DARK_AREAS_UNSET:.1}"), "Ravana's default"),
            Some(share) if share <= 0.0 => Shown::new("0.0", "the game's own light only"),
            Some(share) => Shown::new(format!("{share:.1}"), ""),
        },
        Row::Console => {
            let memory = format!("{} GiB of memory", console_gib(config.console));
            match config.console {
                Console::SeriesX => Shown::parts(config.console.name(), &[&memory], ""),
                Console::SeriesS => {
                    Shown::parts(config.console.name(), &[&memory, "1920x1080"], "")
                }
            }
        }
        Row::Warm => {
            if config.warm {
                Shown::parts("built before play", &["play does not stall"], "")
            } else {
                Shown::parts("built while playing", &["play can stall"], "stalls")
            }
        }
        Row::Get(extra) => {
            if here.kept.contains(&extra) {
                Shown::new("ready", extra.release())
            } else {
                Shown::new("not here", format!("about {} MB", extra.megabytes()))
            }
        }
    }
}

/// The memory `console` gives the game, in gibibytes to one decimal.
pub(crate) fn console_gib(console: Console) -> String {
    let (optimal, standard) = console.title_memory();
    panel::gib(u64::try_from(optimal + standard).unwrap_or(u64::MAX))
}

/// How the output reads, as a start makes it: a Series S and a build Ravana
/// does not know make their own; auto follows the main display.
fn output(config: &Config, here: Here<'_>) -> Shown {
    if config.console == Console::SeriesS {
        return Shown::parts(
            "1920x1080",
            &["the Series S makes its own"],
            "Series S's own",
        );
    }
    let setting = match config.output {
        Output::Auto => String::from("auto"),
        output => size_words(output),
    };
    if !here.known {
        return Shown::parts(
            setting,
            &[
                "3840x2160, the game's own",
                "Ravana does not know this build",
            ],
            "3840x2160",
        );
    }
    match (config.output, here.pc.display) {
        (Output::Auto, Some(_)) => {
            let size = size_words(config.output.resolve(here.pc.display));
            Shown::parts(setting, &[&format!("{size} for this display")], size)
        }
        (Output::Auto, None) => {
            Shown::parts(setting, &["3840x2160: no display was found"], "3840x2160")
        }
        _ => Shown::new(setting, ""),
    }
}

/// The size `output` makes, in pixels.
fn size_words(output: Output) -> String {
    output
        .size()
        .map_or_else(String::new, |(width, height)| format!("{width}x{height}"))
}

/// The display modes this build offers: fullscreen and a window, its
/// fullscreen being a borderless window already.
fn display_choices() -> Vec<DisplayMode> {
    DisplayMode::ALL
        .into_iter()
        .filter(|mode| *mode != DisplayMode::Borderless)
        .collect()
}

/// The card memory limits offered on `pc`: auto, then whole gigabytes up
/// to the card's own.
fn card_memory_choices(pc: &Pc) -> Vec<VramLimit> {
    let most = pc.card_gigabytes().map_or(VRAM_LIMIT_MOST, |gigabytes| {
        u32::try_from(gigabytes)
            .unwrap_or(VRAM_LIMIT_MOST)
            .clamp(VRAM_LIMIT_LEAST, VRAM_LIMIT_MOST)
    });
    std::iter::once(VramLimit::Auto)
        .chain((VRAM_LIMIT_LEAST..=most).map(VramLimit::Gigabytes))
        .collect()
}

/// The item after `now` in `choices`, or before it when `back`; the first
/// when `now` is not among them. Steps stop at the ends.
fn stepped<T: Copy + PartialEq>(choices: &[T], now: T, back: bool) -> Option<T> {
    let at = choices.iter().position(|&choice| choice == now);
    let next = match (at, back) {
        (None, _) => 0,
        (Some(0), true) => return None,
        (Some(at), true) => at - 1,
        (Some(at), false) => at + 1,
    };
    choices.get(next).copied()
}

/// What the frame-rate row shows for `rate` on a display refreshing
/// `refresh` times a second, when that is known: 30 as the console; any
/// other untested, and smooth only at a variable refresh where the
/// display's refreshes are no whole number of its frames, as for
/// unlimited.
fn rate_shown(rate: FrameRate, refresh: Option<f64>) -> Shown {
    const VARIABLE: [&str; 2] = ["untested", "wants variable refresh"];
    match rate.per_second() {
        Some(30) => Shown::new("30 a second", "as the console"),
        Some(frames) => {
            let words = format!("{frames} a second");
            if uneven(frames, refresh) {
                Shown::parts(words, &VARIABLE, VARIABLE[0])
            } else {
                Shown::new(words, VARIABLE[0])
            }
        }
        None => Shown::parts("unlimited", &VARIABLE, VARIABLE[0]),
    }
}

/// Whether `frames` a second go unevenly onto a display refreshing
/// `refresh` times a second, when that is known: its refreshes no whole
/// number of frames.
pub(crate) fn uneven(frames: u32, refresh: Option<f64>) -> bool {
    refresh
        .map(|hertz| hertz / f64::from(frames))
        .is_some_and(|share| (share - share.round()).abs() > 0.05)
}

/// Moves `row` of `config` one value on, or back when `back`, where `here`
/// says; the changes to write, empty when the value stayed, as it does for
/// a setting this build cannot honour yet and for a download.
pub(crate) fn step(row: Row, config: &mut Config, here: Here<'_>, back: bool) -> Vec<Change> {
    if !row.honoured() {
        return Vec::new();
    }
    let graphics = &mut config.graphics;
    let moved = match row {
        Row::Preset | Row::Get(_) => false,
        Row::FrameGeneration => stepped(&frame_choices(), graphics.frame_generation, back)
            .map(|next| graphics.frame_generation = next)
            .is_some(),
        Row::Upscaling => stepped(&upscaling_choices(), graphics.upscaling, back)
            .map(|next| graphics.upscaling = next)
            .is_some(),
        Row::FrameRate => stepped(&FrameRate::ALL, config.frame_rate, back)
            .map(|next| config.frame_rate = next)
            .is_some(),
        Row::Display => stepped(&display_choices(), config.display, back)
            .map(|next| config.display = next)
            .is_some(),
        Row::Output => {
            config.console != Console::SeriesS
                && stepped(&Output::ALL, config.output, back)
                    .map(|next| config.output = next)
                    .is_some()
        }
        Row::Textures => stepped(&TextureDetail::ALL, graphics.texture_detail, back)
            .map(|next| graphics.texture_detail = next)
            .is_some(),
        Row::CardMemory => stepped(&card_memory_choices(here.pc), graphics.vram_limit, back)
            .map(|next| graphics.vram_limit = next)
            .is_some(),
        Row::DarkAreas => {
            let now = graphics.dark_areas.unwrap_or(DARK_AREAS_UNSET);
            let shifted = if back {
                now - DARK_AREAS_STEP
            } else {
                now + DARK_AREAS_STEP
            };
            let next = ((shifted * 10.0).round() / 10.0).clamp(0.0, DARK_AREAS_MOST);
            let changed = (next - now).abs() >= f32::EPSILON;
            if changed {
                graphics.dark_areas =
                    ((next - DARK_AREAS_UNSET).abs() > f32::EPSILON).then_some(next);
            }
            changed
        }
        Row::Console => stepped(&Console::ALL, config.console, back)
            .map(|next| config.console = next)
            .is_some(),
        Row::Warm => {
            config.warm = !config.warm;
            true
        }
    };
    if moved {
        writes(row, config)
    } else {
        Vec::new()
    }
}

/// Every setting of `config` a start honours put back to its default, the
/// others kept as they are: the changes to write.
pub(crate) fn reset(config: &mut Config) -> Vec<Change> {
    let rows: Vec<Row> = Row::ALL.into_iter().filter(|row| row.honoured()).collect();
    for &row in &rows {
        match row {
            Row::Preset | Row::Get(_) => {}
            Row::FrameGeneration => config.graphics.frame_generation = FrameGeneration::default(),
            Row::Upscaling => config.graphics.upscaling = Upscaling::default(),
            Row::FrameRate => config.frame_rate = FrameRate::default(),
            Row::Display => config.display = DisplayMode::default(),
            Row::Output => config.output = Output::default(),
            Row::Textures => config.graphics.texture_detail = TextureDetail::default(),
            Row::CardMemory => config.graphics.vram_limit = VramLimit::default(),
            Row::DarkAreas => config.graphics.dark_areas = None,
            Row::Console => config.console = Console::default(),
            Row::Warm => config.warm = true,
        }
    }
    rows.into_iter()
        .flat_map(|row| writes(row, config))
        .collect()
}

/// The change that stores `row`'s value in `config`: its key taken out at
/// the default, set otherwise. A preset stores nothing here, its settings
/// storing their own, and nor does a download.
fn writes(row: Row, config: &Config) -> Vec<Change> {
    let graphics = &config.graphics;
    let change = match row {
        Row::Preset | Row::Get(_) => return Vec::new(),
        Row::Upscaling => match graphics.upscaling {
            Upscaling::Game => Change::clear("graphics", "upscaling"),
            upscaling => Change::set("graphics", "upscaling", quoted(upscaling.key())),
        },
        Row::FrameGeneration => match graphics.frame_generation {
            FrameGeneration::Off => Change::clear("graphics", "frame_generation"),
            frames => Change::set("graphics", "frame_generation", quoted(frames.key())),
        },
        Row::FrameRate => match config.frame_rate {
            FrameRate::Thirty => Change::clear("game", "frame_rate"),
            rate => Change::set("game", "frame_rate", rate.toml()),
        },
        Row::Display => match config.display {
            DisplayMode::Fullscreen => Change::clear("game", "display"),
            mode => Change::set("game", "display", quoted(mode.key())),
        },
        Row::Output => match config.output {
            Output::Auto => Change::clear("game", "output"),
            output => Change::set("game", "output", quoted(output.key())),
        },
        Row::Textures => match graphics.texture_detail {
            TextureDetail::Auto => Change::clear("graphics", "texture_detail"),
            detail => Change::set("graphics", "texture_detail", quoted(detail.key())),
        },
        Row::CardMemory => match graphics.vram_limit {
            VramLimit::Auto => Change::clear("graphics", "vram_limit"),
            VramLimit::Gigabytes(gigabytes) => {
                Change::set("graphics", "vram_limit", gigabytes.to_string())
            }
        },
        Row::DarkAreas => match graphics.dark_areas {
            None => Change::clear("graphics", "dark_areas"),
            Some(share) => Change::set("graphics", "dark_areas", format!("{share:.1}")),
        },
        Row::Console => match config.console {
            Console::SeriesX => Change::clear("game", "console"),
            console @ Console::SeriesS => Change::set("game", "console", quoted(console.key())),
        },
        Row::Warm => {
            if config.warm {
                Change::clear("play", "warm")
            } else {
                Change::set("play", "warm", "false")
            }
        }
    };
    vec![change]
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use ravana_core::display::{DisplayMode, FrameRate, Vrr};
    use ravana_core::graphics::{
        DlssMode, FrameGeneration, FsrMode, Graphics, TextureDetail, Upscaling, VramLimit,
    };
    use ravana_core::settings::Change;
    use ravana_core::{Config, ConfigOverrides, Console, Output};

    use super::{
        Choice, Here, NOT_YET, NOT_YET_BRIEF, Preset, Row, choices, default_words, reset, shown,
        step, value, writes,
    };
    use crate::get::Extra;
    use crate::pc::Pc;

    /// No change to write.
    const NONE: Vec<Change> = Vec::new();

    /// Each choice of `listed` as its words and its note in one line, the
    /// current one marked with an asterisk.
    fn read_out(listed: &[Choice]) -> Vec<String> {
        listed
            .iter()
            .map(|choice| {
                let mark = if choice.current { "*" } else { "" };
                format!(
                    "{mark}{} | {}",
                    choice.shown.value,
                    choice.shown.note_text()
                )
            })
            .collect()
    }

    /// Every value upscaling offers reads with what it comes to on the
    /// laptop's 1440p output: the size DLSS draws and its share of the
    /// output's pixels, DLAA every pixel, the game's own as the console;
    /// the value set is marked; without DLSS's files each DLSS mode says
    /// it needs them; an AMD FSR mode set by hand is listed at the end, not
    /// honoured, as not in this build yet.
    #[test]
    fn upscaling_choices_read_for_this_pc() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Balanced);
        let fetched = Here {
            kept: &[Extra::Dlss],
            ..here(&pc)
        };
        let listed = choices(Row::Upscaling, &config, fetched);
        assert_eq!(
            read_out(&listed),
            [
                "the game's own | as the console",
                "DLAA | 2560x1440 · every pixel",
                "DLSS Quality | 1706x960 · 44% of the pixels",
                "*DLSS Balanced | 1484x835 · 34% of the pixels",
                "DLSS Performance | 1280x720 · 25% of the pixels",
                "DLSS Ultra Performance | 853x480 · 11% of the pixels",
            ]
        );
        assert!(listed.iter().all(|choice| choice.honoured));
        assert_eq!(listed[3].shown.brief, "1484x835");
        let missing = choices(Row::Upscaling, &config, here(&pc));
        assert_eq!(
            missing[2].shown.note_text(),
            "needs its files · get DLSS below"
        );
        assert_eq!(missing[2].shown.brief, "no files");
        config.graphics.upscaling = Upscaling::Fsr(FsrMode::Quality);
        let hand = choices(Row::Upscaling, &config, fetched);
        assert_eq!(hand.len(), 7);
        let last = &hand[6];
        assert!(last.current && !last.honoured);
        assert_eq!(
            (last.shown.note_text().as_str(), last.shown.brief.as_str()),
            (NOT_YET, NOT_YET_BRIEF)
        );
    }

    /// The two-choice settings say briefly what each choice means; card
    /// memory offers auto and the card's sizes; the dark areas' share
    /// lists six values around the one set; the presets and textures,
    /// which this build cannot honour, list theirs unhonoured; a download
    /// offers none; and each setting names its default but a download.
    #[test]
    fn every_setting_lists_its_choices() {
        let pc = laptop();
        let config = config(PathBuf::from("home"));
        let at = here(&pc);
        let read = |row| read_out(&choices(row, &config, at));
        assert_eq!(
            read(Row::Display),
            [
                "*fullscreen | straight to the display",
                "window | the desktop around it"
            ]
        );
        assert_eq!(
            read(Row::Console),
            [
                "*Xbox Series X | 13.5 GiB of memory",
                "Xbox Series S | 7.6 GiB of memory · 1920x1080"
            ]
        );
        assert_eq!(
            read(Row::Warm),
            [
                "*built before play | play does not stall",
                "built while playing | play can stall"
            ]
        );
        assert_eq!(
            read(Row::CardMemory),
            ["*auto | 8 GB on this card", "6 GB | ", "7 GB | ", "8 GB | "]
        );
        assert_eq!(
            read(Row::DarkAreas),
            [
                "0.6 | ",
                "0.7 | ",
                "*0.8 | Ravana's default",
                "0.9 | ",
                "1.0 | ",
                "1.1 | "
            ]
        );
        let mut far = config.clone();
        far.graphics.dark_areas = Some(4.0);
        let top = read_out(&choices(Row::DarkAreas, &far, at));
        assert_eq!(top.first().map(String::as_str), Some("3.5 | "));
        assert_eq!(top.last().map(String::as_str), Some("*4.0 | "));
        let presets = choices(Row::Preset, &config, at);
        assert_eq!(
            read_out(&presets),
            [
                "*as the console | the game's own upscaler",
                "quality | DLSS Quality",
                "balanced | DLSS Balanced",
                "performance | DLSS Performance · textures on demand"
            ]
        );
        assert!(presets.iter().all(|choice| !choice.honoured));
        assert!(
            choices(Row::Textures, &config, at)
                .iter()
                .all(|choice| !choice.honoured)
        );
        assert_eq!(
            choices(Row::Get(Extra::Dlss), &config, at),
            Vec::<Choice>::new()
        );
        assert_eq!(read(Row::FrameRate).len(), 6);
        assert_eq!(read(Row::FrameGeneration).len(), 6);
        assert_eq!(read(Row::Output)[0], "*auto | 2560x1440 for this display");
        let words = |row| default_words(row, &config, at);
        assert_eq!(
            words(Row::Upscaling).as_deref(),
            Some("the game's own by default")
        );
        assert_eq!(
            words(Row::Preset).as_deref(),
            Some("as the console by default")
        );
        assert_eq!(words(Row::DarkAreas).as_deref(), Some("0.8 by default"));
        assert_eq!(
            words(Row::Warm).as_deref(),
            Some("built before play by default")
        );
        assert_eq!(words(Row::Get(Extra::Fsr)), None);
    }

    /// The settings with nothing chosen, Ravana's home in `home`.
    pub(crate) fn config(home: PathBuf) -> Config {
        Config {
            game_dir: None,
            game_from: None,
            home,
            source: None,
            console: Console::SeriesX,
            output: Output::Auto,
            graphics: Graphics::default(),
            display: DisplayMode::Fullscreen,
            frame_rate: FrameRate::Thirty,
            vrr: Vrr::Auto,
            warm: true,
        }
    }

    /// The laptop this was tested on: an 8 GB RTX 5070 and a 2560x1600
    /// panel at 240 Hz.
    pub(crate) fn laptop() -> Pc {
        Pc {
            card: Some(String::from("NVIDIA GeForce RTX 5070 Laptop GPU")),
            card_memory: 8 << 30,
            driver: Some(String::from("591.44")),
            display: Some((2560, 1600)),
            refresh: Some(240.0),
        }
    }

    /// `pc` with the build known and no download here.
    fn here(pc: &Pc) -> Here<'_> {
        Here {
            pc,
            known: true,
            kept: &[],
        }
    }

    /// A download reads ready with its release once its files are here,
    /// and otherwise what Enter fetches and about how much; the arrows
    /// change nothing on its row, reset passes it by, and it is listed
    /// under the settings in the order `ravana get` names them.
    #[test]
    fn downloads_read_what_is_here() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        let kept = [Extra::Fsr];
        let at = Here {
            kept: &kept,
            ..here(&pc)
        };
        let read = |row| {
            let read = shown(row, &config, at);
            let note = read.note_text();
            (read.value, note)
        };
        assert_eq!(
            read(Row::Get(Extra::Dlss)),
            (String::from("not here"), String::from("about 67 MB"))
        );
        assert_eq!(
            read(Row::Get(Extra::Fsr)),
            (String::from("ready"), String::from("AMD FSR SDK v2.4.0"))
        );
        assert_eq!(read(Row::Get(Extra::D3d12)).1, "about 3 MB");
        assert_eq!(
            Row::ALL[11..],
            Extra::ALL.map(Row::Get),
            "the downloads come last"
        );
        let before = config.clone();
        for row in Extra::ALL.map(Row::Get) {
            assert!(row.honoured());
            assert_eq!(step(row, &mut config, at, false), NONE, "{row:?}");
            assert_eq!(step(row, &mut config, at, true), NONE, "{row:?}");
        }
        assert_eq!(config, before);
        assert_eq!(reset(&mut config).len(), 9);
    }

    /// The presets read back from the three settings they set; any other
    /// mix reads custom, and the row says it is not in this build yet.
    #[test]
    fn presets_read_back() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        assert_eq!(Preset::of(&config), Some(Preset::Console));
        config.graphics.upscaling = Upscaling::Game;
        assert_eq!(Preset::of(&config), Some(Preset::Console));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Balanced);
        assert_eq!(Preset::of(&config), Some(Preset::Balanced));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Performance);
        config.graphics.texture_detail = TextureDetail::OnDemand;
        assert_eq!(Preset::of(&config), Some(Preset::Performance));
        config.graphics.frame_generation = FrameGeneration::Dlss2x;
        assert_eq!(Preset::of(&config), None);
        let read = shown(Row::Preset, &config, here(&pc));
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("custom", NOT_YET_BRIEF)
        );
        assert_eq!(step(Row::Preset, &mut config, here(&pc), false), NONE);
    }

    /// Settings at auto read as what they come to on this PC: the output
    /// for its display, textures and memory for its card; a Series S and
    /// a build Ravana does not know make their own output.
    #[test]
    fn auto_reads_for_this_pc() {
        let pc = laptop();
        let config = config(PathBuf::from("home"));
        let old = here(&pc);
        let note = |row| value(row, &config, old).note_text();
        assert_eq!(note(Row::Output), "2560x1440 for this display");
        assert_eq!(note(Row::Textures), "on demand on this 8 GB card");
        assert_eq!(note(Row::CardMemory), "8 GB on this card");
        assert_eq!(note(Row::DarkAreas), "Ravana's default");
        assert_eq!(shown(Row::DarkAreas, &config, old).value, "0.8");
        let big = Pc {
            card_memory: 16 << 30,
            display: None,
            ..laptop()
        };
        let desktop = here(&big);
        assert_eq!(
            value(Row::Textures, &config, desktop).note_text(),
            "all detail on this 16 GB card"
        );
        assert_eq!(
            shown(Row::Output, &config, desktop).note_text(),
            "3840x2160: no display was found"
        );
        let unknown = Here {
            known: false,
            ..old
        };
        assert!(
            shown(Row::Output, &config, unknown)
                .note_text()
                .ends_with("Ravana does not know this build")
        );
        let mut small = config.clone();
        small.console = Console::SeriesS;
        assert_eq!(shown(Row::Output, &small, old).value, "1920x1080");
    }

    /// What the runtime does not take yet reads so and never changes:
    /// frame generation and textures; DLSS upscaling, the frame rate, the
    /// dark areas' light and pipelines built before play are honoured, DLSS
    /// saying when its files are not here, and a borderless window, which
    /// this build's fullscreen already is, is shown as stored but not
    /// offered.
    #[test]
    fn honours_what_the_runtime_takes() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Quality);
        config.graphics.frame_generation = FrameGeneration::Dlss4x;
        config.display = DisplayMode::Borderless;
        let at = here(&pc);
        let upscaling = shown(Row::Upscaling, &config, at);
        assert_eq!(
            (upscaling.value.as_str(), upscaling.note_text().as_str()),
            ("DLSS Quality", "needs its files · get DLSS below")
        );
        let fetched = Here {
            kept: &[Extra::Dlss],
            ..at
        };
        assert_eq!(
            shown(Row::Upscaling, &config, fetched).note_text(),
            "1706x960 · 44% of the pixels"
        );
        let mut fsr = config.clone();
        fsr.graphics.upscaling = Upscaling::Fsr(FsrMode::Quality);
        assert_eq!(shown(Row::Upscaling, &fsr, at).note_text(), NOT_YET_BRIEF);
        let frames = shown(Row::FrameGeneration, &config, at);
        assert_eq!(frames.value, "DLSS 4x");
        assert_eq!(frames.note_text(), "");
        let mut fsr_frames = config.clone();
        fsr_frames.graphics.frame_generation = FrameGeneration::Fsr2x;
        assert_eq!(
            shown(Row::FrameGeneration, &fsr_frames, at).note_text(),
            NOT_YET_BRIEF
        );
        assert_eq!(
            shown(Row::FrameRate, &config, at).note_text(),
            "as the console"
        );
        assert_eq!(shown(Row::Textures, &config, at).note_text(), NOT_YET_BRIEF);
        assert_eq!(
            shown(Row::DarkAreas, &config, at).note_text(),
            "Ravana's default"
        );
        assert_eq!(shown(Row::Display, &config, at).note_text(), NOT_YET_BRIEF);
        assert!(Row::Warm.honoured());
        let warm = shown(Row::Warm, &config, at);
        assert_eq!(
            (warm.value.as_str(), warm.note_text().as_str()),
            ("built before play", "play does not stall")
        );
        let before = config.clone();
        assert_eq!(step(Row::Textures, &mut config, at, false), NONE);
        assert_eq!(config, before);
        let changes = step(Row::DarkAreas, &mut config, at, true);
        assert_eq!(changes[0].value.as_deref(), Some("0.7"));
        assert_eq!(config.graphics.dark_areas, Some(0.7));
        let changes = step(Row::DarkAreas, &mut config, at, false);
        assert_eq!(
            (changes[0].key, changes[0].value.as_deref()),
            ("dark_areas", None)
        );
        assert_eq!(config, before);
        let changes = step(Row::Warm, &mut config, at, false);
        assert_eq!(changes[0].value.as_deref(), Some("false"));
        step(Row::Warm, &mut config, at, true);
        assert_eq!(config, before);
        let changes = step(Row::Display, &mut config, at, false);
        assert_eq!(config.display, DisplayMode::Fullscreen);
        assert_eq!(changes[0].value, None);
        step(Row::Display, &mut config, at, false);
        assert_eq!(config.display, DisplayMode::Windowed);
        assert_eq!(step(Row::Display, &mut config, at, false), NONE);
        assert_eq!(
            step(Row::FrameRate, &mut config, at, false)[0]
                .value
                .as_deref(),
            Some("40")
        );
    }

    /// The frame-rate row steps along the ladder, 30, 40, 60, 90, 120 and
    /// unlimited, each written as `ravana.toml` takes it and shown with its
    /// note, on the laptop's 240 Hz panel 90 and unlimited wanting a
    /// variable refresh, and stops at unlimited; stepping back to 30 takes
    /// the key out.
    #[test]
    fn frame_rates_step_the_ladder() {
        let pc = laptop();
        let at = here(&pc);
        let mut config = config(PathBuf::from("home"));
        let mut written = Vec::new();
        while let Some(change) = step(Row::FrameRate, &mut config, at, false).pop() {
            let read = shown(Row::FrameRate, &config, at);
            let note = read.note_text();
            written.push((change.value, read.value, note));
        }
        let variable = "untested · wants variable refresh";
        let expected = [
            ("40", "40 a second", "untested"),
            ("60", "60 a second", "untested"),
            ("90", "90 a second", variable),
            ("120", "120 a second", "untested"),
            ("\"unlimited\"", "unlimited", variable),
        ];
        assert_eq!(written.len(), expected.len());
        for ((value, read, note), (want, words, says)) in written.iter().zip(expected) {
            assert_eq!(
                (value.as_deref(), read.as_str(), note.as_str()),
                (Some(want), words, says)
            );
        }
        assert_eq!(config.frame_rate, FrameRate::Unlimited);
        for _ in 0..4 {
            step(Row::FrameRate, &mut config, at, true);
        }
        let changes = step(Row::FrameRate, &mut config, at, true);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        let read = shown(Row::FrameRate, &config, at);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("30 a second", "as the console")
        );
    }

    /// A value at its default takes its key out; others are written; steps
    /// stop at the ends, card memory at the card's own.
    #[test]
    fn writes_only_what_was_chosen() {
        let pc = laptop();
        let old = here(&pc);
        let mut config = config(PathBuf::from("home"));
        let changes = step(Row::Warm, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("false"));
        assert_eq!((changes[0].table, changes[0].key), ("play", "warm"));
        let changes = step(Row::FrameRate, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("40"));
        let changes = step(Row::FrameRate, &mut config, old, true);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        let changes = step(Row::CardMemory, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("6"));
        step(Row::CardMemory, &mut config, old, false);
        step(Row::CardMemory, &mut config, old, false);
        assert_eq!(config.graphics.vram_limit, VramLimit::Gigabytes(8));
        assert_eq!(step(Row::CardMemory, &mut config, old, false), NONE);
        let changes = step(Row::Output, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("\"2160p\""));
        assert_eq!(step(Row::Console, &mut config, old, true), NONE);
    }

    /// Case 1 of spec 15, the file's part: `upscaling = "auto"` reads as the
    /// game's own, the default, so writing it back takes the key out; a
    /// mode is written by its key, and frame generation the same way.
    #[test]
    fn upscaling_keys_leave_at_the_default() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(&file, "[graphics]\nupscaling = \"auto\"\n").unwrap();
        let mut config = Config::load(&ConfigOverrides {
            config_file: Some(file),
            home: Some(folder.path().to_path_buf()),
            ..ConfigOverrides::default()
        })
        .unwrap();
        assert_eq!(config.graphics.upscaling, Upscaling::Game);
        let cleared = writes(Row::Upscaling, &config);
        assert_eq!(
            (cleared[0].key, cleared[0].value.as_deref()),
            ("upscaling", None)
        );
        config.graphics.upscaling = Upscaling::Fsr(FsrMode::Balanced);
        assert_eq!(
            writes(Row::Upscaling, &config)[0].value.as_deref(),
            Some("\"fsr-balanced\"")
        );
        assert_eq!(
            writes(Row::FrameGeneration, &config)[0].value.as_deref(),
            None
        );
        config.graphics.frame_generation = FrameGeneration::Dlss3x;
        assert_eq!(
            writes(Row::FrameGeneration, &config)[0].value.as_deref(),
            Some("\"dlss-3x\"")
        );
    }

    /// Reset puts back what this build honours, the dark areas' light,
    /// frame generation and pipelines built before play among them, and
    /// keeps the rest as the file holds it.
    #[test]
    fn reset_keeps_what_this_build_lacks() {
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Quality);
        config.graphics.frame_generation = FrameGeneration::Dlss4x;
        config.graphics.texture_detail = TextureDetail::All;
        config.graphics.dark_areas = Some(1.2);
        config.frame_rate = FrameRate::Sixty;
        config.console = Console::SeriesS;
        config.warm = false;
        let cleared = reset(&mut config);
        assert!(cleared.iter().all(|change| change.value.is_none()));
        assert_eq!(cleared.len(), 9);
        assert_eq!(config.graphics.dark_areas, None);
        assert_eq!(config.graphics.upscaling, Upscaling::Game);
        assert_eq!(config.graphics.frame_generation, FrameGeneration::Off);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        assert_eq!(config.graphics.texture_detail, TextureDetail::All);
        assert_eq!(config.console, Console::SeriesX);
        assert!(config.warm);
        assert!(cleared.iter().any(|change| change.key == "warm"));
    }

    /// Every change the screen makes, written to `ravana.toml` and read
    /// again as Ravana reads it at a start, gives the settings shown.
    #[test]
    fn toml_writes_round_trip() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(
            &file,
            "# mine\n[graphics]\nframe_generation = \"dlss-4x\"\n",
        )
        .unwrap();
        let pc = laptop();
        let mut config = config(folder.path().to_path_buf());
        config.graphics.frame_generation = FrameGeneration::Dlss4x;
        let steps = [
            (Row::Display, false),
            (Row::Output, false),
            (Row::CardMemory, false),
            (Row::FrameRate, false),
            (Row::FrameRate, false),
            (Row::Warm, false),
        ];
        for (row, back) in steps {
            let changes = step(row, &mut config, here(&pc), back);
            assert!(!changes.is_empty(), "{row:?}");
            ravana_core::settings::save(&file, &changes, None).unwrap();
        }
        let read = Config::load(&ConfigOverrides {
            config_file: Some(file.clone()),
            home: Some(folder.path().to_path_buf()),
            ..ConfigOverrides::default()
        })
        .unwrap();
        assert_eq!(read.display, DisplayMode::Windowed);
        assert_eq!(read.frame_rate, FrameRate::Sixty);
        assert!(!read.warm);
        assert_eq!(read.graphics, config.graphics);
        if std::env::var_os("RAVANA_OUTPUT").is_none() {
            assert_eq!(read.output, Output::P2160);
        }
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("# mine\n")
        );
        let cleared = reset(&mut config);
        ravana_core::settings::save(&file, &cleared, None).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("frame_generation"), "{text}");
        assert!(!text.contains("frame_rate"), "{text}");
        assert!(!text.contains("vram_limit"), "{text}");
    }
}
