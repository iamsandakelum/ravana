//! What Enter will do from the launch screen, step by step, in the order it
//! happens, as the screen's right pane lists it: on the settings page,
//! starting the game with the settings shown, or fetching the download
//! chosen and then starting it; on the saves page, the action chosen; on
//! the log page, opening what is chosen. Each step of a start tells of one
//! thing, so the pane can keep the step of the setting chosen when it has
//! room for only some.

use std::fmt::Write as _;

use ravana_core::choices::{self, Setting};
use ravana_core::display::{DisplayMode, Vrr};
use ravana_core::graphics::{
    self, DARK_AREAS_UNSET, DlssMode, DlssModel, FrameKind, FsrMode, RayTracing, Upscaling,
    VramLimit,
};
use ravana_core::panel::Tone;
use ravana_core::{Console, Output};

use super::model::Row;
use super::{Action, Opening, Screen};
use crate::get::Extra;
use crate::pc::SchedulingOff;

/// What a step of a start tells of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    /// The saves' backup.
    Saves,
    /// The pipelines built before play or during it.
    Pipelines,
    /// The picture's size and how it is brought to the output.
    Picture,
    /// The sharpening of DLSS's picture.
    Sharpening,
    /// Where the picture is shown.
    Display,
    /// How often frames come and how the display shows them.
    Pace,
    /// The memory the game is given.
    Memory,
    /// This window.
    Window,
    /// Frames made between the game's.
    Frames,
    /// The card's memory Ravana plans for.
    CardMemory,
    /// How the game's traced light is made.
    Rays,
    /// The light shaded places get.
    DarkAreas,
    /// How the game is closed.
    Closing,
}

impl Topic {
    /// The topic of the step that tells of `row`; none for a row no step
    /// tells of.
    pub(crate) const fn of(row: Row) -> Option<Self> {
        let Row::Setting(setting) = row else {
            return None;
        };
        match setting {
            Setting::Preset | Setting::Upscaling | Setting::DlssModel | Setting::Output => {
                Some(Self::Picture)
            }
            Setting::Sharpening => Some(Self::Sharpening),
            Setting::FrameGeneration => Some(Self::Frames),
            Setting::RayTracing => Some(Self::Rays),
            Setting::FrameRate | Setting::RefreshRate => Some(Self::Pace),
            Setting::Display | Setting::Monitor | Setting::Resolution => Some(Self::Display),
            Setting::CardMemory => Some(Self::CardMemory),
            Setting::DarkAreas => Some(Self::DarkAreas),
            Setting::Console => Some(Self::Memory),
            Setting::Warm => Some(Self::Pipelines),
            Setting::Textures | Setting::Hud => None,
        }
    }
}

/// A step of what Enter does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    /// What happens.
    pub(crate) text: String,
    /// What to do about it, said after the text where the pane has the
    /// lines for it; empty for nothing.
    pub(crate) advice: String,
    /// Its tone.
    pub(crate) tone: Tone,
    /// What it tells of, for a step of a start.
    pub(crate) topic: Option<Topic>,
}

impl Step {
    /// A plain step telling of `topic`.
    fn of(topic: Topic, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            advice: String::new(),
            tone: Tone::Plain,
            topic: Some(topic),
        }
    }

    /// A plain step of no topic.
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            advice: String::new(),
            tone: Tone::Plain,
            topic: None,
        }
    }

    /// What it says: its text, then its advice after a semicolon when
    /// `advised` and it has any.
    pub(crate) fn says(&self, advised: bool) -> String {
        if advised && !self.advice.is_empty() {
            format!("{}; {}", self.text, self.advice)
        } else {
            self.text.clone()
        }
    }
}

/// What a press of Enter does: its heading and its steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Whether it comes after another plan, its heading saying then.
    pub(crate) then: bool,
    /// What Enter does, in the heading after the key.
    pub(crate) does: String,
    /// The steps, in the order they happen.
    pub(crate) steps: Vec<Step>,
}

/// What Enter does on the settings page: fetching the download chosen when
/// its files are not here, or looking for the BCPack tables when their row
/// is chosen and they are not, after which Enter starts the game; else
/// starting the game.
pub(crate) fn settings(screen: &Screen) -> Vec<Plan> {
    if screen.imports() {
        return vec![import(), start(screen, true)];
    }
    match screen.fetches() {
        Some(extra) => vec![fetch(extra), start(screen, true)],
        None => vec![start(screen, false)],
    }
}

/// What getting the BCPack tables does: where they belong, the places a
/// person leaves a copy of their own, when they are not there, the check,
/// where they stay, and coming back here.
fn import() -> Plan {
    Plan {
        then: false,
        does: String::from("gets the BCPack tables"),
        steps: vec![
            Step::plain(r"looks in Ravana's data folder, %LOCALAPPDATA%\Ravana\data"),
            Step::plain(
                "else imports a copy found beside ravana.exe, in Downloads or on the Desktop",
            ),
            Step::plain("checked by its size and SHA-256"),
            Step::plain("kept there for every start"),
            Step::plain("then back here saying they are ready, or what to do"),
        ],
    }
}

/// What fetching `extra` does: how much from where, the checks, where its
/// files are kept, and coming back here.
fn fetch(extra: Extra) -> Plan {
    Plan {
        then: false,
        does: format!("fetches {}", extra.name()),
        steps: vec![
            Step::plain(format!(
                "about {} MB from {}",
                extra.megabytes(),
                extra.origin()
            )),
            Step::plain(format!(
                "every file checked by {}'s signature",
                extra.maker()
            )),
            Step::plain("kept in Ravana's data folder"),
            Step::plain("then back here saying what was kept"),
        ],
    }
}

