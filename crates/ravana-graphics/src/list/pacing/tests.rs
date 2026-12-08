//! The pacing of ray-tracing structure work: when a submission's work
//! crowds the card beside what is in the air, what may be prepared
//! together, and on the card a submission waiting for room until the
//! flights before it land.

use std::sync::PoisonError;
use std::time::Duration;

use super::{CAP, crowds, force, joins, wait_until_waiting};
use crate::host::Host;
use crate::list::flights;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;

/// A millisecond in nanoseconds.
const MS: u64 = 1_000_000;

/// A submission of one empty list on `host` carrying `nanos` of estimated
/// structure work, holding an item that goes alone when `alone`.
fn structure_run(host: &Host, nanos: u64, alone: bool) -> Run {
    let mut list = HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    list.set_structure_work(nanos, alone);
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
}

/// Lets the relay land again once dropped, so a test that held it never
/// leaves it held, however it ends.
struct RelayHeld;

impl RelayHeld {
    /// Holds the relay from landing anything.
    fn take() -> Self {
        flights::hold_relay(true);
        Self
    }
}

impl Drop for RelayHeld {
    /// Lets the relay land again.
    fn drop(&mut self) {
        flights::hold_relay(false);
    }
}

/// Work crowds the card past the cap beside what is in the air, and an
/// item that goes alone always does; up to the cap it does not.
#[test]
fn work_crowds_the_card_past_the_cap() {
    assert!(!crowds(0, (CAP, false)));
    assert!(!crowds(30 * MS, (20 * MS, false)));
    assert!(crowds(30 * MS, (21 * MS, false)));
    assert!(crowds(0, (CAP + 1, false)));
    assert!(crowds(0, (MS, true)));
}

/// Submissions go together while their work stays within the cap and
/// neither holds an item that goes alone, or neither carries any; with
/// pacing off for the thread, whatever they carry.
#[test]
fn what_goes_together_stays_within_the_cap() {
    force(Some(true));
    let together = [
        joins((30 * MS, false), (15 * MS, false)),
        joins((30 * MS, false), (25 * MS, false)),
        joins((0, false), (0, false)),
        joins((60 * MS, true), (0, false)),
        joins((0, false), (60 * MS, true)),
        joins((CAP, false), (0, false)),
    ];
    force(Some(false));
    let off = joins((60 * MS, true), (60 * MS, true));
    force(None);
    assert_eq!(together, [true, false, true, false, false, true]);
    assert!(off);
}

/// On the card with flights on for this thread and the relay held: a
/// submission of 40 ms of estimated structure work goes into the air, the
/// line counting its work; the next, of 20 ms, would pass the cap beside
/// it and waits until a watcher that sees it waiting lets the relay land
/// the first; once both have landed none is counted in the air.
#[test]
fn submissions_wait_for_room_for_their_structure_work() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    force(Some(true));
    let relay = RelayHeld::take();
    structure_run(host, 40 * MS, false).run(host);
    let in_air = flights::structure();
    let watcher = std::thread::spawn(move || {
        let seen = wait_until_waiting(Duration::from_secs(5));
        drop(relay);
        seen
    });
    structure_run(host, 20 * MS, false).run(host);
    let waited = watcher.join().unwrap();
    flights::drain();
    let after = flights::structure();
    force(None);
    flights::force(false);
    assert_eq!(in_air, 40 * MS);
    assert!(waited, "the second submission did not wait for room");
    assert_eq!(after, 0);
}
