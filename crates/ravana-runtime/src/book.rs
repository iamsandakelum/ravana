//! The settings the in-game menu shows from the runtime: Ravana's own, as
//! the launch screen offers them, on pages of the display, the graphics,
//! the light and performance, and on a page of their own the game's own
//! settings from hooks' table, handed to the launcher's model as rows,
//! under a heading for each of the table's groups in its order, the
//! console's value marked. Each is
//! read from the settings file the game was started with and each change
//! written back to it at once, taking hold at the next start, the
//! sharpening of DLSS's picture handed to its pass too, taking hold at
//! once, the game's
//! own handed to its settings writer too while it takes changes as the
//! game runs, at once or at the frame reset the game asks for; a setting
//! this build cannot honour yet shows as the file holds it and does not
//! change, and one that takes hold only with ray tracing off says so while
//! the game's structures are built. Names and values start with a capital,
//! as the menu's other rows do. The file, the main display, the monitors
//! and the card are read the first time the menu opens, on the overlay's
//! thread, so a game that never opens it pays nothing.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use ravana_core::choices::{self, Context, Handed, Setting, State};
use ravana_core::config::{Config, ConfigOverrides};
use ravana_core::graphics::{RtxSeries, amd_card};
use ravana_core::monitor::Monitor;
use ravana_core::settings;
use ravana_graphics::output::overlay::menu::{Applies, Book, Outcome, Page, Row};
use ravana_sys::scheduling::Scheduling;
use ravana_title::hooks::{Group, Takes, offered};

use crate::settings as game;

/// The game's own settings' page's title.
const GAME_PAGE: &str = "Game";

/// What a row of the game's own settings' names starts with.
const GAME_KEY: &str = "game.";

/// The quiet word before a value that is the console's.
const CONSOLE_MARK: &str = "console";

/// What a heading of the game's own settings' names starts with.
const GROUP_KEY: &str = "group.";

/// Every monitor on the desktop, read the first time the menu opens.
static MONITORS: OnceLock<Vec<Monitor>> = OnceLock::new();

/// The pages Ravana's own settings are listed on, each with its settings in
/// order.
const PAGES: [(&str, &[Setting]); 4] = [
    (
        "Display",
        &[
            Setting::Display,
            Setting::Monitor,
            Setting::Resolution,
            Setting::RefreshRate,
            Setting::Output,
            Setting::Hud,
            Setting::FrameRate,
        ],
    ),
    (
        "Graphics",
        &[
            Setting::Preset,
            Setting::Upscaling,
            Setting::DlssModel,
            Setting::Sharpening,
            Setting::FrameGeneration,
            Setting::Textures,
            Setting::CardMemory,
            Setting::Console,
        ],
    ),
    ("Lighting", &[Setting::RayTracing, Setting::DarkAreas]),
    ("Performance", &[Setting::Warm]),
];

