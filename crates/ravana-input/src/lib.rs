//! The console's input system for the game. The game sees one gamepad,
//! always connected: the PC's controllers through XInput and the keyboard
//! and mouse, merged. Keys follow what the game shows, layer by layer,
//! from one table of the game's own actions with the series' PC keys as
//! defaults, which `[controls]` in `ravana.toml` changes, live;
//! `RAVANA_PRESS` adds presses at set times for runs nobody sits at.
//! While Ravana's settings menu is open, the keys, the mouse and the pads
//! go to it and the game gets a pad at rest.

pub mod action;
mod afoot;
pub mod bindings;
pub mod camera;
pub mod capture;
pub mod context;
pub mod defaults;
pub mod device;
mod dropout;
mod focus;
mod follow;
pub mod game;
mod gameinput;
pub mod hint;
#[cfg(not(test))]
mod host;
pub mod hover;
pub mod icon;
pub mod key;
pub mod layer;
pub mod layout;
mod lost;
pub mod map;
pub mod mapper;
pub mod menu;
pub mod motion;
pub mod native;
pub mod pad;
pub mod panels;
pub mod press;
mod raw;
pub mod settings;
mod sony;
pub mod trace;
pub mod triggers;
pub mod view;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

pub use capture::release as release_cursor;
pub use follow::drawn;
pub use menu::on_menu;
pub use pad::Pad;
pub use panels::on_panel_key;

/// Handles a message of the game's window, on its thread: Ravana's panel
/// keys first, then its first-person key, its key for the keys on foot in
/// a seat, then the mouse's capture; the answer when the message is handled
/// here.
pub fn window_message(window: usize, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    panels::window_message(message, wparam, lparam)
        .or_else(|| view::window_message(message, wparam, lparam))
        .or_else(|| afoot::window_message(message, wparam, lparam))
        .or_else(|| capture::window_message(window, message, wparam, lparam))
}

use crate::bindings::Table;
use crate::game::Live;
use crate::settings::Problem;

/// The game, read through its build's globals, once known.
static GAME: OnceLock<Live> = OnceLock::new();

/// The game's window, as an address; 0 until made.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The controls file watched for changes, and what was last seen of it.
#[derive(Debug, Default)]
struct Watched {
    /// The file.
    path: Option<PathBuf>,
    /// When it was last changed, as last seen.
    modified: Option<SystemTime>,
}

/// The controls file watched.
static WATCHED: Mutex<Watched> = Mutex::new(Watched {
    path: None,
    modified: None,
});

/// Has `listener` told of the buttons the game sees pressed on the pad:
/// each time it takes a reading newer than those it took before, the
/// buttons that reading holds that the one before did not. Only the first
/// listener counts.
pub fn on_press(listener: fn(u32)) {
    gameinput::on_press(listener);
}

/// One frame of the game's input update, on its input thread, through
/// `engine`, the game's control system: the mappings on the game's keyboard
/// device kept and its sources fed what the keys hold, once the game's
/// build is known.
pub fn keyboard_frame(engine: &impl game::Engine) {
    if let Some(live) = GAME.get() {
        game::keyboard_frame(live, engine);
    }
}

/// Puts back every change made to the game's mappings for its keyboard
/// device, as the process ends, with guarded writes alone and no call into
/// the game.
pub fn keyboard_undo() {
    game::keyboard_undo();
}

/// Has `hook` run on the game's thread just before it takes each reading
/// of the pad, as the latency of a frame is cut there. Only the first hook
/// counts.
pub fn before_reading(hook: fn()) {
    gameinput::before_reading(hook);
}

/// The address of Ravana's implementation of the export with `ordinal`
/// imported from `dll`, if Ravana has one.
pub fn find_ordinal(dll: &str, ordinal: u16) -> Option<usize> {
    let module = dll.strip_suffix(".dll").unwrap_or(dll);
    if module != "gameinput" {
        return None;
    }
    gameinput::find_ordinal(ordinal).map(<*const ()>::addr)
}

/// The table the `[controls]` of `text`, a whole `ravana.toml`, builds.
///
/// # Errors
///
/// Returns every mistake, each with where it is.
pub fn controls(text: &str) -> Result<Table, Vec<Problem>> {
    let (controls, problems) = settings::parse(text);
    if !problems.is_empty() {
        return Err(problems);
    }
    Table::build(&controls)
}

/// Readies input for the game at `base`, whose executable hashes to
/// `build`: its situations are read when Ravana knows the build, and the
/// keys come from the file `RAVANA_CONFIG` names, watched for changes, on
/// the layouts the game was last seen in.
pub fn install(base: usize, build: Option<&str>) {
    if let Some(sites) = build.and_then(ravana_title::sites::input) {
        let _ = GAME.set(Live::new(base, sites));
        tracing::info!(target: "input", "keys follow the game's situations");
    } else {
        tracing::warn!(
            target: "input",
            "this build's situations are unknown to Ravana; keys stay as on foot"
        );
    }
    keep_shortcuts_out();
    if let Some(home) = std::env::var_os("RAVANA_HOME").map(PathBuf::from) {
        follow::restore(follow::layout_record(&home));
    }
    let path = std::env::var_os("RAVANA_CONFIG").map(PathBuf::from);
    {
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        watched.path = path;
    }
    reload(true);
}

