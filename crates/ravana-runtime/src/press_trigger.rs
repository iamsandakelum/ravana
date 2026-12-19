//! Presses asked for from outside while the game runs, so a tester in
//! another window can drive it: with `RAVANA_PRESS_TRIGGER=<file>`, each
//! time that file appears it is read and removed, and the pad presses it
//! lists, written as `RAVANA_PRESS` writes them, are pressed with their
//! times counted from then: `LS-Up@0+2, RS-Left@2.5+0.3`. Keys, the wheel
//! and the mouse are left out, and the count left out is told.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ravana_core::switches::Text;
use ravana_input::press;

/// `RAVANA_PRESS_TRIGGER`: the file whose appearing presses what it lists.
static TRIGGER: Text = Text::new("RAVANA_PRESS_TRIGGER");

/// How often the file is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// Starts the watcher of the file `RAVANA_PRESS_TRIGGER` names, where it
/// names one.
pub(crate) fn install() {
    let Some(file) = TRIGGER
        .get()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(PathBuf::from)
    else {
        return;
    };
    let started = std::thread::Builder::new()
        .name("ravana press trigger".to_owned())
        .spawn(move || watch(&file));
    if let Err(error) = started {
        tracing::warn!(target: "input", %error, "the watcher of the presses' trigger could not start (RAVANA_PRESS_TRIGGER)");
    }
}

/// Presses what the file `file` lists each time it appears, removing it,
/// and tells what it held, how many presses were pressed and how many
/// left out; a file that does not read is removed and told.
fn watch(file: &Path) {
    loop {
        std::thread::sleep(LOOK_EVERY);
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        let _ = std::fs::remove_file(file);
        match press::parse(&text) {
            Ok(listed) => {
                let pressed = press::press_from_now(&listed);
                tracing::info!(target: "input", text = text.trim(), pressed, left_out = listed.len() - pressed, "presses from the trigger's file (RAVANA_PRESS_TRIGGER)");
            }
            Err(why) => {
                tracing::warn!(target: "input", text = text.trim(), "the trigger's presses do not read: {why}; nothing is pressed (RAVANA_PRESS_TRIGGER)");
            }
        }
    }
}