/// `label` with its first letter a capital, the rest as it is.
fn titled(label: &str) -> String {
    let mut letters = label.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The setting a row's name names.
fn named(key: &str) -> Option<Setting> {
    Setting::ALL
        .into_iter()
        .find(|setting| setting.label() == key)
}

/// The game's own settings Ravana offers, as rows handed to the launcher's
/// model: grouped in the table's order of groups, in the table's order
/// within each, each with what it changes, its values, the value the game
/// gives it as a Series X where known, and whether a change takes effect
/// at once.
fn game_settings() -> Vec<Handed> {
    Group::ALL
        .into_iter()
        .flat_map(|group| {
            offered()
                .iter()
                .filter(move |setting| setting.group == group)
        })
        .map(|setting| Handed {
            key: setting.key,
            label: setting.label,
            about: setting.about,
            group: setting.group.name(),
            values: setting.choices.iter().map(|choice| choice.text).collect(),
            console: setting.default_choice().map(|choice| choice.text),
            at_once: setting.takes == Takes::Now,
        })
        .collect()
}

/// When a change of the game's own setting `handed` takes hold: at once or
/// at the game's frame reset as the setting takes it while the game's
/// settings take changes as it runs, `live`, else at the next start.
const fn game_applies(handed: &Handed, live: bool) -> Applies {
    match (live, handed.at_once) {
        (true, true) => Applies::Now,
        (true, false) => Applies::Reset,
        (false, _) => Applies::NextStart,
    }
}

/// The line a saved change of the game's own setting `label` to `value`
/// leaves, by when its settings writer said it takes hold, `took`: none
/// when it waits for the next start.
fn took_line(label: &str, value: &str, took: Option<Takes>) -> String {
    let when = match took {
        Some(Takes::Now) => "at once",
        Some(Takes::Reset) => "at the game's next frame reset",
        None => "from the next start",
    };
    format!("{label}: {value}, {when}. Saved to ravana.toml.")
}

/// What the settings' values are read against in the game's process: the
/// desktop's mode of the display the game's window is on, else the main
/// display's, with its refresh, the monitors on the desktop, the card's
/// memory, LUID, RTX series and whether it is an AMD card by its name,
/// whether hardware-accelerated GPU scheduling is off on it, whether
/// Ravana knows the build, `known`, whether the game's ray-tracing
/// structures are built, whether DLSS started and whether AMD's FidelityFX
/// libraries loaded.
fn context(known: bool) -> Context<'static> {
    let card = ravana_d3d::probe::preferred_card().ok();
    let (display, refresh) = ravana_platform::window::shown_display().map_or_else(
        || {
            let output = ravana_d3d::probe::main_output();
            let refresh = output
                .as_ref()
                .and_then(|output| ravana_sys::display::target(&output.device_name, ""))
                .and_then(|target| target.hertz());
            (output.map(|output| (output.width, output.height)), refresh)
        },
        |(size, refresh)| (Some(size), refresh),
    );
    Context {
        display,
        refresh,
        monitors: MONITORS.get_or_init(ravana_d3d::probe::monitors),
        card: card.as_ref().map(|card| card.luid),
        routes: None,
        series: card
            .as_ref()
            .map_or(RtxSeries::None, |card| RtxSeries::of_name(&card.name)),
        amd: card.as_ref().is_some_and(|card| amd_card(&card.name)),
        scheduling_off: card
            .as_ref()
            .is_some_and(|card| Scheduling::read(card.luid).off()),
        card_memory: card.map_or(0, |card| card.memory),
        known,
        structures: ravana_graphics::structures::on(),
        dlss: ravana_graphics::upscale::library::dlss().is_some(),
        fsr: ravana_graphics::upscale::ffx::api().is_some(),
    }
}

/// The settings as read, once the menu first opens.
#[derive(Debug)]
struct Read {
    /// The settings.
    config: Config,
    /// What their values are read against.
    context: Context<'static>,
    /// The file changes are written to; none when Ravana may write none.
    file: Option<PathBuf>,
    /// The game's own settings offered.
    game: Vec<Handed>,
    /// The values the file holds for them, by key.
    game_values: BTreeMap<String, String>,
}

/// Ravana's own settings, for the menu.
#[derive(Debug)]
pub(crate) struct Settings {
    /// Whether Ravana knows the game's build.
    known: bool,
    /// The settings, once read; none before the menu first opens, or when
    /// the file cannot be read.
    read: Option<Read>,
}

impl Settings {
    /// The settings of a game whose build Ravana knows when `known`, read
    /// when the menu first opens.
    pub(crate) const fn new(known: bool) -> Self {
        Self { known, read: None }
    }

    /// The settings, read the first time.
    fn read(&mut self) -> Option<&mut Read> {
        if self.read.is_none() {
            match Config::load(&ConfigOverrides::default()) {
                Ok(config) => {
                    let file = settings::file_for(&config);
                    let game_values = config
                        .source
                        .as_deref()
                        .and_then(|source| ravana_core::config::game_settings(source).ok())
                        .unwrap_or_default();
                    self.read = Some(Read {
                        context: context(self.known),
                        config,
                        file,
                        game: game_settings(),
                        game_values,
                    });
                }
                Err(error) => {
                    tracing::warn!(target: "host", %error, "the menu cannot read the settings");
                }
            }
        }
        self.read.as_mut()
    }
}

