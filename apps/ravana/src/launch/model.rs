//! What the launch screen lists and changes: Ravana's own settings, which
//! [`ravana_core::choices`] offers, reads and steps for this PC, then the
//! downloads `ravana get` fetches, each reading ready with its release once
//! its files are here, and its size when they are not; a download writes
//! nothing to the file and offers no values. The game's own settings, read
//! from the table of the builds Ravana knows, are handed to the same module
//! for the game settings page. Where hardware-accelerated GPU scheduling
//! keeps DLSS's frames from being made, the screen says so as it opens,
//! and frame generation's row says so while it asks for them.

use ravana_core::Config;
use ravana_core::choices::{self, Choice, Context, Handed, Setting, Shown};
use ravana_core::graphics::FrameKind;
use ravana_core::panel::Tone;
use ravana_core::settings::Change;
use ravana_title::hooks::{Group, Takes, offered};

use crate::get::Extra;
use crate::pc::{Pc, SchedulingOff};

/// A row the screen lists, top to bottom: one of Ravana's own settings, or
/// a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    /// One of Ravana's own settings.
    Setting(Setting),
    /// A download's files: whether they are here, fetched on Enter when
    /// they are not.
    Get(Extra),
    /// Microsoft's BCPack decoder tables: whether they are imported and
    /// checked, looked for and imported on Enter when they are not.
    Tables,
}

impl Row {
    /// Every row, top to bottom: the settings, then the BCPack tables, as a
    /// start needs them, then the downloads.
    pub(crate) const ALL: [Self; 22] = [
        Self::Setting(Setting::Preset),
        Self::Setting(Setting::Upscaling),
        Self::Setting(Setting::DlssModel),
        Self::Setting(Setting::Sharpening),
        Self::Setting(Setting::FrameGeneration),
        Self::Setting(Setting::RayTracing),
        Self::Setting(Setting::FrameRate),
        Self::Setting(Setting::Display),
        Self::Setting(Setting::Monitor),
        Self::Setting(Setting::Resolution),
        Self::Setting(Setting::RefreshRate),
        Self::Setting(Setting::Output),
        Self::Setting(Setting::Hud),
        Self::Setting(Setting::Textures),
        Self::Setting(Setting::CardMemory),
        Self::Setting(Setting::DarkAreas),
        Self::Setting(Setting::Console),
        Self::Setting(Setting::Warm),
        Self::Tables,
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
            Self::Tables => "get BCPack",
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
            Self::Tables => {
                r"Microsoft's BCPack decoder tables, which the game's streamed textures need: without them faces, bodies and much of the world draw black. Ravana ships none: import your own copy into %LOCALAPPDATA%\Ravana\data, checked by SHA-256."
            }
        }
    }

    /// Whether a start honours the row: a setting as
    /// [`Setting::honoured`] says; a download's row fetches in this build.
    pub(crate) const fn honoured(self) -> bool {
        match self {
            Self::Setting(setting) => setting.honoured(),
            Self::Get(_) | Self::Tables => true,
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
    /// Whether the BCPack tables are imported and checked.
    pub(crate) tables: bool,
    /// The D3D12 SDK version of this Windows' own runtime, where it reads.
    pub(crate) windows_d3d12: Option<u32>,
}

impl<'a> Here<'a> {
    /// How this Windows' own D3D12 stands against the Agility runtime's,
    /// when it is as new or newer, which leaves the runtime nothing to add;
    /// none where it is older or does not read.
    pub(crate) fn d3d12_needless(&self) -> Option<std::cmp::Ordering> {
        crate::get::windows_against_agility(self.windows_d3d12)
    }

    /// What keeps the DLSS frames `config` asks for from being made for
    /// want of hardware-accelerated GPU scheduling, as [`Pc::scheduling_off`]
    /// says; none where it asks none of DLSS's.
    pub(crate) fn dlss_frames_off(&self, config: &Config) -> Option<SchedulingOff> {
        let asked = config.graphics.frame_generation.kind() == Some(FrameKind::Dlss);
        asked.then(|| self.pc.scheduling_off()).flatten()
    }

    /// What the settings' values are read against here.
    pub(crate) fn context(&self) -> Context<'a> {
        Context {
            display: self.pc.display,
            refresh: self.pc.refresh,
            monitors: &self.pc.monitors,
            card: self.pc.card_luid,
            routes: Some(&self.pc.routes),
            card_memory: self.pc.card_memory,
            series: self.pc.series(),
            amd: self.pc.amd(),
            scheduling_off: self.pc.scheduling_off().is_some(),
            known: self.known,
            structures: false,
            dlss: self.kept.contains(&Extra::Dlss),
            fsr: self.kept.contains(&Extra::Fsr),
        }
    }
}

