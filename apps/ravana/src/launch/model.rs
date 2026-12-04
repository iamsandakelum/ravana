//! What the launch screen shows and changes: the settings in the order the
//! screen lists them, the presets that set several at once, what each value
//! reads as on this PC, what each setting does, which settings the runtime
//! a start uses honours, and the lines of `ravana.toml` a change writes. A
//! value at its default takes its key out of the file, so the file only
//! ever holds what was chosen. A setting this build cannot honour yet is
//! shown as the file holds it, and is never changed or cleared here.

use ravana_core::display::{DisplayMode, FrameRate};
use ravana_core::graphics::{
    DARK_AREAS_MOST, DlssMode, FrameGeneration, TextureDetail, Upscaling, VRAM_LIMIT_LEAST,
    VRAM_LIMIT_MOST, VramLimit,
};
use ravana_core::settings::{Change, quoted};
use ravana_core::{Config, Console, Output};
use ravana_loader::Runtime;

use crate::pc::Pc;

/// What a setting this build cannot honour yet reads, in place of what it
/// comes to.
pub(crate) const NOT_YET: &str = "not in this build yet";

/// The share of the light estimate dark areas get when `dark_areas` is not
/// set, as the game's process takes it.
pub(crate) const DARK_AREAS_DEFAULT: f32 = 0.8;

/// How far one step moves the dark areas' share.
const DARK_AREAS_STEP: f32 = 0.1;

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
}

impl Row {
    /// Every row, top to bottom.
    pub(crate) const ALL: [Self; 11] = [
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
                "How often the game makes a frame. It was made for 30; faster rates are untested and can change how it plays."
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
        }
    }

    /// Whether a start on `runtime` honours the setting: no runtime has
    /// DLSS yet, so neither its settings nor the presets built on them
    /// count; only the fresh runtime takes the frame rate, only the other
    /// one textures and the dark areas' light, and both build pipelines
    /// before play, the fresh one from its book of those the game made.
    pub(crate) const fn honoured(self, runtime: Runtime) -> bool {
        match self {
            Self::Preset | Self::Upscaling | Self::FrameGeneration => false,
            Self::FrameRate => matches!(runtime, Runtime::Fresh),
            Self::Textures | Self::DarkAreas => matches!(runtime, Runtime::Old),
            Self::Display | Self::Output | Self::CardMemory | Self::Console | Self::Warm => true,
        }
    }
}

/// Settings chosen together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preset {
    /// What suits this PC: every setting at auto.
    Recommended,
    /// The console's own upscaler.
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
    const ALL: [Self; 5] = [
        Self::Recommended,
        Self::Console,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
    ];

    /// Its name on the screen.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Recommended => "recommended",
            Self::Console => "as the console",
            Self::Quality => "quality",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
        }
    }

    /// Its upscaling, frame generation and textures.
    const fn values(self) -> (Upscaling, FrameGeneration, TextureDetail) {
        match self {
            Self::Recommended => (Upscaling::Auto, FrameGeneration::Off, TextureDetail::Auto),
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
    /// The runtime a start uses.
    pub(crate) runtime: Runtime,
    /// Whether Ravana knows the game's build; taken as known until it is
    /// read.
    pub(crate) known: bool,
}

/// A value as the screen shows it, and a quiet note on the right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The value.
    pub(crate) value: String,
    /// What it comes to or why, quietly; empty for none.
    pub(crate) note: String,
}

impl Shown {
    /// `value` with `note`.
    fn new(value: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            note: note.into(),
        }
    }
}

/// `upscaling` in words.
fn upscaling_words(upscaling: Upscaling) -> String {
    match upscaling {
        Upscaling::Auto => String::from("auto"),
        Upscaling::Game => String::from("the game's own"),
        Upscaling::Dlss(DlssMode::Dlaa) => String::from("DLAA"),
        Upscaling::Dlss(mode) => format!("DLSS {}", mode.name()),
    }
}

/// `frames` in words.
fn frames_words(frames: FrameGeneration) -> String {
    match frames {
        FrameGeneration::Off => String::from("off"),
        setting => format!("{} frames shown for each drawn", setting.key()),
    }
}

/// How `row` reads with `config` where `here` says: what this build cannot
/// honour yet reads so in place of its note.
pub(crate) fn shown(row: Row, config: &Config, here: Here<'_>) -> Shown {
    let mut shown = value(row, config, here);
    if !row.honoured(here.runtime) {
        NOT_YET.clone_into(&mut shown.note);
    }
    shown
}