impl Read {
    /// When a change of `setting` takes hold: the sharpening of DLSS's
    /// picture at once while DLSS runs, as its pass takes a new strength
    /// each frame; any other a start honours at the next start.
    fn applies(&self, setting: Setting) -> Applies {
        if !setting.honoured() {
            Applies::NotYet
        } else if live(setting) && self.context.dlss {
            Applies::Now
        } else {
            Applies::NextStart
        }
    }

    /// `setting`'s row: a setting a start honours that takes hold only
    /// with ray tracing off says so before its value.
    fn row(&self, setting: Setting) -> Row {
        let shown = choices::shown(setting, &self.config, self.context);
        let why = choices::why_not(setting, &self.config, self.context);
        Row {
            key: setting.label().to_owned(),
            label: titled(setting.label()),
            value: titled(&shown.value),
            note: shown.note_text(),
            mark: why
                .filter(|_| setting.honoured())
                .map_or_else(String::new, str::to_owned),
            about: setting.about().to_owned(),
            applies: self.applies(setting),
        }
    }

    /// The row of the game's own setting `handed`: what its value comes
    /// to at the foot, the console's value marked, taking hold at once or
    /// at the game's frame reset while its settings take changes as it
    /// runs, else at the next start.
    fn game_row(&self, handed: &Handed) -> Row {
        let set = self.game_values.get(handed.key).map(String::as_str);
        let shown = handed.shown(set);
        let console = handed.console == Some(shown.value.as_str());
        Row {
            key: format!("{GAME_KEY}{}", handed.key),
            label: titled(handed.label),
            value: titled(&shown.value),
            note: shown.note_text(),
            mark: if console {
                CONSOLE_MARK.to_owned()
            } else {
                String::new()
            },
            about: handed.about.to_owned(),
            applies: game_applies(handed, game::live()),
        }
    }

    /// The game's own settings' rows, each group's under its heading.
    fn game_rows(&self) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.game.len() + Group::ALL.len());
        let mut group = "";
        for handed in &self.game {
            if handed.group != group {
                group = handed.group;
                rows.push(Row {
                    key: format!("{GROUP_KEY}{group}"),
                    label: group.to_owned(),
                    value: String::new(),
                    note: String::new(),
                    mark: String::new(),
                    about: String::new(),
                    applies: Applies::Heading,
                });
            }
            rows.push(self.game_row(handed));
        }
        rows
    }

    /// Writes `changes` to the file read, `label` now reading `value`,
    /// taking hold at once when `now`, else at the next start.
    fn save(&self, changes: &[settings::Change], label: &str, value: &str, now: bool) -> Outcome {
        let Some(file) = self.file.as_ref() else {
            return Outcome::Refused(format!(
                "{label}: {value} for now, but Ravana may not write the settings file it read."
            ));
        };
        let when = if now {
            "at once"
        } else {
            "from the next start"
        };
        match settings::save(file, changes, self.config.game_dir.as_deref()) {
            Ok(()) => Outcome::Changed(format!("{label}: {value}, {when}. Saved to ravana.toml.")),
            Err(error) => Outcome::Refused(format!("{label} was not saved: {error}.")),
        }
    }

    /// Moves the game's own setting named `key` one value on, or back when
    /// `back`, and writes it.
    fn step_game(&mut self, key: &str, back: bool) -> Outcome {
        let Some(handed) = self.game.iter().find(|handed| handed.key == key).cloned() else {
            return Outcome::Same;
        };
        let set = self.game_values.get(handed.key).map(String::as_str);
        let Some(state) = handed.step(set, back) else {
            return Outcome::Same;
        };
        let chosen = match state {
            State::Set(value) => Some(value),
            State::Own => None,
        };
        match chosen {
            Some(value) if handed.console != Some(value) => {
                self.game_values
                    .insert(handed.key.to_owned(), value.to_owned());
            }
            _ => {
                self.game_values.remove(handed.key);
            }
        }
        let took = game::change(handed.key, chosen).ok();
        let value = titled(
            &handed
                .shown(self.game_values.get(handed.key).map(String::as_str))
                .value,
        );
        let label = titled(handed.label);
        match self.save(&[handed.writes(state)], &label, &value, false) {
            Outcome::Changed(_) => Outcome::Changed(took_line(&label, &value, took)),
            other => other,
        }
    }
}