/// What starting the game with `screen`'s settings does, after another
/// plan when `then`: the BCPack tables looked for while they are not here,
/// the saves backed up, the pipelines, the picture and
/// its sharpening, the display, the pace, the memory, this window, then
/// frame generation, the card's memory, ray tracing, the light of dark
/// areas and how the game is closed.
pub(crate) fn start(screen: &Screen, then: bool) -> Plan {
    let config = &screen.config;
    let tables = (!screen.tables)
        .then(|| Step::plain("the BCPack tables are looked for first: no start without them"));
    let steps = tables
        .into_iter()
        .chain([
            saves(screen),
            Step::of(Topic::Pipelines, pipelines(screen)),
            Step::of(Topic::Picture, picture(screen)),
            Step::of(Topic::Sharpening, sharpening(screen)),
            display(screen),
            Step::of(Topic::Pace, pace(screen)),
            Step::of(
                Topic::Memory,
                format!(
                    "{} GiB of memory, as on a {}",
                    choices::console_gib(config.console),
                    config.console.name().trim_start_matches("Xbox ")
                ),
            ),
            Step::of(Topic::Window, "this window becomes the game's panel"),
            frames(screen),
            Step::of(Topic::CardMemory, card_memory(screen)),
            Step::of(Topic::Rays, rays(screen)),
            Step::of(Topic::DarkAreas, dark_areas(screen)),
            Step::of(
                Topic::Closing,
                "Ctrl+C in the panel closes the game and saves",
            ),
        ])
        .collect();
    Plan {
        then,
        does: String::from("starts the game"),
        steps,
    }
}

/// The saves' step: backed up first when they changed since the newest
/// backup, already backed up when not, none yet; or no game at all, and
/// the start stopping.
fn saves(screen: &Screen) -> Step {
    let count = screen.shelf.saves.len();
    let text = match (screen.game.is_some(), count, screen.shelf.changed) {
        (false, _, _) => {
            return Step {
                text: String::from("no game was found: Ravana says why and stops"),
                advice: String::new(),
                tone: Tone::Warning,
                topic: Some(Topic::Saves),
            };
        }
        (true, 0, _) => String::from("no saves to back up yet"),
        (true, 1, true) => String::from("the save is backed up first"),
        (true, 1, false) => String::from("the save is already backed up"),
        (true, count, true) => format!("the {count} saves are backed up first"),
        (true, count, false) => format!("the {count} saves are already backed up"),
    };
    Step::of(Topic::Saves, text)
}

/// The output's size a start makes: the Series S's own, the game's own for
/// a build Ravana does not know, else the output setting for the chosen
/// monitor's mode.
fn output_size(screen: &Screen) -> (u32, u32) {
    let config = &screen.config;
    let own = Output::P2160.size().unwrap_or((3840, 2160));
    if config.console == Console::SeriesS {
        return Output::P1080.size().unwrap_or((1920, 1080));
    }
    if !screen.here().known {
        return own;
    }
    config
        .output
        .resolve(choices::screen_mode(config, screen.here().context()).0)
        .size()
        .unwrap_or(own)
}

/// The picture's step: which upscaler makes the output, and from what
/// size, the upscaling set or Ravana's choice for the card and the files
/// here, DLSS naming the model it runs with unless it is DLSS's own; the
/// game's own where the files of the DLSS or AMD FSR mode set are not
/// here, as a start then runs it, with the scene it draws where that is
/// smaller than the output, until D gets the files of the upscaler the card
/// would use, [`gets`].
fn picture(screen: &Screen) -> String {
    let config = &screen.config;
    let output = output_size(screen);
    let size = format!("{}x{}", output.0, output.1);
    let own = own_upscaler(screen, output, &size);
    let dlss = screen.kept.contains(&Extra::Dlss);
    let fsr = screen.kept.contains(&Extra::Fsr);
    let upscaling = config
        .graphics
        .upscaling_runs(screen.pc.facts(&screen.kept));
    let model = match config.graphics.model_runs(screen.pc.series()) {
        DlssModel::Default => String::new(),
        model => format!(" with model {}", model.name()),
    };
    if let Some(name) = gets(screen) {
        return format!("{own} until D gets {name}");
    }
    match upscaling {
        Upscaling::Game if config.console == Console::SeriesS && dlss && screen.pc.rtx() => {
            series_s_answer("DLSS", &size, &model)
        }
        Upscaling::Game if config.console == Console::SeriesS && fsr => {
            series_s_answer("FSR", &size, "")
        }
        Upscaling::Game => own,
        Upscaling::Fsr(_) if !fsr => format!("{own}, not FSR"),
        Upscaling::Fsr(_) if config.console == Console::SeriesS => {
            series_s_picture("FSR", upscaling, &size, "")
        }
        Upscaling::Fsr(FsrMode::Native) => format!("FSR smooths all of {size}"),
        Upscaling::Fsr(_) => match upscaling.render_size(output) {
            Some((width, height)) => format!("FSR rebuilds {width}x{height} to {size}"),
            None => format!("FSR rebuilds the picture to {size}"),
        },
        Upscaling::Dlss(_) if !dlss => format!("{own}, not DLSS"),
        Upscaling::Dlss(_) if config.console == Console::SeriesS => {
            series_s_picture("DLSS", upscaling, &size, &model)
        }
        Upscaling::Dlss(DlssMode::Dlaa) => format!("DLAA smooths all of {size}{model}"),
        Upscaling::Dlss(_) => match upscaling.render_size(output) {
            Some((width, height)) => format!("DLSS rebuilds {width}x{height} to {size}{model}"),
            None => format!("DLSS rebuilds the picture to {size}{model}"),
        },
    }
}

/// The upscaler D gets for the picture's step, by its name: DLSS where
/// the RTX card lacks its files and the upscaling set is neither the
/// game's own nor AMD FSR's, AMD FSR where the AMD card lacks its files and
/// the upscaling set is neither the game's own nor DLSS's; none otherwise.
fn gets(screen: &Screen) -> Option<&'static str> {
    let set = screen.config.graphics.upscaling;
    match screen.missing_upscaler()? {
        Extra::Dlss if !matches!(set, Some(Upscaling::Game | Upscaling::Fsr(_))) => Some("DLSS"),
        Extra::Fsr if !matches!(set, Some(Upscaling::Game | Upscaling::Dlss(_))) => Some("FSR"),
        Extra::Dlss | Extra::Fsr | Extra::D3d12 => None,
    }
}