/// How `row`'s value reads with `config` where `here` says, and what it
/// comes to there.
fn value(row: Row, config: &Config, here: Here<'_>) -> Shown {
    let graphics = &config.graphics;
    let pc = here.pc;
    match row {
        Row::Preset => match Preset::of(config) {
            Some(preset) => Shown::new(preset.name(), ""),
            None => Shown::new("custom", "the settings below"),
        },
        Row::Upscaling => Shown::new(upscaling_words(graphics.upscaling), ""),
        Row::FrameGeneration => Shown::new(frames_words(graphics.frame_generation), ""),
        Row::FrameRate => match config.frame_rate {
            FrameRate::Thirty => Shown::new("30 a second", "as the console"),
            FrameRate::Unlimited => Shown::new("unlimited", "untested"),
            rate => Shown::new(format!("{} a second", rate.key()), "untested"),
        },
        Row::Display => match config.display {
            DisplayMode::Fullscreen => Shown::new("fullscreen", ""),
            DisplayMode::Borderless => Shown::new("borderless window", NOT_YET),
            DisplayMode::Windowed => Shown::new("window", ""),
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
            None => Shown::new(format!("{DARK_AREAS_DEFAULT:.1}"), "Ravana's default"),
            Some(share) if share <= 0.0 => Shown::new("0.0", "the game's own light only"),
            Some(share) => Shown::new(format!("{share:.1}"), ""),
        },
        Row::Console => Shown::new(config.console.name(), ""),
        Row::Warm => {
            if config.warm {
                Shown::new("built before play", "")
            } else {
                Shown::new("built while playing", "play can stall")
            }
        }
    }
}