impl Book for Settings {
    fn pages(&mut self) -> Vec<Page> {
        let Some(read) = self.read() else {
            return Vec::new();
        };
        let mut pages: Vec<Page> = PAGES
            .iter()
            .map(|&(title, list)| Page {
                title: title.to_owned(),
                rows: list.iter().map(|&setting| read.row(setting)).collect(),
            })
            .collect();
        if !read.game.is_empty() {
            pages.push(Page {
                title: GAME_PAGE.to_owned(),
                rows: read.game_rows(),
            });
        }
        pages
    }

    fn step(&mut self, key: &str, back: bool) -> Outcome {
        let Some(read) = self.read() else {
            return Outcome::Refused(String::from("The settings could not be read."));
        };
        if let Some(game) = key.strip_prefix(GAME_KEY) {
            return read.step_game(game, back);
        }
        let Some(setting) = named(key) else {
            return Outcome::Same;
        };
        let changes = choices::step(setting, &mut read.config, read.context, back);
        if changes.is_empty() {
            return Outcome::Same;
        }
        let now = live(setting) && read.context.dlss;
        if now {
            ravana_graphics::upscale::sharpen::set(read.config.graphics.sharpening_runs());
        }
        let value = titled(&choices::shown(setting, &read.config, read.context).value);
        read.save(&changes, &titled(setting.label()), &value, now)
    }
}

/// Whether a change of `setting` takes hold as the game runs: the
/// sharpening of DLSS's picture, whose pass takes a new strength each
/// frame.
fn live(setting: Setting) -> bool {
    setting == Setting::Sharpening
}

#[cfg(test)]
mod tests {
    use ravana_core::choices::Setting;
    use ravana_core::graphics::RtxSeries;

    use ravana_graphics::output::overlay::menu::Applies;
    use ravana_title::hooks::Takes;

    use super::{PAGES, game_applies, game_settings, live, named, titled, took_line};

    /// Every setting the launch screen offers is on one page and only one,
    /// named by its label, its first letter a capital.
    #[test]
    fn lists_every_setting_once() {
        let listed: Vec<Setting> = PAGES
            .iter()
            .flat_map(|(_, settings)| settings.iter().copied())
            .collect();
        for setting in Setting::ALL {
            assert_eq!(
                listed.iter().filter(|&&found| found == setting).count(),
                1,
                "{setting:?}"
            );
            assert_eq!(named(setting.label()), Some(setting));
        }
        assert_eq!(titled("frame rate"), "Frame rate");
        assert_eq!(titled("30 a second"), "30 a second");
        assert_eq!(titled("DLSS Quality"), "DLSS Quality");
        assert_eq!(titled(""), "");
        assert_eq!(named("nothing"), None);
    }