/// The game's own upscaler in words for an output of `output` pixels
/// (`size`). It names the scene drawn where that is smaller than the
/// output: 1280x720 on a Series S, and the capped scene on a Series X
/// with the known build.
fn own_upscaler(screen: &Screen, output: (u32, u32), size: &str) -> String {
    let scene = match screen.config.console {
        Console::SeriesS => Some(graphics::SERIES_S_MOST),
        Console::SeriesX if screen.here().known => {
            graphics::own_scene(output, graphics::scene_capped())
        }
        Console::SeriesX => None,
    };
    match scene {
        Some((width, height)) => {
            format!("the game's own upscaler draws {width}x{height} and makes {size}")
        }
        None => format!("the game's own upscaler makes {size}"),
    }
}

/// The picture step on a Series S where `kind` runs `upscaling` for an
/// output of `size`; `model` names the DLSS model. It names the scene:
/// the mode's share of the output, or 1280x720, the most a Series S
/// draws.
fn series_s_picture(kind: &str, upscaling: Upscaling, size: &str, model: &str) -> String {
    let grid = graphics::render_grid();
    let drawn = upscaling
        .series_s_size_on(grid, graphics::s_scene_shared())
        .unwrap_or(graphics::SERIES_S_MOST);
    let own = if upscaling.render_size_on(graphics::SERIES_S_OUTPUT, grid) == Some(drawn) {
        String::new()
    } else {
        format!(", {}", choices::SERIES_S_OWN)
    };
    format!(
        "{kind} rebuilds {}x{} to {size}{model}{own}",
        drawn.0, drawn.1
    )
}

/// The picture step on a Series S where `kind` answers the game's own
/// upscaler for an output of `size`; `model` names the DLSS model. It
/// rebuilds the Series S's own 1280x720.
fn series_s_answer(kind: &str, size: &str, model: &str) -> String {
    let (width, height) = graphics::SERIES_S_MOST;
    format!("{kind} answers the game's own upscaler, rebuilding {width}x{height} to {size}{model}")
}

/// The sharpening's step: where DLSS makes the picture, NVIDIA's NIS
/// sharpening it at the strength set, or not at all, as Ravana's choice and
/// off leave it; none without DLSS, whose picture it sharpens.
fn sharpening(screen: &Screen) -> String {
    let graphics = &screen.config.graphics;
    let dlss = screen.kept.contains(&Extra::Dlss);
    let upscaling = graphics.upscaling_runs(screen.pc.facts(&screen.kept));
    if !dlss || !matches!(upscaling, Upscaling::Dlss(_)) {
        return String::from("no sharpening without DLSS");
    }
    match graphics.sharpening_runs() {
        strength if strength > 0.0 => format!(
            "NIS sharpens DLSS's picture at {}",
            choices::strength_words(strength)
        ),
        _ => String::from("DLSS's picture is not sharpened"),
    }
}

/// The display's step: fullscreen on the chosen monitor at its mode, or a
/// window on it, and in full screen how frames reach it from the card the
/// game draws on: straight, handed over on the PC's own panel, or, in the
/// warning tone, through another card; then how they went at its last
/// full-screen start, straight to the display or, in the warning tone,
/// through Windows with what to do; a saved monitor that is not connected
/// said so. Without monitors read, the main display by its size.
fn display(screen: &Screen) -> Step {
    let context = screen.here().context();
    let placed = choices::placement(&screen.config, context.monitors);
    let windowed = screen.config.display == DisplayMode::Windowed;
    let Some(monitor) = placed.monitor else {
        let on = screen.pc.display.map_or_else(
            || String::from("the main display"),
            |(width, height)| format!("the {width}x{height} display"),
        );
        let text = if windowed {
            format!("in a window on {on}")
        } else {
            format!("fullscreen on {on}")
        };
        return Step::of(Topic::Display, text);
    };
    let name = choices::monitor_name(monitor);
    if windowed {
        return Step::of(Topic::Display, format!("in a window on {name}"));
    }
    let (width, height) = placed.size().unwrap_or(monitor.size);
    let mut text = format!("fullscreen on {name} at {width}x{height}");
    if let Some(hertz) = placed.hertz() {
        let _ = write!(text, " @ {hertz:.0} Hz");
    }
    let mut tone = Tone::Plain;
    if let Some(gone) = &placed.gone {
        let _ = write!(text, ": the saved {gone} is not connected");
    } else if let Some(card) = context.card {
        let route = if monitor.adapter == card {
            ": frames go straight to it"
        } else if monitor.id.built_in {
            ": Advanced Optimus hands it to the card"
        } else {
            tone = Tone::Warning;
            ": through another card, with no variable refresh; a connector on the card drives it directly"
        };
        text.push_str(route);
    }
    if placed.gone.is_none()
        && let Some(last) = choices::last_route(monitor, context)
    {
        if last.direct {
            text.push_str("; last start: straight to the display");
        } else {
            tone = Tone::Warning;
            text.push_str(if monitor.id.built_in {
                "; last start: frames went through Windows: unplug other displays, or set the \
                 laptop's GPU mode to the NVIDIA GPU in its maker's app or the NVIDIA Control \
                 Panel (Manage Display Mode)"
            } else {
                "; last start: frames went through Windows: a connector wired to the card drives it \
                 directly"
            });
        }
    }
    Step {
        text,
        advice: String::new(),
        tone,
        topic: Some(Topic::Display),
    }
}

/// The pace's step: how many frames a second, and how the display shows
/// them: each for a whole number of refreshes, or at a variable refresh
/// where they do not divide its rate, as `vrr` asks.
fn pace(screen: &Screen) -> String {
    let config = &screen.config;
    let refresh = choices::screen_mode(config, screen.here().context()).1;
    let Some(frames) = config.frame_rate.per_second() else {
        return match config.vrr {
            Vrr::Off => String::from("unlimited frames, each waiting for a refresh"),
            Vrr::Auto | Vrr::On => String::from("unlimited frames, at a variable refresh"),
        };
    };
    let rate = format!("{frames} frames a second");
    let uneven = choices::uneven(frames, refresh);
    let variable = match config.vrr {
        Vrr::On => true,
        Vrr::Auto => uneven,
        Vrr::Off => false,
    };
    if variable {
        return format!("{rate} at a variable refresh");
    }
    match refresh {
        Some(_) if uneven => format!("{rate}, each waiting for a refresh"),
        Some(hertz) => {
            let times = (hertz / f64::from(frames)).round();
            if times <= 1.0 {
                format!("{rate}, one each refresh")
            } else {
                format!("{rate}, each shown {times:.0} times")
            }
        }
        None => rate,
    }
}

