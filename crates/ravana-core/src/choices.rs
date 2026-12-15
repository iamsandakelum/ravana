//! Ravana's own settings as a screen offers them, one source for the
//! launch screen and the menu in the game: the settings in the order they
//! are listed, the presets that set several at once, what each value reads
//! as for a PC, every value a setting offers with what it would come to,
//! what each setting does and is by default, which settings a start
//! honours, stepping a setting through its values or putting them all back,
//! and the lines of `ravana.toml` a change writes. A value at its default
//! takes its key out of the file, so the file only ever holds what was
//! chosen; a setting a start cannot honour yet is shown as the file holds
//! it and never changed here. A setting handed in with values of its own,
//! as the game's own settings come from the table of the build that holds
//! them, is listed, read and stepped the same way.

use crate::display::{DisplayMode, FrameRate};
use crate::graphics::{
    CardFacts, DARK_AREAS_MOST, DARK_AREAS_UNSET, DetailRuns, DlssMode, DlssModel, FrameGeneration,
    FrameKind, FsrMode, RayTracing, RtxSeries, SERIES_S_OUTPUT, SHARPENING_AUTO, Sharpening,
    TextureDetail, Upscaling, VRAM_LIMIT_LEAST, VRAM_LIMIT_MOST, VramLimit, auto_model,
    auto_upscaling, card_levels, render_grid, s_scene_shared,
};
use crate::monitor::{Mode, Monitor, Resolution, Wanted, resolve};
use crate::output::{Hud, same_shape};
use crate::panel;
use crate::routes::{self, Route, Routes};
use crate::settings::{Change, quoted};
use crate::{Config, Console, Output};

/// What a setting a start cannot honour yet reads, in place of what it
/// comes to.
const NOT_YET: &str = "not in this build yet";

/// [`NOT_YET`] made short, for a list of settings.
const NOT_YET_BRIEF: &str = "not yet";

/// What a setting reads where the game's rays bring the light it would stand
/// in for, in place of what it comes to.
const RAYS_ONLY: &str = "only with ray tracing off";

/// [`RAYS_ONLY`] made short, for a list of settings.
const RAYS_ONLY_BRIEF: &str = "not with ray tracing";

/// What a setting that takes hold only in full screen reads while the game
/// is in a window, in place of what it comes to.
const FULL_SCREEN_ONLY: &str = "only in full screen";

/// [`FULL_SCREEN_ONLY`] made short, for a list of settings.
const FULL_SCREEN_ONLY_BRIEF: &str = "full screen only";

/// What the HUD's setting reads on a 16:9 output, where both of its values
/// are the same, in place of what it comes to.
const SIXTEEN_NINE_SAME: &str = "the same on a 16:9 output";

/// [`SIXTEEN_NINE_SAME`] made short, for a list of settings.
const SIXTEEN_NINE_SAME_BRIEF: &str = "same at 16:9";

/// What the value the game gives a setting on its own reads, while it is
/// not known.
const GAME_OWN: &str = "the game's own";

/// What the game's own value is noted as while it is not known.
const NOT_KNOWN: &str = "not known yet";

/// What a value the console uses is noted as.
const CONSOLE: &str = "console";

/// How far one step moves the dark areas' share.
const DARK_AREAS_STEP: f32 = 0.1;

/// The sharpenings offered, in the order the arrows step through them:
/// Ravana's choice, off, then four strengths to NVIDIA's strongest.
const SHARPENINGS: [Sharpening; 6] = [
    Sharpening::Auto,
    Sharpening::Strength(0.0),
    Sharpening::Strength(0.25),
    Sharpening::Strength(0.5),
    Sharpening::Strength(0.75),
    Sharpening::Strength(1.0),
];

/// The values listed of a setting that offers many, around the one set.
const WINDOW: usize = 6;

/// One of Ravana's own settings, in the order a screen lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    /// A preset: several settings at once.
    Preset,
    /// How the picture is brought to the output's size.
    Upscaling,
    /// The model DLSS rebuilds the picture with.
    DlssModel,
    /// How much NVIDIA's NIS sharpens the picture DLSS makes.
    Sharpening,
    /// Frames DLSS makes between the game's.
    FrameGeneration,
    /// How the game's traced light, reflections and shadows are made.
    RayTracing,
    /// How often the game makes a frame.
    FrameRate,
    /// How the window is shown.
    Display,
    /// The monitor the game goes on.
    Monitor,
    /// The mode's size asked of that monitor.
    Resolution,
    /// The refresh rate asked of that monitor.
    RefreshRate,
    /// The size of the picture the game makes.
    Output,
    /// Where the menus and HUD go on an output of another shape than 16:9.
    Hud,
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

impl Setting {
    /// Every setting, top to bottom.
    pub const ALL: [Self; 18] = [
        Self::Preset,
        Self::Upscaling,
        Self::DlssModel,
        Self::Sharpening,
        Self::FrameGeneration,
        Self::RayTracing,
        Self::FrameRate,
        Self::Display,
        Self::Monitor,
        Self::Resolution,
        Self::RefreshRate,
        Self::Output,
        Self::Hud,
        Self::Textures,
        Self::CardMemory,
        Self::DarkAreas,
        Self::Console,
        Self::Warm,
    ];

    /// The setting's name on a screen.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Preset => "preset",
            Self::Upscaling => "upscaling",
            Self::DlssModel => "DLSS model",
            Self::Sharpening => "sharpening",
            Self::FrameGeneration => "frame generation",
            Self::RayTracing => "ray tracing",
            Self::FrameRate => "frame rate",
            Self::Display => "display",
            Self::Monitor => "monitor",
            Self::Resolution => "resolution",
            Self::RefreshRate => "refresh rate",
            Self::Output => "output",
            Self::Hud => "HUD and menus",
            Self::Textures => "textures",
            Self::CardMemory => "card memory",
            Self::DarkAreas => "dark areas",
            Self::Console => "console",
            Self::Warm => "pipelines",
        }
    }

    /// What the setting does, in a sentence or two.
    pub const fn about(self) -> &'static str {
        match self {
            Self::Preset => {
                "Sets upscaling, frame generation and textures together. Change any of them and the preset reads custom."
            }
            Self::Upscaling => {
                "DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size; the game's own upscaler is the one the console uses."
            }
            Self::DlssModel => {
                "The model DLSS rebuilds the picture with; each says what it suits. Auto picks M on RTX 40 and 50 cards and DLSS's own on RTX 20 and 30, where M costs more."
            }
            Self::Sharpening => {
                "NVIDIA Image Scaling sharpens DLSS's picture; higher brings out more detail. Auto leaves it unsharpened, like the console's upscaler."
            }
            Self::FrameGeneration => {
                "DLSS or AMD FSR shows extra frames between the ones the game draws: smoother motion, slightly later response. DLSS's pause without focus."
            }
            Self::RayTracing => {
                "The game's traced light, reflections and shadows. DXR hardware acceleration traces the game's own rays on the RT cores; the shader cores, slowly. Off is an approximation: places such as underwater can look wrong."
            }
            Self::FrameRate => {
                "How often the game makes a frame; it was made for 30. Faster rates, up to 120 and unlimited, are untested and can change how it plays."
            }
            Self::Display => {
                "Fullscreen sends frames straight to the display, so a laptop's panel can switch to the graphics card. A window keeps the desktop around the game."
            }
            Self::Monitor => {
                "The monitor the game goes on. Auto is Windows' main display, where the game also goes while the monitor set is not connected."
            }
            Self::Resolution => {
                "The monitor's mode in full screen, or the window's size. Auto keeps the desktop's; a mode belongs to the monitor it was chosen for."
            }
            Self::RefreshRate => {
                "How often the monitor refreshes in full screen. A multiple of 30 shows each frame evenly; other rates want variable refresh."
            }
            Self::Output => {
                "The size of the picture the game makes. Auto takes the display's own size and shape, within 3840x2160's pixels."
            }
            Self::Hud => {
                "Wide lays the radar, the money and the menus out to the picture's own edges on a wider or taller output; 16:9 keeps them in the middle at the console's shape while the view stays wide."
            }
            Self::Textures => {
                "Auto is the best way to get the console experience: full texture detail, kept on demand below 12 GB. Larp mode reduces texture quality by your GPU's memory, as other builds do."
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

    /// Whether a start honours the setting: the runtime takes DLSS
    /// upscaling with its model, NIS's sharpening of its picture and DLSS's
    /// frame generation with it, AMD FSR's upscaling and frame generation,
    /// ray tracing off, on the shader cores or on the RT cores, the
    /// textures' setting through the game's band choice of streamed
    /// textures, and the presets through the three settings each sets; dark
    /// areas get the share of the light estimate asked for, and pipelines
    /// are built before play from the book of those the game made.
    pub const fn honoured(self) -> bool {
        match self {
            Self::Preset
            | Self::Sharpening
            | Self::Textures
            | Self::FrameGeneration
            | Self::RayTracing
            | Self::Upscaling
            | Self::DlssModel
            | Self::FrameRate
            | Self::Display
            | Self::Monitor
            | Self::Resolution
            | Self::RefreshRate
            | Self::Output
            | Self::Hud
            | Self::CardMemory
            | Self::DarkAreas
            | Self::Console
            | Self::Warm => true,
        }
    }
}

/// Settings chosen together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// As the console: the game's own upscaler, what Ravana starts with.
    Console,
    /// Quality: DLSS's on an RTX card, AMD FSR's on any other card.
    Quality,
    /// Balanced: DLSS's on an RTX card, AMD FSR's on any other card.
    Balanced,
    /// Performance: DLSS's on an RTX card, AMD FSR's on any other card;
    /// textures on demand.
    Performance,
}

impl Preset {
    /// Every preset, in the order offered.
    pub const ALL: [Self; 4] = [
        Self::Console,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
    ];

    /// Its name on a screen.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Console => "as the console",
            Self::Quality => "quality",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
        }
    }

    /// What it sets on an RTX card, `rtx`, or on any other card, in parts.
    fn sets(self, rtx: bool) -> Vec<String> {
        let upscaler = upscaling_words(self.values(rtx).0);
        match self {
            Self::Console => vec![String::from("the game's own upscaler")],
            Self::Quality | Self::Balanced => vec![upscaler],
            Self::Performance => vec![upscaler, String::from("textures on demand")],
        }
    }

    /// `config` with the preset's settings for an RTX card, `rtx`, or for
    /// any other card.
    fn set(self, config: &mut Config, rtx: bool) {
        let (upscaling, frames, textures) = self.values(rtx);
        config.graphics.upscaling = Some(upscaling);
        config.graphics.frame_generation = frames;
        config.graphics.texture_detail = textures;
    }

    /// Its upscaling, frame generation and textures, the upscaling in
    /// DLSS's tier on an RTX card, `rtx`, and in AMD FSR's on any other
    /// card, where DLSS cannot run.
    const fn values(self, rtx: bool) -> (Upscaling, FrameGeneration, TextureDetail) {
        let (dlss, fsr, textures) = match self {
            Self::Console => return (Upscaling::Game, FrameGeneration::Off, TextureDetail::Auto),
            Self::Quality => (DlssMode::Quality, FsrMode::Quality, TextureDetail::Auto),
            Self::Balanced => (DlssMode::Balanced, FsrMode::Balanced, TextureDetail::Auto),
            Self::Performance => (
                DlssMode::Performance,
                FsrMode::Performance,
                TextureDetail::OnDemand,
            ),
        };
        let upscaling = if rtx {
            Upscaling::Dlss(dlss)
        } else {
            Upscaling::Fsr(fsr)
        };
        (upscaling, FrameGeneration::Off, textures)
    }

    /// The preset `config` comes to against `context`, the upscaling left
    /// to Ravana read as what it chooses there and the textures as what
    /// they come to on this card; `None` when it comes to none.
    pub fn of(config: &Config, context: Context<'_>) -> Option<Self> {
        let graphics = &config.graphics;
        let textures = |detail: TextureDetail| context.texture_runs(detail);
        let now = (
            graphics.upscaling_runs(context.card_facts()),
            graphics.frame_generation,
            textures(graphics.texture_detail),
        );
        Self::ALL.into_iter().find(|preset| {
            let (upscaling, frames, detail) = preset.values(context.series.rtx());
            (upscaling, frames, textures(detail)) == now
        })
    }
}

/// What the settings' values are read against: the PC's main display, its
/// monitors and card, the card's RTX series and whether it is an AMD card,
/// whether hardware-accelerated GPU scheduling is off on it, the game's
/// build, whether its ray-tracing structures are built and whether DLSS's
/// and AMD FSR's files are here.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the PC, the build and the files here"
)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Context<'a> {
    /// The main display's size in pixels, when known, for where no monitor
    /// is.
    pub display: Option<(u32, u32)>,
    /// The main display's refresh rate in hertz, when known, for where no
    /// monitor is.
    pub refresh: Option<f64>,
    /// Every monitor on the desktop, the main one first; none when they are
    /// not known.
    pub monitors: &'a [Monitor],
    /// The locally unique id of the graphics card the game draws on, which
    /// the monitors it drives carry, when known.
    pub card: Option<u64>,
    /// The routes frames took to the monitors at their last full-screen
    /// starts, as the game's process kept them; none when not read.
    pub routes: Option<&'a Routes>,
    /// The graphics card's own memory in bytes; zero when not known.
    pub card_memory: u64,
    /// The card's RTX series, which DLSS and its frame generation follow.
    pub series: RtxSeries,
    /// Whether the card is an AMD card, which Ravana's choice of upscaling
    /// takes AMD FSR on.
    pub amd: bool,
    /// Whether hardware-accelerated GPU scheduling, which DLSS's frames
    /// need, is not in effect on the card: off, or turned on and waiting
    /// for the PC to restart; false where it is on or not known.
    pub scheduling_off: bool,
    /// Whether Ravana knows the game's build.
    pub known: bool,
    /// Whether the game's ray-tracing structures are built, so its own rays
    /// on the shader cores find what the fill light would stand in for.
    pub structures: bool,
    /// Whether DLSS's files are here, so DLSS can run.
    pub dlss: bool,
    /// Whether AMD FSR's files are here, so FSR can run.
    pub fsr: bool,
}

impl Context<'_> {
    /// The card's memory in whole gigabytes, as cards are sold; `None`
    /// when not known.
    pub fn card_gigabytes(&self) -> Option<u64> {
        card_gigabytes(self.card_memory)
    }

    /// What the upscaling left to Ravana is chosen by here.
    pub const fn card_facts(&self) -> CardFacts {
        CardFacts {
            series: self.series,
            amd: self.amd,
            memory: self.card_memory,
            dlss: self.dlss,
            fsr: self.fsr,
        }
    }

    /// What `setting` comes to on this card; none taken on demand on a
    /// card whose memory is not known.
    fn texture_runs(&self, setting: TextureDetail) -> DetailRuns {
        let runs = setting.runs(self.card_memory);
        DetailRuns {
            on_demand: runs.on_demand && self.card_memory > 0,
            ..runs
        }
    }
}

/// A card's memory of `bytes` in whole gigabytes, as cards are sold; `None`
/// for none.
pub fn card_gigabytes(bytes: u64) -> Option<u64> {
    (bytes > 0).then(|| bytes.div_ceil(1 << 30))
}

/// A value as a screen shows it, and a quiet note after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The value.
    pub value: String,
    /// What it comes to or why, in parts a screen joins with quiet dots,
    /// leaving out the last where they do not fit; empty for none.
    pub note: Vec<String>,
    /// The note made short, for where not even its first part fits; empty
    /// for none.
    pub brief: String,
    /// Whether the note is a warning: the value works against its purpose
    /// here, such as a refresh rate that drops frames or judders.
    pub warning: bool,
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
            warning: false,
        }
    }

    /// This value with its note marked as a warning.
    fn warned(mut self) -> Self {
        self.warning = true;
        self
    }

    /// `value` with the note of `parts`, made short as `brief`.
    fn parts(value: impl Into<String>, parts: &[&str], brief: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            note: parts.iter().map(|part| (*part).to_owned()).collect(),
            brief: brief.into(),
            warning: false,
        }
    }

    /// The note in one line, its parts joined by dots.
    pub fn note_text(&self) -> String {
        self.note.join(" · ")
    }
}

/// A value a setting offers, as its list of choices shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The value and what it would come to.
    pub shown: Shown,
    /// Whether it is the value set.
    pub current: bool,
    /// Whether a start honours it.
    pub honoured: bool,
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

/// What AMD FSR's frame generation reads while the game's own upscaler
/// runs, whose depth and motion vectors it cannot read.
const FSR_FRAMES_ALONE: &str = "needs DLSS or AMD FSR upscaling";

/// [`FSR_FRAMES_ALONE`] made short, for a list of settings.
const FSR_FRAMES_ALONE_BRIEF: &str = "needs DLSS or FSR";

/// What DLSS's frames read where hardware-accelerated GPU scheduling is
/// off, which they need.
const NEEDS_SCHEDULING: &str = "needs GPU scheduling";

/// The frame generation a card of `series` makes: DLSS's as the card
/// offers them, then AMD FSR's two, which any card makes.
fn frames_offered(series: RtxSeries) -> Vec<FrameGeneration> {
    let mut offered = series.frames().to_vec();
    offered.push(FrameGeneration::Fsr2x);
    offered
}

/// The frame generation a list shows on a card of `series`: what it
/// offers, and on an RTX 50 DLSS choosing its frames too, which this build
/// does not run yet, before AMD FSR's.
fn frames_listed(series: RtxSeries) -> Vec<FrameGeneration> {
    let mut listed = series.frames().to_vec();
    if series == RtxSeries::Fifty {
        listed.push(FrameGeneration::DlssDynamic);
    }
    listed.push(FrameGeneration::Fsr2x);
    listed
}

/// `frames` as a card holds a choice to it, such as `2x` or `off`.
fn frames_held(frames: FrameGeneration) -> String {
    match frames.kind() {
        None => String::from("off"),
        Some(_) => format!("{}x", frames.count()),
    }
}

/// How frame generation reads with `config` against `context`: a choice
/// the card cannot make held to what it makes, saying so; DLSS choosing
/// its frames as not in this build yet; DLSS's frames needing
/// hardware-accelerated GPU scheduling where it is off, a warning; DLSS's
/// or AMD FSR's frames needing their files where they are not here, and
/// FSR's an upscaling of DLSS or FSR, whose depth and motion vectors it
/// reads, where the game's own upscaler runs.
fn frames_shown(config: &Config, context: Context<'_>) -> Shown {
    let asked = config.graphics.frame_generation;
    let words = frames_words(asked);
    let runs = context.series.caps(asked);
    if runs != asked {
        let held = format!("{} on this card", frames_held(runs));
        return Shown::parts(words, &[&held], held.as_str());
    }
    let upscaler = config.graphics.upscaling_runs(context.card_facts());
    match asked {
        FrameGeneration::DlssDynamic => Shown::parts(words, &[NOT_YET], NOT_YET_BRIEF),
        FrameGeneration::Fsr2x if !context.fsr => {
            Shown::parts(words, &["needs its files", "get FSR below"], "no files")
        }
        FrameGeneration::Fsr2x if upscaler == Upscaling::Game => {
            Shown::parts(words, &[FSR_FRAMES_ALONE], FSR_FRAMES_ALONE_BRIEF)
        }
        FrameGeneration::Off | FrameGeneration::Fsr2x => Shown::new(words, ""),
        _ if context.scheduling_off => {
            Shown::parts(words, &[NEEDS_SCHEDULING], "scheduling off").warned()
        }
        _ if !context.dlss => {
            Shown::parts(words, &["needs its files", "get DLSS below"], "no files")
        }
        _ => Shown::new(words, ""),
    }
}

/// How `setting` reads in a list of settings with `config` against
/// `context`: what a start cannot honour yet reads "not yet" in
/// place of its note, DLSS choosing its frames and a borderless window
/// among it.
pub fn shown(setting: Setting, config: &Config, context: Context<'_>) -> Shown {
    let mut shown = value(setting, config, context);
    let frames = setting == Setting::FrameGeneration && {
        let asked = config.graphics.frame_generation;
        context.series.caps(asked) == asked && asked == FrameGeneration::DlssDynamic
    };
    let borderless = setting == Setting::Display && config.display == DisplayMode::Borderless;
    if !setting.honoured() || frames || borderless {
        shown.note = vec![NOT_YET_BRIEF.to_owned()];
        NOT_YET_BRIEF.clone_into(&mut shown.brief);
    } else if !applies(setting, config, context) {
        let (why, brief) = held_by(setting);
        shown.note = vec![why.to_owned()];
        brief.clone_into(&mut shown.brief);
    }
    shown
}

