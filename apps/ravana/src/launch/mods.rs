//! The player's mods as the launch screen shows them: whether a start loads
//! any, the files it would load from the mods folders, those left to a
//! plugin host and those skipped, and whether a script extender lies beside
//! `ravana.exe`, read as the screen opens.

use std::path::{Path, PathBuf};

use ravana_core::Config;
use ravana_core::mods::{self, Event};
use ravana_core::switches::{Flag, Rule, Text};

/// Loads the player's mods: on unless 0.
static MODS: Flag = Flag::new("RAVANA_MODS", Rule::OnUnlessZero);

/// A folder searched for mods before the others, when set.
static EXTRA: Text = Text::new("RAVANA_MODS_DIR");

/// The player's mods as a start would take them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Mods {
    /// Whether `RAVANA_MODS=0` keeps every mod out.
    pub(crate) off: bool,
    /// What a start would do with each file of the mods folders.
    pub(crate) planned: Vec<Event>,
    /// Whether a script extender lies beside `ravana.exe`.
    pub(crate) extender: bool,
}

impl Mods {
    /// The mods of the folders beside `ravana.exe`, in `config`'s home and
    /// in `RAVANA_MODS_DIR`, as a start would take them now.
    pub(crate) fn look(config: &Config) -> Self {
        let program = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let folders = mods::folders(
            EXTRA.get().map(PathBuf::from),
            program.as_deref(),
            &config.home,
        );
        Self {
            off: !MODS.on(),
            planned: mods::planned(&folders),
            extender: program.as_deref().and_then(mods::extender).is_some(),
        }
    }

    /// Whether there is nothing to tell: no mod file and no extender.
    pub(crate) fn is_empty(&self) -> bool {
        self.planned.is_empty() && !self.extender
    }

    /// The names of the files a start would load, in the order it would.
    pub(crate) fn loading(&self) -> Vec<String> {
        self.planned
            .iter()
            .filter_map(|event| match event {
                Event::Loaded(path) => Some(mods::name(path)),
                Event::Failed(..) | Event::LeftToHost { .. } | Event::Skipped(_) => None,
            })
            .collect()
    }

    /// How many `.asi` files a plugin host would load in Ravana's place.
    pub(crate) fn hosted(&self) -> usize {
        self.planned
            .iter()
            .filter(|event| matches!(event, Event::LeftToHost { .. }))
            .count()
    }

    /// How many files a start would skip, an earlier folder holding a file
    /// of the same name.
    pub(crate) fn skipped(&self) -> usize {
        self.planned
            .iter()
            .filter(|event| matches!(event, Event::Skipped(_)))
            .count()
    }
}
