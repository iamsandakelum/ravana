//! Windows on title memory in the card's own memory, which the processor
//! maps, behind `RAVANA_WINDOWS_MAPPED=1`. On a card with GPU upload heaps,
//! while the card's account has room for copies and the windows there stay
//! within `RAVANA_WINDOWS_MAPPED_MB`, unless set a sixteenth of the card's
//! budget and at most 1,024 MiB, a window is one
//! buffer in a GPU upload heap with no card side: its refreshes write the
//! title's bytes into the card's memory through the processor's
//! write-combining, and shaders read them there rather than over the bus
//! from the PC's memory, which the window no longer takes. Nothing on the
//! processor reads it back: a window with no card side has nothing to send
//! or compare, and windows are not declared written. Elsewhere a window is
//! made as before. While the card is over its line the sweep gives idle
//! windows there back, so the textures that need the card have it, and
//! they are made again in the PC's memory at their next use.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};

use super::copy::Copy;
use super::factory::{self, Kind};
use crate::host::Host;

/// Whether windows may lie in the card's mapped memory:
/// `RAVANA_WINDOWS_MAPPED`, only when 1.
static ON: Flag = Flag::new("RAVANA_WINDOWS_MAPPED", Rule::OnlyIfOne);

/// The most MiB of windows in the card's mapped memory, when set to a
/// whole number: `RAVANA_WINDOWS_MAPPED_MB`.
static CAP_MB: Number = Number::new("RAVANA_WINDOWS_MAPPED_MB");

/// The most bytes of windows there unless set otherwise: 1 GiB at most.
const CAP: u64 = 1 << 30;

/// The share of the card's budget windows there take at most unless set
/// otherwise: a sixteenth.
const SHARE: u64 = 16;

/// The bytes of the windows there now.
static HELD: AtomicU64 = AtomicU64::new(0);

/// The windows there now, by (start, length).
static WINDOWS: Mutex<BTreeSet<(u64, u64)>> = Mutex::new(BTreeSet::new());

/// Since the run began: windows made there, let go from there, and made
/// as before as the card's account had no room or the cap was reached.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Gives the long line to the meter, once.
static TELLING: Once = Once::new();

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone: windows go to the card's
    /// mapped memory whatever the switch and the card's account say, or
    /// never; none as they say.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Has the calling test's windows go to the card's mapped memory whatever
/// the switch and the card's account say, `Some(true)`, or never,
/// `Some(false)`; none goes back to them.
#[cfg(test)]
pub fn force(mapped: Option<bool>) {
    FORCED.set(mapped);
}

/// Whether a window of `size` bytes goes in the card's mapped memory, the
/// switch `on`, the card having GPU upload heaps when `there`, its account
/// having room when `room`, `held` bytes of windows there already and a
/// cap of `cap` bytes.
pub const fn goes(on: bool, there: bool, room: bool, (held, size, cap): (u64, u64, u64)) -> bool {
    on && there && room && held.saturating_add(size) <= cap
}

/// The most bytes of windows in the card's mapped memory on a card of
/// `budget` bytes: a sixteenth of it, at most 1 GiB, and 1 GiB when the
/// budget is not known.
pub const fn cap_for(budget: u64) -> u64 {
    if budget == 0 || budget / SHARE > CAP {
        CAP
    } else {
        budget / SHARE
    }
}

/// The most bytes of windows in the card's mapped memory on `host`'s card:
/// `RAVANA_WINDOWS_MAPPED_MB` when set, else as [`cap_for`] says.
fn cap(host: &Host) -> u64 {
    CAP_MB
        .get()
        .and_then(|mb| u64::try_from(mb).ok())
        .map_or_else(
            || {
                cap_for(
                    host.adapter()
                        .and_then(crate::video::video_memory)
                        .map_or(0, |memory| memory.budget),
                )
            },
            |mb| mb << 20,
        )
}

/// The switch and the card's room for a window, a test's word first.
fn asked() -> (bool, bool) {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return (forced, forced);
    }
    (ON.on(), crate::resource::room::has_room())
}

/// Takes `size` bytes for a window in the card's mapped memory when they
/// fit under the cap `cap`: whether they did.
fn reserve(size: u64, cap: u64) -> bool {
    HELD.try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
        goes(true, true, true, (held, size, cap)).then_some(held + size)
    })
    .is_ok()
}

/// The window `key` names, made in the card's mapped memory when it goes
/// there: one buffer in a GPU upload heap, no card side, no room of the
/// PC's memory taken and its bytes counted in the card's account. None
/// when it does not go there or the buffer cannot be made, its bytes given
/// back, and the window is then made as before.
pub fn window(host: &Host, key: (u64, u64)) -> Option<Arc<Copy>> {
    let (on, room) = asked();
    if !on || !host.card_mapped() {
        return None;
    }
    if !room {
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    if !reserve(key.1, cap(host)) {
        COUNTS[3].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let Some(buffer) = factory::make_for(
        host,
        Kind::CardMapped,
        key.1,
        crate::residency::Maker::Window,
    ) else {
        HELD.fetch_sub(key.1, Ordering::AcqRel);
        return None;
    };
    crate::removal::name(&buffer.resource, || {
        format!(
            "window on title memory at {:#x}, {} bytes, in the card's mapped memory",
            key.0, key.1
        )
    });
    crate::resource::room::count_card(key.1);
    WINDOWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key);
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    TELLING.call_once(|| crate::output::meter::add_speaker(speak));
    Some(Arc::new_cyclic(|myself| {
        Copy::new(key.0, key.1, (buffer, None), true, myself.clone())
    }))
}

/// Takes the windows `gone`, let go by the sweep, off the windows in the
/// card's mapped memory where they lay there.
pub fn let_go(gone: &[Arc<Copy>]) {
    let mut windows = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
    for copy in gone {
        let key = copy.range();
        if windows.remove(&key) {
            HELD.fetch_sub(key.1, Ordering::AcqRel);
            COUNTS[1].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The windows in the card's mapped memory, by (start, length).
pub fn keys() -> BTreeSet<(u64, u64)> {
    WINDOWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Whether the window `key` names lies in the card's mapped memory.
pub fn holds(key: (u64, u64)) -> bool {
    WINDOWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&key)
}

/// The bytes of the windows in the card's mapped memory.
pub fn held() -> u64 {
    HELD.load(Ordering::Acquire)
}

/// Says on the meter's longer lines what lies in the card's mapped memory
/// for windows: those there, their MiB and the cap, those made and let go
/// so far, and those made as before for want of room or past the cap.
fn speak(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let windows = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner).len();
    let [made, gone, no_room, capped] =
        COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    let cap_mib = crate::host::made().map_or(0, |host| cap(host) >> 20);
    tracing::info!(target: "d3d12", windows, mib = held() >> 20, cap_mib, made, gone, no_room, capped, "windows in the card's mapped memory (RAVANA_WINDOWS_MAPPED)");
}

#[cfg(test)]
mod tests;