/// Why `setting` does not take effect where it does not, in full and made
/// short: the refresh rate only in full screen, the HUD's place only on an
/// output of another shape than 16:9, the dark areas' share only with ray
/// tracing off.
const fn held_by(setting: Setting) -> (&'static str, &'static str) {
    match setting {
        Setting::RefreshRate => (FULL_SCREEN_ONLY, FULL_SCREEN_ONLY_BRIEF),
        Setting::Hud => (SIXTEEN_NINE_SAME, SIXTEEN_NINE_SAME_BRIEF),
        _ => (RAYS_ONLY, RAYS_ONLY_BRIEF),
    }
}

/// Whether `setting` takes effect with `config` against `context`: the
/// dark areas' fill light stands in for the light the game's rays would
/// bring where they find nothing, so only with ray tracing off, or on the
/// shader cores while the game's structures are not built; the refresh
/// rate only in full screen; the HUD's place only on an output of another
/// shape than 16:9; every other setting whenever this build has it.
pub fn applies(setting: Setting, config: &Config, context: Context<'_>) -> bool {
    match setting {
        Setting::DarkAreas => match config.graphics.ray_tracing {
            RayTracing::Off => true,
            RayTracing::Software => !context.structures,
            RayTracing::Hardware => false,
        },
        Setting::RefreshRate => config.display != DisplayMode::Windowed,
        Setting::Hud => !sixteen_nine(made(config, context)),
        Setting::Preset
        | Setting::Upscaling
        | Setting::DlssModel
        | Setting::Sharpening
        | Setting::FrameGeneration
        | Setting::RayTracing
        | Setting::FrameRate
        | Setting::Display
        | Setting::Monitor
        | Setting::Resolution
        | Setting::Output
        | Setting::Textures
        | Setting::CardMemory
        | Setting::Console
        | Setting::Warm => true,
    }
}

/// Whether a start honours `setting` with `config` against `context`: this
/// build has it, and it takes effect with the settings it depends on.
pub fn honoured(setting: Setting, config: &Config, context: Context<'_>) -> bool {
    setting.honoured() && applies(setting, config, context)
}

/// Why a start does not honour `setting` with `config` against `context`,
/// in words: not in this build yet, only with ray tracing off, or only in
/// full screen; none when it does.
pub fn why_not(setting: Setting, config: &Config, context: Context<'_>) -> Option<&'static str> {
    if !setting.honoured() {
        Some(NOT_YET)
    } else if !applies(setting, config, context) {
        Some(held_by(setting).0)
    } else {
        None
    }
}

/// What `setting` is by default, in words, for the head of its choices.
pub fn default_words(setting: Setting, config: &Config, context: Context<'_>) -> String {
    let mut defaults = config.clone();
    let _ = reset(&mut defaults);
    defaults.graphics.texture_detail = TextureDetail::default();
    format!("{} by default", value(setting, &defaults, context).value)
}

/// The values `setting` offers with `config` against `context`, in the
/// order the arrows step through them, each with what it would come to: the
/// value set among them, marked, and added at the end when it is not
/// offered, as one a start cannot honour; card memory and the dark areas'
/// share listed only around the value set.
pub fn choices(setting: Setting, config: &Config, context: Context<'_>) -> Vec<Choice> {
    let fixed = setting != Setting::Output || config.console != Console::SeriesS;
    let mut all: Vec<Choice> = offered(Lister {
        setting,
        config,
        context,
    })
    .into_iter()
    .map(|choice| Choice {
        honoured: choice.honoured && honoured(setting, config, context) && fixed,
        ..choice
    })
    .collect();
    if matches!(setting, Setting::CardMemory | Setting::DarkAreas) && all.len() > WINDOW {
        let at = all.iter().position(|choice| choice.current).unwrap_or(0);
        let start = at.saturating_sub(2).min(all.len() - WINDOW);
        all = all.split_off(start);
        all.truncate(WINDOW);
    }
    all
}

/// Every value `list`'s setting offers, each read as [`choices`] reads it.
fn offered(list: Lister<'_>) -> Vec<Choice> {
    let config = list.config;
    let graphics = &config.graphics;
    match list.setting {
        Setting::Preset => Preset::ALL
            .into_iter()
            .map(|preset| {
                let mut copy = config.clone();
                preset.set(&mut copy, list.context.series.rtx());
                Choice {
                    shown: value(list.setting, &copy, list.context),
                    current: Preset::of(config, list.context) == Some(preset),
                    honoured: PRESET_PARTS
                        .into_iter()
                        .all(|part| honoured(part, &copy, list.context)),
                }
            })
            .collect(),
        Setting::Upscaling => list.of(&upscaling_choices(), graphics.upscaling, |copy, value| {
            copy.graphics.upscaling = value;
        }),
        Setting::DlssModel => list.of(&model_choices(), graphics.dlss_preset, |copy, value| {
            copy.graphics.dlss_preset = value;
        }),
        Setting::Sharpening => sharpening_choices(list),
        Setting::FrameGeneration => list.listed(
            &frames_listed(list.context.series),
            &frames_offered(list.context.series),
            graphics.frame_generation,
            |copy, value| {
                copy.graphics.frame_generation = value;
            },
        ),
        Setting::RayTracing => list.of(&RayTracing::ALL, graphics.ray_tracing, |copy, value| {
            copy.graphics.ray_tracing = value;
        }),
        Setting::FrameRate => list.of(&FrameRate::ALL, config.frame_rate, |copy, value| {
            copy.frame_rate = value;
        }),
        Setting::Display => list.of(&display_choices(), config.display, |copy, value| {
            copy.display = value;
        }),
        Setting::Monitor => monitor_choices(config, list.context),
        Setting::Resolution => resolution_choices(config, list.context),
        Setting::RefreshRate => refresh_choices(config, list.context),
        Setting::Output => {
            let listed = outputs_offered(config, list.context, Output::by_shape());
            let mut taken = listed.clone();
            taken.push(config.output);
            list.listed(&listed, &taken, config.output, |copy, value| {
                copy.output = value;
            })
        }
        Setting::Hud => list.of(&Hud::ALL, config.hud, |copy, value| {
            copy.hud = value;
        }),
        Setting::Textures => list.of(
            &TextureDetail::ALL,
            graphics.texture_detail,
            |copy, value| {
                copy.graphics.texture_detail = value;
            },
        ),
        Setting::CardMemory => list.of(
            &memory_limits_offered(list.context),
            graphics.vram_limit,
            |copy, value| {
                copy.graphics.vram_limit = value;
            },
        ),
        Setting::DarkAreas => list.of(
            &dark_area_choices(),
            dark_areas_now(config),
            |copy, value| {
                copy.graphics.dark_areas = dark_areas_kept(value);
            },
        ),
        Setting::Console => list.of(&Console::ALL, config.console, |copy, value| {
            copy.console = value;
        }),
        Setting::Warm => list.of(&[true, false], config.warm, |copy, value| {
            copy.warm = value;
        }),
    }
}

/// What a setting's choices are read against.
#[derive(Debug, Clone, Copy)]
struct Lister<'a> {
    /// The setting.
    setting: Setting,
    /// The settings as they are.
    config: &'a Config,
    /// What the values are read against.
    context: Context<'a>,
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
        self.listed(offered, offered, now, set)
    }

    /// The choices `listed` shows, `now` the value set, each read from a
    /// copy of the settings that `set` gives that value: the value set
    /// added at the end when it is not listed, and each honoured only when
    /// it is among `offered`.
    fn listed<T: Copy + PartialEq>(
        self,
        listed: &[T],
        offered: &[T],
        now: T,
        set: impl Fn(&mut Config, T),
    ) -> Vec<Choice> {
        let mut values = listed.to_vec();
        if !values.contains(&now) {
            values.push(now);
        }
        values
            .into_iter()
            .map(|choice| {
                let mut copy = self.config.clone();
                set(&mut copy, choice);
                Choice {
                    shown: value(self.setting, &copy, self.context),
                    current: choice == now,
                    honoured: offered.contains(&choice),
                }
            })
            .collect()
    }
}

/// The sharpenings offered, each read as [`choices`] reads it: the value
/// set among them, or added at the end, every strength from 0 to 1 being
/// one a start honours.
fn sharpening_choices(list: Lister<'_>) -> Vec<Choice> {
    let now = list.config.graphics.sharpening;
    let mut values = SHARPENINGS.to_vec();
    if !values.contains(&now) {
        values.push(now);
    }
    values
        .into_iter()
        .map(|sharpening| {
            let mut copy = list.config.clone();
            copy.graphics.sharpening = sharpening;
            Choice {
                shown: value(list.setting, &copy, list.context),
                current: sharpening == now,
                honoured: true,
            }
        })
        .collect()
}

/// The sharpening after `now` among those offered, or before it when
/// `back`: a strength not offered steps to the nearest offered past it,
/// Ravana's choice lying before off; none past either end.
fn sharpening_stepped(now: Sharpening, back: bool) -> Option<Sharpening> {
    let Sharpening::Strength(strength) = now else {
        return stepped(&SHARPENINGS, now, back);
    };
    if SHARPENINGS.contains(&now) {
        return stepped(&SHARPENINGS, now, back);
    }
    let beyond = |offered: &&Sharpening| match **offered {
        Sharpening::Strength(value) if back => value < strength,
        Sharpening::Strength(value) => value > strength,
        Sharpening::Auto => back,
    };
    if back {
        SHARPENINGS.iter().rev().find(beyond).copied()
    } else {
        SHARPENINGS.iter().find(beyond).copied()
    }
}

/// A strength of sharpening in words: off at 0, else the number, as short
/// as it reads, such as 0.25 or 1.
pub fn strength_words(strength: f32) -> String {
    if strength <= 0.0 {
        String::from("off")
    } else {
        format!("{strength}")
    }
}

/// How the sharpening reads with `config` against `context`: Ravana's
/// choice as auto with what it comes to, off as on the console, whatever
/// the upscaling; a strength set as it is, noted as working only with DLSS
/// while another upscaler runs.
fn sharpening_shown(config: &Config, context: Context<'_>) -> Shown {
    let dlss = matches!(
        config.graphics.upscaling_runs(context.card_facts()),
        Upscaling::Dlss(_)
    );
    match config.graphics.sharpening {
        Sharpening::Auto => {
            let auto = strength_words(SHARPENING_AUTO);
            Shown::parts("auto", &[auto.as_str(), "as the console"], auto.as_str())
        }
        Sharpening::Strength(strength) if strength <= 0.0 || dlss => {
            Shown::new(strength_words(strength), "")
        }
        Sharpening::Strength(strength) => {
            Shown::parts(strength_words(strength), &["only with DLSS"], "DLSS only")
        }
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

/// The upscaling this build offers: Ravana's choice, the game's own,
/// DLSS's modes and AMD FSR's.
fn upscaling_choices() -> Vec<Option<Upscaling>> {
    std::iter::once(None)
        .chain(Upscaling::ALL.into_iter().map(Some))
        .collect()
}

/// The DLSS models a screen offers: Ravana's choice, DLSS's own and each
/// preset by its letter.
fn model_choices() -> Vec<Option<DlssModel>> {
    std::iter::once(None)
        .chain(DlssModel::ALL.into_iter().map(Some))
        .collect()
}

/// How DLSS's model reads with `config` against `context`: auto, with the
/// model it comes to and why, M on an RTX 40 or 50 and DLSS's own on any
/// other card; a model set as itself, with what kind of model it is and
/// what it suits, M on an RTX 20 or 30 saying first what it costs there.
fn model_shown(config: &Config, context: Context<'_>) -> Shown {
    match config.graphics.dlss_preset {
        None => {
            let runs = auto_model(context.series).name();
            let why = match context.series {
                RtxSeries::Forty | RtxSeries::Fifty => "the sharpest, cheap on RTX 40 and 50",
                RtxSeries::Older => "M costs more on RTX 20 and 30",
                RtxSeries::None => "DLSS needs an NVIDIA RTX card",
            };
            Shown::parts("auto", &[runs, why], runs)
        }
        Some(DlssModel::M) if context.series == RtxSeries::Older => {
            Shown::parts("M", &["costs more on RTX 20 and 30", NEWEST], "")
        }
        Some(model) => {
            let (kind, suits) = model_words(model);
            let parts: Vec<&str> = [kind, suits]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
            Shown::parts(model.name(), &parts, kind)
        }
    }
}

/// The kind of the newest DLSS models.
const NEWEST: &str = "newest transformer";

/// What kind of model `model` is and what it suits, as NVIDIA describes
/// its presets.
const fn model_words(model: DlssModel) -> (&'static str, &'static str) {
    match model {
        DlssModel::Default => ("DLSS picks for each mode", ""),
        DlssModel::E => ("older CNN model", "steady, with some ghosting"),
        DlssModel::F => ("older CNN model", "for 4K, Ultra Performance, DLAA"),
        DlssModel::J => ("transformer", "sharper, less steady than K"),
        DlssModel::K => ("transformer", "steadier, a little softer than J"),
        DlssModel::L => (NEWEST, "for 4K, Ultra Performance, DLAA"),
        DlssModel::M => (NEWEST, "for Performance, Balanced, Quality"),
    }
}

/// How the upscaling left to Ravana reads with `config` against `context`:
/// auto, with what it comes to and why: DLSS on an NVIDIA RTX card whose
/// DLSS files are here and AMD FSR on an AMD card whose FSR files are here,
/// Performance under 12 GB of the card's own memory and Balanced from 12 GB
/// on, with the size the upscaler draws at; else the game's own, for want
/// of the files, which the mode the card would take needs, or of an RTX or
/// AMD card.
fn auto_shown(config: &Config, context: Context<'_>) -> Shown {
    let card = context.card_facts();
    let runs = auto_upscaling(card);
    let words = upscaling_words(runs);
    let wanted = upscaling_words(auto_upscaling(CardFacts {
        dlss: true,
        fsr: true,
        ..card
    }));
    let here = if card.series.rtx() {
        card.dlss
    } else {
        card.fsr
    };
    match (card.series.rtx() || card.amd, here) {
        (true, true) => {
            let mut note = vec![words.clone()];
            note.extend(upscaling_shown(runs, config, context).note);
            Shown {
                value: String::from("auto"),
                note,
                brief: words,
                warning: false,
            }
        }
        (true, false) => Shown::parts(
            "auto",
            &[&words, &format!("{wanted} needs its files")],
            words.as_str(),
        ),
        (false, _) => Shown::parts(
            "auto",
            &[&words, "DLSS needs an NVIDIA RTX card"],
            words.as_str(),
        ),
    }
}

/// How `upscaling` reads with `config` against `context`: the game's own as
/// the console; DLSS's or AMD FSR's mode with the size the game then draws
/// its scene at for the output and that size's share of the output's
/// pixels, or that its files are not here yet.
fn upscaling_shown(upscaling: Upscaling, config: &Config, context: Context<'_>) -> Shown {
    let words = upscaling_words(upscaling);
    let (here, get) = match upscaling {
        Upscaling::Game => return Shown::parts(words, &["as the console"], ""),
        Upscaling::Dlss(_) => (context.dlss, "get DLSS below"),
        Upscaling::Fsr(_) => (context.fsr, "get FSR below"),
    };
    if !here {
        return Shown::parts(words, &["needs its files", get], "no files");
    }
    if config.console == Console::SeriesS {
        return series_s_shown(upscaling, words);
    }
    let output = config.output.resolve(screen_mode(config, context).0).size();
    let Some((output, render)) =
        output.and_then(|output| upscaling.render_size(output).map(|render| (output, render)))
    else {
        return Shown::new(words, "");
    };
    let size = format!("{}x{}", render.0, render.1);
    if matches!(
        upscaling,
        Upscaling::Dlss(DlssMode::Dlaa) | Upscaling::Fsr(FsrMode::Native)
    ) {
        return Shown::parts(words, &[&size, "every pixel"], size.as_str());
    }
    let share = format!("{}% of the pixels", pixel_share(render, output));
    Shown::parts(words, &[&size, &share], size.as_str())
}

/// How `upscaling`, named `words`, reads on a Series S. It shows the
/// scene size drawn from the 1920x1080 output and its share of the
/// pixels, or the console's own 1280x720 where the mode would draw more.
fn series_s_shown(upscaling: Upscaling, words: String) -> Shown {
    let grid = render_grid();
    let Some(drawn) = upscaling.series_s_size_on(grid, s_scene_shared()) else {
        return Shown::new(words, "");
    };
    let size = format!("{}x{}", drawn.0, drawn.1);
    let share = format!("{}% of the pixels", pixel_share(drawn, SERIES_S_OUTPUT));
    let note = if upscaling.render_size_on(SERIES_S_OUTPUT, grid) == Some(drawn) {
        share.as_str()
    } else {
        SERIES_S_OWN
    };
    Shown::parts(words, &[&size, note], size.as_str())
}

/// The note for a mode that draws the Series S's own 1280x720, the most
/// a Series S draws.
pub const SERIES_S_OWN: &str = "the Series S's own";

/// The share of `output`'s pixels a picture `render` pixels in size has, in
/// whole hundredths, rounded.
fn pixel_share(render: (u32, u32), output: (u32, u32)) -> u64 {
    let drawn = u64::from(render.0) * u64::from(render.1);
    let whole = (u64::from(output.0) * u64::from(output.1)).max(1);
    (drawn * 200 + whole) / (whole * 2)
}

/// How `setting`'s value reads with `config` against `context`, and what it
/// comes to there.
pub fn value(setting: Setting, config: &Config, context: Context<'_>) -> Shown {
    let graphics = &config.graphics;
    match setting {
        Setting::Preset => match Preset::of(config, context) {
            Some(preset) => Shown {
                value: preset.name().to_owned(),
                note: preset.sets(context.series.rtx()),
                brief: String::new(),
                warning: false,
            },
            None => Shown::new("custom", "the settings below"),
        },
        Setting::DlssModel => model_shown(config, context),
        Setting::Upscaling => match graphics.upscaling {
            None => auto_shown(config, context),
            Some(upscaling) => upscaling_shown(upscaling, config, context),
        },
        Setting::Sharpening => sharpening_shown(config, context),
        Setting::FrameGeneration => frames_shown(config, context),
        Setting::RayTracing => rays_shown(graphics.ray_tracing),
        Setting::FrameRate => rate_shown(config.frame_rate, screen_mode(config, context).1),
        Setting::Monitor => monitor_shown(config, context),
        Setting::Resolution => resolution_shown(config, context),
        Setting::RefreshRate => refresh_shown(config, context),
        Setting::Display => match config.display {
            DisplayMode::Fullscreen => Shown::parts("fullscreen", &["straight to the display"], ""),
            DisplayMode::Borderless => Shown::parts("borderless window", &[NOT_YET], NOT_YET_BRIEF),
            DisplayMode::Windowed => Shown::parts("window", &["the desktop around it"], ""),
        },
        Setting::Output => output(config, context),
        Setting::Hud => match config.hud {
            Hud::Wide => Shown::parts("wide", &["to the picture's edges"], "to the edges"),
            Hud::Console => Shown::parts("16:9", &["centred", "the view still wide"], "centred"),
        },
        Setting::Textures => textures_shown(graphics.texture_detail, context),
        Setting::CardMemory => match (graphics.vram_limit, context.card_gigabytes()) {
            (VramLimit::Auto, Some(gigabytes)) => {
                Shown::new("auto", format!("{gigabytes} GB on this card"))
            }
            (VramLimit::Auto, None) => Shown::new("auto", ""),
            (VramLimit::Gigabytes(gigabytes), _) => Shown::new(format!("{gigabytes} GB"), ""),
        },
        Setting::DarkAreas => match graphics.dark_areas {
            None => Shown::new(format!("{DARK_AREAS_UNSET:.1}"), "Ravana's default"),
            Some(share) if share <= 0.0 => Shown::new("0.0", "the game's own light only"),
            Some(share) => Shown::new(format!("{share:.1}"), ""),
        },
        Setting::Console => {
            let memory = format!("{} GiB of memory", console_gib(config.console));
            match config.console {
                Console::SeriesX => Shown::parts(config.console.name(), &[&memory], ""),
                Console::SeriesS => {
                    Shown::parts(config.console.name(), &[&memory, "1920x1080"], "")
                }
            }
        }
        Setting::Warm => {
            if config.warm {
                Shown::parts("built before play", &["play does not stall"], "")
            } else {
                Shown::parts("built while playing", &["play can stall"], "stalls")
            }
        }
    }
}

/// What auto is, before what it comes to on the card.
const AUTO_WORDS: [&str; 2] = [
    "the best way to get the console experience",
    "full texture detail, kept on demand below 12 GB",
];

/// What on demand is.
const ON_DEMAND_WORDS: [&str; 2] = [
    "the console's full texture detail",
    "lowered only while the GPU's memory is short",
];

/// What the choice `larp mode` is, before what it comes to on the card.
const BY_CARD_WORDS: &str = "reduced by your GPU's memory, as other builds do";

/// The rule of the choice `larp mode` in words.
const BY_CARD_RULE: &str =
    "two levels down at 6 GB or less, one at 8 or 10 GB, full at 12 GB or more";

/// The textures' row for `detail` on `context`'s card: auto as the best
/// way to get the console experience, with what it comes to on a card of
/// known memory; all as all detail; on demand as the console's detail,
/// lowered only while the card is short; and the choice `larp mode` as
/// [`by_card_shown`] gives it.
fn textures_shown(detail: TextureDetail, context: Context<'_>) -> Shown {
    let on_demand = context.texture_runs(detail).on_demand;
    match (detail, context.card_gigabytes()) {
        (TextureDetail::Auto, Some(gigabytes)) if on_demand => Shown::parts(
            "auto",
            &[
                AUTO_WORDS[0],
                AUTO_WORDS[1],
                &format!("on demand on this {gigabytes} GB card"),
            ],
            "on demand",
        ),
        (TextureDetail::Auto, Some(gigabytes)) => Shown::parts(
            "auto",
            &[
                AUTO_WORDS[0],
                AUTO_WORDS[1],
                &format!("all detail on this {gigabytes} GB card"),
            ],
            "all detail",
        ),
        (TextureDetail::Auto, None) => Shown::parts("auto", &AUTO_WORDS, "console experience"),
        (TextureDetail::All, _) => Shown::new("all detail", ""),
        (TextureDetail::OnDemand, _) => {
            Shown::parts("on demand", &ON_DEMAND_WORDS, "the console's detail")
        }
        (TextureDetail::ByCard, gigabytes) => by_card_shown(context.card_memory, gigabytes),
    }
}

/// `levels` below the game's choice in words, every level for none.
fn levels_words(levels: u32) -> String {
    match levels {
        0 => String::from("all detail"),
        1 => String::from("1 level down"),
        levels => format!("{levels} levels down"),
    }
}

/// The choice `larp mode` as the textures' row shows it on a card with
/// `card_bytes` of memory of its own, `gigabytes` in whole gigabytes when
/// known: texture quality reduced by the card's memory as other builds
/// reduce it, what that comes to on this card, and the rule.
fn by_card_shown(card_bytes: u64, gigabytes: Option<u64>) -> Shown {
    let mut note = vec![String::from(BY_CARD_WORDS)];
    if let Some(gigabytes) = gigabytes {
        note.push(format!(
            "{} on this {gigabytes} GB card",
            levels_words(card_levels(card_bytes))
        ));
    }
    note.push(String::from(BY_CARD_RULE));
    Shown {
        value: TextureDetail::ByCard.key().to_owned(),
        note,
        brief: String::from("as other builds do"),
        warning: false,
    }
}

/// Ray tracing's row: off warned as lighting approximated, the shader
/// cores noted slow, and DXR hardware acceleration on the RT cores with
/// the game's own light, shadows and reflections.
fn rays_shown(tracing: RayTracing) -> Shown {
    match tracing {
        RayTracing::Off => Shown {
            warning: true,
            ..Shown::parts(
                "off",
                &["lighting approximated", "RT cores for the game's own"],
                "approximate",
            )
        },
        RayTracing::Software => Shown::parts(
            "on the shader cores",
            &["slow", "the console's picture"],
            "slow",
        ),
        RayTracing::Hardware => Shown::parts(
            "DXR hardware acceleration",
            &[
                "on the RT cores",
                "the game's light, shadows and reflections",
            ],
            "RT cores",
        ),
    }
}

/// The memory `console` gives the game, in gibibytes to one decimal.
pub fn console_gib(console: Console) -> String {
    let (optimal, standard) = console.title_memory();
    panel::gib(u64::try_from(optimal + standard).unwrap_or(u64::MAX))
}

/// How the output reads, as a start makes it: a Series S and a build Ravana
/// does not know make their own; auto follows the chosen monitor's mode, by
/// its own shape unless `RAVANA_OUTPUT_SHAPE=0`.
fn output(config: &Config, context: Context<'_>) -> Shown {
    output_by(config, context, Output::by_shape())
}

/// How the output reads with auto following the display's own shape when
/// `shape` holds: auto as the display's own size, the panel's on the PC's
/// own, or a size of its shape where its own is too large for the game,
/// and any size of another shape noted with bars; with `shape` off, auto as
/// the console's size for the display, as before the display's own shape.
fn output_by(config: &Config, context: Context<'_>, shape: bool) -> Shown {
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
    if !context.known {
        return Shown::parts(
            setting,
            &[
                "3840x2160, the game's own",
                "Ravana does not know this build",
            ],
            "3840x2160",
        );
    }
    let display = screen_mode(config, context).0;
    let made = config.output.resolve_shaped(display, shape);
    let size = size_words(made);
    let barred = shape
        && made
            .size()
            .zip(display)
            .is_some_and(|(made, screen)| !same_shape(made, screen));
    match (config.output, display) {
        (Output::Auto, Some(screen)) if shape => {
            let whose = if placement(config, context.monitors)
                .monitor
                .is_some_and(|monitor| monitor.id.built_in)
            {
                "the panel's"
            } else {
                "this display's"
            };
            let note = if made.size() == Some(screen) {
                format!("{size}, {whose} own")
            } else if barred {
                format!("{size} for this display")
            } else {
                format!("{size}, {whose} shape")
            };
            let parts: Vec<&str> = std::iter::once(note.as_str())
                .chain(barred.then_some(WITH_BARS))
                .collect();
            Shown::parts(setting, &parts, size)
        }
        (Output::Auto, Some(_)) => {
            Shown::parts(setting, &[&format!("{size} for this display")], size)
        }
        (Output::Auto, None) => {
            Shown::parts(setting, &["3840x2160: no display was found"], "3840x2160")
        }
        _ if barred => Shown::new(setting, WITH_BARS),
        _ => Shown::new(setting, ""),
    }
}

/// What an output of another shape than its display's shows around its
/// picture.
const WITH_BARS: &str = "with bars";

/// The fewest lines a size of the display's own shape the output row offers
/// has: the console's smallest output's.
const OWN_SIZES_FEWEST_LINES: u32 = 1080;

/// The outputs offered with `config` against `context`, auto following the
/// display's own shape when `shape` holds: auto, the sizes of the display's
/// shape the monitor a start goes on lists that the game takes, from 1080
/// lines up to the display's own and the largest first, then 2160p, 1440p
/// and 1080p; with `shape` off, or no display known, auto and the three.
fn outputs_offered(config: &Config, context: Context<'_>, shape: bool) -> Vec<Output> {
    let console = [Output::P2160, Output::P1440, Output::P1080];
    let screen = screen_mode(config, context).0;
    let Some(screen) = screen.filter(|_| shape) else {
        return Output::ALL.to_vec();
    };
    let listed = placement(config, context.monitors)
        .monitor
        .map_or_else(Vec::new, |monitor| {
            monitor
                .modes
                .iter()
                .map(|mode| (mode.width, mode.height))
                .collect()
        });
    let mut own: Vec<(u32, u32)> = std::iter::once(screen)
        .chain(listed)
        .filter(|&(width, height)| {
            height >= OWN_SIZES_FEWEST_LINES
                && width <= screen.0
                && height <= screen.1
                && same_shape((width, height), screen)
                && Output::takes((width, height))
        })
        .collect();
    own.sort_by_key(|&(width, height)| std::cmp::Reverse(u64::from(width) * u64::from(height)));
    own.dedup();
    std::iter::once(Output::Auto)
        .chain(
            own.into_iter()
                .map(Output::of)
                .filter(|size| !console.contains(size)),
        )
        .chain(console)
        .collect()
}

/// The size of the picture a start makes with `config` against `context`:
/// the Series S's own 1920x1080, 3840x2160 for a build Ravana does not
/// know, else the output set, auto following the display it goes on.
fn made(config: &Config, context: Context<'_>) -> (u32, u32) {
    if config.console == Console::SeriesS {
        return (1920, 1080);
    }
    if !context.known {
        return (3840, 2160);
    }
    config
        .output
        .resolve(screen_mode(config, context).0)
        .size()
        .unwrap_or((3840, 2160))
}

/// Whether `width` by `height` is of the console's 16:9 shape.
fn sixteen_nine((width, height): (u32, u32)) -> bool {
    u64::from(width) * 9 == u64::from(height) * 16
}

/// The size `output` makes, in pixels.
fn size_words(output: Output) -> String {
    output
        .size()
        .map_or_else(String::new, |(width, height)| format!("{width}x{height}"))
}

/// Where a start puts the game: the monitor, and the mode asked of it that
/// a start honours.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement<'a> {
    /// The monitor: the one `[game] monitor` names while it is connected,
    /// else Windows' main display; none while no monitor is known.
    pub monitor: Option<&'a Monitor>,
    /// The name of the monitor `[game] monitor` names while it is not
    /// connected.
    pub gone: Option<String>,
    /// The resolution asked of the monitor: the one set, while the monitor
    /// it was chosen for is connected and has it; none for the desktop's.
    pub resolution: Option<Resolution>,
    /// The refresh rate asked of the monitor in full screen: the one set,
    /// while that monitor is connected and lists it at the resolution; none
    /// for the desktop's.
    pub refresh: Option<u32>,
}

impl Placement<'_> {
    /// The size the picture goes out at: the resolution asked, else the
    /// monitor's desktop's; none without a monitor.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.resolution
            .map(|size| (size.width, size.height))
            .or_else(|| self.monitor.map(|monitor| monitor.size))
    }

    /// The refresh rate the monitor runs at, in hertz: the one asked, else
    /// the desktop's; none without a monitor or a rate known.
    pub fn hertz(&self) -> Option<f64> {
        self.refresh
            .map(f64::from)
            .or_else(|| self.monitor.and_then(Monitor::hertz))
    }
}

