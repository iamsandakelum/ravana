//! What the graphics layer is told about the game's memory: each section
//! holding GPU-visible memory gets an id, and every change to what shows at
//! the game's addresses goes to the listener the runtime names, in the
//! order the changes happen.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::memory::Event;

/// Who is told of memory changes: the graphics layer.
static LISTENER: OnceLock<fn(&Event)> = OnceLock::new();

/// The id the next section gets.
static NEXT_SECTION: AtomicU64 = AtomicU64::new(1);

/// Has `listener` told of every change to the game's GPU-visible memory
/// from now on. Only the first listener counts.
pub fn on_graphics_memory(listener: fn(&Event)) {
    let _ = LISTENER.set(listener);
}

/// Tells the listener of `event`, if there is one.
pub(crate) fn emit(event: &Event) {
    if let Some(listener) = LISTENER.get() {
        listener(event);
    }
}

/// A new section id.
pub(crate) fn section_id() -> u64 {
    NEXT_SECTION.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use ravana_core::memory::Event;

    use super::{on_graphics_memory, section_id};

    /// Every event emitted while tests run.
    static SEEN: Mutex<Vec<Event>> = Mutex::new(Vec::new());

    /// Records `event`.
    fn record(event: &Event) {
        SEEN.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(*event);
    }

    /// Starts recording events, if no listener is set yet.
    pub(crate) fn listen() {
        on_graphics_memory(record);
    }

    /// The events seen so far, with recording started.
    pub(crate) fn seen() -> MutexGuard<'static, Vec<Event>> {
        listen();
        SEEN.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The events seen whose addresses fall in `[start, end)`, or that
    /// release one of `sections`.
    pub(crate) fn seen_in(start: u64, end: u64, sections: &[u64]) -> Vec<Event> {
        seen()
            .iter()
            .filter(|event| match **event {
                Event::Mapped { va, .. }
                | Event::Unmapped { va, .. }
                | Event::Classified { va, .. }
                | Event::Written { va, .. } => (start..end).contains(&va),
                Event::Released { section } => sections.contains(&section),
            })
            .copied()
            .collect()
    }

    /// Section ids are never handed out twice.
    #[test]
    fn ids_are_unique() {
        let first = section_id();
        assert!(section_id() > first);
    }
}