/// How `row` reads in the list with `config` where `here` says: a setting
/// as [`choices::shown`] reads it, frame generation as [`frames_shown`]
/// does, a download ready with its release or not here with its size,
/// Direct3D 12 not needed where this Windows' own is as new as the Agility
/// runtime or newer, and the BCPack tables ready, checked, or not here with
/// what draws black without them.
pub(crate) fn shown(row: Row, config: &Config, here: Here<'_>) -> Shown {
    let (value, note) = match row {
        Row::Setting(Setting::FrameGeneration) => return frames_shown(config, here),
        Row::Setting(setting) => return choices::shown(setting, config, here.context()),
        Row::Get(extra) if here.kept.contains(&extra) => ("ready", extra.release()),
        Row::Get(Extra::D3d12) if here.d3d12_needless().is_some() => {
            let note = match here.d3d12_needless() {
                Some(std::cmp::Ordering::Equal) => "Windows' own is as new",
                _ => "Windows' own is newer",
            };
            return Shown {
                value: String::from("not needed"),
                note: vec![String::from(note)],
                brief: String::from(NEEDLESS_BRIEF),
                warning: false,
            };
        }
        Row::Get(extra) => ("not here", format!("about {} MB", extra.megabytes())),
        Row::Tables if here.tables => ("ready", String::from("tables checked")),
        Row::Tables => ("not here", String::from("faces draw black")),
    };
    Shown {
        value: value.to_owned(),
        note: vec![note.clone()],
        brief: note,
        warning: false,
    }
}

/// What Direct3D 12's row says after not needed where its note does not fit
/// the list.
pub(crate) const NEEDLESS_BRIEF: &str = "Windows has it";

/// How frame generation reads in the list with `config` where `here` says:
/// as [`choices::shown`] reads it, but warning that hardware-accelerated
/// GPU scheduling is off, and what to do or why, where it keeps the DLSS
/// frames asked for from being made.
fn frames_shown(config: &Config, here: Here<'_>) -> Shown {
    let shown = choices::shown(Setting::FrameGeneration, config, here.context());
    let Some(off) = here.dlss_frames_off(config) else {
        return shown;
    };
    let (todo, brief) = match off {
        SchedulingOff::Off => ("turn it on in Windows", "scheduling off"),
        SchedulingOff::UntilRestart => ("restart the PC", "restart the PC"),
        SchedulingOff::Unheeded => ("Windows kept it off", "scheduling off"),
    };
    Shown {
        note: vec![String::from("GPU scheduling off"), String::from(todo)],
        brief: String::from(brief),
        warning: true,
        ..shown
    }
}

/// What the screen says as it opens on `pc`: a warning where
/// hardware-accelerated GPU scheduling keeps DLSS's frames from being made,
/// saying what to do, or why where Windows did not follow its switch; none
/// elsewhere.
pub(crate) fn opening_news(pc: &Pc) -> Option<(Tone, String)> {
    let said = match pc.scheduling_off()? {
        SchedulingOff::Off => format!(
            "Hardware-accelerated GPU scheduling is off, so DLSS Frame Generation cannot run. {}",
            sentence(crate::words::SCHEDULING_ON)
        ),
        SchedulingOff::UntilRestart => String::from(
            "Hardware-accelerated GPU scheduling is turned on but not in effect yet, so DLSS Frame Generation cannot run. Restart the PC to turn it on.",
        ),
        SchedulingOff::Unheeded => String::from(
            "Hardware-accelerated GPU scheduling is turned on in Windows Settings, but Windows kept it off when the PC started, so DLSS Frame Generation cannot run.",
        ),
    };
    Some((Tone::Warning, said))
}