/// Where a start puts the game with `config` among `monitors`: the monitor
/// `[game] monitor` names while it is connected, else Windows' main display;
/// the resolution and refresh rate set asked only of the monitor they were
/// chosen for while it is connected, and only where it has them: in full
/// screen a mode it lists, in a window, which takes no refresh rate, any
/// size within its desktop.
pub fn placement<'a>(config: &Config, monitors: &'a [Monitor]) -> Placement<'a> {
    let wanted = config.monitor.clone().unwrap_or(Wanted::Main);
    let Some(monitor) = resolve(&wanted, monitors) else {
        return Placement {
            monitor: resolve(&Wanted::Main, monitors),
            gone: (!monitors.is_empty()).then(|| named(&wanted)),
            resolution: None,
            refresh: None,
        };
    };
    let windowed = config.display == DisplayMode::Windowed;
    let resolution = config.resolution.filter(|size| {
        if windowed {
            size.width <= monitor.size.0 && size.height <= monitor.size.1
        } else {
            monitor.modes.iter().any(|mode| size.holds(*mode))
        }
    });
    let size = resolution.map_or(monitor.size, |size| (size.width, size.height));
    let refresh = config
        .refresh
        .filter(|hertz| !windowed && rates(monitor, size).contains(hertz));
    Placement {
        monitor: Some(monitor),
        gone: None,
        resolution,
        refresh,
    }
}

/// The name of the monitor `wanted` names, as a note gives it: its own,
/// else its identity; Windows' name for a display.
fn named(wanted: &Wanted) -> String {
    match wanted {
        Wanted::Id(id) if !id.name.is_empty() => panel::clean(&id.name),
        Wanted::Main => String::from("main display"),
        other => panel::clean(&other.to_string()),
    }
}

/// The size and the refresh rate the picture goes out at with `config`
/// against `context`: the chosen monitor's chosen mode, else the main
/// display's as `context` gives it.
pub fn screen_mode(config: &Config, context: Context<'_>) -> (Option<(u32, u32)>, Option<f64>) {
    let placed = placement(config, context.monitors);
    (
        placed.size().or(context.display),
        placed.hertz().or(context.refresh),
    )
}

/// `monitor`'s name as a screen shows it: the name it goes by, else its
/// maker and model.
pub fn monitor_name(monitor: &Monitor) -> String {
    let id = &monitor.id;
    let name = if id.name.is_empty() {
        &id.product
    } else {
        &id.name
    };
    if name.is_empty() {
        String::from("a display")
    } else {
        panel::clean(name)
    }
}

/// How frames reach `monitor` from the card the game draws on, `card`, in
/// words for a note, when that card is known: straight where it drives the
/// monitor; to the PC's own panel, which Advanced Optimus hands to it in
/// full screen; else through the other card.
pub fn route(monitor: &Monitor, card: Option<u64>) -> Option<&'static str> {
    let card = card?;
    Some(if monitor.adapter == card {
        "straight from the card"
    } else if monitor.id.built_in {
        "handed to the card in full screen"
    } else {
        "through another card"
    })
}

/// `mode` in words, such as `2560x1600 @ 240 Hz`, its rate left out when
/// not known.
fn mode_words(mode: Mode) -> String {
    if mode.hertz == 0 {
        format!("{}x{}", mode.width, mode.height)
    } else {
        mode.to_string()
    }
}

/// The route frames took to `monitor` at its last full-screen start, as
/// `context`'s routes keep it by the monitor's key; none when not kept.
pub fn last_route<'a>(monitor: &Monitor, context: Context<'a>) -> Option<&'a Route> {
    context.routes?.of(&routes::key(&monitor.id))
}

/// `monitor` as a list shows it: its name, with its desktop's mode, the
/// route its frames take from the card the game draws on, and the route
/// they took at its last full-screen start: straight to the display, or
/// through Windows.
fn monitor_listed(monitor: &Monitor, context: Context<'_>) -> Shown {
    let mode = mode_words(monitor.desktop());
    let mut note = vec![mode.clone()];
    note.extend(route(monitor, context.card).map(str::to_owned));
    note.extend(last_route(monitor, context).map(|last| {
        String::from(if last.direct {
            "last start: straight to the display"
        } else {
            "last start: through Windows"
        })
    }));
    Shown {
        value: monitor_name(monitor),
        note,
        brief: mode,
        warning: false,
    }
}

/// Whether `config` chooses a monitor, connected, rather than leaving the
/// game on Windows' main display.
fn chooses(config: &Config, placed: &Placement<'_>) -> bool {
    placed.gone.is_none() && matches!(config.monitor, Some(Wanted::Id(_) | Wanted::Device(_)))
}

/// Auto as the monitor's list shows it: Windows' main display, by name.
fn monitor_auto(context: Context<'_>) -> Shown {
    let name = resolve(&Wanted::Main, context.monitors).map_or_else(String::new, monitor_name);
    Shown::parts("auto", &["main display", &name], name.as_str())
}

/// How the monitor reads with `config` against `context`: the one monitor
/// by its name, with nothing to choose; auto, Windows' main display by
/// name, the saved monitor that is not connected named as such; a monitor
/// chosen by its name, with its desktop's mode and its frames' route.
fn monitor_shown(config: &Config, context: Context<'_>) -> Shown {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Shown::new("auto", "no monitor was found");
    };
    if let Some(gone) = &placed.gone {
        let name = monitor_name(monitor);
        let note = format!("the saved {gone} is not connected");
        return Shown::parts("auto", &[&name, &note], name.as_str());
    }
    if context.monitors.len() > 1 && !chooses(config, &placed) {
        return monitor_auto(context);
    }
    monitor_listed(monitor, context)
}

/// The monitors offered with `config` against `context`, as [`choices`]
/// reads them: auto, then each monitor, the one a start goes on current;
/// the one monitor alone where there is one.
fn monitor_choices(config: &Config, context: Context<'_>) -> Vec<Choice> {
    let placed = placement(config, context.monitors);
    if context.monitors.len() <= 1 {
        return vec![Choice {
            shown: monitor_shown(config, context),
            current: true,
            honoured: true,
        }];
    }
    let chosen = chooses(config, &placed);
    let auto = Choice {
        shown: monitor_auto(context),
        current: !chosen,
        honoured: true,
    };
    std::iter::once(auto)
        .chain(context.monitors.iter().map(|monitor| Choice {
            shown: monitor_listed(monitor, context),
            current: chosen && placed.monitor == Some(monitor),
            honoured: true,
        }))
        .collect()
}

/// Moves `config`'s monitor one on among auto and each monitor `context`
/// gives, or back when `back`, its resolution and refresh rate back to
/// auto, as they belong to the monitor they were chosen for: the changes
/// to write; none past either end or with one monitor.
fn step_monitor(config: &mut Config, context: Context<'_>, back: bool) -> Vec<Change> {
    let monitors = context.monitors;
    if monitors.len() <= 1 {
        return Vec::new();
    }
    let placed = placement(config, monitors);
    let at = if chooses(config, &placed) {
        placed
            .monitor
            .and_then(|monitor| monitors.iter().position(|other| other == monitor))
            .map_or(0, |at| at + 1)
    } else {
        0
    };
    let positions: Vec<usize> = (0..=monitors.len()).collect();
    let Some(next) = stepped(&positions, at, back) else {
        return Vec::new();
    };
    config.monitor = next
        .checked_sub(1)
        .and_then(|at| monitors.get(at))
        .map(|monitor| Wanted::Id(monitor.kept(monitors)));
    config.resolution = None;
    config.refresh = None;
    mode_writes(config)
}

/// The changes storing `config`'s monitor, resolution and refresh rate.
fn mode_writes(config: &Config) -> Vec<Change> {
    [Setting::Monitor, Setting::Resolution, Setting::RefreshRate]
        .into_iter()
        .flat_map(|setting| writes(setting, config))
        .collect()
}

/// `config` with the mode now asked tied to `monitor`, among `monitors`:
/// a resolution or refresh rate set names the monitor it was chosen for.
fn tie(config: &mut Config, monitor: &Monitor, monitors: &[Monitor]) {
    if config.resolution.is_some() || config.refresh.is_some() {
        config.monitor = Some(Wanted::Id(monitor.kept(monitors)));
    }
}

/// The sizes a resolution can be set to on `monitor`: in full screen each
/// size its modes list, the largest first; in a window, `windowed`, those
/// smaller than its desktop both ways.
fn sizes(monitor: &Monitor, windowed: bool) -> Vec<Resolution> {
    let (width, height) = monitor.size;
    let mut sizes: Vec<Resolution> = Vec::new();
    for mode in &monitor.modes {
        let size = Resolution::of(*mode);
        let fits = !windowed || (size.width < width && size.height < height);
        if fits && !sizes.contains(&size) {
            sizes.push(size);
        }
    }
    sizes
}

/// `size` as a list shows it on `monitor`: noted as its native size.
fn size_shown(size: Resolution, monitor: &Monitor) -> Shown {
    let native = monitor.native.is_some_and(|native| size.holds(native));
    Shown::new(size.to_string(), if native { "native" } else { "" })
}

/// Auto as the resolution's list shows it: `monitor`'s desktop's size.
fn resolution_auto(monitor: &Monitor) -> Shown {
    let desktop = format!("{}x{}", monitor.size.0, monitor.size.1);
    Shown::parts("auto", &[&desktop, "the desktop's"], desktop.as_str())
}

/// How the resolution reads with `config` against `context`: auto, the
/// desktop's size; one set, noted as native where it is; one set for a
/// monitor not connected, or one the monitor does not have, as auto with
/// why.
fn resolution_shown(config: &Config, context: Context<'_>) -> Shown {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Shown::new(
            config
                .resolution
                .map_or_else(|| String::from("auto"), |size| size.to_string()),
            "",
        );
    };
    let desktop = format!("{}x{}", monitor.size.0, monitor.size.1);
    match (config.resolution, placed.resolution, &placed.gone) {
        (Some(_), _, Some(gone)) => Shown::parts(
            "auto",
            &[&desktop, &format!("kept for {gone}")],
            desktop.as_str(),
        ),
        (None, _, _) => resolution_auto(monitor),
        (Some(_), Some(size), None) => size_shown(size, monitor),
        (Some(size), None, None) => Shown::parts(
            "auto",
            &[&desktop, &format!("{size} is not listed")],
            desktop.as_str(),
        ),
    }
}

