//! Where Ravana's helper threads run and how eagerly: each asks once, at
//! its start, for the priority `RAVANA_HELPER_PRIORITY` gives (above normal
//! by default) and, when `RAVANA_FAST_CORES` reaches its stage, for the
//! fastest cores of a processor that mixes core kinds.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use crate::settings;

/// The stage at which helpers ask for the fast cores.
const HELPER_STAGE: i64 = 2;

/// Group 0's fastest cores, asked once; empty on a processor of one kind.
static FAST: OnceLock<Vec<u32>> = OnceLock::new();

/// Places the calling helper thread.
pub(crate) fn helper() {
    let settings = settings::get();
    let level = i32::try_from(settings.helper_priority.load(Ordering::Relaxed)).unwrap_or(1);
    if let Err(error) = ravana_sys::cpu::set_current_thread_level(level) {
        tracing::debug!(%error, level, "a helper's priority stays as it was");
    }
    if settings.fast_cores.load(Ordering::Relaxed) < HELPER_STAGE {
        return;
    }
    let fast = FAST.get_or_init(|| ravana_sys::cpu::fast_sets().unwrap_or_default());
    if fast.is_empty() {
        return;
    }
    match ravana_sys::cpu::keep_current_thread_on(fast) {
        Ok(()) => tracing::debug!(cores = fast.len(), "a helper keeps to the fast cores"),
        Err(error) => tracing::warn!(%error, "a helper could not keep to the fast cores"),
    }
}
