//! The settings the in-game menu shows from the runtime: Ravana's own, as
//! the launch screen offers them, on pages of the display, the graphics,
//! the light and performance, read from the settings file the game was
//! started with and each change written back to it at once, taking hold
//! at the next start; a setting this build cannot honour yet shows as the
//! file holds it and does not change. Names and values start with a
//! capital, as the menu's other rows do. The file, the main display and the
//! card are read the first time the menu opens, on the overlay's thread,
//! so a game that never opens it pays nothing.

use std::path::PathBuf;

use ravana_core::choices::{self, Context, Setting};
use ravana_core::config::{Config, ConfigOverrides};
use ravana_core::settings;
use ravana_graphics::output::overlay::menu::{Applies, Book, Outcome, Page, Row};

/// The pages Ravana's own settings are listed on, each with its settings in
/// order.
const PAGES: [(&str, &[Setting]); 4] = [
    (
        "Display",
        &[Setting::Display, Setting::Output, Setting::FrameRate],
    ),
    (
        "Graphics",
        &[
            Setting::Preset,
            Setting::Upscaling,
            Setting::FrameGeneration,
            Setting::Textures,
            Setting::CardMemory,
            Setting::Console,
        ],
    ),
    ("Lighting", &[Setting::DarkAreas]),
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

/// What the settings' values are read against in the game's process: the
/// main display and its refresh, the card's memory, whether Ravana knows
/// the build, `known`, and whether DLSS started.
fn context(known: bool) -> Context {
    let card = ravana_d3d::probe::preferred_card().ok();
    let output = ravana_d3d::probe::main_output();
    let refresh = output
        .as_ref()
        .and_then(|output| ravana_sys::display::target(&output.device_name, ""))
        .and_then(|target| target.hertz());
    Context {
        display: output.map(|output| (output.width, output.height)),
        refresh,
        card_memory: card.map_or(0, |card| card.memory),
        known,
        dlss: ravana_graphics::upscale::started().is_ok(),
    }
}

/// The settings as read, once the menu first opens.
#[derive(Debug)]
struct Read {
    /// The settings.
    config: Config,
    /// What their values are read against.
    context: Context,
    /// The file changes are written to; none when Ravana may write none.
    file: Option<PathBuf>,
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
                    self.read = Some(Read {
                        context: context(self.known),
                        config,
                        file,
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
    /// `setting`'s row.
    fn row(&self, setting: Setting) -> Row {
        let shown = choices::shown(setting, &self.config, self.context);
        Row {
            key: setting.label().to_owned(),
            label: titled(setting.label()),
            value: titled(&shown.value),
            note: shown.note_text(),
            about: setting.about().to_owned(),
            applies: if setting.honoured() {
                Applies::NextStart
            } else {
                Applies::NotYet
            },
        }
    }
}

impl Book for Settings {
    fn pages(&mut self) -> Vec<Page> {
        let Some(read) = self.read() else {
            return Vec::new();
        };
        PAGES
            .iter()
            .map(|&(title, list)| Page {
                title: title.to_owned(),
                rows: list.iter().map(|&setting| read.row(setting)).collect(),
            })
            .collect()
    }

    fn step(&mut self, key: &str, back: bool) -> Outcome {
        let Some(setting) = named(key) else {
            return Outcome::Same;
        };
        let Some(read) = self.read() else {
            return Outcome::Refused(String::from("The settings could not be read."));
        };
        let label = titled(setting.label());
        let changes = choices::step(setting, &mut read.config, read.context, back);
        if changes.is_empty() {
            return Outcome::Same;
        }
        let value = titled(&choices::shown(setting, &read.config, read.context).value);
        let Some(file) = read.file.as_ref() else {
            return Outcome::Refused(format!(
                "{label}: {value} for now, but Ravana may not write the settings file it read."
            ));
        };
        match settings::save(file, &changes, read.config.game_dir.as_deref()) {
            Ok(()) => Outcome::Changed(format!(
                "{label}: {value}, from the next start. Saved to ravana.toml."
            )),
            Err(error) => Outcome::Refused(format!("{label} was not saved: {error}.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::choices::Setting;

    use super::{PAGES, named, titled};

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
}
