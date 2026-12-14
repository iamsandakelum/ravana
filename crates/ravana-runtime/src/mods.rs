//! The player's mods, loaded into the game's process once its libraries
//! have started and before the game's own code starts, so they may patch
//! it: a script extender beside `ravana.exe` first, through its loader,
//! then the `.dll` and `.asi` files of the mods folders as
//! [`ravana_core::mods`] orders them. `RAVANA_MODS=0` loads none, and a
//! run recording the book loads none. Each file's outcome is logged, and a
//! line sums them up.

use std::path::{Path, PathBuf};

use ravana_core::mods::{self, Event};
use ravana_core::switches::{Flag, Rule, Text};

/// Loads the player's mods: on unless 0.
static MODS: Flag = Flag::new("RAVANA_MODS", Rule::OnUnlessZero);

/// A folder searched for mods before the others, when set.
static EXTRA: Text = Text::new("RAVANA_MODS_DIR");

/// The folder of `ravana.exe`, as the launcher names it.
static PROGRAM: Text = Text::new("RAVANA_PROGRAM_DIR");

/// What the loading came to, for the line that sums it up.
#[derive(Debug, Default)]
struct Tally {
    /// Files loaded.
    loaded: usize,
    /// Files Windows refused.
    failed: usize,
    /// `.asi` files left to their plugin host.
    hosted: usize,
    /// Files skipped as an earlier folder held their name.
    skipped: usize,
}

/// Loads the player's mods from the folders under `home` and beside
/// `ravana.exe`, unless switched off or the run records the book.
pub(crate) fn load(home: &Path) {
    if !MODS.on() {
        tracing::info!(target: "host", "mods are off (RAVANA_MODS=0)");
        return;
    }
    if ravana_graphics::pipeline::book::recording() {
        tracing::info!(target: "host", "mods wait while the book of pipelines is recorded");
        return;
    }
    let program = PROGRAM.get().map(PathBuf::from);
    if let Some(loader) = program.as_deref().and_then(mods::extender) {
        load_extender(&loader);
    }
    let folders = mods::folders(EXTRA.get().map(PathBuf::from), program.as_deref(), home);
    let mut tally = Tally::default();
    mods::load_folders(
        folders.iter().map(|folder| mods::files(folder)).collect(),
        |path| ravana_sys::library::load_mod(path).map(|_| ()),
        |event| tell(&event, &mut tally),
    );
    let searched: Vec<String> = folders
        .iter()
        .map(|folder| folder.display().to_string())
        .collect();
    tracing::info!(target: "host", loaded = tally.loaded, failed = tally.failed, left_to_host = tally.hosted, skipped = tally.skipped, folders = %searched.join("; "), "mods: the .dll and .asi files of the mods folders (RAVANA_MODS)");
}

/// Starts the script extender through its `loader`, logging the outcome.
fn load_extender(loader: &Path) {
    match ravana_sys::library::load_mod(loader) {
        Ok(_) => {
            tracing::info!(target: "host", loader = %loader.display(), "the script extender beside ravana.exe started");
        }
        Err(code) => {
            tracing::warn!(target: "host", loader = %loader.display(), error = code, "the script extender beside ravana.exe did not start; the game runs without it");
        }
    }
}

/// Logs `event` and counts it in `tally`.
fn tell(event: &Event, tally: &mut Tally) {
    match event {
        Event::Loaded(path) => {
            tally.loaded += 1;
            tracing::info!(target: "host", name = %mods::name(path), path = %path.display(), "mod loaded");
        }
        Event::Failed(path, code) => {
            tally.failed += 1;
            tracing::warn!(target: "host", name = %mods::name(path), path = %path.display(), error = code, "mod not loaded: Windows refused it; the game runs without it");
        }
        Event::LeftToHost { file, host } => {
            tally.hosted += 1;
            tracing::info!(target: "host", name = %mods::name(file), host = %mods::name(host), "mod left to the plugin host beside it, which loads it");
        }
        Event::Skipped(path) => {
            tally.skipped += 1;
            tracing::info!(target: "host", name = %mods::name(path), path = %path.display(), "mod skipped: a file of the same name in an earlier mods folder came first");
        }
    }
}
