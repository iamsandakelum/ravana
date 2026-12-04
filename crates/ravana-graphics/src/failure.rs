//! Failures of the card's device. A failure is logged with what failed,
//! the device's removal reason when it was removed and, once, what the
//! device's removal records say and the newest things done to the card's
//! objects; then the platform's failure hook
//! ends the run with a crash report, or the process aborts without one.
//! The console has no such state, and carrying on would draw nothing at
//! seconds a frame. The timeout policy Windows applies to the card is read
//! when the device is made, with a warning for a policy that freezes or
//! stops the machine.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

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

/// The card failed doing `what`: logged with the removal reason when the
/// device was removed, and the first time a removal is told, what the
/// removal records say and the action log; then the failure hook, or an
/// abort without one.
pub fn fail(what: &str) -> ! {
    let mut text = what.to_owned();
    if let Some(reason) = crate::host::removed_reason() {
        let _ = write!(text, "; the card's device was removed ({reason:#010x})");
        if !LOSS_TOLD.swap(true, Ordering::AcqRel) {
            let records = crate::host::made()
                .map_or_else(Vec::new, |host| crate::removal::report(host.device()));
            for line in records.into_iter().chain(actions(Instant::now())) {
                text.push_str("\n  ");
                text.push_str(&line);
            }
        }
    }
    tracing::error!(target: "d3d12", "{text}");
    match ON_FAILURE.get() {
        Some(hook) => hook(&text),
        None => std::process::abort(),
    }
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
