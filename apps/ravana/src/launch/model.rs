//! What the launch screen lists and changes: Ravana's own settings, which
//! [`ravana_core::choices`] offers, reads and steps for this PC, then the
//! downloads `ravana get` fetches, each reading ready with its release once
//! its files are here, and its size when they are not; a download writes
//! nothing to the file and offers no values. The game's own settings, read
//! from the table of the builds Ravana knows, are handed to the same module
//! for the game settings page.

use ravana_core::Config;
use ravana_core::choices::{self, Choice, Context, Handed, Setting, Shown};
use ravana_core::settings::Change;
use ravana_title::hooks::{Group, Takes, offered};

use crate::get::Extra;
use crate::pc::Pc;

/// A row the screen lists, top to bottom: one of Ravana's own settings, or
/// a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    /// One of Ravana's own settings.
    Setting(Setting),
    /// A download's files: whether they are here, fetched on Enter when
    /// they are not.
    Get(Extra),
}

impl Row {
    /// Every row, top to bottom: the settings, then the downloads.
    pub(crate) const ALL: [Self; 17] = [
        Self::Setting(Setting::Preset),
        Self::Setting(Setting::Upscaling),
        Self::Setting(Setting::DlssModel),
        Self::Setting(Setting::Sharpening),
        Self::Setting(Setting::FrameGeneration),
        Self::Setting(Setting::RayTracing),
        Self::Setting(Setting::FrameRate),
        Self::Setting(Setting::Display),
        Self::Setting(Setting::Output),
        Self::Setting(Setting::Textures),
        Self::Setting(Setting::CardMemory),
        Self::Setting(Setting::DarkAreas),
        Self::Setting(Setting::Console),
        Self::Setting(Setting::Warm),
        Self::Get(Extra::Dlss),
        Self::Get(Extra::Fsr),
        Self::Get(Extra::D3d12),
    ];

    /// The row's name on the screen.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Setting(setting) => setting.label(),
            Self::Get(Extra::Dlss) => "get DLSS",
            Self::Get(Extra::Fsr) => "get FSR",
            Self::Get(Extra::D3d12) => "get D3D12",
        }
    }

    /// What the row does, in a sentence or two.
    pub(crate) const fn about(self) -> &'static str {
        match self {
            Self::Setting(setting) => setting.about(),
            Self::Get(Extra::Dlss) => {
                "NVIDIA DLSS for any RTX card, frame generation for RTX 40 and 50 cards, from NVIDIA's GitHub and checked by NVIDIA's signature. DLSS upscaling uses it."
            }
            Self::Get(Extra::Fsr) => {
                "AMD FSR Upscaling and Frame Generation for any card, machine-learned on recent Radeon cards, checked by AMD's signature. Both FSR settings use it."
            }
            Self::Get(Extra::D3d12) => {
                "Microsoft's newer Direct3D 12 runtime, from nuget.org and checked by known hashes and Microsoft's signature. Windows 11 has a current one already."
            }
        }
    }

    /// Whether a start honours the row: a setting as
    /// [`Setting::honoured`] says; a download's row fetches in this build.
    pub(crate) const fn honoured(self) -> bool {
        match self {
            Self::Setting(setting) => setting.honoured(),
            Self::Get(_) => true,
        }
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

impl Here<'_> {
    /// What the settings' values are read against here.
    pub(crate) fn context(&self) -> Context {
        Context {
            display: self.pc.display,
            refresh: self.pc.refresh,
            card_memory: self.pc.card_memory,
            series: self.pc.series(),
            known: self.known,
            structures: false,
            dlss: self.kept.contains(&Extra::Dlss),
            fsr: self.kept.contains(&Extra::Fsr),
        }
    }
}

/// How `row` reads in the list with `config` where `here` says: a setting
/// as [`choices::shown`] reads it, a download ready with its release or not
/// here with its size.
pub(crate) fn shown(row: Row, config: &Config, here: Here<'_>) -> Shown {
    match row {
        Row::Setting(setting) => choices::shown(setting, config, here.context()),
        Row::Get(extra) => {
            let (value, note) = if here.kept.contains(&extra) {
                ("ready", extra.release())
            } else {
                ("not here", format!("about {} MB", extra.megabytes()))
            };
            Shown {
                value: value.to_owned(),
                note: vec![note.clone()],
                brief: note,
            }
        }
    }
}

/// Whether a start honours `row` with `config` where `here` says: a
/// setting as [`choices::honoured`] says, with the settings it depends on;
/// a download's row fetches.
pub(crate) fn honoured(row: Row, config: &Config, here: Here<'_>) -> bool {
    match row {
        Row::Setting(setting) => choices::honoured(setting, config, here.context()),
        Row::Get(_) => true,
    }
}