/// The resolutions offered with `config` against `context`, as [`choices`]
/// reads them: auto, then the sizes of the monitor a start goes on.
fn resolution_choices(config: &Config, context: Context<'_>) -> Vec<Choice> {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Vec::new();
    };
    let auto = Choice {
        shown: resolution_auto(monitor),
        current: placed.resolution.is_none(),
        honoured: true,
    };
    let windowed = config.display == DisplayMode::Windowed;
    std::iter::once(auto)
        .chain(sizes(monitor, windowed).into_iter().map(|size| Choice {
            shown: size_shown(size, monitor),
            current: placed.resolution == Some(size),
            honoured: true,
        }))
        .collect()
}

/// Moves `config`'s resolution one on among auto and the sizes of the
/// monitor a start goes on, or back when `back`, the monitor named with
/// it and a refresh rate that size does not list back to auto: the
/// changes to write; none past either end.
fn step_resolution(config: &mut Config, context: Context<'_>, back: bool) -> Vec<Change> {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Vec::new();
    };
    let windowed = config.display == DisplayMode::Windowed;
    let offered: Vec<Option<Resolution>> = std::iter::once(None)
        .chain(sizes(monitor, windowed).into_iter().map(Some))
        .collect();
    let Some(next) = stepped(&offered, placed.resolution, back) else {
        return Vec::new();
    };
    config.resolution = next;
    let size = next.map_or(monitor.size, |size| (size.width, size.height));
    config.refresh = placed
        .refresh
        .filter(|hertz| rates(monitor, size).contains(hertz));
    tie(config, monitor, context.monitors);
    mode_writes(config)
}

/// The refresh rates `monitor` lists at `size`, the fastest first.
fn rates(monitor: &Monitor, size: (u32, u32)) -> Vec<u32> {
    let mut rates: Vec<u32> = monitor
        .modes
        .iter()
        .filter(|mode| (mode.width, mode.height) == size)
        .map(|mode| mode.hertz)
        .collect();
    rates.dedup();
    rates
}

/// The refresh rate auto comes to on `monitor` at `size`: the desktop's
/// where that size lists it, else the fastest listed there, else the
/// desktop's; none when no rate is known.
fn auto_rate(monitor: &Monitor, size: (u32, u32)) -> Option<u32> {
    let listed = rates(monitor, size);
    let desktop = monitor.desktop().hertz;
    if listed.contains(&desktop) {
        Some(desktop)
    } else {
        listed
            .first()
            .copied()
            .or_else(|| (desktop > 0).then_some(desktop))
    }
}

/// The console's frame rate, 30 a second. Unlimited frames are read
/// against it.
const CONSOLE_RATE: u32 = 30;

/// What a monitor's refresh rates are read against: the frames a second
/// shown, whether its last full-screen start went through Windows (which
/// keeps the refresh fixed), and the fastest listed rate that shows each
/// frame evenly.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// The frames a second shown.
    frames: u32,
    /// Whether frames went through Windows at its last full-screen start.
    composed: bool,
    /// The fastest rate listed that shows each frame evenly.
    even: Option<u32>,
}

/// How refresh rates read on `monitor` at `size`, for `config` and
/// `context`.
fn pace(config: &Config, context: Context<'_>, monitor: &Monitor, size: (u32, u32)) -> Pace {
    let frames = shown_rate(config, context);
    Pace {
        frames,
        composed: last_route(monitor, context).is_some_and(|last| !last.direct),
        even: rates(monitor, size)
            .into_iter()
            .find(|hertz| *hertz >= frames && hertz.is_multiple_of(frames)),
    }
}

/// The frames a second the display shows: the frame rate set (30 when
/// unlimited) times the frames frame generation adds where it runs.
fn shown_rate(config: &Config, context: Context<'_>) -> u32 {
    config
        .frame_rate
        .per_second()
        .unwrap_or(CONSOLE_RATE)
        .max(1)
        .saturating_mul(frames_made(config, context))
}

/// The frames frame generation shows for each frame the game draws. It
/// is one when frame generation does not run: off, DLSS's own choice
/// (not in this build), DLSS frames without DLSS files, a DLSS upscaling
/// or hardware-accelerated GPU scheduling, or FSR frames without FSR files
/// or beside the game's own upscaler.
fn frames_made(config: &Config, context: Context<'_>) -> u32 {
    let runs = context.series.caps(config.graphics.frame_generation);
    let upscaler = config.graphics.upscaling_runs(context.card_facts());
    let made = match runs.kind() {
        None => false,
        Some(FrameKind::Fsr) => context.fsr && upscaler != Upscaling::Game,
        Some(FrameKind::Dlss) => {
            runs != FrameGeneration::DlssDynamic
                && context.dlss
                && !context.scheduling_off
                && matches!(upscaler, Upscaling::Dlss(_))
        }
    };
    if made { runs.count() } else { 1 }
}

/// How a refresh rate of `hertz` (shown as `rate`) reads at `pace`.
/// Below the frames a second, frames are dropped: a warning. At a whole
/// multiple, each frame shows evenly. Otherwise the rate needs variable
/// refresh, unless the monitor's last full-screen start went through
/// Windows, which keeps the refresh fixed. Then it judders: a warning
/// that names the even rate the monitor lists.
fn rate_note(rate: String, hertz: u32, pace: Pace) -> Shown {
    let frames = pace.frames;
    if hertz < frames {
        return Shown::new(rate, format!("below {frames}: frames are dropped")).warned();
    }
    if hertz.is_multiple_of(frames) {
        return Shown::new(rate, format!("even at {frames} a second"));
    }
    if pace.composed {
        let even = pace.even.map(|even| format!("{even} Hz is even"));
        let mut parts = vec!["judders here: no variable refresh"];
        parts.extend(even.as_deref());
        return Shown::parts(rate, &parts, "judders here").warned();
    }
    Shown::new(rate, "wants variable refresh")
}

/// Auto as the refresh rate's list shows it: the rate it comes to on
/// `monitor` at `size`, read at `pace`.
fn refresh_auto(monitor: &Monitor, size: (u32, u32), pace: Pace) -> Shown {
    match auto_rate(monitor, size) {
        Some(hertz) => {
            let rate = format!("{hertz} Hz");
            let read = rate_note(rate.clone(), hertz, pace);
            let mut parts = vec![rate.as_str()];
            parts.extend(read.note.iter().map(String::as_str));
            let shown = Shown::parts("auto", &parts, rate.as_str());
            if read.warning { shown.warned() } else { shown }
        }
        None => Shown::new("auto", ""),
    }
}

/// How the refresh rate reads with `config` against `context`: auto, the
/// rate it comes to; one set, with what it comes to; one set for a monitor
/// not connected, or one the monitor does not list at the resolution, as
/// auto with why.
fn refresh_shown(config: &Config, context: Context<'_>) -> Shown {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Shown::new(
            config
                .refresh
                .map_or_else(|| String::from("auto"), |hertz| format!("{hertz} Hz")),
            "",
        );
    };
    let size = placed.size().unwrap_or(monitor.size);
    let at = pace(config, context, monitor, size);
    let auto = auto_rate(monitor, size).map_or_else(String::new, |hertz| format!("{hertz} Hz"));
    match (config.refresh, placed.refresh, &placed.gone) {
        (Some(_), _, Some(gone)) => {
            Shown::parts("auto", &[&auto, &format!("kept for {gone}")], auto.as_str())
        }
        (None, _, _) => refresh_auto(monitor, size, at),
        (Some(_), Some(hertz), None) => rate_note(format!("{hertz} Hz"), hertz, at),
        (Some(hertz), None, None) => Shown::parts(
            "auto",
            &[&auto, &format!("{hertz} Hz is not listed")],
            auto.as_str(),
        ),
    }
}

/// The refresh rates offered with `config` against `context`, as
/// [`choices`] reads them: auto, then the rates the monitor a start goes on
/// lists at the resolution, the fastest first.
fn refresh_choices(config: &Config, context: Context<'_>) -> Vec<Choice> {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Vec::new();
    };
    let size = placed.size().unwrap_or(monitor.size);
    let at = pace(config, context, monitor, size);
    let auto = Choice {
        shown: refresh_auto(monitor, size, at),
        current: placed.refresh.is_none(),
        honoured: true,
    };
    std::iter::once(auto)
        .chain(rates(monitor, size).into_iter().map(|hertz| Choice {
            shown: rate_note(format!("{hertz} Hz"), hertz, at),
            current: placed.refresh == Some(hertz),
            honoured: true,
        }))
        .collect()
}

/// Moves `config`'s refresh rate one on among auto and the rates the
/// monitor a start goes on lists at the resolution, or back when `back`,
/// the monitor named with it: the changes to write; none past either end.
fn step_refresh(config: &mut Config, context: Context<'_>, back: bool) -> Vec<Change> {
    let placed = placement(config, context.monitors);
    let Some(monitor) = placed.monitor else {
        return Vec::new();
    };
    let size = placed.size().unwrap_or(monitor.size);
    let offered: Vec<Option<u32>> = std::iter::once(None)
        .chain(rates(monitor, size).into_iter().map(Some))
        .collect();
    let Some(next) = stepped(&offered, placed.refresh, back) else {
        return Vec::new();
    };
    config.resolution = placed.resolution;
    config.refresh = next;
    tie(config, monitor, context.monitors);
    mode_writes(config)
}

/// The display modes this build offers: fullscreen and a window, its
/// fullscreen being a borderless window already.
fn display_choices() -> Vec<DisplayMode> {
    DisplayMode::ALL
        .into_iter()
        .filter(|mode| *mode != DisplayMode::Borderless)
        .collect()
}

