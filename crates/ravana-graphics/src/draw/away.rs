//! Texture memory gone and back, spec 05 3.21. A title that moves a
//! texture in its streaming memory unmaps it before it maps it again, and a
//! slot made null at the first look showed black meanwhile, faces, books
//! and posters for 0.3 to 2 seconds. So a slot whose texture's memory the
//! texture pass finds unmapped keeps what it shows: the first look notes
//! the slot's record and the moment, and only a look with the same record
//! once `RAVANA_TEXTURE_AWAY_MS` (3,000; 0 at once) has passed makes the
//! slot null, so its copy may be let go. Memory found mapped again
//! forgets the note.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;

/// How long a texture's memory may be away before its slot shows nothing,
/// in milliseconds.
static TEXTURE_AWAY: Number = Number::new("RAVANA_TEXTURE_AWAY_MS");

/// [`TEXTURE_AWAY`] when the switch is unset.
const TEXTURE_AWAY_DEFAULT: i64 = 3_000;

/// The slots found away, by title heap and slot: the record each held and
/// when it was first found so.
type Away = HashMap<(usize, u32), (u64, Instant)>;

/// The slots found away.
static AWAY: LazyLock<Mutex<Away>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Slots made null for memory away.
static NULLED: AtomicU64 = AtomicU64::new(0);

/// How long memory may be away, from the switch.
fn wait() -> Duration {
    let millis = TEXTURE_AWAY.or(TEXTURE_AWAY_DEFAULT);
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Whether slot `slot` of the title heap at `heap`, built from the record
/// keyed `key` (0 when nothing is built), is to be made null at `now` as
/// its texture's memory was found unmapped: never while nothing is built;
/// with a wait of `wait`, not at the first look with this record nor
/// before the wait has passed since it, and then once, its note forgotten
/// and counted.
pub fn gone_after(heap: usize, slot: u32, key: u64, now: Instant, wait: Duration) -> bool {
    if key == 0 {
        return false;
    }
    let mut away = AWAY.lock().unwrap_or_else(PoisonError::into_inner);
    if !wait.is_zero() {
        match away.get(&(heap, slot)) {
            Some(&(noted, since)) if noted == key => {
                if now.saturating_duration_since(since) < wait {
                    return false;
                }
            }
            _ => {
                away.insert((heap, slot), (key, now));
                return false;
            }
        }
    }
    away.remove(&(heap, slot));
    NULLED.fetch_add(1, Ordering::Relaxed);
    true
}

/// [`gone_after`] with the wait `RAVANA_TEXTURE_AWAY_MS` gives.
pub fn gone(heap: usize, slot: u32, key: u64, now: Instant) -> bool {
    gone_after(heap, slot, key, now, wait())
}

/// Slot `slot` of the title heap at `heap` found its texture's memory
/// mapped again: its note is forgotten.
pub fn back(heap: usize, slot: u32) {
    AWAY.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&(heap, slot));
}

/// Slots made null for memory away so far.
pub fn nulled() -> u64 {
    NULLED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests;
