//! What the runtime plugs into the platform at start, so the platform
//! never depends on the crate above it: whether a title image's thread
//! notices may be left out, where the title's debug output is noted for
//! crash reports, and the crash report itself.

use std::sync::OnceLock;

/// The runtime's answers.
#[derive(Debug, Clone, Copy)]
pub struct Hooks {
    /// `DisableThreadLibraryCalls` for the title image at a base: whether
    /// its thread notices are left out from now on.
    pub disable_thread_calls: fn(usize) -> bool,
    /// Notes what the title said last, for crash reports.
    pub title_output: fn(&str),
    /// Reports an unhandled exception, given its `EXCEPTION_POINTERS`'
    /// address.
    pub crash: fn(usize),
}

/// The hooks, once installed.
static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Installs the runtime's hooks, once; false when some were in place.
pub fn install(hooks: Hooks) -> bool {
    HOOKS.set(hooks).is_ok()
}

/// Whether the title image at `base` leaves its thread notices out; true
/// when no runtime answers.
pub fn disable_thread_calls(base: usize) -> bool {
    HOOKS
        .get()
        .is_none_or(|hooks| (hooks.disable_thread_calls)(base))
}

/// Notes the title's debug output for crash reports.
pub fn title_output(text: &str) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.title_output)(text);
    }
}

/// Reports an unhandled exception.
pub fn crash(pointers: usize) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.crash)(pointers);
    }
}
