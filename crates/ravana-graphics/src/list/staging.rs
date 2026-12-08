//! The texture uploads lead-ins stage that are still on the card, and
//! their cap, `RAVANA_STAGING_CAP_MB`, 256 MiB unless set to another whole
//! number, 0 or less turning it off. Each upload a lead-in records holds
//! its staging buffer until the submission has landed and the lead-in is
//! reset, counted here meanwhile. With the cap set and those bytes past
//! it, a submission whose lists ask an upload that may not wait first
//! waits for the flights in the air to land until they are back under it,
//! a backlog the card has to clear anyway, so the staging of submissions in
//! flight no longer grows the upload memory in bursts; its own uploads then
//! stage whatever they need, so one over the cap alone still goes. Uploads
//! that may wait are carried to a later submission while the cap is
//! passed. A line a second tells the MiB staged, held now and at most, the
//! waits with their milliseconds and the longest, and the uploads carried.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::Number;

use super::host::HostList;
use crate::memory::factory::{self, Buffer};

/// The most MiB of lead-ins' staging on the card before a submission
/// waits: `RAVANA_STAGING_CAP_MB`, a whole number, 0 or less for none;
/// [`CAP`] unless set.
static CAP_MB: Number = Number::new("RAVANA_STAGING_CAP_MB");

/// The cap unless the switch sets another: 256 MiB.
const CAP: u64 = 256 << 20;

/// The bytes of staging buffers lead-ins hold now.
static HELD: AtomicU64 = AtomicU64::new(0);

/// The bytes lead-ins took since the last line.
static STAGED: AtomicU64 = AtomicU64::new(0);

/// The most bytes held since the last line.
static MOST: AtomicU64 = AtomicU64::new(0);

/// Waits for room since the last line.
static WAITS: AtomicU64 = AtomicU64::new(0);

/// Their microseconds.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The longest one's microseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);

/// Uploads that may wait carried for the cap since the last line.
static CARRIED: AtomicU64 = AtomicU64::new(0);

/// Gives the line to the meter, once.
static TELLING: Once = Once::new();