/// Frame generation's step: as [`frames_made`] words it, or in the warning
/// tone none, where hardware-accelerated GPU scheduling keeps the DLSS
/// frames asked for from being made, and why: off, with how to turn it on
/// as its advice; turned on, waiting for the PC to restart; or kept off by
/// Windows though its switch is on.
fn frames(screen: &Screen) -> Step {
    let Some(off) = screen.here().dlss_frames_off(&screen.config) else {
        return Step::of(Topic::Frames, frames_made(screen));
    };
    let (text, advice) = match off {
        SchedulingOff::Off => (
            "no frames generated: GPU scheduling is off",
            crate::words::SCHEDULING_ON,
        ),
        SchedulingOff::UntilRestart => (
            "no frames generated until the PC restarts, which turns GPU scheduling on",
            "",
        ),
        SchedulingOff::Unheeded => ("no frames generated: Windows kept GPU scheduling off", ""),
    };
    Step {
        text: String::from(text),
        advice: String::from(advice),
        tone: Tone::Warning,
        topic: Some(Topic::Frames),
    }
}

/// The frames a start generates: none, DLSS's frames for each drawn, held
/// to what the card makes, two where DLSS's own choice of them is not in
/// this build yet; AMD FSR's two, [`fsr_frames`]; or none where the card
/// makes none of DLSS's or DLSS's files are not here.
fn frames_made(screen: &Screen) -> String {
    let asked = screen.config.graphics.frame_generation;
    let runs = screen.config.graphics.frames_runs(screen.pc.series());
    match (asked.kind(), runs.kind()) {
        (None, _) => String::from("no frames generated between the game's"),
        (Some(FrameKind::Fsr), _) => fsr_frames(screen),
        (Some(FrameKind::Dlss), None) => {
            String::from("no frames generated: they need an RTX 40 or 50 card")
        }
        _ if !screen.kept.contains(&Extra::Dlss) => {
            String::from("no frames generated without DLSS's files")
        }
        _ if runs.dynamic() => {
            String::from("DLSS shows 2 frames for each drawn: its own choice is not in yet")
        }
        _ if runs != asked => format!(
            "DLSS shows {} frames for each drawn, the most this card makes",
            runs.count()
        ),
        _ => format!("DLSS shows {} frames for each drawn", runs.count()),
    }
}

/// AMD FSR's frame generation's step: two frames shown for each drawn,
/// made from the depth and motion vectors of the DLSS or FSR upscaling a
/// start runs; none without FSR's files, or where the game's own upscaler
/// runs, the upscaling set or its files missing.
fn fsr_frames(screen: &Screen) -> String {
    let dlss = screen.kept.contains(&Extra::Dlss);
    if !screen.kept.contains(&Extra::Fsr) {
        return String::from("no frames generated without FSR's files");
    }
    let upscaling = screen
        .config
        .graphics
        .upscaling_runs(screen.pc.facts(&screen.kept));
    let read = match upscaling {
        Upscaling::Dlss(_) => dlss,
        Upscaling::Fsr(_) => true,
        Upscaling::Game => false,
    };
    if read {
        String::from("AMD FSR shows 2 frames for each drawn")
    } else {
        String::from("no frames generated: FSR's need DLSS or FSR upscaling")
    }
}

/// The card memory's step: what Ravana plans for, the card's own or the
/// limit set.
fn card_memory(screen: &Screen) -> String {
    match (
        screen.config.graphics.vram_limit,
        screen.pc.card_gigabytes(),
    ) {
        (VramLimit::Auto, Some(gigabytes)) => {
            format!("Ravana plans for the card's {gigabytes} GB")
        }
        (VramLimit::Auto, None) => String::from("Ravana plans for what Windows reports"),
        (VramLimit::Gigabytes(gigabytes), _) => {
            format!("Ravana plans for {gigabytes} GB of the card")
        }
    }
}

/// The pipelines' step: built before play or during it; the first start
/// on the RT cores, before their pipelines were built in this home, builds
/// several thousand more before play.
const fn pipelines(screen: &Screen) -> &'static str {
    let config = &screen.config;
    match (config.warm, config.graphics.ray_tracing) {
        (true, RayTracing::Hardware) if !screen.rt_cores_warmed => {
            "the first start on the RT cores builds several thousand pipelines before play: it takes a while"
        }
        (true, _) => "the pipelines are built before play",
        (false, _) => "the pipelines are built during play",
    }
}

/// Ray tracing's step: the game's light drawn without rays, or its rays on
/// the shader cores, slowly, or on the RT cores with DXR hardware
/// acceleration.
const fn rays(screen: &Screen) -> &'static str {
    match screen.config.graphics.ray_tracing {
        RayTracing::Off => "the game's light is drawn without rays",
        RayTracing::Software => "the game's rays run on the shader cores, slowly",
        RayTracing::Hardware => {
            "the game's rays run on the RT cores with DXR hardware acceleration"
        }
    }
}

/// The dark areas' step: the share of the bounced light shaded places get,
/// or the game's own light alone; the game's rays lighting them where ray
/// tracing makes the fill light step aside.
fn dark_areas(screen: &Screen) -> String {
    if !choices::applies(Setting::DarkAreas, &screen.config, screen.here().context()) {
        return String::from("the game's rays light shaded places");
    }
    match screen.config.graphics.dark_areas {
        None => format!("shaded places get {DARK_AREAS_UNSET:.1} of the bounced light"),
        Some(share) if share <= 0.0 => String::from("shaded places get the game's own light alone"),
        Some(share) => format!("shaded places get {share:.1} of the bounced light"),
    }
}

