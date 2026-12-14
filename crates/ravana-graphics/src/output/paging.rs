//! How hard the game pages, a second at a time, for the frame line, so
//! stutter from paging shows beside it: the process's page faults, those
//! met in memory and those read from disk alike, and the pages the PC read
//! from disk for every process.

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// The process's page faults when last asked, and when.
static LAST: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

/// A rate a second as the frame line tells it, or that it is not known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rate(pub Option<f64>);

impl std::fmt::Display for Rate {
    /// The rate, whole, or `not known`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(rate) => write!(f, "{rate:.0}"),
            None => f.write_str("not known"),
        }
    }
}

/// The page faults a second from `then` faults at `since` to `now` faults
/// at `at`; none where no time passed or the count is not known, as 0.
#[expect(
    clippy::cast_precision_loss,
    reason = "page fault counts a second are far below 2^52"
)]
fn rate(then: u64, since: Instant, now: u64, at: Instant) -> Option<f64> {
    let seconds = at.saturating_duration_since(since).as_secs_f64();
    (now > 0 && seconds > 0.0).then(|| now.saturating_sub(then) as f64 / seconds)
}

/// The process's page faults a second since the last ask and the pages
/// the PC read from disk a second; none the first time or where not known.
pub fn per_second() -> (Rate, Rate) {
    let now = (ravana_sys::memory::process().page_faults, Instant::now());
    let last = LAST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(now);
    let faults = last.and_then(|(then, since)| rate(then, since, now.0, now.1));
    (
        Rate(faults),
        Rate(ravana_sys::paging::pages_read_per_second()),
    )
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Rate, rate};

    /// Faults a second come from the count's rise over the time between
    /// two asks; none with no time between or a count not known.
    #[test]
    fn faults_a_second() {
        let since = Instant::now();
        let at = since + Duration::from_millis(500);
        assert_eq!(rate(1_000, since, 1_600, at), Some(1_200.0));
        assert_eq!(rate(1_000, since, 1_600, since), None);
        assert_eq!(rate(1_000, since, 0, at), None);
    }

    /// Rates are told whole, and those not known so, never as none.
    #[test]
    fn rates_are_told_whole_or_not_known() {
        assert_eq!(Rate(Some(12.4)).to_string(), "12");
        assert_eq!(Rate(None).to_string(), "not known");
    }
}