/// How the output reads, as a start makes it: a Series S and a build Ravana
/// does not know make their own; auto follows the main display.
fn output(config: &Config, here: Here<'_>) -> Shown {
    if config.console == Console::SeriesS {
        return Shown::new("1920x1080", "the Series S makes its own");
    }
    let setting = match config.output {
        Output::Auto => String::from("auto"),
        output => size_words(output),
    };
    if !here.known {
        return Shown::new(
            setting,
            "3840x2160, the game's own: Ravana does not know this build",
        );
    }
    match (config.output, here.pc.display) {
        (Output::Auto, Some(_)) => Shown::new(
            setting,
            format!(
                "{} for this display",
                size_words(config.output.resolve(here.pc.display))
            ),
        ),
        (Output::Auto, None) => Shown::new(setting, "3840x2160: no display was found"),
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

/// Moves `row` of `config` one value on, or back when `back`, where `here`
/// says; the changes to write, empty when the value stayed, as it does for
/// a setting this build cannot honour yet.
pub(crate) fn step(row: Row, config: &mut Config, here: Here<'_>, back: bool) -> Vec<Change> {
    if !row.honoured(here.runtime) {
        return Vec::new();
    }
    let graphics = &mut config.graphics;
    let moved = match row {
        Row::Preset | Row::Upscaling | Row::FrameGeneration => false,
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
            let now = graphics.dark_areas.unwrap_or(DARK_AREAS_DEFAULT);
            let shifted = if back {
                now - DARK_AREAS_STEP
            } else {
                now + DARK_AREAS_STEP
            };
            let next = ((shifted * 10.0).round() / 10.0).clamp(0.0, DARK_AREAS_MOST);
            let changed = (next - now).abs() >= f32::EPSILON;
            if changed {
                graphics.dark_areas =
                    ((next - DARK_AREAS_DEFAULT).abs() > f32::EPSILON).then_some(next);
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

/// Every setting of `config` a start on `runtime` honours put back to its
/// default, the others kept as they are: the changes to write.
pub(crate) fn reset(config: &mut Config, runtime: Runtime) -> Vec<Change> {
    let rows: Vec<Row> = Row::ALL
        .into_iter()
        .filter(|row| row.honoured(runtime))
        .collect();
    for &row in &rows {
        match row {
            Row::Preset | Row::Upscaling | Row::FrameGeneration => {}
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
/// the default, set otherwise. Neither a preset nor a setting no runtime
/// takes yet stores anything here.
fn writes(row: Row, config: &Config) -> Vec<Change> {
    let graphics = &config.graphics;
    let change = match row {
        Row::Preset | Row::Upscaling | Row::FrameGeneration => return Vec::new(),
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

    use ravana_core::display::{DisplayMode, FrameRate};
    use ravana_core::graphics::{
        DlssMode, FrameGeneration, Graphics, TextureDetail, Upscaling, VramLimit,
    };
    use ravana_core::settings::Change;
    use ravana_core::{Config, ConfigOverrides, Console, Output};
    use ravana_loader::Runtime;

    use super::{Here, NOT_YET, Preset, Row, reset, shown, step};
    use crate::pc::Pc;

    /// No change to write.
    const NONE: Vec<Change> = Vec::new();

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

    /// `pc` with a start on `runtime`, the build known.
    fn here(pc: &Pc, runtime: Runtime) -> Here<'_> {
        Here {
            pc,
            runtime,
            known: true,
        }
    }

    /// The presets read back from the three settings they set; any other
    /// mix reads custom, and the row says it is not in this build yet.
    #[test]
    fn presets_read_back() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        assert_eq!(Preset::of(&config), Some(Preset::Recommended));
        config.graphics.upscaling = Upscaling::Game;
        assert_eq!(Preset::of(&config), Some(Preset::Console));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Balanced);
        assert_eq!(Preset::of(&config), Some(Preset::Balanced));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Performance);
        config.graphics.texture_detail = TextureDetail::OnDemand;
        assert_eq!(Preset::of(&config), Some(Preset::Performance));
        config.graphics.frame_generation = FrameGeneration::Double;
        assert_eq!(Preset::of(&config), None);
        let read = shown(Row::Preset, &config, here(&pc, Runtime::Old));
        assert_eq!(
            (read.value.as_str(), read.note.as_str()),
            ("custom", NOT_YET)
        );
        assert_eq!(
            step(Row::Preset, &mut config, here(&pc, Runtime::Old), false),
            NONE
        );
    }

    /// Settings at auto read as what they come to on this PC: the output
    /// for its display, textures and memory for its card; a Series S and
    /// a build Ravana does not know make their own output.
    #[test]
    fn auto_reads_for_this_pc() {
        let pc = laptop();
        let config = config(PathBuf::from("home"));
        let old = here(&pc, Runtime::Old);
        let note = |row| shown(row, &config, old).note;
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
        let desktop = here(&big, Runtime::Old);
        assert_eq!(
            shown(Row::Textures, &config, desktop).note,
            "all detail on this 16 GB card"
        );
        assert_eq!(
            shown(Row::Output, &config, desktop).note,
            "3840x2160: no display was found"
        );
        let unknown = Here {
            known: false,
            ..old
        };
        assert!(
            shown(Row::Output, &config, unknown)
                .note
                .ends_with("Ravana does not know this build")
        );
        let mut small = config.clone();
        small.console = Console::SeriesS;
        assert_eq!(shown(Row::Output, &small, old).value, "1920x1080");
    }

    /// What no runtime takes yet reads so and never changes; the frame
    /// rate is honoured only on the fresh runtime, textures and dark areas
    /// only on the other, pipelines built before play on both, and a
    /// borderless window, which this build's fullscreen already is, is shown
    /// as stored but not offered.
    #[test]
    fn honours_what_the_runtime_takes() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Quality);
        config.graphics.frame_generation = FrameGeneration::Quadruple;
        config.display = DisplayMode::Borderless;
        let old = here(&pc, Runtime::Old);
        let fresh = here(&pc, Runtime::Fresh);
        let upscaling = shown(Row::Upscaling, &config, old);
        assert_eq!(
            (upscaling.value.as_str(), upscaling.note.as_str()),
            ("DLSS Quality", NOT_YET)
        );
        let frames = shown(Row::FrameGeneration, &config, fresh);
        assert_eq!(frames.value, "4 frames shown for each drawn");
        assert_eq!(frames.note, NOT_YET);
        assert_eq!(shown(Row::FrameRate, &config, old).note, NOT_YET);
        assert_eq!(shown(Row::FrameRate, &config, fresh).note, "as the console");
        assert_eq!(shown(Row::Textures, &config, fresh).note, NOT_YET);
        assert_eq!(shown(Row::DarkAreas, &config, fresh).note, NOT_YET);
        assert_eq!(shown(Row::Display, &config, old).note, NOT_YET);
        assert!(Row::Warm.honoured(Runtime::Old));
        assert!(Row::Warm.honoured(Runtime::Fresh));
        assert_eq!(shown(Row::Warm, &config, old).note, "");
        let warm = shown(Row::Warm, &config, fresh);
        assert_eq!(
            (warm.value.as_str(), warm.note.as_str()),
            ("built before play", "")
        );
        let before = config.clone();
        for row in [Row::Upscaling, Row::FrameGeneration, Row::FrameRate] {
            assert_eq!(step(row, &mut config, old, false), NONE, "{row:?}");
        }
        assert_eq!(step(Row::Textures, &mut config, fresh, false), NONE);
        assert_eq!(config, before);
        let changes = step(Row::Warm, &mut config, fresh, false);
        assert_eq!(changes[0].value.as_deref(), Some("false"));
        step(Row::Warm, &mut config, fresh, true);
        assert_eq!(config, before);
        let changes = step(Row::Display, &mut config, old, false);
        assert_eq!(config.display, DisplayMode::Fullscreen);
        assert_eq!(changes[0].value, None);
        step(Row::Display, &mut config, old, false);
        assert_eq!(config.display, DisplayMode::Windowed);
        assert_eq!(step(Row::Display, &mut config, old, false), NONE);
        assert_eq!(
            step(Row::FrameRate, &mut config, fresh, false)[0]
                .value
                .as_deref(),
            Some("40")
        );
    }

    /// A value at its default takes its key out; others are written; steps
    /// stop at the ends, card memory at the card's own.
    #[test]
    fn writes_only_what_was_chosen() {
        let pc = laptop();
        let old = here(&pc, Runtime::Old);
        let mut config = config(PathBuf::from("home"));
        let changes = step(Row::Warm, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("false"));
        assert_eq!((changes[0].table, changes[0].key), ("play", "warm"));
        let changes = step(Row::DarkAreas, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("0.9"));
        step(Row::DarkAreas, &mut config, old, true);
        assert_eq!(config.graphics.dark_areas, None);
        let changes = step(Row::CardMemory, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("6"));
        step(Row::CardMemory, &mut config, old, false);
        step(Row::CardMemory, &mut config, old, false);
        assert_eq!(config.graphics.vram_limit, VramLimit::Gigabytes(8));
        assert_eq!(step(Row::CardMemory, &mut config, old, false), NONE);
        let changes = step(Row::Output, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("\"2160p\""));
        assert_eq!(step(Row::Console, &mut config, old, true), NONE);
        let changes = step(Row::Textures, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("\"all\""));
    }

    /// Reset puts back what this build honours and keeps the rest as the
    /// file holds it, pipelines built before play put back on both
    /// runtimes.
    #[test]
    fn reset_keeps_what_this_build_lacks() {
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Quality);
        config.graphics.texture_detail = TextureDetail::All;
        config.frame_rate = FrameRate::Sixty;
        config.console = Console::SeriesS;
        config.warm = false;
        let cleared = reset(&mut config, Runtime::Old);
        assert!(cleared.iter().all(|change| change.value.is_none()));
        assert_eq!(cleared.len(), 7);
        assert_eq!(
            config.graphics.upscaling,
            Upscaling::Dlss(DlssMode::Quality)
        );
        assert_eq!(config.frame_rate, FrameRate::Sixty);
        assert_eq!(config.graphics.texture_detail, TextureDetail::Auto);
        assert_eq!(config.console, Console::SeriesX);
        assert!(config.warm);
        config.warm = false;
        config.graphics.texture_detail = TextureDetail::All;
        let fresh = reset(&mut config, Runtime::Fresh);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        assert!(config.warm);
        assert_eq!(config.graphics.texture_detail, TextureDetail::All);
        assert_eq!(fresh.len(), 6);
        assert!(fresh.iter().any(|change| change.key == "warm"));
    }

    /// Every change the screen makes, written to `ravana.toml` and read
    /// again as Ravana reads it at a start, gives the settings shown.
    #[test]
    fn toml_writes_round_trip() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(&file, "# mine\n[graphics]\nupscaling = \"dlss-quality\"\n").unwrap();
        let pc = laptop();
        let mut config = config(folder.path().to_path_buf());
        config.graphics.upscaling = Upscaling::Dlss(DlssMode::Quality);
        let steps = [
            (Row::Display, Runtime::Old, false),
            (Row::Output, Runtime::Old, false),
            (Row::Textures, Runtime::Old, false),
            (Row::CardMemory, Runtime::Old, false),
            (Row::DarkAreas, Runtime::Old, true),
            (Row::DarkAreas, Runtime::Old, true),
            (Row::FrameRate, Runtime::Fresh, false),
            (Row::FrameRate, Runtime::Fresh, false),
            (Row::Warm, Runtime::Old, false),
        ];
        for (row, runtime, back) in steps {
            let changes = step(row, &mut config, here(&pc, runtime), back);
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
        assert_eq!(read.graphics.dark_areas, Some(0.6));
        if std::env::var_os("RAVANA_OUTPUT").is_none() {
            assert_eq!(read.output, Output::P2160);
        }
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("# mine\n")
        );
        let cleared = reset(&mut config, Runtime::Old);
        ravana_core::settings::save(&file, &cleared, None).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("upscaling = \"dlss-quality\""), "{text}");
        assert!(text.contains("frame_rate = 60"), "{text}");
        assert!(!text.contains("vram_limit"), "{text}");
    }
}