/// What Enter does on the game settings page: starting the game, the game
/// first handed its own settings as the file holds them, or keeping all
/// its own values.
pub(crate) fn game_page(screen: &Screen) -> Vec<Plan> {
    let count = u64::try_from(screen.game_values.len()).unwrap_or(u64::MAX);
    let handed = if count == 0 {
        String::from("the game keeps all its own settings")
    } else {
        format!(
            "the game is handed {} as set here",
            ravana_core::panel::counted(count, "of its settings", "of its settings")
        )
    };
    let mut plan = start(screen, false);
    plan.steps.insert(0, Step::plain(handed));
    vec![plan]
}

/// What Enter does on the saves page with `action` chosen, once `armed`
/// for a backup waiting for a second Enter.
pub(crate) fn saves_page(screen: &Screen, action: Action) -> Vec<Plan> {
    let plan = match action {
        Action::BackUp => Plan {
            then: false,
            does: String::from("backs the saves up"),
            steps: vec![
                Step::plain("a new dated backup of the saves and storage"),
                Step::plain("in the backups folder"),
                Step::plain("nothing is removed"),
            ],
        },
        Action::BringBack(at) => {
            let saves = screen.shelf.copies.get(at).map_or(0, |backup| backup.saves);
            let count = u64::try_from(saves).unwrap_or(u64::MAX);
            let held = format!(
                "then its {} and settings take their place",
                ravana_core::panel::counted(count, "save", "saves")
            );
            if screen.armed == Some(at) {
                Plan {
                    then: false,
                    does: String::from("again brings this backup back"),
                    steps: vec![
                        Step::plain("the saves there now are backed up first"),
                        Step::plain(held),
                    ],
                }
            } else {
                Plan {
                    then: false,
                    does: String::from("brings this backup back"),
                    steps: vec![
                        Step::plain("a second Enter is asked first"),
                        Step::plain("the saves there now are backed up first"),
                        Step::plain(held),
                    ],
                }
            }
        }
        Action::Open => Plan {
            then: false,
            does: String::from("opens the saves folder"),
            steps: vec![Step::plain("in File Explorer")],
        },
    };
    vec![plan]
}

/// What Enter does on the log page with `opening` chosen.
pub(crate) fn log_page(opening: Opening) -> Vec<Plan> {
    let plan = match opening {
        Opening::Log(_) => Plan {
            then: false,
            does: String::from("opens it in Notepad"),
            steps: vec![Step::plain("Notepad shows every line of it")],
        },
        Opening::Folder => Plan {
            then: false,
            does: String::from("opens the logs folder"),
            steps: vec![Step::plain("in File Explorer")],
        },
    };
    vec![plan]
}

#[cfg(test)]
mod tests {
    use ravana_core::display::{DisplayMode, FrameRate, Vrr};
    use ravana_core::graphics::{
        DlssMode, FrameGeneration, FsrMode, RayTracing, Sharpening, Upscaling, VramLimit,
    };
    use ravana_core::panel::Tone;
    use ravana_core::{Console, Output};

    use super::{Screen, Topic, settings, start};
    use crate::get::Extra;
    use crate::launch::model::Row;
    use crate::launch::tests::screen;

    /// The words of each step of `steps`.
    fn texts(steps: &[super::Step]) -> Vec<&str> {
        steps.iter().map(|step| step.text.as_str()).collect()
    }

    /// A start's steps come in their order, each telling what a start with
    /// the settings shown does on the laptop: no saves yet, the first start
    /// on the RT cores building their pipelines before play, the game's own
    /// upscaler drawing 2428x1517 for the panel's own
    /// 2560x1600 until D gets DLSS for the RTX card, so no sharpening,
    /// fullscreen, each of 30
    /// frames shown 8 times on the 240 Hz panel, a Series X's memory, the
    /// window, no generated frames, the card's own memory, the game's rays on
    /// the RT cores lighting shaded places too, and Ctrl+C.
    #[test]
    fn a_start_says_what_it_does() {
        let plan = start(&screen(), false);
        assert_eq!(plan.does, "starts the game");
        assert_eq!(
            texts(&plan.steps),
            [
                "no saves to back up yet",
                "the first start on the RT cores builds several thousand pipelines before play: it takes a while",
                "the game's own upscaler draws 2428x1517 and makes 2560x1600 until D gets DLSS",
                "no sharpening without DLSS",
                "fullscreen on NE160QDM-NZC at 2560x1600 @ 240 Hz: Advanced Optimus hands it to the card",
                "30 frames a second, each shown 8 times",
                "13.5 GiB of memory, as on a Series X",
                "this window becomes the game's panel",
                "no frames generated between the game's",
                "Ravana plans for the card's 8 GB",
                "the game's rays run on the RT cores with DXR hardware acceleration",
                "the game's rays light shaded places",
                "Ctrl+C in the panel closes the game and saves",
            ]
        );
        let topics: Vec<Option<Topic>> = plan.steps.iter().map(|step| step.topic).collect();
        assert_eq!(topics[0], Some(Topic::Saves));
        assert_eq!(topics[12], Some(Topic::Closing));
        assert!(
            Row::ALL
                .iter()
                .all(|row| Topic::of(*row).is_none_or(|topic| topics.contains(&Some(topic))))
        );
    }

