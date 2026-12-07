//! Failures of the card's device. A failure is logged with what failed,
//! the device's removal reason with what Windows says of it when it was
//! removed and, once, what the device's removal records say, what the
//! queue had been sent and what had landed by then, and the newest things
//! done to the card's objects, with the debug layer's first error when it
//! is on; then the platform's failure hook ends the run with a crash
//! report, or the process aborts without one. The console has no such
//! state, and carrying on would draw nothing at seconds a frame. The
//! timeout policy Windows applies to the card is read when the device is
//! made, with a warning for a policy that freezes or stops the machine.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::core::HRESULT;

/// Where Windows keeps the card's timeout policy, under the local
/// machine's key.
const POLICY: &str = r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers";

/// How many things done to the card's objects the action log keeps.
const KEPT: usize = 96;

/// Whether the action log is kept.
static TRAIL: Flag = Flag::new("RAVANA_TRAIL", Rule::OnUnlessZero);

/// What ends the run when the card fails: the platform's crash report.
static ON_FAILURE: OnceLock<fn(&str) -> !> = OnceLock::new();

/// The newest things done to the card's objects: when, by which thread,
/// and what.
static ACTIONS: Mutex<VecDeque<(Instant, String, String)>> = Mutex::new(VecDeque::new());

/// Whether a loss was reported with its context already.
static LOSS_TOLD: AtomicBool = AtomicBool::new(false);

/// Whether the report of the loss, its records and all, was logged.
static LOSS_LOGGED: AtomicBool = AtomicBool::new(false);

/// How long a failure that finds the loss told by another thread waits,
/// at most, for that report to be logged before it ends the run.
const REPORT_WAIT: Duration = Duration::from_secs(10);

/// Submissions sent to the card's queues so far, the lists of the last,
/// and when it was sent, in microseconds since [`EPOCH`] plus one; 0
/// before the first.
static SENT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Flights landed so far.
static LANDED: AtomicU64 = AtomicU64::new(0);

/// What the sending times count from.
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Notes a submission of `lists` lists sent to a queue of the card, for
/// the report of a loss.
pub fn note_sent(lists: usize) {
    let since = EPOCH.get_or_init(Instant::now).elapsed();
    SENT[0].fetch_add(1, Ordering::Relaxed);
    SENT[1].store(u64::try_from(lists).unwrap_or(u64::MAX), Ordering::Relaxed);
    let micros = u64::try_from(since.as_micros()).unwrap_or(u64::MAX - 1);
    SENT[2].store(micros + 1, Ordering::Relaxed);
}

/// Notes `count` flights landed, for the report of a loss.
pub fn note_landed(count: u64) {
    LANDED.fetch_add(count, Ordering::Relaxed);
}

/// What had been sent and landed when a loss was found at `now`: the
/// submissions sent, how long before the last went and of how many lists,
/// and the flights landed.
pub fn sending(now: Instant) -> String {
    let before = match (SENT[2].load(Ordering::Relaxed), EPOCH.get()) {
        (0, _) | (_, None) => None,
        (micros, Some(epoch)) => {
            let at = *epoch + Duration::from_micros(micros - 1);
            Some(now.saturating_duration_since(at).as_secs_f64() * 1000.0)
        }
    };
    sent_text(
        SENT[0].load(Ordering::Relaxed),
        (SENT[1].load(Ordering::Relaxed), before),
        LANDED.load(Ordering::Relaxed),
    )
}

/// The line [`sending`] gives for `sent` submissions, the last of `lists`
/// lists sent `before` milliseconds before the loss was found, none
/// before the first, and `landed` flights.
pub fn sent_text(sent: u64, (lists, before): (u64, Option<f64>), landed: u64) -> String {
    let last = before.map_or_else(
        || String::from("none sent yet"),
        |before| format!("the last {before:.1} ms before, of {lists} lists"),
    );
    format!(
        "when the loss was found: {sent} submissions sent to the card's queues, {last}; {landed} flights landed"
    )
}

/// Whether a loss of the card was found and its report begun.
pub fn loss_told() -> bool {
    LOSS_TOLD.load(Ordering::Acquire)
}

/// Installs what ends the run when the card fails; only the first
/// counts. False when one was installed already.
pub fn on_failure(hook: fn(&str) -> !) -> bool {
    ON_FAILURE.set(hook).is_ok()
}

/// Notes `what` was done to the card's objects, in the action log, when
/// it is kept.
pub fn note(what: impl Into<String>) {
    if !TRAIL.on() {
        return;
    }
    let thread = std::thread::current();
    let name = thread
        .name()
        .map_or_else(|| format!("{:?}", thread.id()), str::to_owned);
    let mut actions = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    if actions.len() == KEPT {
        actions.pop_front();
    }
    actions.push_back((Instant::now(), name, what.into()));
}