/// Why a start does not honour `row` with `config` where `here` says, as
/// [`choices::why_not`] words it; none when it does.
pub(crate) fn why_not(row: Row, config: &Config, here: Here<'_>) -> Option<&'static str> {
    match row {
        Row::Setting(setting) => choices::why_not(setting, config, here.context()),
        Row::Get(_) => None,
    }
}

/// What `row` is by default, in words, for the head of its choices; none
/// for a download, which has no default.
pub(crate) fn default_words(row: Row, config: &Config, here: Here<'_>) -> Option<String> {
    match row {
        Row::Setting(setting) => Some(choices::default_words(setting, config, here.context())),
        Row::Get(_) => None,
    }
}

/// The values `row` offers with `config` where `here` says, as
/// [`choices::choices`] lists them; a download offers none.
pub(crate) fn choices(row: Row, config: &Config, here: Here<'_>) -> Vec<Choice> {
    match row {
        Row::Setting(setting) => choices::choices(setting, config, here.context()),
        Row::Get(_) => Vec::new(),
    }
}

/// Moves `row` of `config` one value on, or back when `back`, where `here`
/// says; the changes to write, empty when the value stayed, as it does for
/// a setting this build cannot honour yet and for a download.
pub(crate) fn step(row: Row, config: &mut Config, here: Here<'_>, back: bool) -> Vec<Change> {
    match row {
        Row::Setting(setting) => choices::step(setting, config, here.context(), back),
        Row::Get(_) => Vec::new(),
    }
}

/// Every setting of `config` a start honours put back to its default, the
/// others kept as they are: the changes to write.
pub(crate) fn reset(config: &mut Config) -> Vec<Change> {
    choices::reset(config)
}

/// The game's own settings Ravana offers, as the game settings page lists
/// them: grouped in the table's order of groups, in the table's order
/// within each, each with what it changes, its values, the value the game
/// gives it as a Series X where known, and whether a change takes effect
/// at once.
pub(crate) fn game_settings() -> Vec<Handed> {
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

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use ravana_core::choices::{Choice, Setting};
    use ravana_core::display::{DisplayMode, FrameRate, Vrr};
    use ravana_core::graphics::Graphics;
    use ravana_core::settings::Change;
    use ravana_core::{Config, Console, Output};

    use super::{Here, Row, choices, default_words, reset, shown, step};
    use crate::get::Extra;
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

    /// The settings come first, as the shared list has them, then the
    /// downloads in the order `ravana get` names them; the context a row is
    /// read against is this PC's, DLSS counted as here once its files are.
    #[test]
    fn lists_the_settings_then_the_downloads() {
        let settings: Vec<Row> = Setting::ALL.into_iter().map(Row::Setting).collect();
        assert_eq!(Row::ALL[..Setting::ALL.len()], settings[..]);
        assert_eq!(
            Row::ALL[Setting::ALL.len()..],
            Extra::ALL.map(Row::Get),
            "the downloads come last"
        );
        let pc = laptop();
        let context = here(&pc).context();
        assert_eq!(context.display, Some((2560, 1600)));
        assert_eq!(context.card_gigabytes(), Some(8));
        assert!(context.known && !context.dlss);
        let fetched = Here {
            kept: &[Extra::Dlss],
            ..here(&pc)
        };
        assert!(fetched.context().dlss);
        assert_eq!(Row::Setting(Setting::Warm).label(), "pipelines");
        assert!(Row::Setting(Setting::Textures).honoured());
    }

    /// A download reads ready with its release once its files are here,
    /// and otherwise how much it fetches; it offers no values and has no
    /// default; the arrows change nothing on its row and reset passes it
    /// by.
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
            choices(Row::Get(Extra::Dlss), &config, at),
            Vec::<Choice>::new()
        );
        assert_eq!(default_words(Row::Get(Extra::Fsr), &config, at), None);
        assert_eq!(
            default_words(Row::Setting(Setting::Upscaling), &config, at).as_deref(),
            Some("auto by default")
        );
        let before = config.clone();
        for row in Extra::ALL.map(Row::Get) {
            assert!(row.honoured());
            assert_eq!(step(row, &mut config, at, false), NONE, "{row:?}");
            assert_eq!(step(row, &mut config, at, true), NONE, "{row:?}");
        }
        assert_eq!(config, before);
        assert_eq!(reset(&mut config).len(), 13);
    }
}