    /// The display's step names the monitor a start goes on at the mode
    /// chosen and how frames reach it: straight from the card that drives
    /// it, and in the warning tone through another card; a saved monitor
    /// that is not connected leaves the game on the main display, said so;
    /// the last full-screen start's route follows, through Windows in the
    /// warning tone with what to do; and without monitors read, the main
    /// display by its size.
    #[test]
    fn the_display_step_follows_the_monitor() {
        use crate::launch::model::tests::{desk, panel, studio};
        use ravana_core::monitor::{Resolution, Wanted};
        let mut chosen = screen();
        chosen.pc.monitors = vec![panel(), studio(), desk()];
        let step = |screen: &Screen| {
            let display = start(screen, false)
                .steps
                .into_iter()
                .find(|step| step.topic == Some(Topic::Display))
                .unwrap();
            (display.text, display.tone)
        };
        chosen.config.monitor = Some(Wanted::Id("Studio 27 (ABC1234#A1B2C3D4)".parse().unwrap()));
        assert_eq!(
            step(&chosen),
            (
                String::from(
                    "fullscreen on Studio 27 at 3440x1440 @ 100 Hz: frames go straight to it"
                ),
                Tone::Plain
            )
        );
        chosen.config.resolution = Some(Resolution {
            width: 2560,
            height: 1440,
        });
        chosen.config.refresh = Some(60);
        assert_eq!(
            step(&chosen).0,
            "fullscreen on Studio 27 at 2560x1440 @ 60 Hz: frames go straight to it"
        );
        chosen.config.resolution = None;
        chosen.config.refresh = None;
        chosen.config.monitor = Some(Wanted::Id(
            "Desk 24 (DEF5678@5&20b&0&UID8)".parse().unwrap(),
        ));
        let (text, tone) = step(&chosen);
        assert!(
            text.contains(": through another card, with no variable refresh"),
            "{text}"
        );
        assert_eq!(tone, Tone::Warning);
        chosen.config.monitor = Some(Wanted::Id("Gone 27 (GHI1111#S9)".parse().unwrap()));
        assert_eq!(
            step(&chosen).0,
            "fullscreen on NE160QDM-NZC at 2560x1600 @ 240 Hz: the saved Gone 27 is not connected"
        );
        chosen.config.monitor = None;
        let route = |direct: bool| ravana_core::routes::Route {
            monitor: ravana_core::routes::key(&panel().id),
            card: String::from("NVIDIA GeForce RTX 5070 Laptop GPU"),
            direct,
            same_card: direct,
            fills: true,
        };
        chosen.pc.routes = ravana_core::routes::Routes::default().with(route(true));
        assert_eq!(
            step(&chosen),
            (
                String::from(
                    "fullscreen on NE160QDM-NZC at 2560x1600 @ 240 Hz: Advanced Optimus hands it to the card; last start: straight to the display"
                ),
                Tone::Plain
            )
        );
        chosen.pc.routes = ravana_core::routes::Routes::default().with(route(false));
        let (text, tone) = step(&chosen);
        assert!(
            text.ends_with("; last start: frames went through Windows: unplug other displays, or set the laptop's GPU mode to the NVIDIA GPU in its maker's app or the NVIDIA Control Panel (Manage Display Mode)"),
            "{text}"
        );
        assert_eq!(tone, Tone::Warning);
        chosen.pc.monitors.clear();
        assert_eq!(step(&chosen).0, "fullscreen on the 2560x1600 display");
    }

    /// On an AMD card the picture's step reads AMD FSR as Ravana's choice:
    /// the game's own upscaler until D gets FSR's files, then FSR rebuilding
    /// its smaller picture, Performance on the 8 GB card; the game's own
    /// upscaler set leaves D's offer out.
    #[test]
    fn an_amd_card_gets_fsr() {
        let mut amd = screen();
        amd.pc.card = Some(String::from("AMD Radeon RX 7600M XT"));
        let steps = start(&amd, false).steps;
        assert_eq!(
            steps[2].text,
            "the game's own upscaler draws 2428x1517 and makes 2560x1600 until D gets FSR"
        );
        assert_eq!(steps[3].text, "no sharpening without DLSS");
        amd.kept = vec![Extra::Fsr];
        assert_eq!(
            start(&amd, false).steps[2].text,
            "FSR rebuilds 1280x800 to 2560x1600"
        );
        amd.kept = Vec::new();
        amd.config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(
            start(&amd, false).steps[2].text,
            "the game's own upscaler draws 2428x1517 and makes 2560x1600"
        );
    }