/// The card memory limits offered against `context`: auto, then whole
/// gigabytes up to the card's own.
fn memory_limits_offered(context: Context<'_>) -> Vec<VramLimit> {
    let most = context
        .card_gigabytes()
        .map_or(VRAM_LIMIT_MOST, |gigabytes| {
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

/// What the frame rate shows for `rate` on a display refreshing `refresh`
/// times a second, when that is known: 30 as the console; any other
/// untested, and smooth only at a variable refresh where the display's
/// refreshes are no whole number of its frames, as for unlimited.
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
pub fn uneven(frames: u32, refresh: Option<f64>) -> bool {
    refresh
        .map(|hertz| hertz / f64::from(frames))
        .is_some_and(|share| (share - share.round()).abs() > 0.05)
}

/// Moves `setting` of `config` one value on, or back when `back`, against
/// `context`; the changes to write, empty when the value stayed, as it does
/// for a setting a start does not honour with these settings.
pub fn step(
    setting: Setting,
    config: &mut Config,
    context: Context<'_>,
    back: bool,
) -> Vec<Change> {
    if !honoured(setting, config, context) {
        return Vec::new();
    }
    match setting {
        Setting::Preset => return step_preset(config, context, back),
        Setting::Monitor => return step_monitor(config, context, back),
        Setting::Resolution => return step_resolution(config, context, back),
        Setting::RefreshRate => return step_refresh(config, context, back),
        _ => {}
    }
    let graphics = &mut config.graphics;
    let moved = match setting {
        Setting::Preset | Setting::Monitor | Setting::Resolution | Setting::RefreshRate => false,
        Setting::FrameGeneration => stepped(
            &frames_offered(context.series),
            graphics.frame_generation,
            back,
        )
        .map(|next| graphics.frame_generation = next)
        .is_some(),
        Setting::DlssModel => stepped(&model_choices(), graphics.dlss_preset, back)
            .map(|next| graphics.dlss_preset = next)
            .is_some(),
        Setting::Upscaling => stepped(&upscaling_choices(), graphics.upscaling, back)
            .map(|next| graphics.upscaling = next)
            .is_some(),
        Setting::Sharpening => sharpening_stepped(graphics.sharpening, back)
            .map(|next| graphics.sharpening = next)
            .is_some(),
        Setting::RayTracing => stepped(&RayTracing::ALL, graphics.ray_tracing, back)
            .map(|next| graphics.ray_tracing = next)
            .is_some(),
        Setting::FrameRate => stepped(&FrameRate::ALL, config.frame_rate, back)
            .map(|next| config.frame_rate = next)
            .is_some(),
        Setting::Display => stepped(&display_choices(), config.display, back)
            .map(|next| config.display = next)
            .is_some(),
        Setting::Output => {
            config.console != Console::SeriesS
                && stepped(
                    &outputs_offered(config, context, Output::by_shape()),
                    config.output,
                    back,
                )
                .map(|next| config.output = next)
                .is_some()
        }
        Setting::Hud => stepped(&Hud::ALL, config.hud, back)
            .map(|next| config.hud = next)
            .is_some(),
        Setting::Textures => stepped(&TextureDetail::ALL, graphics.texture_detail, back)
            .map(|next| graphics.texture_detail = next)
            .is_some(),
        Setting::CardMemory => stepped(&memory_limits_offered(context), graphics.vram_limit, back)
            .map(|next| graphics.vram_limit = next)
            .is_some(),
        Setting::DarkAreas => {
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
        Setting::Console => stepped(&Console::ALL, config.console, back)
            .map(|next| config.console = next)
            .is_some(),
        Setting::Warm => {
            config.warm = !config.warm;
            true
        }
    };
    if moved {
        writes(setting, config)
    } else {
        Vec::new()
    }
}

/// The settings a preset sets.
const PRESET_PARTS: [Setting; 3] = [
    Setting::Upscaling,
    Setting::FrameGeneration,
    Setting::Textures,
];

/// Moves `config` to the preset after the one it comes to against
/// `context`, or before it when `back`, among the presets whose frame
/// generation the card offers, from a mix of no preset to the first, or
/// the last going back: the changes the three settings it sets write,
/// none past either end.
fn step_preset(config: &mut Config, context: Context<'_>, back: bool) -> Vec<Change> {
    let offered: Vec<Preset> = Preset::ALL
        .into_iter()
        .filter(|preset| {
            context
                .series
                .frames()
                .contains(&preset.values(context.series.rtx()).1)
        })
        .collect();
    let next = match Preset::of(config, context) {
        Some(now) => stepped(&offered, now, back),
        None if back => offered.last().copied(),
        None => offered.first().copied(),
    };
    let Some(preset) = next else {
        return Vec::new();
    };
    preset.set(config, context.series.rtx());
    PRESET_PARTS
        .into_iter()
        .flat_map(|part| writes(part, config))
        .collect()
}

/// Every setting of `config` a start honours put back to its default, the
/// others kept as they are: the changes to write.
pub fn reset(config: &mut Config) -> Vec<Change> {
    let settings: Vec<Setting> = Setting::ALL
        .into_iter()
        .filter(|setting| setting.honoured())
        .collect();
    for &setting in &settings {
        match setting {
            Setting::Preset => {}
            Setting::FrameGeneration => {
                config.graphics.frame_generation = FrameGeneration::default();
            }
            Setting::Upscaling => config.graphics.upscaling = None,
            Setting::DlssModel => config.graphics.dlss_preset = None,
            Setting::Sharpening => config.graphics.sharpening = Sharpening::Auto,
            Setting::RayTracing => config.graphics.ray_tracing = RayTracing::default(),
            Setting::FrameRate => config.frame_rate = FrameRate::default(),
            Setting::Display => config.display = DisplayMode::default(),
            Setting::Monitor => config.monitor = None,
            Setting::Resolution => config.resolution = None,
            Setting::RefreshRate => config.refresh = None,
            Setting::Output => config.output = Output::default(),
            Setting::Hud => config.hud = Hud::default(),
            Setting::Textures => config.graphics.texture_detail = TextureDetail::default(),
            Setting::CardMemory => config.graphics.vram_limit = VramLimit::default(),
            Setting::DarkAreas => config.graphics.dark_areas = None,
            Setting::Console => config.console = Console::default(),
            Setting::Warm => config.warm = true,
        }
    }
    settings
        .into_iter()
        .flat_map(|setting| writes(setting, config))
        .collect()
}

/// The change that stores `setting`'s value in `config`: its key taken out
/// at the default, set otherwise. A preset stores nothing here, its
/// settings storing their own.
pub fn writes(setting: Setting, config: &Config) -> Vec<Change> {
    let graphics = &config.graphics;
    let change = match setting {
        Setting::Preset => return Vec::new(),
        Setting::DlssModel => match graphics.dlss_preset {
            None => Change::clear("graphics", "dlss_preset"),
            Some(model) => Change::set("graphics", "dlss_preset", quoted(model.key())),
        },
        Setting::Upscaling => match graphics.upscaling {
            None => Change::clear("graphics", "upscaling"),
            Some(upscaling) => Change::set("graphics", "upscaling", quoted(upscaling.key())),
        },
        Setting::Sharpening => match graphics.sharpening {
            Sharpening::Auto => Change::clear("graphics", "sharpening"),
            Sharpening::Strength(strength) if strength <= 0.0 => {
                Change::set("graphics", "sharpening", quoted("off"))
            }
            Sharpening::Strength(strength) => {
                Change::set("graphics", "sharpening", format!("{strength}"))
            }
        },
        Setting::FrameGeneration => match graphics.frame_generation {
            FrameGeneration::Off => Change::clear("graphics", "frame_generation"),
            frames => Change::set("graphics", "frame_generation", quoted(frames.key())),
        },
        Setting::RayTracing => match graphics.ray_tracing {
            RayTracing::Hardware => Change::clear("graphics", "ray_tracing"),
            tracing => Change::set("graphics", "ray_tracing", quoted(tracing.key())),
        },
        Setting::FrameRate => match config.frame_rate {
            FrameRate::Thirty => Change::clear("game", "frame_rate"),
            rate => Change::set("game", "frame_rate", rate.toml()),
        },
        Setting::Display => match config.display {
            DisplayMode::Fullscreen => Change::clear("game", "display"),
            mode => Change::set("game", "display", quoted(mode.key())),
        },
        Setting::Monitor => match &config.monitor {
            None | Some(Wanted::Main) => Change::clear("game", "monitor"),
            Some(wanted) => Change::set("game", "monitor", quoted(&wanted.to_string())),
        },
        Setting::Resolution => match config.resolution {
            None => Change::clear("game", "resolution"),
            Some(size) => Change::set("game", "resolution", quoted(&size.to_string())),
        },
        Setting::RefreshRate => match config.refresh {
            None => Change::clear("game", "refresh"),
            Some(hertz) => Change::set("game", "refresh", hertz.to_string()),
        },
        Setting::Output => match config.output {
            Output::Auto => Change::clear("game", "output"),
            output => Change::set("game", "output", quoted(&output.key())),
        },
        Setting::Hud => match config.hud {
            Hud::Wide => Change::clear("game", "hud"),
            hud @ Hud::Console => Change::set("game", "hud", quoted(hud.key())),
        },
        Setting::Textures => match graphics.texture_detail {
            TextureDetail::Auto => Change::clear("graphics", "texture_detail"),
            detail => Change::set("graphics", "texture_detail", quoted(detail.key())),
        },
        Setting::CardMemory => match graphics.vram_limit {
            VramLimit::Auto => Change::clear("graphics", "vram_limit"),
            VramLimit::Gigabytes(gigabytes) => {
                Change::set("graphics", "vram_limit", gigabytes.to_string())
            }
        },
        Setting::DarkAreas => match graphics.dark_areas {
            None => Change::clear("graphics", "dark_areas"),
            Some(share) => Change::set("graphics", "dark_areas", format!("{share:.1}")),
        },
        Setting::Console => match config.console {
            Console::SeriesX => Change::clear("game", "console"),
            console @ Console::SeriesS => Change::set("game", "console", quoted(console.key())),
        },
        Setting::Warm => {
            if config.warm {
                Change::clear("play", "warm")
            } else {
                Change::set("play", "warm", "false")
            }
        }
    };
    vec![change]
}

/// A setting handed in with values of its own, as the game's own settings
/// come from the table of the build that holds them, which this crate
/// cannot name: listed, read, stepped and written as Ravana's own are. Left
/// unset it keeps the game's own value, which is the console's when that
/// is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handed {
    /// Its key in `ravana.toml`'s `[game]`.
    pub key: &'static str,
    /// Its name on a screen.
    pub label: &'static str,
    /// What it changes, in a sentence or two.
    pub about: &'static str,
    /// The group it is listed under.
    pub group: &'static str,
    /// The values it offers, in the order the arrows step through them.
    pub values: Vec<&'static str>,
    /// The value the game gives it on its own as the console, when known.
    pub console: Option<&'static str>,
    /// Whether a change reaches the picture at once, rather than at the
    /// frame reset it asks for.
    pub at_once: bool,
}

/// What a setting handed in is left at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The game's own value, its key out of `ravana.toml`.
    Own,
    /// One of its values.
    Set(&'static str),
}

impl Handed {
    /// The value `text` names among the values, any case.
    fn value_of(&self, text: &str) -> Option<&'static str> {
        self.values
            .iter()
            .copied()
            .find(|value| value.eq_ignore_ascii_case(text.trim()))
    }

    /// What it offers, in order: the game's own value first while the
    /// console's is not known, as a state of its own, then each value.
    fn states(&self) -> Vec<State> {
        let own = self.console.is_none().then_some(State::Own);
        own.into_iter()
            .chain(self.values.iter().map(|value| State::Set(value)))
            .collect()
    }

    /// The state `set` names: the value it names, or the game's own when
    /// it names none, which is the console's value when known.
    fn now(&self, set: Option<&str>) -> State {
        set.and_then(|set| self.value_of(set))
            .or(self.console)
            .map_or(State::Own, State::Set)
    }

    /// How `state` reads: a value, noted as the console's when it is; the
    /// game's own value, not known yet.
    fn shown_as(&self, state: State) -> Shown {
        match state {
            State::Set(value) if Some(value) == self.console => Shown::new(value, CONSOLE),
            State::Set(value) => Shown::new(value, ""),
            State::Own => Shown::new(GAME_OWN, NOT_KNOWN),
        }
    }

    /// How it reads with `set`, the value `ravana.toml` holds for it, or
    /// none for the game's own.
    pub fn shown(&self, set: Option<&str>) -> Shown {
        self.shown_as(self.now(set))
    }

    /// Every state it offers, the one `set` names current, the console's
    /// value noted.
    pub fn choices(&self, set: Option<&str>) -> Vec<Choice> {
        let now = self.now(set);
        self.states()
            .into_iter()
            .map(|state| Choice {
                shown: self.shown_as(state),
                current: state == now,
                honoured: true,
            })
            .collect()
    }

    /// The state after the one `set` names, or before it when `back`;
    /// `None` at the ends, where it stays.
    pub fn step(&self, set: Option<&str>, back: bool) -> Option<State> {
        let states = self.states();
        let now = self.now(set);
        let at = states.iter().position(|state| *state == now).unwrap_or(0);
        let next = if back { at.checked_sub(1)? } else { at + 1 };
        states.get(next).copied()
    }

    /// The change that stores `state`: the key taken out for the game's
    /// own value or the console's, set otherwise.
    pub fn writes(&self, state: State) -> Change {
        match state {
            State::Set(value) if Some(value) != self.console => {
                Change::set("game", self.key, quoted(value))
            }
            State::Set(_) | State::Own => Change::clear("game", self.key),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::display::{DisplayMode, FrameRate, Vrr};
    use crate::graphics::{
        DlssMode, DlssModel, FrameGeneration, FsrMode, Graphics, RayTracing, RtxSeries, Sharpening,
        TextureDetail, Upscaling, VramLimit,
    };
    use crate::monitor::{Mode, Monitor, MonitorId, Resolution, Wanted};
    use crate::output::Hud;
    use crate::routes::{Route, Routes, key};
    use crate::settings::Change;
    use crate::{Config, ConfigOverrides, Console, Output};

    use super::{
        CONSOLE, Choice, Context, GAME_OWN, Handed, NOT_KNOWN, NOT_YET_BRIEF, Preset, RAYS_ONLY,
        SIXTEEN_NINE_SAME, Setting, State, applies, card_gigabytes, choices, default_words,
        honoured, output_by, outputs_offered, placement, reset, shown, step, strength_words, value,
        why_not, writes,
    };

    /// No change to write.
    const NONE: Vec<Change> = Vec::new();

    /// AMD FSR's frame generation as a list reads it without its files.
    const FSR_NO_FILES: &str = "AMD FSR 2x | needs its files · get FSR below";

    /// The settings with nothing chosen, Ravana's home in `home`.
    fn config(home: PathBuf) -> Config {
        Config {
            game_dir: None,
            game_from: None,
            home,
            source: None,
            console: Console::SeriesX,
            output: Output::Auto,
            hud: Hud::Wide,
            graphics: Graphics::default(),
            display: DisplayMode::Fullscreen,
            monitor: None,
            resolution: None,
            refresh: None,
            frame_rate: FrameRate::Thirty,
            vrr: Vrr::Auto,
            warm: true,
        }
    }

    /// The laptop this was tested on: an 8 GB NVIDIA RTX card and a
    /// 2560x1600 panel at 240 Hz, the build known, DLSS's files not here,
    /// its monitors not read.
    fn laptop() -> Context<'static> {
        Context {
            display: Some((2560, 1600)),
            refresh: Some(240.0),
            monitors: &[],
            card: None,
            routes: None,
            card_memory: 8 << 30,
            series: RtxSeries::Fifty,
            amd: false,
            scheduling_off: false,
            known: true,
            structures: false,
            dlss: false,
            fsr: false,
        }
    }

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
    /// laptop's own 2560x1600 output: Ravana's choice first, DLSS
    /// Performance on its 8 GB card; the size DLSS draws and its share of
    /// the output's pixels, DLAA every pixel, the game's own as the
    /// console; the value set is marked; without DLSS's files each DLSS
    /// mode says it needs them; AMD FSR's modes follow, each with the size
    /// it draws and its share, native AA every pixel, once FSR's files are
    /// here, and saying they need them while they are not.
    #[test]
    fn upscaling_choices_read_for_this_pc() {
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Balanced));
        let fetched = Context {
            dlss: true,
            ..laptop()
        };
        let listed = choices(Setting::Upscaling, &config, fetched);
        assert_eq!(
            read_out(&listed)[..7],
            [
                "auto | DLSS Performance · 1280x800 · 25% of the pixels",
                "the game's own | as the console",
                "DLAA | 2560x1600 · every pixel",
                "DLSS Quality | 1696x1056 · 44% of the pixels",
                "*DLSS Balanced | 1472x928 · 33% of the pixels",
                "DLSS Performance | 1280x800 · 25% of the pixels",
                "DLSS Ultra Performance | 853x533 · 11% of the pixels",
            ]
        );
        assert_eq!(listed.len(), 12);
        assert!(listed.iter().all(|choice| choice.honoured));
        assert_eq!(listed[4].shown.brief, "1472x928");
        let missing = choices(Setting::Upscaling, &config, laptop());
        assert_eq!(
            missing[3].shown.note_text(),
            "needs its files · get DLSS below"
        );
        assert_eq!(missing[3].shown.brief, "no files");
        config.graphics.upscaling = Some(Upscaling::Fsr(FsrMode::Quality));
        let amd = Context {
            fsr: true,
            ..fetched
        };
        let listed = choices(Setting::Upscaling, &config, amd);
        assert_eq!(
            read_out(&listed)[7..],
            [
                "AMD FSR Native AA | 2560x1600 · every pixel",
                "*AMD FSR Quality | 1696x1056 · 44% of the pixels",
                "AMD FSR Balanced | 1504x928 · 34% of the pixels",
                "AMD FSR Performance | 1280x800 · 25% of the pixels",
                "AMD FSR Ultra Performance | 848x528 · 11% of the pixels",
            ]
        );
        assert!(listed.iter().all(|choice| choice.honoured));
        let unfetched = choices(Setting::Upscaling, &config, fetched);
        assert_eq!(
            (
                unfetched[8].shown.note_text().as_str(),
                unfetched[8].shown.brief.as_str()
            ),
            ("needs its files · get FSR below", "no files")
        );
    }

    /// Left to Ravana, as by default, upscaling reads auto with what it
    /// comes to and why: on the RTX card once DLSS's files are here, DLSS
    /// Performance with the laptop's 8 GB and DLSS Balanced with 12 GB or
    /// with its memory not known; the game's own while the files are not
    /// here, naming the mode they would bring, and the game's own on a card
    /// that is not an RTX card; a value set reads as itself and wins; the
    /// arrows step from auto to the game's own, written, and back, the key
    /// taken out, and stop at auto.
    #[test]
    fn upscaling_left_to_ravana_reads_for_the_card() {
        let mut config = config(PathBuf::from("home"));
        let at = laptop();
        let fetched = Context { dlss: true, ..at };
        let other = Context {
            series: RtxSeries::None,
            ..fetched
        };
        let read = |config: &Config, context| {
            let read = shown(Setting::Upscaling, config, context);
            let note = read.note_text();
            (read.value, note, read.brief)
        };
        assert_eq!(
            read(&config, fetched),
            (
                String::from("auto"),
                String::from("DLSS Performance · 1280x800 · 25% of the pixels"),
                String::from("DLSS Performance")
            )
        );
        let large = Context {
            card_memory: 12 << 30,
            ..fetched
        };
        let unknown = Context {
            card_memory: 0,
            ..fetched
        };
        for context in [large, unknown] {
            assert_eq!(
                read(&config, context).1,
                "DLSS Balanced · 1472x928 · 33% of the pixels"
            );
        }
        assert_eq!(
            read(&config, at),
            (
                String::from("auto"),
                String::from("the game's own · DLSS Performance needs its files"),
                String::from("the game's own")
            )
        );
        assert_eq!(
            read(
                &config,
                Context {
                    dlss: false,
                    ..large
                }
            )
            .1,
            "the game's own · DLSS Balanced needs its files"
        );
        assert_eq!(
            read(&config, other).1,
            "the game's own · DLSS needs an NVIDIA RTX card"
        );
        assert_eq!(
            default_words(Setting::Upscaling, &config, at),
            "auto by default"
        );
        assert!(choices(Setting::Upscaling, &config, at)[0].current);
        assert_eq!(step(Setting::Upscaling, &mut config, at, true), NONE);
        let changes = step(Setting::Upscaling, &mut config, at, false);
        assert_eq!(
            (changes[0].key, changes[0].value.as_deref()),
            ("upscaling", Some("\"game\""))
        );
        assert_eq!(config.graphics.upscaling, Some(Upscaling::Game));
        assert_eq!(read(&config, fetched).0, "the game's own");
        assert_eq!(
            config.graphics.upscaling_runs(fetched.card_facts()),
            Upscaling::Game
        );
        let changes = step(Setting::Upscaling, &mut config, at, true);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.graphics.upscaling, None);
    }

    /// Left to Ravana on an AMD card, upscaling reads auto with AMD FSR's
    /// mode once FSR's files are here, Performance with the 8 GB and
    /// Balanced with 16 GB, each with the size it draws and that size's
    /// share of the pixels; the game's own naming the mode while they are
    /// not, DLSS's files changing nothing there; and a start runs the same.
    #[test]
    fn upscaling_left_to_ravana_reads_for_an_amd_card() {
        let config = config(PathBuf::from("home"));
        let amd = Context {
            series: RtxSeries::None,
            amd: true,
            ..laptop()
        };
        let fetched = Context { fsr: true, ..amd };
        let read = |context| {
            let read = shown(Setting::Upscaling, &config, context);
            let note = read.note_text();
            (read.value, note, read.brief)
        };
        assert_eq!(
            read(fetched),
            (
                String::from("auto"),
                String::from("AMD FSR Performance · 1280x800 · 25% of the pixels"),
                String::from("AMD FSR Performance")
            )
        );
        assert_eq!(
            read(Context {
                card_memory: 16 << 30,
                ..fetched
            })
            .1,
            "AMD FSR Balanced · 1504x928 · 34% of the pixels"
        );
        assert_eq!(
            read(Context { dlss: true, ..amd }).1,
            "the game's own · AMD FSR Performance needs its files"
        );
        assert_eq!(
            config.graphics.upscaling_runs(fetched.card_facts()),
            Upscaling::Fsr(FsrMode::Performance)
        );
    }

    /// The two-choice settings say briefly what each choice means; card
    /// memory offers auto and the card's sizes; the dark areas' share
    /// lists six values around the one set; the presets, each with the
    /// settings it sets, and the textures list theirs honoured; and each
    /// setting names its default.
    #[test]
    fn every_setting_lists_its_choices() {
        let config = config(PathBuf::from("home"));
        let at = laptop();
        let read = |setting| read_out(&choices(setting, &config, at));
        assert_eq!(
            read(Setting::Display),
            [
                "*fullscreen | straight to the display",
                "window | the desktop around it"
            ]
        );
        assert_eq!(
            read(Setting::Console),
            [
                "*Xbox Series X | 13.5 GiB of memory",
                "Xbox Series S | 7.6 GiB of memory · 1920x1080"
            ]
        );
        assert_eq!(
            read(Setting::Warm),
            [
                "*built before play | play does not stall",
                "built while playing | play can stall"
            ]
        );
        assert_eq!(
            read(Setting::Hud),
            [
                "*wide | to the picture's edges",
                "16:9 | centred · the view still wide"
            ]
        );
        assert_eq!(
            read(Setting::CardMemory),
            ["*auto | 8 GB on this card", "6 GB | ", "7 GB | ", "8 GB | "]
        );
        assert_eq!(
            read(Setting::DarkAreas),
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
        let top = read_out(&choices(Setting::DarkAreas, &far, at));
        assert_eq!(top.first().map(String::as_str), Some("3.5 | "));
        assert_eq!(top.last().map(String::as_str), Some("*4.0 | "));
        let presets = choices(Setting::Preset, &config, at);
        assert_eq!(
            read_out(&presets),
            [
                "*as the console | the game's own upscaler",
                "quality | DLSS Quality",
                "balanced | DLSS Balanced",
                "performance | DLSS Performance · textures on demand"
            ]
        );
        assert!(presets.iter().all(|choice| choice.honoured));
        assert!(
            choices(Setting::Textures, &config, at)
                .iter()
                .all(|choice| choice.honoured)
        );
        assert_eq!(read(Setting::FrameRate).len(), 6);
        assert_eq!(read(Setting::FrameGeneration).len(), 8);
        assert_eq!(
            read(Setting::Output)[0],
            "*auto | 2560x1600, this display's own"
        );
        let words = |setting| default_words(setting, &config, at);
        assert_eq!(words(Setting::Upscaling), "auto by default");
        assert_eq!(words(Setting::Preset), "as the console by default");
        assert_eq!(words(Setting::DarkAreas), "0.8 by default");
        assert_eq!(words(Setting::Warm), "built before play by default");
        assert_eq!(words(Setting::Hud), "wide by default");
    }

    /// The HUD's place steps between wide and 16:9 on an output of another
    /// shape, writing `[game] hud` and taking it out at wide, and stops at
    /// either end; on a 16:9 output, as a Series S and for a build Ravana
    /// does not know, both are the same, so it reads so and does not step.
    #[test]
    fn the_hud_steps_off_16_9() {
        let mut config = config(PathBuf::from("home"));
        let at = laptop();
        assert!(applies(Setting::Hud, &config, at));
        let changes = step(Setting::Hud, &mut config, at, false);
        assert_eq!(
            (
                changes[0].table,
                changes[0].key,
                changes[0].value.as_deref()
            ),
            ("game", "hud", Some("\"16:9\""))
        );
        assert_eq!(config.hud, Hud::Console);
        assert_eq!(
            shown(Setting::Hud, &config, at).note_text(),
            "centred · the view still wide"
        );
        assert_eq!(step(Setting::Hud, &mut config, at, false), NONE);
        assert_eq!(step(Setting::Hud, &mut config, at, true)[0].value, None);
        assert_eq!(config.hud, Hud::Wide);
        config.output = Output::P1440;
        assert!(!applies(Setting::Hud, &config, at));
        assert_eq!(
            shown(Setting::Hud, &config, at).note_text(),
            SIXTEEN_NINE_SAME
        );
        assert_eq!(step(Setting::Hud, &mut config, at, false), NONE);
        config.output = Output::Size(3440, 1440);
        assert!(applies(Setting::Hud, &config, at));
        let unknown = Context { known: false, ..at };
        assert!(!applies(Setting::Hud, &config, unknown));
        config.console = Console::SeriesS;
        assert!(!applies(Setting::Hud, &config, at));
    }

    /// The presets read back from the three settings they set, the
    /// upscaling left to Ravana read as what it chooses and the textures as
    /// whether they come on demand on the card: the game's own without
    /// DLSS's files; with them DLSS Performance on the 8 GB laptop card,
    /// where textures at auto come on demand, and DLSS Balanced on a 12 GB
    /// card, where they stay whole; any other mix reads custom; a step from
    /// custom takes the first preset,
    /// writing its three settings, the game's own upscaler by its key as
    /// the default is Ravana's choice, the next steps the following ones,
    /// and no step goes past either end.
    #[test]
    fn presets_read_back() {
        let mut config = config(PathBuf::from("home"));
        let at = laptop();
        let fetched = Context { dlss: true, ..at };
        assert_eq!(Preset::of(&config, at), Some(Preset::Console));
        assert_eq!(Preset::of(&config, fetched), Some(Preset::Performance));
        let large = Context {
            card_memory: 12 << 30,
            ..fetched
        };
        assert_eq!(Preset::of(&config, large), Some(Preset::Balanced));
        config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(Preset::of(&config, fetched), Some(Preset::Console));
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Balanced));
        assert_eq!(Preset::of(&config, at), Some(Preset::Balanced));
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Performance));
        config.graphics.texture_detail = TextureDetail::OnDemand;
        assert_eq!(Preset::of(&config, at), Some(Preset::Performance));
        config.graphics.frame_generation = FrameGeneration::Dlss2x;
        assert_eq!(Preset::of(&config, at), None);
        let read = shown(Setting::Preset, &config, laptop());
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("custom", "the settings below")
        );
        let written = |changes: Vec<Change>| -> Vec<(&str, Option<String>)> {
            changes
                .into_iter()
                .map(|change| (change.key, change.value))
                .collect()
        };
        let first = step(Setting::Preset, &mut config, at, false);
        assert_eq!(Preset::of(&config, at), Some(Preset::Console));
        assert_eq!(
            written(first),
            [
                ("upscaling", Some(String::from("\"game\""))),
                ("frame_generation", None),
                ("texture_detail", None)
            ]
        );
        assert_eq!(step(Setting::Preset, &mut config, laptop(), true), NONE);
        for preset in &Preset::ALL[1..] {
            assert_eq!(step(Setting::Preset, &mut config, at, false).len(), 3);
            assert_eq!(Preset::of(&config, at), Some(*preset));
        }
        assert_eq!(config.graphics.texture_detail, TextureDetail::OnDemand);
        assert_eq!(step(Setting::Preset, &mut config, laptop(), false), NONE);
        let back = step(Setting::Preset, &mut config, at, true);
        assert_eq!(Preset::of(&config, at), Some(Preset::Balanced));
        assert_eq!(written(back)[2], ("texture_detail", None));
    }

    /// On a card that is not an RTX card each preset sets AMD FSR's tier in
    /// place of DLSS's, so none sets a DLSS mode the card cannot run, and an
    /// RTX card's keep DLSS's: on an AMD card with FSR's files the settings
    /// chosen for it read as the performance preset with the 8 GB and the
    /// balanced one with 16 GB, never custom, each saying it sets AMD FSR;
    /// without the files they read as the console, and a step writes FSR's
    /// tier all the same, on an AMD card and on any other card that is not
    /// an RTX card.
    #[test]
    fn presets_take_fsr_where_dlss_cannot_run() {
        let mut config = config(PathBuf::from("home"));
        for preset in Preset::ALL {
            assert!(
                !matches!(preset.values(false).0, Upscaling::Dlss(_)),
                "{preset:?}"
            );
            assert!(
                !matches!(preset.values(true).0, Upscaling::Fsr(_)),
                "{preset:?}"
            );
        }
        let amd = Context {
            series: RtxSeries::None,
            amd: true,
            ..laptop()
        };
        let fetched = Context { fsr: true, ..amd };
        assert_eq!(Preset::of(&config, fetched), Some(Preset::Performance));
        let read = shown(Setting::Preset, &config, fetched);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("performance", "AMD FSR Performance · textures on demand")
        );
        let large = Context {
            card_memory: 16 << 30,
            ..fetched
        };
        assert_eq!(Preset::of(&config, large), Some(Preset::Balanced));
        assert_eq!(Preset::of(&config, amd), Some(Preset::Console));
        let first = step(Setting::Preset, &mut config, amd, false);
        assert_eq!(
            (first[0].key, first[0].value.as_deref()),
            ("upscaling", Some("\"fsr-quality\""))
        );
        assert_eq!(Preset::of(&config, amd), Some(Preset::Quality));
        let other = Context { amd: false, ..amd };
        assert_eq!(Preset::of(&config, other), Some(Preset::Quality));
        let next = step(Setting::Preset, &mut config, other, false);
        assert_eq!(next[0].value.as_deref(), Some("\"fsr-balanced\""));
        assert_eq!(Preset::of(&config, laptop()), None);
    }

    /// Settings at auto read as what they come to on this PC: the output
    /// for its display, textures and memory for its card; a Series S and
    /// a build Ravana does not know make their own output.
    #[test]
    fn auto_reads_for_this_pc() {
        let config = config(PathBuf::from("home"));
        let old = laptop();
        let note = |setting| value(setting, &config, old).note_text();
        assert_eq!(note(Setting::Output), "2560x1600, this display's own");
        assert_eq!(
            note(Setting::Textures),
            "the best way to get the console experience · full texture detail, kept on demand below 12 GB · on demand on this 8 GB card"
        );
        assert_eq!(note(Setting::CardMemory), "8 GB on this card");
        assert_eq!(note(Setting::DarkAreas), "Ravana's default");
        assert_eq!(shown(Setting::DarkAreas, &config, old).value, "0.8");
        let desktop = Context {
            card_memory: 16 << 30,
            display: None,
            ..laptop()
        };
        assert_eq!(
            value(Setting::Textures, &config, desktop).note[2],
            "all detail on this 16 GB card"
        );
        assert_eq!(
            shown(Setting::Output, &config, desktop).note_text(),
            "3840x2160: no display was found"
        );
        let unknown = Context {
            known: false,
            ..old
        };
        assert!(
            shown(Setting::Output, &config, unknown)
                .note_text()
                .ends_with("Ravana does not know this build")
        );
        let mut small = config.clone();
        small.console = Console::SeriesS;
        assert_eq!(shown(Setting::Output, &small, old).value, "1920x1080");
    }

    /// The textures offer auto, all, on demand and by the card's memory,
    /// auto by default; the choice by the card's memory reads as `larp
    /// mode`, reduced by the GPU's memory as other builds do, what that
    /// comes to on this card where its memory is known and the rule, short
    /// as other builds do; stepped to from on demand it is written to the
    /// file, its preset custom, and stepped back it is on demand again,
    /// the console's detail lowered only while the card is short.
    #[test]
    fn textures_offer_the_choice_by_the_cards_memory() {
        let mut config = config(PathBuf::from("home"));
        let at = laptop();
        assert_eq!(config.graphics.texture_detail, TextureDetail::Auto);
        let listed: Vec<String> = choices(Setting::Textures, &config, at)
            .into_iter()
            .map(|choice| choice.shown.value)
            .collect();
        assert_eq!(listed, ["auto", "all detail", "on demand", "larp mode"]);
        config.graphics.texture_detail = TextureDetail::ByCard;
        let read = shown(Setting::Textures, &config, at);
        assert_eq!(
            (read.value.as_str(), read.brief.as_str()),
            ("larp mode", "as other builds do")
        );
        assert_eq!(
            read.note_text(),
            "reduced by your GPU's memory, as other builds do · 1 level down on this 8 GB card · two levels down at 6 GB or less, one at 8 or 10 GB, full at 12 GB or more"
        );
        let large = Context {
            card_memory: 16 << 30,
            ..at
        };
        assert_eq!(
            shown(Setting::Textures, &config, large).note[1],
            "all detail on this 16 GB card"
        );
        let unknown = Context {
            card_memory: 0,
            ..at
        };
        assert_eq!(shown(Setting::Textures, &config, unknown).note.len(), 2);
        assert_eq!(Preset::of(&config, at), None);
        config.graphics.texture_detail = TextureDetail::OnDemand;
        let written = step(Setting::Textures, &mut config, at, false);
        assert_eq!(
            (written[0].key, written[0].value.as_deref()),
            ("texture_detail", Some("\"larp mode\""))
        );
        assert_eq!(config.graphics.texture_detail, TextureDetail::ByCard);
        assert_eq!(step(Setting::Textures, &mut config, at, false), NONE);
        step(Setting::Textures, &mut config, at, true);
        assert_eq!(config.graphics.texture_detail, TextureDetail::OnDemand);
        assert_eq!(
            shown(Setting::Textures, &config, at).note_text(),
            "the console's full texture detail · lowered only while the GPU's memory is short"
        );
    }

    /// AMD FSR's frame generation says what it needs: its files where they
    /// are not here, nothing once they are and DLSS upscales, and DLSS or
    /// FSR upscaling where the game's own upscaler runs, whose depth and
    /// motion vectors it cannot read.
    #[test]
    fn fsr_frames_say_what_they_need() {
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Quality));
        config.graphics.frame_generation = FrameGeneration::Fsr2x;
        let at = laptop();
        assert_eq!(
            shown(Setting::FrameGeneration, &config, at).note_text(),
            "needs its files · get FSR below"
        );
        let amd = Context { fsr: true, ..at };
        assert_eq!(
            shown(Setting::FrameGeneration, &config, amd).note_text(),
            ""
        );
        config.graphics.upscaling = Some(Upscaling::Game);
        let alone = shown(Setting::FrameGeneration, &config, amd);
        assert_eq!(
            (alone.note_text().as_str(), alone.brief.as_str()),
            ("needs DLSS or AMD FSR upscaling", "needs DLSS or FSR")
        );
    }

    /// What the runtime does not take yet reads so and never changes: DLSS
    /// and FSR upscaling, the frame rate, the dark areas' light with ray
    /// tracing off and pipelines built before play are honoured, each upscaler saying when
    /// its files are not here, and a borderless window, which this build's
    /// fullscreen already is, is shown as stored but not offered.
    #[test]
    fn honours_what_the_runtime_takes() {
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Quality));
        config.graphics.frame_generation = FrameGeneration::Dlss4x;
        config.graphics.ray_tracing = RayTracing::Off;
        config.display = DisplayMode::Borderless;
        let at = laptop();
        let upscaling = shown(Setting::Upscaling, &config, at);
        assert_eq!(
            (upscaling.value.as_str(), upscaling.note_text().as_str()),
            ("DLSS Quality", "needs its files · get DLSS below")
        );
        let fetched = Context { dlss: true, ..at };
        assert_eq!(
            shown(Setting::Upscaling, &config, fetched).note_text(),
            "1696x1056 · 44% of the pixels"
        );
        let mut fsr = config.clone();
        fsr.graphics.upscaling = Some(Upscaling::Fsr(FsrMode::Quality));
        assert_eq!(
            shown(Setting::Upscaling, &fsr, at).note_text(),
            "needs its files · get FSR below"
        );
        let frames = shown(Setting::FrameGeneration, &config, at);
        assert_eq!(frames.value, "DLSS 4x");
        assert_eq!(frames.note_text(), "needs its files · get DLSS below");
        assert_eq!(
            shown(Setting::FrameGeneration, &config, fetched).note_text(),
            ""
        );
        assert_eq!(
            shown(Setting::FrameRate, &config, at).note_text(),
            "as the console"
        );
        assert_eq!(
            shown(Setting::Textures, &config, at).note[2],
            "on demand on this 8 GB card"
        );
        assert_eq!(
            shown(Setting::DarkAreas, &config, at).note_text(),
            "Ravana's default"
        );
        assert_eq!(
            shown(Setting::Display, &config, at).note_text(),
            NOT_YET_BRIEF
        );
        assert!(Setting::Warm.honoured());
        let warm = shown(Setting::Warm, &config, at);
        assert_eq!(
            (warm.value.as_str(), warm.note_text().as_str()),
            ("built before play", "play does not stall")
        );
        let before = config.clone();
        let textures = step(Setting::Textures, &mut config, at, false);
        assert_eq!(
            (textures[0].key, textures[0].value.as_deref()),
            ("texture_detail", Some("\"all\""))
        );
        assert_eq!(
            step(Setting::Textures, &mut config, at, true)[0].value,
            None
        );
        assert_eq!(config, before);
        let changes = step(Setting::DarkAreas, &mut config, at, true);
        assert_eq!(changes[0].value.as_deref(), Some("0.7"));
        assert_eq!(config.graphics.dark_areas, Some(0.7));
        let changes = step(Setting::DarkAreas, &mut config, at, false);
        assert_eq!(
            (changes[0].key, changes[0].value.as_deref()),
            ("dark_areas", None)
        );
        assert_eq!(config, before);
        let changes = step(Setting::Warm, &mut config, at, false);
        assert_eq!(changes[0].value.as_deref(), Some("false"));
        step(Setting::Warm, &mut config, at, true);
        assert_eq!(config, before);
        let changes = step(Setting::Display, &mut config, at, false);
        assert_eq!(config.display, DisplayMode::Fullscreen);
        assert_eq!(changes[0].value, None);
        step(Setting::Display, &mut config, at, false);
        assert_eq!(config.display, DisplayMode::Windowed);
        assert_eq!(step(Setting::Display, &mut config, at, false), NONE);
        assert_eq!(
            step(Setting::FrameRate, &mut config, at, false)[0]
                .value
                .as_deref(),
            Some("40")
        );
    }

    /// The frame rate steps along the ladder, 30, 40, 60, 90, 120 and
    /// unlimited, each written as `ravana.toml` takes it and shown with its
    /// note, on the laptop's 240 Hz panel 90 and unlimited wanting a
    /// variable refresh, and stops at unlimited; stepping back to 30 takes
    /// the key out.
    #[test]
    fn frame_rates_step_the_ladder() {
        let at = laptop();
        let mut config = config(PathBuf::from("home"));
        let mut written = Vec::new();
        while let Some(change) = step(Setting::FrameRate, &mut config, at, false).pop() {
            let read = shown(Setting::FrameRate, &config, at);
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
            step(Setting::FrameRate, &mut config, at, true);
        }
        let changes = step(Setting::FrameRate, &mut config, at, true);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        let read = shown(Setting::FrameRate, &config, at);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("30 a second", "as the console")
        );
    }

    /// A value at its default takes its key out; others are written; steps
    /// stop at the ends, card memory at the card's own.
    #[test]
    fn writes_only_what_was_chosen() {
        let old = laptop();
        let mut config = config(PathBuf::from("home"));
        let changes = step(Setting::Warm, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("false"));
        assert_eq!((changes[0].table, changes[0].key), ("play", "warm"));
        let changes = step(Setting::FrameRate, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("40"));
        let changes = step(Setting::FrameRate, &mut config, old, true);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        let changes = step(Setting::CardMemory, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("6"));
        step(Setting::CardMemory, &mut config, old, false);
        step(Setting::CardMemory, &mut config, old, false);
        assert_eq!(config.graphics.vram_limit, VramLimit::Gigabytes(8));
        assert_eq!(step(Setting::CardMemory, &mut config, old, false), NONE);
        let changes = step(Setting::Output, &mut config, old, false);
        assert_eq!(changes[0].value.as_deref(), Some("\"2560x1600\""));
        assert_eq!(step(Setting::Console, &mut config, old, true), NONE);
    }

    /// Case 1 of spec 15, the file's part: `upscaling = "auto"` leaves it to
    /// Ravana, the default, so writing it back takes the key out; a mode,
    /// the game's own among them, is written by its key, and frame
    /// generation the same way.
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
        assert_eq!(config.graphics.upscaling, None);
        let cleared = writes(Setting::Upscaling, &config);
        assert_eq!(
            (cleared[0].key, cleared[0].value.as_deref()),
            ("upscaling", None)
        );
        config.graphics.upscaling = Some(Upscaling::Fsr(FsrMode::Balanced));
        assert_eq!(
            writes(Setting::Upscaling, &config)[0].value.as_deref(),
            Some("\"fsr-balanced\"")
        );
        assert_eq!(
            writes(Setting::FrameGeneration, &config)[0]
                .value
                .as_deref(),
            None
        );
        config.graphics.frame_generation = FrameGeneration::Dlss3x;
        assert_eq!(
            writes(Setting::FrameGeneration, &config)[0]
                .value
                .as_deref(),
            Some("\"dlss-3x\"")
        );
    }

    /// Reset puts back every setting a start honours, the dark areas'
    /// light, frame generation, ray tracing, the textures, the HUD's place
    /// and pipelines built before play among them, each key taken out of
    /// the file.
    #[test]
    fn reset_puts_back_what_a_start_honours() {
        let mut config = config(PathBuf::from("home"));
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Quality));
        config.graphics.frame_generation = FrameGeneration::Dlss4x;
        config.graphics.ray_tracing = RayTracing::Software;
        config.graphics.texture_detail = TextureDetail::All;
        config.graphics.dark_areas = Some(1.2);
        config.graphics.sharpening = Sharpening::Strength(0.75);
        config.graphics.dlss_preset = Some(DlssModel::K);
        config.frame_rate = FrameRate::Sixty;
        config.console = Console::SeriesS;
        config.warm = false;
        config.hud = Hud::Console;
        config.monitor = Some(Wanted::Main);
        config.resolution = Some(Resolution {
            width: 1920,
            height: 1080,
        });
        config.refresh = Some(60);
        let cleared = reset(&mut config);
        assert!(cleared.iter().all(|change| change.value.is_none()));
        assert_eq!(cleared.len(), 17);
        assert_eq!(config.hud, Hud::Wide);
        assert_eq!(
            (config.monitor.clone(), config.resolution, config.refresh),
            (None, None, None)
        );
        assert_eq!(config.graphics.dark_areas, None);
        assert_eq!(config.graphics.sharpening, Sharpening::Auto);
        assert_eq!(config.graphics.dlss_preset, None);
        assert_eq!(config.graphics.upscaling, None);
        assert_eq!(config.graphics.frame_generation, FrameGeneration::Off);
        assert_eq!(config.graphics.ray_tracing, RayTracing::Hardware);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        assert_eq!(config.graphics.texture_detail, TextureDetail::Auto);
        assert_eq!(config.console, Console::SeriesX);
        assert!(config.warm);
        assert!(cleared.iter().any(|change| change.key == "warm"));
    }

    /// Every change a screen makes, written to `ravana.toml` and read again
    /// as Ravana reads it at a start, gives the settings shown.
    #[test]
    fn toml_writes_round_trip() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(
            &file,
            "# mine\n[graphics]\nframe_generation = \"dlss-4x\"\n",
        )
        .unwrap();
        let mut config = config(folder.path().to_path_buf());
        config.graphics.frame_generation = FrameGeneration::Dlss4x;
        let steps = [
            (Setting::Display, false),
            (Setting::Hud, false),
            (Setting::Output, false),
            (Setting::CardMemory, false),
            (Setting::RayTracing, true),
            (Setting::FrameRate, false),
            (Setting::FrameRate, false),
            (Setting::Warm, false),
            (Setting::Sharpening, false),
            (Setting::Sharpening, false),
        ];
        for (setting, back) in steps {
            let changes = step(setting, &mut config, laptop(), back);
            assert!(!changes.is_empty(), "{setting:?}");
            crate::settings::save(&file, &changes, None).unwrap();
        }
        let read = Config::load(&ConfigOverrides {
            config_file: Some(file.clone()),
            home: Some(folder.path().to_path_buf()),
            ..ConfigOverrides::default()
        })
        .unwrap();
        assert_eq!(read.display, DisplayMode::Windowed);
        assert_eq!(read.frame_rate, FrameRate::Sixty);
        assert_eq!(read.hud, Hud::Console);
        assert!(!read.warm);
        assert_eq!(read.graphics.ray_tracing, RayTracing::Software);
        assert_eq!(read.graphics, config.graphics);
        if std::env::var_os("RAVANA_OUTPUT").is_none() {
            assert_eq!(read.output, Output::Size(2560, 1600));
        }
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("# mine\n")
        );
        let cleared = reset(&mut config);
        crate::settings::save(&file, &cleared, None).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("frame_generation"), "{text}");
        assert!(!text.contains("frame_rate"), "{text}");
        assert!(!text.contains("vram_limit"), "{text}");
        assert!(!text.contains("ray_tracing"), "{text}");
        assert!(!text.contains("sharpening"), "{text}");
        assert!(!text.contains("hud"), "{text}");
    }

    /// The sharpening left to Ravana reads off, as the console, whatever
    /// the upscaling, DLSS set or Ravana's choice with DLSS's files on the
    /// RTX card as the game's own; a strength set reads as it is,
    /// noted as working only with DLSS under another upscaler. It steps
    /// from auto through off and the four strengths and stops at either
    /// end, a strength not offered stepping to the nearest past it; auto
    /// takes the key out, off is written as a word and a strength as a
    /// number.
    #[test]
    fn sharpening_reads_and_steps() {
        let at = laptop();
        let fetched = Context { dlss: true, ..at };
        let mut config = config(PathBuf::from("home"));
        let read = |config: &Config, context: Context<'_>| {
            let read = shown(Setting::Sharpening, config, context);
            format!("{} | {}", read.value, read.note_text())
        };
        assert_eq!(read(&config, at), "auto | off · as the console");
        assert_eq!(read(&config, fetched), "auto | off · as the console");
        config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Dlaa));
        assert_eq!(read(&config, at), "auto | off · as the console");
        config.graphics.upscaling = Some(Upscaling::Fsr(FsrMode::Quality));
        assert_eq!(read(&config, fetched), "auto | off · as the console");
        config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(read(&config, fetched), "auto | off · as the console");
        config.graphics.sharpening = Sharpening::Strength(0.75);
        assert_eq!(read(&config, fetched), "0.75 | only with DLSS");
        config.graphics.upscaling = None;
        assert_eq!(read(&config, fetched), "0.75 | ");
        config.graphics.sharpening = Sharpening::Strength(0.0);
        assert_eq!(read(&config, fetched), "off | ");
        assert_eq!(
            read_out(&choices(Setting::Sharpening, &config, fetched)),
            [
                "auto | off · as the console",
                "*off | ",
                "0.25 | ",
                "0.5 | ",
                "0.75 | ",
                "1 | "
            ]
        );
        assert_eq!(
            default_words(Setting::Sharpening, &config, at),
            "auto by default"
        );
        config.graphics.sharpening = Sharpening::Auto;
        let mut written = Vec::new();
        for _ in 0..5 {
            let changes = step(Setting::Sharpening, &mut config, at, false);
            written.push(changes[0].value.clone());
        }
        assert_eq!(
            written,
            [
                Some(String::from("\"off\"")),
                Some(String::from("0.25")),
                Some(String::from("0.5")),
                Some(String::from("0.75")),
                Some(String::from("1")),
            ]
        );
        assert_eq!(step(Setting::Sharpening, &mut config, at, false), NONE);
        config.graphics.sharpening = Sharpening::Auto;
        assert_eq!(step(Setting::Sharpening, &mut config, at, true), NONE);
        config.graphics.sharpening = Sharpening::Strength(0.0);
        let changes = step(Setting::Sharpening, &mut config, at, true);
        assert_eq!(
            (changes[0].key, changes[0].value.as_deref()),
            ("sharpening", None)
        );
        config.graphics.sharpening = Sharpening::Strength(0.3);
        step(Setting::Sharpening, &mut config, at, false);
        assert_eq!(config.graphics.sharpening, Sharpening::Strength(0.5));
        config.graphics.sharpening = Sharpening::Strength(0.3);
        step(Setting::Sharpening, &mut config, at, true);
        assert_eq!(config.graphics.sharpening, Sharpening::Strength(0.25));
        assert_eq!(strength_words(0.0), "off");
        assert_eq!(strength_words(0.25), "0.25");
        assert_eq!(strength_words(1.0), "1");
    }

    /// A card's memory reads in whole gigabytes, rounded up as cards are
    /// sold; auto keeps every texture whole on a card of 12 GB or more and
    /// brings them on demand on a smaller one, a card of unknown memory
    /// says neither, and the choice by the card's memory takes a level off
    /// an 8 GB card's textures from the start and none on demand.
    #[test]
    fn cards_read_in_gigabytes() {
        assert_eq!(card_gigabytes(8 << 30), Some(8));
        assert_eq!(card_gigabytes((8 << 30) - (100 << 20)), Some(8));
        assert_eq!(card_gigabytes(0), None);
        let card = |gigabytes: u64| Context {
            card_memory: gigabytes << 30,
            ..laptop()
        };
        let on_demand = |context: Context<'_>, detail| context.texture_runs(detail).on_demand;
        assert!(on_demand(card(8), TextureDetail::Auto));
        assert!(!on_demand(card(16), TextureDetail::Auto));
        assert!(!on_demand(card(8), TextureDetail::All));
        assert!(!on_demand(card(0), TextureDetail::OnDemand));
        assert!(!on_demand(card(8), TextureDetail::ByCard));
        assert_eq!(card(8).texture_runs(TextureDetail::ByCard).below, 1);
    }

    /// The dark areas' light stands in for what the game's rays would bring,
    /// so it is honoured with ray tracing off and on the
    /// shader cores while the game's structures are not built; with them
    /// built, or on the ray-tracing hardware, it reads only with ray
    /// tracing off, offers its values unhonoured, keeps its value against
    /// the arrows, and says why; every other setting stays as it was.
    #[test]
    fn dark_areas_only_with_ray_tracing_off() {
        let mut config = config(PathBuf::from("home"));
        let at = laptop();
        assert_eq!(config.graphics.ray_tracing, RayTracing::Hardware);
        assert!(!honoured(Setting::DarkAreas, &config, at));
        config.graphics.ray_tracing = RayTracing::Off;
        assert!(honoured(Setting::DarkAreas, &config, at));
        assert_eq!(why_not(Setting::DarkAreas, &config, at), None);
        config.graphics.ray_tracing = RayTracing::Software;
        assert!(honoured(Setting::DarkAreas, &config, at));
        let built = Context {
            structures: true,
            ..at
        };
        assert!(!honoured(Setting::DarkAreas, &config, built));
        config.graphics.ray_tracing = RayTracing::Hardware;
        for context in [at, built] {
            assert!(!applies(Setting::DarkAreas, &config, context));
            assert_eq!(
                why_not(Setting::DarkAreas, &config, context),
                Some(RAYS_ONLY)
            );
            let read = shown(Setting::DarkAreas, &config, context);
            assert_eq!(
                (
                    read.value.as_str(),
                    read.note_text().as_str(),
                    read.brief.as_str()
                ),
                ("0.8", RAYS_ONLY, "not with ray tracing")
            );
            assert!(
                choices(Setting::DarkAreas, &config, context)
                    .iter()
                    .all(|choice| !choice.honoured)
            );
            let before = config.clone();
            assert_eq!(step(Setting::DarkAreas, &mut config, context, false), NONE);
            assert_eq!(config, before);
        }
        assert_eq!(why_not(Setting::Textures, &config, at), None);
        assert!(
            Setting::ALL
                .into_iter()
                .filter(|setting| *setting != Setting::DarkAreas)
                .all(|setting| applies(setting, &config, built))
        );
    }

    /// Ray tracing reads DXR hardware acceleration by default, on the RT
    /// cores with the game's light, shadows and reflections; lists off,
    /// warned as lighting approximated, and the shader cores, noted slow,
    /// all offered; steps back to the shader cores, then off, and forward
    /// again, stopping at the ends, writing the key for off and the shader
    /// cores and taking it out at the RT cores, the default; a start honours
    /// each; and the dark areas follow it.
    #[test]
    fn ray_tracing_offers_off_and_both_cores() {
        let mut config = config(PathBuf::from("home"));
        let at = laptop();
        let read = shown(Setting::RayTracing, &config, at);
        assert_eq!(
            (
                read.value.as_str(),
                read.note_text().as_str(),
                read.brief.as_str()
            ),
            (
                "DXR hardware acceleration",
                "on the RT cores · the game's light, shadows and reflections",
                "RT cores"
            )
        );
        assert!(!read.warning);
        assert!(honoured(Setting::RayTracing, &config, at));
        assert_eq!(why_not(Setting::RayTracing, &config, at), None);
        assert_eq!(
            default_words(Setting::RayTracing, &config, at),
            "DXR hardware acceleration by default"
        );
        let listed = choices(Setting::RayTracing, &config, at);
        assert_eq!(
            read_out(&listed),
            [
                "off | lighting approximated · RT cores for the game's own",
                "on the shader cores | slow · the console's picture",
                "*DXR hardware acceleration | on the RT cores · the game's light, shadows and reflections"
            ]
        );
        assert_eq!(
            listed
                .iter()
                .map(|choice| choice.honoured)
                .collect::<Vec<_>>(),
            [true, true, true]
        );
        assert!(!honoured(Setting::DarkAreas, &config, at));
        assert_eq!(step(Setting::RayTracing, &mut config, at, false), NONE);
        let changes = step(Setting::RayTracing, &mut config, at, true);
        assert_eq!(
            (
                changes[0].table,
                changes[0].key,
                changes[0].value.as_deref()
            ),
            ("graphics", "ray_tracing", Some("\"software\""))
        );
        assert_eq!(config.graphics.ray_tracing, RayTracing::Software);
        assert_eq!(
            shown(Setting::RayTracing, &config, at).note_text(),
            "slow · the console's picture"
        );
        let changes = step(Setting::RayTracing, &mut config, at, true);
        assert_eq!(changes[0].value.as_deref(), Some("\"off\""));
        assert_eq!(config.graphics.ray_tracing, RayTracing::Off);
        let read = shown(Setting::RayTracing, &config, at);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("off", "lighting approximated · RT cores for the game's own")
        );
        assert!(read.warning);
        assert!(honoured(Setting::RayTracing, &config, at));
        assert!(
            choices(Setting::RayTracing, &config, at)
                .iter()
                .any(|choice| choice.current && choice.honoured)
        );
        assert!(honoured(Setting::DarkAreas, &config, at));
        assert_eq!(step(Setting::RayTracing, &mut config, at, true), NONE);
        assert_eq!(config.graphics.ray_tracing, RayTracing::Off);
        step(Setting::RayTracing, &mut config, at, false);
        let changes = step(Setting::RayTracing, &mut config, at, false);
        assert_eq!(
            (changes[0].key, changes[0].value.as_deref()),
            ("ray_tracing", None)
        );
        assert_eq!(config.graphics.ray_tracing, RayTracing::Hardware);
        assert!(!honoured(Setting::DarkAreas, &config, at));
    }

    /// Frame generation follows the card: an RTX 50 lists off and two to
    /// six frames, DLSS choosing them listed as not in this build yet, then
    /// AMD FSR's two; an RTX 40 off, two and FSR's; an RTX 30 and any other
    /// card off and FSR's, a step taking off to FSR's; a saved six on an RTX
    /// 40 reads held to two, is listed at the end unhonoured, and a step
    /// takes it to what the card offers; two on an RTX 30 reads off on this
    /// card; and DLSS's and FSR's frames without their files say so, as
    /// upscaling does.
    #[test]
    fn frames_follow_the_card() {
        let mut config = config(PathBuf::from("home"));
        let fifty = Context {
            dlss: true,
            ..laptop()
        };
        let forty = Context {
            series: RtxSeries::Forty,
            ..fifty
        };
        let thirty = Context {
            series: RtxSeries::Older,
            ..fifty
        };
        let other = Context {
            series: RtxSeries::None,
            ..fifty
        };
        let listed = |config: &Config, context| {
            let listed = choices(Setting::FrameGeneration, config, context);
            let honoured: Vec<bool> = listed.iter().map(|choice| choice.honoured).collect();
            (read_out(&listed), honoured)
        };
        assert_eq!(
            listed(&config, fifty),
            (
                vec![
                    String::from("*off | "),
                    String::from("DLSS 2x | "),
                    String::from("DLSS 3x | "),
                    String::from("DLSS 4x | "),
                    String::from("DLSS 5x | "),
                    String::from("DLSS 6x | "),
                    String::from("DLSS dynamic | not in this build yet"),
                    String::from(FSR_NO_FILES),
                ],
                vec![true, true, true, true, true, true, false, true]
            )
        );
        assert_eq!(
            listed(&config, forty).0,
            [
                String::from("*off | "),
                String::from("DLSS 2x | "),
                String::from(FSR_NO_FILES)
            ]
        );
        for context in [thirty, other] {
            assert_eq!(
                listed(&config, context),
                (
                    vec![String::from("*off | "), String::from(FSR_NO_FILES)],
                    vec![true, true]
                )
            );
            assert_eq!(shown(Setting::FrameGeneration, &config, context).brief, "");
            let mut stepped = config.clone();
            let changes = step(Setting::FrameGeneration, &mut stepped, context, false);
            assert_eq!(changes[0].value.as_deref(), Some("\"fsr-2x\""));
            assert_eq!(stepped.graphics.frame_generation, FrameGeneration::Fsr2x);
        }
        config.graphics.frame_generation = FrameGeneration::Dlss6x;
        let read = shown(Setting::FrameGeneration, &config, forty);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("DLSS 6x", "2x on this card")
        );
        assert_eq!(
            listed(&config, forty),
            (
                vec![
                    String::from("off | "),
                    String::from("DLSS 2x | "),
                    String::from(FSR_NO_FILES),
                    String::from("*DLSS 6x | 2x on this card"),
                ],
                vec![true, true, true, false]
            )
        );
        assert_eq!(
            shown(Setting::FrameGeneration, &config, fifty).note_text(),
            ""
        );
        config.graphics.frame_generation = FrameGeneration::Dlss2x;
        assert_eq!(
            shown(Setting::FrameGeneration, &config, thirty).note_text(),
            "off on this card"
        );
        let missing = Context {
            dlss: false,
            ..forty
        };
        assert_eq!(
            shown(Setting::FrameGeneration, &config, missing).note_text(),
            "needs its files · get DLSS below"
        );
        config.graphics.frame_generation = FrameGeneration::Dlss6x;
        let changes = step(Setting::FrameGeneration, &mut config, forty, false);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.graphics.frame_generation, FrameGeneration::Off);
    }

    /// With hardware-accelerated GPU scheduling off, each of DLSS's frames
    /// on an RTX 50 or 40 warns that it needs it, before the files DLSS
    /// lacks, short as scheduling off; DLSS choosing its frames stays not
    /// in this build yet, and off and AMD FSR's two read as before. On an
    /// RTX 30 two still reads off on this card.
    #[test]
    fn dlss_frames_need_scheduling() {
        let mut config = config(PathBuf::from("home"));
        let fifty = Context {
            dlss: true,
            scheduling_off: true,
            ..laptop()
        };
        let forty = Context {
            series: RtxSeries::Forty,
            ..fifty
        };
        assert_eq!(
            warned_out(&choices(Setting::FrameGeneration, &config, fifty)),
            [
                "off | ",
                "!DLSS 2x | needs GPU scheduling",
                "!DLSS 3x | needs GPU scheduling",
                "!DLSS 4x | needs GPU scheduling",
                "!DLSS 5x | needs GPU scheduling",
                "!DLSS 6x | needs GPU scheduling",
                "DLSS dynamic | not in this build yet",
                "AMD FSR 2x | needs its files · get FSR below",
            ]
        );
        assert_eq!(
            warned_out(&choices(Setting::FrameGeneration, &config, forty)),
            [
                "off | ",
                "!DLSS 2x | needs GPU scheduling",
                "AMD FSR 2x | needs its files · get FSR below",
            ]
        );
        config.graphics.frame_generation = FrameGeneration::Dlss2x;
        for context in [
            fifty,
            Context {
                dlss: false,
                ..fifty
            },
        ] {
            let read = shown(Setting::FrameGeneration, &config, context);
            assert_eq!(
                (read.note_text().as_str(), read.brief.as_str(), read.warning),
                ("needs GPU scheduling", "scheduling off", true)
            );
        }
        let thirty = Context {
            series: RtxSeries::Older,
            ..fifty
        };
        assert_eq!(
            shown(Setting::FrameGeneration, &config, thirty).note_text(),
            "off on this card"
        );
    }

    /// The presets set frame generation off, which every card offers, so
    /// they step through all four on any card.
    #[test]
    fn presets_step_on_every_card() {
        for series in [
            RtxSeries::None,
            RtxSeries::Older,
            RtxSeries::Forty,
            RtxSeries::Fifty,
        ] {
            assert!(
                Preset::ALL
                    .into_iter()
                    .all(|preset| series.frames().contains(&preset.values(series.rtx()).1)),
                "{series:?}"
            );
        }
    }

    /// DLSS's model reads auto by default, with what it comes to and why:
    /// M on an RTX 50 or 40, DLSS's own on an RTX 30, where M costs more,
    /// and on a card that is not an RTX card; the arrows step from auto
    /// through DLSS's own and each letter, written by its key, M set on an
    /// RTX 30 saying what it costs there, and back to auto, the key taken
    /// out.
    #[test]
    fn dlss_model_reads_for_the_card() {
        let mut config = config(PathBuf::from("home"));
        let fifty = laptop();
        let forty = Context {
            series: RtxSeries::Forty,
            ..fifty
        };
        let thirty = Context {
            series: RtxSeries::Older,
            ..fifty
        };
        let other = Context {
            series: RtxSeries::None,
            ..fifty
        };
        let read = |config: &Config, context| {
            let read = shown(Setting::DlssModel, config, context);
            let note = read.note_text();
            (read.value, note, read.brief)
        };
        for context in [fifty, forty] {
            assert_eq!(
                read(&config, context),
                (
                    String::from("auto"),
                    String::from("M · the sharpest, cheap on RTX 40 and 50"),
                    String::from("M")
                )
            );
        }
        assert_eq!(
            read(&config, thirty).1,
            "DLSS's own · M costs more on RTX 20 and 30"
        );
        assert_eq!(
            read(&config, other).1,
            "DLSS's own · DLSS needs an NVIDIA RTX card"
        );
        assert_eq!(
            default_words(Setting::DlssModel, &config, fifty),
            "auto by default"
        );
        let listed = choices(Setting::DlssModel, &config, fifty);
        assert_eq!(listed.len(), 8);
        assert!(listed[0].current && listed.iter().all(|choice| choice.honoured));
        let changes = step(Setting::DlssModel, &mut config, fifty, false);
        assert_eq!(
            (changes[0].key, changes[0].value.as_deref()),
            ("dlss_preset", Some("\"default\""))
        );
        assert_eq!(read(&config, fifty).0, "DLSS's own");
        config.graphics.dlss_preset = Some(DlssModel::M);
        assert_eq!(
            read(&config, thirty),
            (
                String::from("M"),
                String::from("costs more on RTX 20 and 30 · newest transformer"),
                String::new()
            )
        );
        assert_eq!(
            read(&config, fifty).1,
            "newest transformer · for Performance, Balanced, Quality"
        );
        config.graphics.dlss_preset = Some(DlssModel::K);
        assert_eq!(
            read(&config, fifty),
            (
                String::from("K"),
                String::from("transformer · steadier, a little softer than J"),
                String::from("transformer")
            )
        );
        config.graphics.dlss_preset = Some(DlssModel::Default);
        assert_eq!(read(&config, fifty).1, "DLSS picks for each mode");
        for model in DlssModel::ALL {
            config.graphics.dlss_preset = Some(model);
            assert!(!read(&config, fifty).1.is_empty(), "{model:?}");
        }
        config.graphics.dlss_preset = Some(DlssModel::M);
        assert_eq!(step(Setting::DlssModel, &mut config, fifty, false), NONE);
        config.graphics.dlss_preset = Some(DlssModel::Default);
        let changes = step(Setting::DlssModel, &mut config, fifty, true);
        assert_eq!(changes[0].value, None);
        assert_eq!(config.graphics.dlss_preset, None);
    }

    /// A setting handed in whose console value is known reads its value
    /// set, or the console's when none is, noted as the console's; lists
    /// every value with the one set current; steps along them to the ends,
    /// a value named in any case; and writes a value but the console's,
    /// which takes the key out.
    #[test]
    fn handed_settings_list_as_ours() {
        let shadows = Handed {
            key: "sun_shadows",
            label: "Sun shadows",
            about: "How sharp and far the sun's shadows are.",
            group: "Shadows",
            values: vec!["low", "medium", "high", "ultra"],
            console: Some("high"),
            at_once: false,
        };
        let read = shadows.shown(None);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            ("high", CONSOLE)
        );
        assert_eq!(shadows.shown(Some("Ultra")).note_text(), "");
        let listed: Vec<String> = shadows
            .choices(Some("low"))
            .iter()
            .map(|choice| {
                format!(
                    "{}{} {}",
                    if choice.current { "*" } else { "" },
                    choice.shown.value,
                    choice.shown.note_text()
                )
            })
            .collect();
        assert_eq!(listed, ["*low ", "medium ", "high console", "ultra "]);
        assert_eq!(shadows.step(None, false), Some(State::Set("ultra")));
        assert_eq!(shadows.step(Some("ultra"), false), None);
        assert_eq!(shadows.step(Some("low"), true), None);
        assert_eq!(shadows.step(Some("medium"), true), Some(State::Set("low")));
        assert_eq!(
            shadows.step(Some("nonsense"), true),
            Some(State::Set("medium"))
        );
        assert_eq!(
            shadows.writes(State::Set("ultra")),
            Change::set("game", "sun_shadows", "\"ultra\"")
        );
        assert_eq!(
            shadows.writes(State::Set("high")),
            Change::clear("game", "sun_shadows")
        );
        assert_eq!(
            shadows.writes(State::Own),
            Change::clear("game", "sun_shadows")
        );
    }

    /// A setting handed in whose console value is not known yet offers the
    /// game's own value first, as a state of its own read so, and steps
    /// from it to the values and back; left at it, its key comes out.
    #[test]
    fn handed_settings_keep_the_game_own() {
        let scale = Handed {
            key: "render_scale",
            label: "Render scale",
            about: "The share of the output the scene is drawn at.",
            group: "Other",
            values: vec!["0.5", "0.75", "1"],
            console: None,
            at_once: true,
        };
        let read = scale.shown(None);
        assert_eq!(
            (read.value.as_str(), read.note_text().as_str()),
            (GAME_OWN, NOT_KNOWN)
        );
        let listed = scale.choices(None);
        assert_eq!(listed.len(), 4);
        assert!(listed[0].current && listed[0].shown.value == GAME_OWN);
        assert_eq!(scale.step(None, false), Some(State::Set("0.5")));
        assert_eq!(scale.step(Some("0.5"), true), Some(State::Own));
        assert_eq!(scale.step(None, true), None);
        assert_eq!(
            scale.writes(State::Own),
            Change::clear("game", "render_scale")
        );
        assert_eq!(
            scale.writes(State::Set("1")),
            Change::set("game", "render_scale", "\"1\"")
        );
    }

    /// The locally unique id of the made-up RTX card the game draws on.
    const RTX: u64 = 0xA000;

    /// The locally unique id of the made-up Intel graphics.
    const INTEL: u64 = 0xA001;

    /// A made-up monitor with the identity `id`, called `device` now, driven
    /// by the card `adapter`, its part of the desktop at `place`, listing
    /// `modes` as width, height and hertz, the first its desktop's and
    /// native one.
    fn monitor(
        id: MonitorId,
        device: &str,
        adapter: u64,
        place: (i32, i32),
        modes: &[(u32, u32, u32)],
    ) -> Monitor {
        let modes: Vec<Mode> = modes
            .iter()
            .map(|&(width, height, hertz)| Mode {
                width,
                height,
                hertz,
            })
            .collect();
        Monitor {
            id,
            device: String::from(device),
            adapter,
            place,
            size: (modes[0].width, modes[0].height),
            primary: place == (0, 0),
            refresh: (modes[0].hertz, 1),
            native: modes.first().copied(),
            modes,
            vrr: None,
        }
    }

    /// A made-up laptop panel the Intel graphics drive at the desktop,
    /// 2560x1600 at 240, 165 and 60 Hz, and two smaller sizes at 60 Hz.
    fn panel() -> Monitor {
        monitor(
            MonitorId::new("Panel 16", "XYZ0F00", "", None, "4&10a&0&UID1", true),
            r"\\.\DISPLAY1",
            INTEL,
            (0, 0),
            &[
                (2560, 1600, 240),
                (2560, 1600, 165),
                (2560, 1600, 60),
                (1920, 1200, 60),
                (1920, 1080, 60),
            ],
        )
    }

    /// A made-up 3440x1440 monitor at 100 Hz on a connector of the RTX card.
    fn studio() -> Monitor {
        monitor(
            MonitorId::new(
                "Studio 27",
                "ABC1234",
                "A1B2C3D4",
                None,
                "5&20b&0&UID7",
                false,
            ),
            r"\\.\DISPLAY2",
            RTX,
            (2560, 0),
            &[
                (3440, 1440, 100),
                (3440, 1440, 60),
                (2560, 1440, 100),
                (2560, 1440, 60),
                (1920, 1080, 60),
            ],
        )
    }

    /// A made-up 1920x1080 monitor at 75 Hz on a connector of the Intel
    /// graphics.
    fn desk() -> Monitor {
        monitor(
            MonitorId::new("Desk 24", "DEF5678", "", None, "5&20b&0&UID8", false),
            r"\\.\DISPLAY3",
            INTEL,
            (-1920, 0),
            &[(1920, 1080, 75), (1920, 1080, 60), (1280, 720, 60)],
        )
    }

    /// The laptop's context with `monitors` on its desktop, the RTX card
    /// drawing.
    fn with(monitors: &[Monitor]) -> Context<'_> {
        Context {
            monitors,
            card: Some(RTX),
            ..laptop()
        }
    }

    /// How `setting` reads with `config` against `context`, its value and
    /// its note in one line.
    fn read(setting: Setting, config: &Config, context: Context<'_>) -> String {
        let shown = shown(setting, config, context);
        format!("{} | {}", shown.value, shown.note_text())
    }

    /// The keys and values `changes` write.
    fn written(changes: &[Change]) -> Vec<(&'static str, Option<String>)> {
        changes
            .iter()
            .map(|change| (change.key, change.value.clone()))
            .collect()
    }

    /// The monitor offers auto, Windows' main display by name, then each
    /// monitor with its desktop's mode and the route its frames take from
    /// the card the game draws on, with one, two and three made-up
    /// monitors; the one monitor reads by its name with nothing to step
    /// to, and the arrows step through auto and each monitor, writing what
    /// `ravana.toml` keeps of it.
    #[test]
    fn monitors_list_their_choices() {
        let mut config = config(PathBuf::from("home"));
        let one = [panel()];
        assert_eq!(
            read_out(&choices(Setting::Monitor, &config, with(&one))),
            ["*Panel 16 | 2560x1600 @ 240 Hz · handed to the card in full screen"]
        );
        assert_eq!(step(Setting::Monitor, &mut config, with(&one), false), NONE);
        let two = [panel(), studio()];
        assert_eq!(
            read_out(&choices(Setting::Monitor, &config, with(&two))),
            [
                "*auto | main display · Panel 16",
                "Panel 16 | 2560x1600 @ 240 Hz · handed to the card in full screen",
                "Studio 27 | 3440x1440 @ 100 Hz · straight from the card",
            ]
        );
        let three = [panel(), studio(), desk()];
        let at = with(&three);
        let listed = read_out(&choices(Setting::Monitor, &config, at));
        assert_eq!(
            listed.last().map(String::as_str),
            Some("Desk 24 | 1920x1080 @ 75 Hz · through another card")
        );
        assert_eq!(
            read(Setting::Monitor, &config, at),
            "auto | main display · Panel 16"
        );
        let changes = step(Setting::Monitor, &mut config, at, false);
        assert_eq!(
            written(&changes),
            [
                (
                    "monitor",
                    Some(String::from(
                        "\"Panel 16 (XYZ0F00@4&10a&0&UID1, built-in)\""
                    ))
                ),
                ("resolution", None),
                ("refresh", None),
            ]
        );
        step(Setting::Monitor, &mut config, at, false);
        assert_eq!(
            read(Setting::Monitor, &config, at),
            "Studio 27 | 3440x1440 @ 100 Hz · straight from the card"
        );
        let changes = step(Setting::Monitor, &mut config, at, false);
        assert_eq!(
            changes[0].value.as_deref(),
            Some("\"Desk 24 (DEF5678@5&20b&0&UID8)\"")
        );
        assert_eq!(step(Setting::Monitor, &mut config, at, false), NONE);
        for _ in 0..3 {
            step(Setting::Monitor, &mut config, at, true);
        }
        assert_eq!(config.monitor, None);
        assert_eq!(step(Setting::Monitor, &mut config, at, true), NONE);
    }

    /// A monitor's last full-screen start reads from the routes the game
    /// kept, found by the monitor's key: straight to the display, or
    /// through Windows; a monitor without one says nothing of it.
    #[test]
    fn last_starts_read_from_the_routes() {
        let config = config(PathBuf::from("home"));
        let monitors = [panel(), studio(), desk()];
        let kept = |monitor: &Monitor, direct: bool| Route {
            monitor: key(&monitor.id),
            card: String::from("Card A"),
            direct,
            same_card: direct,
            fills: true,
        };
        let routes = Routes::default()
            .with(kept(&monitors[0], false))
            .with(kept(&monitors[1], true));
        let at = Context {
            routes: Some(&routes),
            ..with(&monitors)
        };
        assert_eq!(
            read_out(&choices(Setting::Monitor, &config, at))[1..],
            [
                "Panel 16 | 2560x1600 @ 240 Hz · handed to the card in full screen · last start: through Windows",
                "Studio 27 | 3440x1440 @ 100 Hz · straight from the card · last start: straight to the display",
                "Desk 24 | 1920x1080 @ 75 Hz · through another card",
            ]
        );
    }

    /// A saved monitor that is not connected reads as auto on Windows' main
    /// display, saying so, and its resolution and refresh rate read as auto
    /// kept for it, a start asking neither of the main display though it
    /// lists both; a resolution a connected monitor does not have reads its
    /// desktop's.
    #[test]
    fn a_saved_monitor_gone_reads_as_the_main_display() {
        let mut config = config(PathBuf::from("home"));
        config.monitor = Some(Wanted::Id("Studio 27 (ABC1234#A1B2C3D4)".parse().unwrap()));
        config.resolution = Some(Resolution {
            width: 1920,
            height: 1080,
        });
        config.refresh = Some(60);
        let alone = [panel()];
        let at = with(&alone);
        assert_eq!(
            read(Setting::Monitor, &config, at),
            "auto | Panel 16 · the saved Studio 27 is not connected"
        );
        assert_eq!(
            read(Setting::Resolution, &config, at),
            "auto | 2560x1600 · kept for Studio 27"
        );
        assert_eq!(
            read(Setting::RefreshRate, &config, at),
            "auto | 240 Hz · kept for Studio 27"
        );
        let placed = placement(&config, &alone);
        assert_eq!(placed.monitor, Some(&alone[0]));
        assert_eq!((placed.resolution, placed.refresh), (None, None));
        assert!(honoured(Setting::Monitor, &config, at));
        let both = [panel(), studio()];
        config.monitor = None;
        config.resolution = Some(Resolution {
            width: 1280,
            height: 1024,
        });
        assert_eq!(
            read(Setting::Resolution, &config, with(&both)),
            "auto | 2560x1600 · 1280x1024 is not listed"
        );
    }

    /// The resolution lists the monitor's sizes in full screen, its native
    /// one noted, and in a window only those smaller than its desktop; the
    /// refresh rate lists the rates at the resolution, each noted for the
    /// game's 30 frames a second, and in a window takes hold only in full
    /// screen.
    #[test]
    fn modes_list_by_display_mode() {
        let mut config = config(PathBuf::from("home"));
        let monitors = [panel(), studio()];
        let at = with(&monitors);
        assert_eq!(
            read_out(&choices(Setting::Resolution, &config, at)),
            [
                "*auto | 2560x1600 · the desktop's",
                "2560x1600 | native",
                "1920x1200 | ",
                "1920x1080 | ",
            ]
        );
        assert_eq!(
            read_out(&choices(Setting::RefreshRate, &config, at)),
            [
                "*auto | 240 Hz · even at 30 a second",
                "240 Hz | even at 30 a second",
                "165 Hz | wants variable refresh",
                "60 Hz | even at 30 a second",
            ]
        );
        config.display = DisplayMode::Windowed;
        assert_eq!(
            read_out(&choices(Setting::Resolution, &config, at)),
            [
                "*auto | 2560x1600 · the desktop's",
                "1920x1200 | ",
                "1920x1080 | ",
            ]
        );
        assert_eq!(
            shown(Setting::RefreshRate, &config, at).note_text(),
            "only in full screen"
        );
        assert_eq!(
            why_not(Setting::RefreshRate, &config, at),
            Some("only in full screen")
        );
        assert!(
            choices(Setting::RefreshRate, &config, at)
                .iter()
                .all(|choice| !choice.honoured)
        );
        assert_eq!(step(Setting::RefreshRate, &mut config, at, false), NONE);
    }

    /// A resolution or refresh rate chosen names the monitor it was chosen
    /// for, a refresh rate the next resolution does not list going back to
    /// auto; changing the monitor puts both back to auto; and while the
    /// saved monitor is not connected, a step names the main display.
    #[test]
    fn modes_belong_to_their_monitor() {
        let mut config = config(PathBuf::from("home"));
        let monitors = [panel(), studio()];
        let at = with(&monitors);
        let panel_kept = Some(String::from(
            "\"Panel 16 (XYZ0F00@4&10a&0&UID1, built-in)\"",
        ));
        assert_eq!(
            written(&step(Setting::Resolution, &mut config, at, false)),
            [
                ("monitor", panel_kept.clone()),
                ("resolution", Some(String::from("\"2560x1600\""))),
                ("refresh", None),
            ]
        );
        step(Setting::RefreshRate, &mut config, at, false);
        step(Setting::RefreshRate, &mut config, at, false);
        assert_eq!(config.refresh, Some(165));
        assert_eq!(
            read(Setting::RefreshRate, &config, at),
            "165 Hz | wants variable refresh"
        );
        step(Setting::Resolution, &mut config, at, false);
        assert_eq!(
            (config.resolution, config.refresh),
            (
                Some(Resolution {
                    width: 1920,
                    height: 1200
                }),
                None
            )
        );
        step(Setting::Monitor, &mut config, at, false);
        assert_eq!(
            read(Setting::Monitor, &config, at).split(' ').next(),
            Some("Studio")
        );
        assert_eq!((config.resolution, config.refresh), (None, None));
        config.monitor = Some(Wanted::Id("Old 24 (GHI1111#S9)".parse().unwrap()));
        assert_eq!(
            written(&step(Setting::Resolution, &mut config, at, false))[0],
            ("monitor", panel_kept)
        );
    }

    /// The monitor, its resolution and its refresh rate, written to
    /// `ravana.toml` as the arrows change them and read again as a start
    /// reads them, give the settings shown; reset takes all three out.
    #[test]
    fn monitor_keys_round_trip() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(&file, "# mine\n").unwrap();
        let mut config = config(folder.path().to_path_buf());
        let monitors = [panel(), studio()];
        let at = with(&monitors);
        let steps = [
            Setting::Monitor,
            Setting::Monitor,
            Setting::Resolution,
            Setting::Resolution,
            Setting::RefreshRate,
            Setting::RefreshRate,
        ];
        for setting in steps {
            let changes = step(setting, &mut config, at, false);
            assert!(!changes.is_empty(), "{setting:?}");
            crate::settings::save(&file, &changes, None).unwrap();
        }
        let read = Config::load(&ConfigOverrides {
            config_file: Some(file.clone()),
            home: Some(folder.path().to_path_buf()),
            ..ConfigOverrides::default()
        })
        .unwrap();
        if std::env::var_os("RAVANA_MONITOR").is_none() {
            assert_eq!(read.monitor, config.monitor);
            assert_eq!(read.resolution, config.resolution);
            assert_eq!(read.refresh, config.refresh);
        }
        assert_eq!(
            (config.resolution, config.refresh),
            (
                Some(Resolution {
                    width: 2560,
                    height: 1440
                }),
                Some(60)
            )
        );
        let cleared = reset(&mut config);
        crate::settings::save(&file, &cleared, None).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        for key in ["monitor", "resolution", "refresh"] {
            assert!(!text.contains(key), "{text}");
        }
    }

    /// Auto reads the display's own size by its shape: this display's own
    /// at 21:9, 32:9, 16:10 and 16:9, the panel's own on the PC's own
    /// panel, a size of its shape where its own has more pixels than the
    /// game takes, and the console's 1080p with bars on a portrait display;
    /// with the display's own shape off, the console's size for it as
    /// before; a size set by hand of another shape reads with bars, and of
    /// its own without; a Series S and a build Ravana does not know still
    /// make their own.
    #[test]
    fn the_output_reads_its_own_size_per_shape() {
        let config = config(PathBuf::from("home"));
        let at = |display, shape| {
            let context = Context {
                display: Some(display),
                ..laptop()
            };
            output_by(&config, context, shape).note_text()
        };
        assert_eq!(at((3440, 1440), true), "3440x1440, this display's own");
        assert_eq!(at((5120, 1440), true), "5120x1440, this display's own");
        assert_eq!(at((2560, 1600), true), "2560x1600, this display's own");
        assert_eq!(at((1920, 1080), true), "1920x1080, this display's own");
        assert_eq!(at((5120, 2160), true), "4416x1864, this display's shape");
        assert_eq!(
            at((1080, 1920), true),
            "1920x1080 for this display · with bars"
        );
        assert_eq!(at((2560, 1600), false), "2560x1440 for this display");
        assert_eq!(at((3440, 1440), false), "2560x1440 for this display");
        let own = [panel()];
        assert_eq!(
            output_by(&config, with(&own), true).note_text(),
            "2560x1600, the panel's own"
        );
        let wide = [studio()];
        let read = |config: &Config, shape| {
            let shown = output_by(config, with(&wide), shape);
            format!("{} | {}", shown.value, shown.note_text())
        };
        let mut set = config.clone();
        set.output = Output::P1440;
        assert_eq!(read(&set, true), "2560x1440 | with bars");
        assert_eq!(read(&set, false), "2560x1440 | ");
        set.output = Output::Size(3440, 1440);
        assert_eq!(read(&set, true), "3440x1440 | ");
        set.console = Console::SeriesS;
        assert_eq!(output_by(&set, with(&wide), true).value, "1920x1080");
        let unknown = Context {
            known: false,
            ..with(&wide)
        };
        assert!(
            output_by(&config, unknown, true)
                .note_text()
                .starts_with("3840x2160, the game's own")
        );
    }

    /// The output offers auto, then the sizes of the display's own shape
    /// its monitor lists from 1080 lines up, the largest first, then 2160p,
    /// 1440p and 1080p, those of another shape with bars: on the panel
    /// 2560x1600 and 1920x1200, on a 21:9 monitor 3440x1440, on a 16:9 one
    /// the console's sizes alone; with the display's own shape off, auto
    /// and the three; a size set by hand that is not offered comes after
    /// them, still honoured; and the arrows step through what is offered.
    #[test]
    fn outputs_offered_per_monitor() {
        let mut config = config(PathBuf::from("home"));
        let keys = |offered: Vec<Output>| -> Vec<String> {
            offered.into_iter().map(Output::key).collect()
        };
        let own = [panel()];
        assert_eq!(
            keys(outputs_offered(&config, with(&own), true)),
            ["auto", "2560x1600", "1920x1200", "2160p", "1440p", "1080p"]
        );
        let wide = [studio()];
        assert_eq!(
            keys(outputs_offered(&config, with(&wide), true)),
            ["auto", "3440x1440", "2160p", "1440p", "1080p"]
        );
        let small = [desk()];
        assert_eq!(
            keys(outputs_offered(&config, with(&small), true)),
            ["auto", "2160p", "1440p", "1080p"]
        );
        assert_eq!(
            keys(outputs_offered(&config, with(&own), false)),
            ["auto", "2160p", "1440p", "1080p"]
        );
        assert_eq!(
            read_out(&choices(Setting::Output, &config, with(&own))),
            [
                "*auto | 2560x1600, the panel's own",
                "2560x1600 | ",
                "1920x1200 | ",
                "3840x2160 | with bars",
                "2560x1440 | with bars",
                "1920x1080 | with bars",
            ]
        );
        config.output = Output::Size(3440, 1440);
        let listed = choices(Setting::Output, &config, with(&own));
        assert_eq!(listed.len(), 7);
        assert!(listed[6].current && listed[6].honoured);
        assert_eq!(listed[6].shown.note_text(), "with bars");
        config.output = Output::Auto;
        let changes = step(Setting::Output, &mut config, with(&own), false);
        assert_eq!(config.output, Output::Size(2560, 1600));
        assert_eq!(
            written(&changes),
            [("output", Some(String::from("\"2560x1600\"")))]
        );
        let _ = step(Setting::Output, &mut config, with(&own), false);
        assert_eq!(config.output, Output::Size(1920, 1200));
        let _ = step(Setting::Output, &mut config, with(&own), false);
        assert_eq!(config.output, Output::P2160);
    }

    /// On a Series S each upscaling mode shows the scene it draws from
    /// 1920x1080 and its share of the pixels, DLSS Performance's up to its
    /// next 16-pixel line. DLAA shows the Series S's own 1280x720. The
    /// laptop's default is DLSS Performance.
    #[test]
    fn a_series_s_reads_its_scenes() {
        let mut config = config(PathBuf::from("home"));
        config.console = Console::SeriesS;
        let fetched = Context {
            dlss: true,
            ..laptop()
        };
        let listed = choices(Setting::Upscaling, &config, fetched);
        assert_eq!(
            read_out(&listed)[..7],
            [
                "*auto | DLSS Performance · 960x544 · 25% of the pixels",
                "the game's own | as the console",
                "DLAA | 1280x720 · the Series S's own",
                "DLSS Quality | 1280x720 · 44% of the pixels",
                "DLSS Balanced | 1104x624 · 33% of the pixels",
                "DLSS Performance | 960x544 · 25% of the pixels",
                "DLSS Ultra Performance | 640x360 · 11% of the pixels",
            ]
        );
    }

    /// Each choice of `listed` as its words and its note, a warning marked
    /// with an exclamation mark.
    fn warned_out(listed: &[Choice]) -> Vec<String> {
        listed
            .iter()
            .map(|choice| {
                let mark = if choice.shown.warning { "!" } else { "" };
                format!(
                    "{mark}{} | {}",
                    choice.shown.value,
                    choice.shown.note_text()
                )
            })
            .collect()
    }

    /// A TV's refresh rates against the frames a second shown. At 30 a
    /// second, 120, 60 and 30 Hz are even, 50 Hz needs variable refresh, and
    /// 25 and 24 Hz drop frames (a warning). With DLSS frame generation at
    /// 2x the display shows 60 a second, so 50 and 30 Hz drop frames too;
    /// with hardware-accelerated GPU scheduling off DLSS makes no frames,
    /// and the rates read as at 30 again. On an Intel-driven 100 Hz monitor
    /// whose last full-screen start went through Windows, 100 Hz judders (a
    /// warning) and the note names the 60 Hz it lists.
    #[test]
    fn refresh_rates_read_against_the_frames_shown() {
        let tv = monitor(
            MonitorId::new("Lounge 65", "TVS0001", "", None, "5&20b&0&UID9", false),
            r"\\.\DISPLAY4",
            RTX,
            (0, 0),
            &[
                (3840, 2160, 120),
                (3840, 2160, 60),
                (3840, 2160, 50),
                (3840, 2160, 30),
                (3840, 2160, 25),
                (3840, 2160, 24),
            ],
        );
        let screens = [tv];
        let mut set = config(PathBuf::from("home"));
        assert_eq!(
            warned_out(&choices(Setting::RefreshRate, &set, with(&screens))),
            [
                "auto | 120 Hz · even at 30 a second",
                "120 Hz | even at 30 a second",
                "60 Hz | even at 30 a second",
                "50 Hz | wants variable refresh",
                "30 Hz | even at 30 a second",
                "!25 Hz | below 30: frames are dropped",
                "!24 Hz | below 30: frames are dropped",
            ]
        );
        set.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Performance));
        set.graphics.frame_generation = FrameGeneration::Dlss2x;
        let fetched = Context {
            dlss: true,
            ..with(&screens)
        };
        assert_eq!(
            warned_out(&choices(Setting::RefreshRate, &set, fetched))[1..5],
            [
                "120 Hz | even at 60 a second",
                "60 Hz | even at 60 a second",
                "!50 Hz | below 60: frames are dropped",
                "!30 Hz | below 60: frames are dropped",
            ]
        );
        let unscheduled = Context {
            scheduling_off: true,
            ..fetched
        };
        assert_eq!(
            warned_out(&choices(Setting::RefreshRate, &set, unscheduled))[1..5],
            [
                "120 Hz | even at 30 a second",
                "60 Hz | even at 30 a second",
                "50 Hz | wants variable refresh",
                "30 Hz | even at 30 a second",
            ]
        );
        let office = monitor(
            MonitorId::new(
                "Office 34",
                "OFC0034",
                "B2C3D4E5",
                None,
                "5&20b&0&UID10",
                false,
            ),
            r"\\.\DISPLAY5",
            INTEL,
            (0, 0),
            &[(3440, 1440, 100), (3440, 1440, 60)],
        );
        let routes = Routes::default().with(Route {
            monitor: key(&office.id),
            card: String::from("Card B"),
            direct: false,
            same_card: true,
            fills: true,
        });
        let desk = [office];
        let composed = Context {
            routes: Some(&routes),
            ..with(&desk)
        };
        let plain = config(PathBuf::from("home"));
        assert_eq!(
            warned_out(&choices(Setting::RefreshRate, &plain, composed)),
            [
                "!auto | 100 Hz · judders here: no variable refresh · 60 Hz is even",
                "!100 Hz | judders here: no variable refresh · 60 Hz is even",
                "60 Hz | even at 30 a second",
            ]
        );
    }
}
