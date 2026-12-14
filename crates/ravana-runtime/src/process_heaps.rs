//! The process's heaps of Windows' heap manager, which the game's C
//! runtime and the drivers allocate from, not Ravana's own: their sizes,
//! committed and handed out, read at most every minute for the line of
//! the process's private memory, so what they hold beside Ravana's own
//! heap shows. Each heap's lock is taken once by a read, which may hold
//! the game's allocations up; once a read takes longer than 4 ms the line
//! reads them no more, said once.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_sys::heap::Heaps;

/// The shortest time between two reads of the heaps' sizes.
const READ_EVERY: Duration = Duration::from_secs(60);

/// A read of the heaps' sizes taking longer stops the reads.
const SLOW_READ: Duration = Duration::from_millis(4);

/// The heaps' sizes last read, when, and the time the read took.
type Read = (Instant, Option<Heaps>, Duration);

/// What the heaps were last read as, and whether a read was slow, so they
/// are read no more.
static SEEN: Mutex<(Option<Read>, bool)> = Mutex::new((None, false));

/// Whether a read made at `at` still stands at `now`: less than a minute
/// before.
fn stands(at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(at) < READ_EVERY
}

/// The heaps' sizes for the line: read anew at most every minute, else
/// as last read, and the time the read took; none where they are not
/// known, under the layer where the reads are stubs, or once a read was
/// slow.
pub(crate) fn sizes() -> (Option<Heaps>, Duration) {
    let now = Instant::now();
    {
        let seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.1 {
            return (None, Duration::ZERO);
        }
        if let Some((at, heaps, took)) = seen.0
            && stands(at, now)
        {
            return (heaps, took);
        }
    }
    let heaps = ravana_sys::heap::sizes();
    let took = now.elapsed();
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    seen.0 = Some((now, heaps, took));
    if took > SLOW_READ && !seen.1 {
        seen.1 = true;
        tracing::info!(target: "host", ms = took.as_millis(), "reading the process's heaps took long: the line reads them no more");
    }
    (heaps, took)
}

/// Mebibytes as the line tells them, or that they are not known.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Told(pub(crate) Option<u64>);

impl std::fmt::Display for Told {
    /// The mebibytes, or `not known`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(bytes) => write!(f, "{}", bytes >> 20),
            None => f.write_str("not known"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Told, stands};

    /// A read stands for a minute, then the heaps are read again.
    #[test]
    fn a_read_stands_a_minute() {
        let now = Instant::now();
        assert!(stands(now, now));
        assert!(stands(now, now + Duration::from_secs(59)));
        assert!(!stands(now, now + Duration::from_secs(60)));
    }

    /// Sizes not known are told so, never as nothing.
    #[test]
    fn unknown_sizes_are_told_so() {
        assert_eq!(Told(Some(3 << 20)).to_string(), "3");
        assert_eq!(Told(None).to_string(), "not known");
    }
}