    /// A start's steps follow the settings: DLSS rebuilding its smaller
    /// picture once its files are here and the game's own until D gets
    /// them, DLSS's picture left unsharpened by Ravana and once turned off,
    /// NIS sharpening it at the strength saved, a window, faster rates
    /// shown each for whole refreshes or at a variable refresh, DLSS's
    /// generated frames, a limit on the card's memory, the game's rays on
    /// the shader cores, the game's own light alone; and a screen without
    /// the game warns that the start stops.
    #[test]
    fn a_start_follows_the_settings() {
        let mut chosen = screen();
        chosen.config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Balanced));
        chosen.config.graphics.frame_generation = FrameGeneration::Dlss3x;
        chosen.config.display = DisplayMode::Windowed;
        chosen.config.frame_rate = FrameRate::Sixty;
        chosen.config.graphics.vram_limit = VramLimit::Gigabytes(6);
        chosen.config.graphics.ray_tracing = RayTracing::Software;
        chosen.config.graphics.dark_areas = Some(0.0);
        let steps = start(&chosen, false).steps;
        assert_eq!(
            steps[2].text,
            "the game's own upscaler draws 2428x1517 and makes 2560x1600 until D gets DLSS"
        );
        assert_eq!(steps[3].text, "no sharpening without DLSS");
        assert_eq!(steps[8].text, "no frames generated without DLSS's files");
        chosen.kept = vec![Extra::Dlss];
        let steps = start(&chosen, false).steps;
        assert_eq!(
            steps[2].text,
            "DLSS rebuilds 1472x928 to 2560x1600 with model M"
        );
        assert_eq!(steps[3].text, "DLSS's picture is not sharpened");
        assert_eq!(steps[4].text, "in a window on NE160QDM-NZC");
        assert_eq!(steps[5].text, "60 frames a second, each shown 4 times");
        assert_eq!(steps[8].text, "DLSS shows 3 frames for each drawn");
        assert_eq!(steps[9].text, "Ravana plans for 6 GB of the card");
        assert_eq!(
            steps[10].text,
            "the game's rays run on the shader cores, slowly"
        );
        assert_eq!(
            steps[11].text,
            "shaded places get the game's own light alone"
        );
        chosen.config.graphics.sharpening = Sharpening::Strength(0.75);
        assert_eq!(
            start(&chosen, false).steps[3].text,
            "NIS sharpens DLSS's picture at 0.75"
        );
        chosen.config.graphics.sharpening = Sharpening::Strength(0.0);
        assert_eq!(
            start(&chosen, false).steps[3].text,
            "DLSS's picture is not sharpened"
        );
        chosen.config.frame_rate = FrameRate::Ninety;
        assert_eq!(
            start(&chosen, false).steps[5].text,
            "90 frames a second at a variable refresh"
        );
        chosen.config.vrr = Vrr::Off;
        assert_eq!(
            start(&chosen, false).steps[5].text,
            "90 frames a second, each waiting for a refresh"
        );
        let mut lost = screen();
        lost.game = None;
        let first = &start(&lost, false).steps[0];
        assert_eq!(first.tone, Tone::Warning);
        assert!(
            first.text.starts_with("no game was found"),
            "{}",
            first.text
        );
    }

    /// On the RT cores the game's rays run there with DXR hardware
    /// acceleration; until their
    /// pipelines were built in this home, the first start on them says it
    /// builds several thousand before play and takes a while, and once
    /// they were, with pipelines built during play, or with another ray
    /// tracing, the pipelines' step reads as for any start.
    #[test]
    fn the_first_start_on_the_rt_cores_builds_their_pipelines() {
        let step = |screen: &Screen, topic: Topic| {
            start(screen, false)
                .steps
                .into_iter()
                .find(|step| step.topic == Some(topic))
                .unwrap()
                .text
        };
        let mut chosen = screen();
        chosen.config.graphics.ray_tracing = RayTracing::Hardware;
        assert_eq!(
            step(&chosen, Topic::Rays),
            "the game's rays run on the RT cores with DXR hardware acceleration"
        );
        assert_eq!(
            step(&chosen, Topic::Pipelines),
            "the first start on the RT cores builds several thousand pipelines before play: it takes a while"
        );
        chosen.rt_cores_warmed = true;
        assert_eq!(
            step(&chosen, Topic::Pipelines),
            "the pipelines are built before play"
        );
        chosen.rt_cores_warmed = false;
        chosen.config.warm = false;
        assert_eq!(
            step(&chosen, Topic::Pipelines),
            "the pipelines are built during play"
        );
        chosen.config.warm = true;
        chosen.config.graphics.ray_tracing = RayTracing::Software;
        assert_eq!(
            step(&chosen, Topic::Pipelines),
            "the pipelines are built before play"
        );
    }

    /// AMD FSR's frame generation shows two frames for each drawn beside
    /// FSR's upscaling or DLSS's once the files of both are here, and none
    /// without FSR's files or with the game's own upscaler.
    #[test]
    fn fsr_frames_need_their_files_and_an_upscaler() {
        let mut chosen = screen();
        chosen.config.graphics.frame_generation = FrameGeneration::Fsr2x;
        chosen.config.graphics.upscaling = Some(Upscaling::Fsr(FsrMode::Quality));
        let step = |screen: &Screen| start(screen, false).steps[8].text.clone();
        assert_eq!(step(&chosen), "no frames generated without FSR's files");
        chosen.kept = vec![Extra::Fsr];
        assert_eq!(step(&chosen), "AMD FSR shows 2 frames for each drawn");
        chosen.config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Balanced));
        assert_eq!(
            step(&chosen),
            "no frames generated: FSR's need DLSS or FSR upscaling"
        );
        chosen.kept = vec![Extra::Dlss, Extra::Fsr];
        assert_eq!(step(&chosen), "AMD FSR shows 2 frames for each drawn");
        chosen.config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(
            step(&chosen),
            "no frames generated: FSR's need DLSS or FSR upscaling"
        );
    }

    /// With hardware-accelerated GPU scheduling off on the RTX card, DLSS's
    /// frames asked for are not generated, said in the warning tone with
    /// why, how to turn it on its advice, before DLSS's files are fetched
    /// too; where Windows kept it off though its switch is on, that it did;
    /// turned on since the PC started, they wait for a restart. AMD FSR's
    /// frames and none at all read as before, in the plain tone, with no
    /// advice. A step says its advice after its text only when advised.
    #[test]
    fn dlss_frames_wait_for_scheduling() {
        use crate::launch::model::tests::UNSCHEDULED;
        use ravana_sys::scheduling::{Scheduling, Standing};
        let mut chosen = screen();
        chosen.pc.scheduling = Some(UNSCHEDULED);
        chosen.config.graphics.frame_generation = FrameGeneration::Dlss2x;
        let step = |screen: &Screen| {
            let step = start(screen, false).steps.swap_remove(8);
            assert_eq!(step.topic, Some(Topic::Frames));
            (step.says(false), step.says(true), step.tone)
        };
        let off = "no frames generated: GPU scheduling is off";
        let warned = (
            String::from(off),
            format!("{off}; {}", crate::words::SCHEDULING_ON),
            Tone::Warning,
        );
        assert_eq!(
            warned.1,
            "no frames generated: GPU scheduling is off; turn it on in Windows Settings > System \
             > Display > Graphics, then restart the PC"
        );
        assert_eq!(step(&chosen), warned);
        chosen.kept = vec![Extra::Dlss];
        assert_eq!(step(&chosen), warned);
        let alone = |text: &str, tone| (String::from(text), String::from(text), tone);
        chosen.pc.scheduling = Some(Scheduling::Supported {
            on: false,
            by_default: false,
            switch: Standing::Unheeded,
        });
        assert_eq!(
            step(&chosen),
            alone(
                "no frames generated: Windows kept GPU scheduling off",
                Tone::Warning
            )
        );
        chosen.pc.scheduling = Some(Scheduling::Supported {
            on: false,
            by_default: false,
            switch: Standing::Restart,
        });
        assert_eq!(
            step(&chosen),
            alone(
                "no frames generated until the PC restarts, which turns GPU scheduling on",
                Tone::Warning
            )
        );
        chosen.config.graphics.frame_generation = FrameGeneration::Off;
        assert_eq!(
            step(&chosen),
            alone("no frames generated between the game's", Tone::Plain)
        );
        chosen.config.graphics.frame_generation = FrameGeneration::Fsr2x;
        chosen.config.graphics.upscaling = Some(Upscaling::Fsr(FsrMode::Quality));
        chosen.kept = vec![Extra::Fsr];
        assert_eq!(
            step(&chosen),
            alone("AMD FSR shows 2 frames for each drawn", Tone::Plain)
        );
    }

    /// The upscaling left to Ravana makes the picture as a start chooses
    /// it: on the RTX card once DLSS's files are here, DLSS Performance with
    /// the laptop's 8 GB and DLSS Balanced with 12 GB, the game's own on
    /// another card, saying nothing of D there, and the game's own set by
    /// hand wins on the RTX card, D unsaid as well.
    #[test]
    fn the_picture_follows_the_choice_left_to_ravana() {
        let mut chosen = screen();
        chosen.kept = vec![Extra::Dlss];
        assert_eq!(
            start(&chosen, false).steps[2].text,
            "DLSS rebuilds 1280x800 to 2560x1600 with model M"
        );
        let mut large = screen();
        large.kept = vec![Extra::Dlss];
        large.pc.card_memory = 12 << 30;
        assert_eq!(
            start(&large, false).steps[2].text,
            "DLSS rebuilds 1472x928 to 2560x1600 with model M"
        );
        chosen.pc.card = Some(String::from("NVIDIA GeForce GTX 1660 SUPER"));
        assert_eq!(
            start(&chosen, false).steps[2].text,
            "the game's own upscaler draws 2428x1517 and makes 2560x1600"
        );
        let mut own = screen();
        own.config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(
            start(&own, false).steps[2].text,
            "the game's own upscaler draws 2428x1517 and makes 2560x1600"
        );
    }

    /// The picture's step names the scene each mode draws side by side at
    /// 21:9 and 32:9 on the grid's 16-pixel lines, DLSS Performance up to
    /// its next one: at 3440x1440 Performance 1728x720, Balanced 1984x832 and
    /// Quality 2288x960, DLAA all of it; at 5120x1440 Performance
    /// 2560x720 and Balanced 2960x832; the game's own upscaler draws the
    /// console's pixels, 2967x1242 at 3440x1440 and 3620x1018 at 5120x1440,
    /// and all of 2560x1440.
    #[test]
    fn the_picture_reads_per_side() {
        let mut chosen = screen();
        chosen.kept = vec![Extra::Dlss];
        let step = |chosen: &Screen| start(chosen, false).steps[2].text.clone();
        chosen.config.output = Output::Size(3440, 1440);
        for (mode, words) in [
            (
                DlssMode::Performance,
                "DLSS rebuilds 1728x720 to 3440x1440 with model M",
            ),
            (
                DlssMode::Balanced,
                "DLSS rebuilds 1984x832 to 3440x1440 with model M",
            ),
            (
                DlssMode::Quality,
                "DLSS rebuilds 2288x960 to 3440x1440 with model M",
            ),
            (DlssMode::Dlaa, "DLAA smooths all of 3440x1440 with model M"),
        ] {
            chosen.config.graphics.upscaling = Some(Upscaling::Dlss(mode));
            assert_eq!(step(&chosen), words);
        }
        chosen.config.output = Output::Size(5120, 1440);
        for (mode, words) in [
            (
                DlssMode::Performance,
                "DLSS rebuilds 2560x720 to 5120x1440 with model M",
            ),
            (
                DlssMode::Balanced,
                "DLSS rebuilds 2960x832 to 5120x1440 with model M",
            ),
        ] {
            chosen.config.graphics.upscaling = Some(Upscaling::Dlss(mode));
            assert_eq!(step(&chosen), words);
        }
        chosen.config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(
            step(&chosen),
            "the game's own upscaler draws 3620x1018 and makes 5120x1440"
        );
        chosen.config.output = Output::Size(3440, 1440);
        assert_eq!(
            step(&chosen),
            "the game's own upscaler draws 2967x1242 and makes 3440x1440"
        );
        chosen.config.output = Output::P1440;
        assert_eq!(step(&chosen), "the game's own upscaler makes 2560x1440");
    }

    /// On a Series S the picture step names the scene each mode draws from
    /// 1920x1080. The laptop's default, DLSS Performance, draws 960x544,
    /// Balanced 1104x624, and DLAA the Series S's own 1280x720. DLSS
    /// answering the game's own upscaler rebuilds 1280x720. Without DLSS
    /// files, the game's own upscaler draws it.
    #[test]
    fn a_series_s_picture_reads_its_scene() {
        let mut chosen = screen();
        chosen.kept = vec![Extra::Dlss];
        chosen.config.console = Console::SeriesS;
        let step = |chosen: &Screen| start(chosen, false).steps[2].text.clone();
        assert_eq!(
            step(&chosen),
            "DLSS rebuilds 960x544 to 1920x1080 with model M"
        );
        chosen.config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Balanced));
        assert_eq!(
            step(&chosen),
            "DLSS rebuilds 1104x624 to 1920x1080 with model M"
        );
        chosen.config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Dlaa));
        assert_eq!(
            step(&chosen),
            "DLSS rebuilds 1280x720 to 1920x1080 with model M, the Series S's own"
        );
        chosen.config.graphics.upscaling = Some(Upscaling::Game);
        assert_eq!(
            step(&chosen),
            "DLSS answers the game's own upscaler, rebuilding 1280x720 to 1920x1080 with model M"
        );
        chosen.kept.clear();
        assert_eq!(
            step(&chosen),
            "the game's own upscaler draws 1280x720 and makes 1920x1080"
        );
    }

    /// On a download whose files are not here, Enter fetches it, saying how
    /// much from where, its checks and where it is kept, and then starts
    /// the game; on one that is here it starts the game.
    #[test]
    fn a_fetch_comes_first() {
        let mut chosen = screen();
        chosen.row = Row::ALL
            .iter()
            .position(|row| *row == Row::Get(Extra::Fsr))
            .unwrap();
        let plans = settings(&chosen);
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].does, "fetches FSR");
        assert_eq!(
            texts(&plans[0].steps),
            [
                "about 83 MB from AMD's GitHub",
                "every file checked by AMD's signature",
                "kept in Ravana's data folder",
                "then back here saying what was kept",
            ]
        );
        assert!(plans[1].then && plans[1].does == "starts the game");
        chosen.kept = vec![Extra::Fsr];
        let plans = settings(&chosen);
        assert_eq!(plans.len(), 1);
        assert!(!plans[0].then);
    }
}