/// The action log as of `now`, oldest first, one line each: how long
/// before, which thread, what.
pub fn actions(now: Instant) -> Vec<String> {
    let actions = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    actions
        .iter()
        .map(|(at, thread, what)| {
            let before = now.saturating_duration_since(*at).as_millis();
            format!("{before} ms before, thread {thread}: {what}")
        })
        .collect()
}

/// The card failed doing `what`: logged with the removal reason and what
/// Windows says of it when the device was removed, and the first time a
/// removal is told, what the removal records say, what was sent and
/// landed, and the action log; with the debug layer's first error when it
/// is on; then the failure hook, or an abort without one. After a removal
/// no thread ends the run before the card driver's dump is written, when
/// NVIDIA Aftermath's dumps are on, [`crate::aftermath::settle`].
pub fn fail(what: &str) -> ! {
    let mut text = what.to_owned();
    let mut telling = false;
    let removed = crate::host::removed_reason();
    if let Some(reason) = removed {
        let said = HRESULT(reason).message();
        let _ = write!(
            text,
            "; the card's device was removed ({reason:#010x}: {})",
            said.trim()
        );
        if !LOSS_TOLD.swap(true, Ordering::AcqRel) {
            telling = true;
            let now = Instant::now();
            let records = crate::host::made()
                .map_or_else(Vec::new, |host| crate::removal::report(host.device()));
            let lines = records
                .into_iter()
                .chain(std::iter::once(sending(now)))
                .chain(actions(now));
            for line in lines {
                text.push_str("\n  ");
                text.push_str(&line);
            }
        }
        crate::aftermath::settle();
    }
    if let Some(first) =
        crate::host::made().and_then(|host| crate::removal::layer_messages(host.device()))
    {
        let _ = write!(text, "; the debug layer's first error: {first}");
    }
    tracing::error!(target: "d3d12", "{text}");
    if telling {
        LOSS_LOGGED.store(true, Ordering::Release);
    } else if removed.is_some() {
        wait_until(&LOSS_LOGGED, REPORT_WAIT);
    }
    match ON_FAILURE.get() {
        Some(hook) => hook(&text),
        None => std::process::abort(),
    }
}

/// Waits until `done` is set or `most` has passed, looking every 10 ms;
/// whether it was set.
fn wait_until(done: &AtomicBool, most: Duration) -> bool {
    let end = Instant::now() + most;
    while !done.load(Ordering::Acquire) {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Ends the run as [`fail`] does when the device was removed, failing at
/// what `what` says the host refused: the first refusal after a loss
/// names the loss, before a submission finds it.
pub fn if_lost(what: impl FnOnce() -> String) {
    if crate::host::removed_reason().is_some() {
        fail(&what());
    }
}

/// A timeout policy's value as logged: the number, or "default" when it
/// is unset.
pub fn shown(value: Option<u32>) -> String {
    value.map_or_else(|| String::from("default"), |value| value.to_string())
}

/// The warning a timeout level `level` deserves: level 0 freezes the
/// machine when a card hangs, level 1 stops it with an error screen; the
/// delays alone never deserve one.
pub fn policy_warning(level: Option<u32>) -> Option<&'static str> {
    match level {
        Some(0) => Some(
            "card timeouts are off: a card that hangs freezes the whole machine instead of ending the run; delete TdrLevel or set it to 3, and raise TdrDelay for slow frames",
        ),
        Some(1) => Some(
            "a card timeout stops the machine with an error screen; delete TdrLevel or set it to 3",
        ),
        _ => None,
    }
}

/// The card's timeout policy, logged once when the device is made: the
/// level, the delay and the driver's delay, with the warning the level
/// deserves.
pub fn note_timeout_policy() {
    let level = ravana_sys::registry::read_dword(POLICY, "TdrLevel");
    let delay = ravana_sys::registry::read_dword(POLICY, "TdrDelay");
    let driver = ravana_sys::registry::read_dword(POLICY, "TdrDdiDelay");
    tracing::info!(target: "d3d12", level = shown(level), delay_s = shown(delay), driver_delay_s = shown(driver), "the card's timeout policy");
    if let Some(warning) = policy_warning(level) {
        tracing::warn!(target: "d3d12", "{warning}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::wait_until;

    /// A failure that finds the loss told by another thread waits for that
    /// report to be logged, and ends the wait at its bound when it never
    /// is.
    #[test]
    fn waits_for_the_report_up_to_its_bound() {
        let done = Arc::new(AtomicBool::new(false));
        let setter = Arc::clone(&done);
        let started = Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            setter.store(true, Ordering::Release);
        });
        assert!(wait_until(&done, Duration::from_secs(5)));
        assert!(started.elapsed() >= Duration::from_millis(50));
        thread.join().unwrap();
        let never = AtomicBool::new(false);
        let started = Instant::now();
        assert!(!wait_until(&never, Duration::from_millis(30)));
        assert!(started.elapsed() >= Duration::from_millis(30));
    }
}