    /// The game's own settings come from hooks' table in its groups'
    /// order, every one offered once, each with its values and, where the
    /// table knows it, the console's among them.
    #[test]
    fn hands_in_the_games_own_settings() {
        let game = game_settings();
        assert_eq!(game.len(), ravana_title::hooks::offered().len());
        let mut keys: Vec<&str> = game.iter().map(|handed| handed.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), game.len());
        let groups: Vec<&str> = game.iter().map(|handed| handed.group).collect();
        let order: Vec<&str> = ravana_title::hooks::Group::ALL
            .iter()
            .map(|group| group.name())
            .filter(|name| groups.contains(name))
            .collect();
        let mut seen: Vec<&str> = groups.clone();
        seen.dedup();
        assert_eq!(seen, order, "grouped in the table's order");
        for handed in &game {
            assert!(!handed.values.is_empty(), "{}", handed.key);
            if let Some(console) = handed.console {
                assert!(handed.values.contains(&console), "{}", handed.key);
            }
        }
    }

    /// The game's own settings take hold at once or at the frame reset as
    /// each takes it while the game takes changes as it runs, else at the
    /// next start; the line a change leaves says which.
    #[test]
    fn says_when_a_game_setting_takes_hold() {
        let game = game_settings();
        let now = game.iter().find(|handed| handed.at_once).unwrap();
        let reset = game.iter().find(|handed| !handed.at_once).unwrap();
        assert_eq!(game_applies(now, true), Applies::Now);
        assert_eq!(game_applies(reset, true), Applies::Reset);
        assert_eq!(game_applies(now, false), Applies::NextStart);
        assert_eq!(game_applies(reset, false), Applies::NextStart);
        assert_eq!(
            took_line("Gamma", "15", Some(Takes::Now)),
            "Gamma: 15, at once. Saved to ravana.toml."
        );
        assert_eq!(
            took_line("Sun shadows", "High", Some(Takes::Reset)),
            "Sun shadows: High, at the game's next frame reset. Saved to ravana.toml."
        );
        assert_eq!(
            took_line("Fur", "Ultra", None),
            "Fur: Ultra, from the next start. Saved to ravana.toml."
        );
    }

    /// The sharpening of DLSS's picture is listed on the Graphics page
    /// under the upscaling and DLSS's model and takes hold at once while
    /// DLSS runs, else at the next start, every other setting of Ravana's
    /// own at the next start; left to Ravana it reads off, as the console,
    /// with the game's own upscaler and with DLSS chosen here for the next
    /// start alike.
    #[test]
    fn sharpening_takes_hold_at_once() {
        use ravana_core::graphics::{DlssMode, Upscaling};
        let graphics = PAGES
            .iter()
            .find(|(title, _)| *title == "Graphics")
            .unwrap()
            .1;
        let place = |wanted: Setting| graphics.iter().position(|&setting| setting == wanted);
        let under = |setting: Setting| place(setting).map(|at| at + 1);
        assert_eq!(place(Setting::DlssModel), under(Setting::Upscaling));
        assert_eq!(place(Setting::Sharpening), under(Setting::DlssModel));
        assert!(live(Setting::Sharpening));
        let lively = Setting::ALL.into_iter().filter(|&setting| live(setting));
        assert_eq!(lively.count(), 1);
        let mut read = read();
        let row = read.row(Setting::Sharpening);
        assert_eq!(
            (row.value.as_str(), row.note.as_str()),
            ("Auto", "off · as the console")
        );
        assert_eq!(row.applies, Applies::NextStart);
        read.config.graphics.upscaling = Some(Upscaling::Dlss(DlssMode::Quality));
        let row = read.row(Setting::Sharpening);
        assert_eq!(
            (row.note.as_str(), row.mark.as_str()),
            ("off · as the console", "")
        );
        assert_eq!(row.applies, Applies::NextStart);
        read.context.dlss = true;
        read.context.series = RtxSeries::Forty;
        assert_eq!(read.row(Setting::Sharpening).applies, Applies::Now);
        assert_eq!(read.row(Setting::Upscaling).applies, Applies::NextStart);
    }

    /// Ray tracing is on the Lighting page and reads DXR hardware
    /// acceleration by default; it steps back to the shader cores and to
    /// off, writing off to the file, and forward again to the RT cores,
    /// which takes the key out again, each read with no mark and taking
    /// hold from the next start, as the line a change leaves says; the dark
    /// areas take effect only with ray tracing off.
    #[test]
    fn ray_tracing_offers_the_rt_cores() {
        use ravana_graphics::output::overlay::menu::{Book, Outcome};
        let lighting = PAGES
            .iter()
            .find(|(title, _)| *title == "Lighting")
            .unwrap()
            .1;
        assert!(lighting.contains(&Setting::RayTracing));
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        let mut read = read();
        read.file = Some(file.clone());
        let row = read.row(Setting::RayTracing);
        assert_eq!(
            (row.value.as_str(), row.mark.as_str()),
            ("DXR hardware acceleration", "")
        );
        let mut settings = super::Settings {
            known: true,
            read: Some(read),
        };
        let line = |value: &str| {
            Outcome::Changed(format!(
                "Ray tracing: {value}, from the next start. Saved to ravana.toml."
            ))
        };
        assert_eq!(
            settings.step("ray tracing", true),
            line("On the shader cores")
        );
        assert_eq!(settings.step("ray tracing", true), line("Off"));
        assert_eq!(settings.step("ray tracing", true), Outcome::Same);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("ray_tracing = \"off\""), "{written}");
        let read = settings.read.as_ref().unwrap();
        assert_eq!(read.row(Setting::RayTracing).value, "Off");
        assert_eq!(read.row(Setting::DarkAreas).mark, "");
        assert_eq!(
            settings.step("ray tracing", false),
            line("On the shader cores")
        );
        assert_eq!(
            settings.step("ray tracing", false),
            line("DXR hardware acceleration")
        );
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(!written.contains("ray_tracing"), "{written}");
        let read = settings.read.as_ref().unwrap();
        let row = read.row(Setting::RayTracing);
        assert_eq!(
            (row.value.as_str(), row.note.as_str(), row.mark.as_str()),
            (
                "DXR hardware acceleration",
                "on the RT cores · the game's light, shadows and reflections",
                ""
            )
        );
        assert_eq!(row.applies, Applies::NextStart);
        assert_eq!(
            read.row(Setting::DarkAreas).mark,
            "only with ray tracing off"
        );
    }

    /// Upscaling left to Ravana reads auto with what it runs on the card:
    /// DLSS Performance on an RTX 50 card of 8 GB with DLSS's files, DLSS
    /// Balanced on one of 12 GB, and AMD FSR Performance on an AMD card of
    /// 8 GB with FSR's files, taking hold from the next start.
    #[test]
    fn upscaling_reads_what_auto_runs() {
        let mut read = read();
        read.context.series = RtxSeries::Fifty;
        read.context.dlss = true;
        read.context.card_memory = 8 << 30;
        let row = read.row(Setting::Upscaling);
        assert_eq!(row.value, "Auto");
        assert!(row.note.starts_with("DLSS Performance"), "{}", row.note);
        assert_eq!(row.applies, Applies::NextStart);
        read.context.card_memory = 12 << 30;
        let row = read.row(Setting::Upscaling);
        assert!(row.note.starts_with("DLSS Balanced"), "{}", row.note);
        read.context.series = RtxSeries::None;
        read.context.amd = true;
        read.context.fsr = true;
        read.context.card_memory = 8 << 30;
        let row = read.row(Setting::Upscaling);
        assert!(row.note.starts_with("AMD FSR Performance"), "{}", row.note);
    }

    /// Settings read with nothing chosen, against a PC nobody looked at.
    fn read() -> super::Read {
        use ravana_core::choices::Context;
        use ravana_core::display::{DisplayMode, FrameRate, Vrr};
        use ravana_core::graphics::Graphics;
        use ravana_core::output::Hud;
        use ravana_core::{Config, Console, Output};
        super::Read {
            config: Config {
                game_dir: None,
                game_from: None,
                home: std::path::PathBuf::from("home"),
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
            },
            context: Context {
                display: None,
                refresh: None,
                monitors: &[],
                card: None,
                routes: None,
                card_memory: 0,
                series: RtxSeries::None,
                amd: false,
                scheduling_off: false,
                known: true,
                structures: false,
                dlss: false,
                fsr: false,
            },
            file: None,
            game: game_settings(),
            game_values: std::collections::BTreeMap::new(),
        }
    }

    /// The Game page lists each of the table's groups under a heading of
    /// its name, in the table's order, every setting after its group's
    /// heading; a value that is the console's is marked so.
    #[test]
    fn heads_each_group() {
        use ravana_graphics::output::overlay::menu::Applies;
        let read = read();
        let rows = read.game_rows();
        let headings: Vec<&str> = rows
            .iter()
            .filter(|row| row.applies == Applies::Heading)
            .map(|row| row.label.as_str())
            .collect();
        let groups: Vec<&str> = read.game.iter().map(|handed| handed.group).collect();
        let mut order = groups.clone();
        order.dedup();
        assert_eq!(headings, order);
        assert_eq!(rows.len(), read.game.len() + headings.len());
        assert_eq!(rows[0].applies, Applies::Heading);
        let mut under = "";
        let mut handed = read.game.iter();
        for row in &rows {
            if row.applies == Applies::Heading {
                under = row.label.as_str();
            } else {
                let setting = handed.next().unwrap();
                assert_eq!(setting.group, under, "{}", setting.key);
                assert_eq!(row.key, format!("game.{}", setting.key));
                let console = setting.console.is_some();
                assert_eq!(row.mark == "console", console, "{}", setting.key);
            }
        }
    }
}