#[cfg(test)]
thread_local! {
    /// A test's cap in bytes, for its own thread alone, whatever the
    /// switch says; none as it says.
    static FORCED: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Whether a submission waits for room now, for a test that lets the
/// flights land only once one does.
#[cfg(test)]
static WAITING: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Woken as a wait for room begins or ends.
#[cfg(test)]
static WAITING_MOVED: std::sync::Condvar = std::sync::Condvar::new();

/// Has the calling test's submissions take the cap of `cap` bytes,
/// whatever the switch says; none goes back to it.
#[cfg(test)]
pub fn force(cap: Option<u64>) {
    FORCED.set(cap);
}

/// Waits until a submission waits for room, at most `within`; whether one
/// does.
#[cfg(test)]
pub fn wait_until_waiting(within: std::time::Duration) -> bool {
    let began = Instant::now();
    let mut waiting = WAITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while !*waiting {
        let left = within.saturating_sub(began.elapsed());
        if left.is_zero() {
            break;
        }
        waiting = WAITING_MOVED
            .wait_timeout(waiting, left)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
    *waiting
}

/// Marks a wait for room begun, `true`, or ended, and wakes a test
/// waiting for one.
#[cfg(test)]
fn note_waiting(waiting: bool) {
    *WAITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = waiting;
    WAITING_MOVED.notify_all();
}

/// Marks a wait for room begun or ended: nothing outside tests.
#[cfg(not(test))]
const fn note_waiting(_waiting: bool) {}

/// The cap in bytes the switch's whole number `mb` gives: 256 MiB when
/// it is unset, none when it is 0 or less.
pub const fn bytes_of(mb: Option<i64>) -> Option<u64> {
    match mb {
        None => Some(CAP),
        Some(mb) if mb > 0 => Some(mb.unsigned_abs().saturating_mul(1 << 20)),
        Some(_) => None,
    }
}

/// The cap in bytes, when set, a test's word first.
pub fn cap() -> Option<u64> {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return Some(forced);
    }
    bytes_of(CAP_MB.get())
}

/// Whether `held` bytes held and `more` about to be staged pass `cap`.
pub const fn passed(cap: u64, held: u64, more: u64) -> bool {
    held.saturating_add(more) > cap
}

/// The bytes of staging buffers lead-ins hold now.
pub fn held() -> u64 {
    HELD.load(Ordering::Acquire)
}

/// Whether the cap is set and the bytes held now pass it.
pub fn passed_now() -> bool {
    cap().is_some_and(|cap| passed(cap, held(), 0))
}

/// Has the lead-in `list` hold the staging buffer `buffer` until it is
/// next reset or let go, counted as held meanwhile; the line given to the
/// meter once with the cap set.
pub fn hold(list: &mut HostList, buffer: Buffer) {
    let size = buffer.size;
    let now = HELD.fetch_add(size, Ordering::AcqRel).saturating_add(size);
    STAGED.fetch_add(size, Ordering::Relaxed);
    MOST.fetch_max(now, Ordering::Relaxed);
    if cap().is_some() {
        TELLING.call_once(|| crate::output::meter::add_speaker(speak));
    }
    list.hold_until_reset(buffer, given_back);
}

/// Takes the staging buffer `buffer`, its lead-in done with it, off the
/// bytes held, and gives it back to the pool.
fn given_back(buffer: Buffer) {
    HELD.fetch_sub(buffer.size, Ordering::AcqRel);
    factory::give_back(buffer);
}

/// With the cap set and the bytes held past it, runs `wait`, a wait for
/// the flights in the air to land while the test it is given says the
/// bytes held still pass the cap, counted for the line with its time when
/// it waited; whether it waited.
pub fn make_room(wait: impl FnOnce(&dyn Fn() -> bool) -> bool) -> bool {
    let Some(cap) = cap() else {
        return false;
    };
    if !passed(cap, held(), 0) {
        return false;
    }
    note_waiting(true);
    let began = Instant::now();
    let waited = wait(&|| passed(cap, held(), 0));
    note_waiting(false);
    if waited {
        let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        WAITS.fetch_add(1, Ordering::Relaxed);
        WAITED.fetch_add(micros, Ordering::Relaxed);
        LONGEST.fetch_max(micros, Ordering::Relaxed);
    }
    waited
}

/// Whether an upload that may wait is carried to a later submission, with
/// `staged` bytes staged for this one so far: when the cap is set and the
/// bytes held and those pass it, counted.
pub fn carries(staged: u64) -> bool {
    let carried = cap().is_some_and(|cap| passed(cap, held(), staged));
    if carried {
        CARRIED.fetch_add(1, Ordering::Relaxed);
    }
    carried
}

/// Says once a meter second, when anything was staged, waited for or
/// carried in it: the MiB lead-ins took, held now and at most, the cap,
/// the waits with their milliseconds and the longest, and the uploads that
/// may wait carried for the cap.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's bytes and microseconds are far below 2^52"
)]
fn speak(_frames: u64, _long: bool) {
    let staged = STAGED.swap(0, Ordering::Relaxed);
    let waits = WAITS.swap(0, Ordering::Relaxed);
    let waited = WAITED.swap(0, Ordering::Relaxed);
    let longest = LONGEST.swap(0, Ordering::Relaxed);
    let carried = CARRIED.swap(0, Ordering::Relaxed);
    let now = held();
    let most = MOST.swap(now, Ordering::Relaxed).max(now);
    if staged == 0 && waits == 0 && carried == 0 {
        return;
    }
    let mib = |bytes: u64| format!("{:.1}", bytes as f64 / f64::from(1_u32 << 20));
    let ms = |micros: u64| format!("{:.1}", micros as f64 / 1_000.0);
    tracing::info!(target: "d3d12", staged_mib = mib(staged), held_mib = mib(now), most_mib = mib(most), cap_mib = cap().map_or(0, |cap| cap >> 20), waits, waited_ms = ms(waited), longest_ms = ms(longest), carried, "lead-ins' staging on the card this second (RAVANA_STAGING_CAP_MB)");
}

#[cfg(test)]
mod tests;