/// Where the Sticky Keys setting is kept while Ravana runs: in its home's
/// cache.
#[must_use]
pub fn accessibility_record(home: &std::path::Path) -> PathBuf {
    home.join("cache").join("accessibility.toml")
}

/// Turns the Sticky Keys shortcut off for the run, unless
/// `RAVANA_KEEP_ACCESSIBILITY=1`; the launcher puts it back.
fn keep_shortcuts_out() {
    let keep = std::env::var_os("RAVANA_KEEP_ACCESSIBILITY").is_some_and(|value| value == "1");
    let Some(home) = std::env::var_os("RAVANA_HOME").map(PathBuf::from) else {
        return;
    };
    if !keep && ravana_sys::accessibility::shortcut_off(&accessibility_record(&home)) {
        tracing::info!(target: "input", "the Sticky Keys shortcut is off while the game runs");
    }
}

/// Has input know the game's window, as an address.
pub fn use_window(window: usize) {
    WINDOW.store(window, Ordering::Release);
}

/// Brings the game's window to the front, as a run nobody sits at needs
/// for the game to take its presses while another window, such as the
/// console that started it, is in front: the caller's input joined to the
/// front window's thread while it asks, as Windows gives the front to a
/// thread sharing that input. Whether the window is in front after; false
/// before it is made.
#[cfg(not(test))]
pub fn bring_to_front() -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };
    let Some(window) = game_window() else {
        return false;
    };
    let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
    let front = unsafe { GetForegroundWindow() };
    if front == handle {
        return true;
    }
    let ours = unsafe { GetCurrentThreadId() };
    let theirs = unsafe { GetWindowThreadProcessId(front, None) };
    let joined =
        theirs != 0 && theirs != ours && unsafe { AttachThreadInput(ours, theirs, true) }.as_bool();
    let _ = unsafe { BringWindowToTop(handle) };
    let _ = unsafe { SetForegroundWindow(handle) };
    if joined {
        let _ = unsafe { AttachThreadInput(ours, theirs, false) };
    }
    let now = unsafe { GetForegroundWindow() };
    now == handle
}

/// The game's window, once made.
#[cfg(not(test))]
pub(crate) fn game_window() -> Option<usize> {
    let window = WINDOW.load(Ordering::Acquire);
    (window != 0).then_some(window)
}

/// The game, read through its build's globals, when the build is known.
#[cfg(not(test))]
pub(crate) fn game_view() -> Option<&'static Live> {
    GAME.get()
}

/// Applies the controls file, with the layouts the game was seen in put
/// in, if it changed since last applied, or `first`; a file with mistakes
/// leaves the keys as they were.
pub(crate) fn reload(first: bool) {
    let path = {
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(path) = watched.path.clone() else {
            if first {
                let _ = follow::apply(settings::Controls::default());
                tracing::info!(target: "input", "controls: the defaults");
            }
            return;
        };
        let modified = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok();
        if !first && modified == watched.modified {
            return;
        }
        watched.modified = modified;
        path
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(target: "input", path = %path.display(), %error, "controls: the file cannot be read; the keys stay as they were");
            return;
        }
    };
    let (parsed, problems) = settings::parse(&text);
    let applied = if problems.is_empty() {
        follow::apply(parsed)
    } else {
        Err(problems)
    };
    match applied {
        Ok((generation, changes)) => {
            tracing::info!(target: "input", changes, generation, "controls: the defaults with the file's changes");
        }
        Err(problems) => {
            for problem in problems {
                tracing::warn!(target: "input", path = %path.display(), "controls: {}", problem.describe(&text));
            }
            tracing::warn!(target: "input", "controls: the file has mistakes; the keys stay as they were");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{controls, find_ordinal};

    /// The library's one export resolves by ordinal, and only it.
    #[test]
    fn resolves_its_export() {
        assert!(find_ordinal("gameinput.dll", 1).is_some());
        assert!(find_ordinal("gameinput", 1).is_some());
        assert!(find_ordinal("gameinput.dll", 2).is_none());
        assert!(find_ordinal("xmem.dll", 1).is_none());
    }

    /// A file's controls build a table, or are refused with every
    /// mistake.
    #[test]
    fn builds_controls() {
        let table = controls("[controls.menu]\naccept = [\"Enter\", \"N\"]\n").unwrap();
        assert_eq!(table.changes(), 1);
        let problems = controls("[controls]\nprompts = 'loud'\n").err().unwrap();
        assert_eq!(problems.len(), 1);
    }
}