/// `words` as a sentence: its first letter a capital, a full stop at its
/// end; nothing for no words.
pub(crate) fn sentence(words: &str) -> String {
    let mut characters = words.chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    let mut text: String = first.to_uppercase().chain(characters).collect();
    if !text.ends_with('.') {
        text.push('.');
    }
    text
}

/// Whether a start honours `row` with `config` where `here` says: a
/// setting as [`choices::honoured`] says, with the settings it depends on;
/// a download's row fetches.
pub(crate) fn honoured(row: Row, config: &Config, here: Here<'_>) -> bool {
    match row {
        Row::Setting(setting) => choices::honoured(setting, config, here.context()),
        Row::Get(_) | Row::Tables => true,
    }
}

/// Why a start does not honour `row` with `config` where `here` says, as
/// [`choices::why_not`] words it; none when it does.
pub(crate) fn why_not(row: Row, config: &Config, here: Here<'_>) -> Option<&'static str> {
    match row {
        Row::Setting(setting) => choices::why_not(setting, config, here.context()),
        Row::Get(_) | Row::Tables => None,
    }
}

/// What `row` is by default, in words, for the head of its choices; none
/// for a download, which has no default.
pub(crate) fn default_words(row: Row, config: &Config, here: Here<'_>) -> Option<String> {
    match row {
        Row::Setting(setting) => Some(choices::default_words(setting, config, here.context())),
        Row::Get(_) | Row::Tables => None,
    }
}

/// The values `row` offers with `config` where `here` says, as
/// [`choices::choices`] lists them; a download offers none.
pub(crate) fn choices(row: Row, config: &Config, here: Here<'_>) -> Vec<Choice> {
    match row {
        Row::Setting(setting) => choices::choices(setting, config, here.context()),
        Row::Get(_) | Row::Tables => Vec::new(),
    }
}

/// Moves `row` of `config` one value on, or back when `back`, where `here`
/// says; the changes to write, empty when the value stayed, as it does for
/// a setting this build cannot honour yet and for a download.
pub(crate) fn step(row: Row, config: &mut Config, here: Here<'_>, back: bool) -> Vec<Change> {
    match row {
        Row::Setting(setting) => choices::step(setting, config, here.context(), back),
        Row::Get(_) | Row::Tables => Vec::new(),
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

    use ravana_core::choices::{self as shared, Choice, Setting, Shown};
    use ravana_core::display::{DisplayMode, FrameRate, Vrr};
    use ravana_core::graphics::{FrameGeneration, Graphics};
    use ravana_core::monitor::{Mode, Monitor, MonitorId};
    use ravana_core::output::Hud;
    use ravana_core::panel::Tone;
    use ravana_core::settings::Change;
    use ravana_core::{Config, Console, Output};
    use ravana_sys::scheduling::{Scheduling, Standing, Switch};

    use super::{Here, Row, choices, default_words, opening_news, reset, shown, step};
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

    /// The LUID of the laptop's RTX card in these tests.
    pub(crate) const RTX: u64 = 0xA000;

    /// The LUID of the laptop's Intel graphics in these tests.
    pub(crate) const INTEL: u64 = 0xA001;

    /// A made-up monitor with the identity `id`, called `device` now,
    /// driven by the card `adapter`, its part of the desktop at `place`, at
    /// `size` and `hertz`, listing each of `sizes` at that rate, 120 and
    /// 60 Hz, its native mode the first.
    pub(crate) fn monitor(
        id: MonitorId,
        device: &str,
        adapter: u64,
        place: (i32, i32),
        (size, hertz): ((u32, u32), u32),
        sizes: &[(u32, u32)],
    ) -> Monitor {
        let mut modes: Vec<Mode> = sizes
            .iter()
            .flat_map(|&(width, height)| {
                [hertz, 120, 60].map(|hertz| Mode {
                    width,
                    height,
                    hertz,
                })
            })
            .collect();
        modes.dedup();
        Monitor {
            id,
            device: String::from(device),
            adapter,
            place,
            size,
            primary: place == (0, 0),
            refresh: (hertz, 1),
            native: modes.first().copied(),
            modes,
            vrr: None,
        }
    }

    /// The laptop's own panel, 2560x1600 at 240 Hz, which the Intel
    /// graphics drive at the desktop.
    pub(crate) fn panel() -> Monitor {
        monitor(
            MonitorId::new("NE160QDM-NZC", "BOE0CFB", "", None, "4&10a&0&UID1", true),
            r"\\.\DISPLAY1",
            INTEL,
            (0, 0),
            ((2560, 1600), 240),
            &[(2560, 1600), (1920, 1200), (1920, 1080), (1280, 800)],
        )
    }

    /// A made-up monitor of 3440x1440 at 100 Hz on a connector of the RTX card,
    /// to the panel's right.
    pub(crate) fn studio() -> Monitor {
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
            ((3440, 1440), 100),
            &[(3440, 1440), (2560, 1440), (1920, 1080)],
        )
    }

    /// A made-up monitor of 1920x1080 at 75 Hz on a connector of the Intel
    /// graphics, to the panel's left.
    pub(crate) fn desk() -> Monitor {
        monitor(
            MonitorId::new("Desk 24", "DEF5678", "", None, "5&20b&0&UID8", false),
            r"\\.\DISPLAY3",
            INTEL,
            (-1920, 0),
            ((1920, 1080), 75),
            &[(1920, 1080), (1280, 720)],
        )
    }

    /// Hardware-accelerated GPU scheduling as the laptop's RTX card reports
    /// it: supported and on, with its switch never set.
    pub(crate) const SCHEDULED: Scheduling = Scheduling::Supported {
        on: true,
        by_default: false,
        switch: Standing::Agrees,
    };

    /// Hardware-accelerated GPU scheduling supported and off, as a card
    /// whose switch was turned off reports it once the PC restarted.
    pub(crate) const UNSCHEDULED: Scheduling = Scheduling::Supported {
        on: false,
        by_default: false,
        switch: Standing::Agrees,
    };

    /// The laptop this was tested on: an 8 GB RTX 5070 with
    /// hardware-accelerated GPU scheduling on, and a 2560x1600 panel at
    /// 240 Hz, its only monitor.
    pub(crate) fn laptop() -> Pc {
        Pc {
            card: Some(String::from("NVIDIA GeForce RTX 5070 Laptop GPU")),
            card_memory: 8 << 30,
            card_luid: Some(RTX),
            driver: Some(String::from("621.47")),
            driver_old: false,
            scheduling: Some(SCHEDULED),
            display: Some((2560, 1600)),
            refresh: Some(240.0),
            monitors: vec![panel()],
            routes: ravana_core::routes::Routes::default(),
        }
    }

    /// `pc` with the build known and no download here.
    fn here(pc: &Pc) -> Here<'_> {
        Here {
            pc,
            known: true,
            kept: &[],
            tables: false,
            windows_d3d12: None,
        }
    }

    /// The settings come first, as the shared list has them, then the
    /// BCPack tables, then the downloads in the order `ravana get` names
    /// them; the context a row is
    /// read against is this PC's, DLSS counted as here once its files are.
    #[test]
    fn lists_the_settings_then_the_downloads() {
        let settings: Vec<Row> = Setting::ALL.into_iter().map(Row::Setting).collect();
        assert_eq!(Row::ALL[..Setting::ALL.len()], settings[..]);
        let downloads: Vec<Row> = std::iter::once(Row::Tables)
            .chain(Extra::ALL.map(Row::Get))
            .collect();
        assert_eq!(
            Row::ALL[Setting::ALL.len()..],
            downloads[..],
            "the BCPack tables come after the settings, then the downloads"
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
        assert_eq!(reset(&mut config).len(), 17);
    }

    /// The BCPack tables' row reads ready with what they are once they are
    /// imported and checked, and not here with what needs them before; it
    /// says Ravana ships none and the user imports their own copy, and has
    /// no values, no default, nothing a start leaves, and the arrows change
    /// nothing on it.
    #[test]
    fn the_tables_row_reads_whether_they_are_here() {
        let pc = laptop();
        let mut config = config(PathBuf::from("home"));
        let missing = here(&pc);
        let ready = Here {
            tables: true,
            ..here(&pc)
        };
        let read = |at: Here<'_>| {
            let shown = shown(Row::Tables, &config, at);
            (shown.value.clone(), shown.note_text())
        };
        assert_eq!(
            read(missing),
            (String::from("not here"), String::from("faces draw black"))
        );
        assert_eq!(
            read(ready),
            (String::from("ready"), String::from("tables checked"))
        );
        assert_eq!(Row::Tables.label(), "get BCPack");
        assert!(
            Row::Tables.about().contains(
                r"Ravana ships none: import your own copy into %LOCALAPPDATA%\Ravana\data"
            )
        );
        assert!(!Row::Tables.about().contains("Downloads"));
        assert!(!Row::Tables.about().contains("ravana.exe"));
        assert!(Row::Tables.honoured());
        assert_eq!(choices(Row::Tables, &config, missing), Vec::<Choice>::new());
        assert_eq!(default_words(Row::Tables, &config, missing), None);
        let before = config.clone();
        assert_eq!(step(Row::Tables, &mut config, missing, false), NONE);
        assert_eq!(config, before);
    }

    /// With hardware-accelerated GPU scheduling off on the laptop's RTX 50,
    /// frame generation asking for DLSS's frames keeps its value and warns
    /// that scheduling is off and what to do: turn it on, restart where it
    /// was turned on since the PC started, or that Windows kept it off where
    /// it was turned on before, a warning that wins over the files DLSS
    /// lacks; the settings are read against scheduling off. Off, AMD FSR's
    /// frames, scheduling on and an RTX 30, which makes none of DLSS's
    /// frames, read as the shared list reads them.
    #[test]
    fn frame_generation_warns_without_scheduling() {
        let mut pc = laptop();
        assert!(!here(&pc).context().scheduling_off);
        pc.scheduling = Some(UNSCHEDULED);
        assert!(here(&pc).context().scheduling_off);
        let mut config = config(PathBuf::from("home"));
        config.graphics.frame_generation = FrameGeneration::Dlss2x;
        let read = frames_read(&pc, &config, &[Extra::Dlss]);
        assert_eq!(read.value, "DLSS 2x");
        assert_eq!(
            read.note_text(),
            "GPU scheduling off · turn it on in Windows"
        );
        assert_eq!(
            (read.brief.as_str(), read.warning),
            ("scheduling off", true)
        );
        assert_eq!(frames_read(&pc, &config, &[]), read);
        pc.scheduling = Some(Scheduling::Supported {
            on: false,
            by_default: true,
            switch: Standing::Restart,
        });
        let restart = frames_read(&pc, &config, &[Extra::Dlss]);
        assert_eq!(restart.note_text(), "GPU scheduling off · restart the PC");
        assert_eq!(
            (restart.brief.as_str(), restart.warning),
            ("restart the PC", true)
        );
        pc.scheduling = Some(Scheduling::Supported {
            on: false,
            by_default: false,
            switch: Standing::Unheeded,
        });
        let unheeded = frames_read(&pc, &config, &[Extra::Dlss]);
        assert_eq!(
            unheeded.note_text(),
            "GPU scheduling off · Windows kept it off"
        );
        assert_eq!(
            (unheeded.brief.as_str(), unheeded.warning),
            ("scheduling off", true)
        );
        pc.scheduling = Some(UNSCHEDULED);
        for frames in [FrameGeneration::Off, FrameGeneration::Fsr2x] {
            let mut other = config.clone();
            other.graphics.frame_generation = frames;
            let read = frames_read(&pc, &other, &[Extra::Dlss]);
            assert_eq!(read, frames_shared(&pc, &other), "{frames:?}");
            assert!(!read.warning, "{frames:?}");
        }
        let on = laptop();
        assert_eq!(
            frames_read(&on, &config, &[Extra::Dlss]),
            frames_shared(&on, &config)
        );
        let older = Pc {
            card: Some(String::from("NVIDIA GeForce RTX 3080")),
            ..pc.clone()
        };
        let held = frames_read(&older, &config, &[Extra::Dlss]);
        assert_eq!(held, frames_shared(&older, &config));
        assert_eq!(held.note_text(), "off on this card");
    }

    /// How frame generation's row reads on `pc` with `config` and the
    /// downloads `kept` here.
    fn frames_read(pc: &Pc, config: &Config, kept: &[Extra]) -> Shown {
        let at = Here { kept, ..here(pc) };
        shown(Row::Setting(Setting::FrameGeneration), config, at)
    }

    /// How the shared list reads frame generation on `pc` with `config`,
    /// DLSS's files here.
    fn frames_shared(pc: &Pc, config: &Config) -> Shown {
        let at = Here {
            kept: &[Extra::Dlss],
            ..here(pc)
        };
        shared::shown(Setting::FrameGeneration, config, at.context())
    }

    /// The screen opens with a warning where scheduling keeps DLSS's frames
    /// from being made: off, it says what it costs and where Windows keeps
    /// the switch; turned on since the PC started, that the PC must restart;
    /// turned on before, that Windows kept it off. With scheduling on,
    /// whatever its switch says, not supported or not known, on an AMD card
    /// or an RTX 30, it opens with no news.
    #[test]
    fn opens_with_a_warning_without_scheduling() {
        let mut pc = laptop();
        assert_eq!(opening_news(&pc), None);
        pc.scheduling = Some(UNSCHEDULED);
        assert_eq!(
            opening_news(&pc),
            Some((
                Tone::Warning,
                String::from(
                    "Hardware-accelerated GPU scheduling is off, so DLSS Frame Generation cannot \
                     run. Turn it on in Windows Settings > System > Display > Graphics, then \
                     restart the PC."
                )
            ))
        );
        pc.scheduling = Some(Scheduling::Switch(Switch::Off));
        assert_eq!(
            opening_news(&pc),
            opening_news(&Pc {
                scheduling: Some(UNSCHEDULED),
                ..laptop()
            })
        );
        let off = |switch| {
            Some(Scheduling::Supported {
                on: false,
                by_default: false,
                switch,
            })
        };
        pc.scheduling = off(Standing::Restart);
        let (tone, said) = opening_news(&pc).unwrap();
        assert_eq!(tone, Tone::Warning);
        assert!(
            said.ends_with("cannot run. Restart the PC to turn it on."),
            "{said}"
        );
        pc.scheduling = off(Standing::Unheeded);
        assert_eq!(
            opening_news(&pc),
            Some((
                Tone::Warning,
                String::from(
                    "Hardware-accelerated GPU scheduling is turned on in Windows Settings, but \
                     Windows kept it off when the PC started, so DLSS Frame Generation cannot run."
                )
            ))
        );
        for scheduling in [
            Some(Scheduling::Supported {
                on: true,
                by_default: false,
                switch: Standing::Restart,
            }),
            Some(Scheduling::Supported {
                on: true,
                by_default: false,
                switch: Standing::Unheeded,
            }),
            Some(Scheduling::Unsupported),
            Some(Scheduling::Switch(Switch::On)),
            Some(Scheduling::Switch(Switch::Unset)),
            None,
        ] {
            pc.scheduling = scheduling;
            assert_eq!(opening_news(&pc), None, "{scheduling:?}");
        }
        for card in ["AMD Radeon RX 7900 XTX", "NVIDIA GeForce RTX 3080"] {
            let other = Pc {
                card: Some(String::from(card)),
                scheduling: Some(UNSCHEDULED),
                ..laptop()
            };
            assert_eq!(opening_news(&other), None, "{card}");
        }
    }

    /// Direct3D 12's row reads not needed where this Windows' own runtime is
    /// newer than the Agility runtime, or as new, and not here with its size
    /// where it is older or does not read; once fetched it reads ready
    /// whatever Windows has.
    #[test]
    fn d3d12_is_not_needed_where_windows_is_as_new() {
        let pc = laptop();
        let config = config(PathBuf::from("home"));
        let read = |windows: Option<u32>, kept: &[Extra]| {
            let at = Here {
                windows_d3d12: windows,
                kept,
                ..here(&pc)
            };
            let shown = shown(Row::Get(Extra::D3d12), &config, at);
            (shown.value.clone(), shown.note_text())
        };
        let newer = (
            String::from("not needed"),
            String::from("Windows' own is newer"),
        );
        assert_eq!(read(Some(616), &[]), newer);
        assert_eq!(
            read(Some(614), &[]),
            (
                String::from("not needed"),
                String::from("Windows' own is as new")
            )
        );
        let missing = (String::from("not here"), String::from("about 3 MB"));
        assert_eq!(read(Some(613), &[]), missing);
        assert_eq!(read(None, &[]), missing);
        assert_eq!(read(Some(616), &[Extra::D3d12]).0, "ready");
    }
}
