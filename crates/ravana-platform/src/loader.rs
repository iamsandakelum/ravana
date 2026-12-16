//! What the runtime plugs into the platform at start, so the platform
//! never depends on the crate above it: whether a title image's thread
//! notices may be left out, where the title's debug output is noted for
//! crash reports, the crash log the platform writes notes to, the crash
//! report itself, and Ravana's own heap giving back what it holds free.

use std::sync::OnceLock;

/// The runtime's answers.
#[derive(Debug, Clone, Copy)]
pub struct Hooks {
    /// `DisableThreadLibraryCalls` for the title image at a base: whether
    /// its thread notices are left out from now on.
    pub stop_thread_notices: fn(usize) -> bool,
    /// Notes what the title said last, for crash reports.
    pub title_output: fn(&str),
    /// Writes a message to the crash log.
    pub crash_note: fn(&str),
    /// Reports an unhandled exception, given its `EXCEPTION_POINTERS`'
    /// address.
    pub crash: fn(usize),
    /// Has Ravana's own heap give back to Windows all it holds free.
    pub heap_give_back: fn(),
}

/// The hooks, once installed.
static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Installs the runtime's hooks, once; false when some were in place.
pub fn install(hooks: Hooks) -> bool {
    HOOKS.set(hooks).is_ok()
}

/// Whether the title image at `base` leaves its thread notices out; true
/// when no runtime answers.
pub fn stop_thread_notices(base: usize) -> bool {
    HOOKS
        .get()
        .is_none_or(|hooks| (hooks.stop_thread_notices)(base))
}

/// Notes the title's debug output for crash reports.
pub fn title_output(text: &str) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.title_output)(text);
    }
}

/// Reports an unhandled exception, the log's last lines given a short
/// while to reach its file.
pub fn crash(pointers: usize) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.crash)(pointers);
    }
    ravana_core::logging::flush(ravana_core::logging::LAST_LINES);
}

/// Has Ravana's own heap give back to Windows all it holds free; nothing
/// when no runtime answers.
pub fn heap_give_back() {
    if let Some(hooks) = HOOKS.get() {
        (hooks.heap_give_back)();
    }
}

/// Writes `text` to the crash log, and to the log as an error, which is
/// given a short while to reach the log's file.
pub fn crash_note(text: &str) {
    tracing::error!("{text}");
    ravana_core::logging::flush(ravana_core::logging::LAST_LINES);
    if let Some(hooks) = HOOKS.get() {
        (hooks.crash_note)(text);
    }
}
