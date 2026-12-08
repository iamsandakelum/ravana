//! The card kept awake: the switch's texts, standing aside while structure
//! work flies, the counting program sent while it is wanted and nothing
//! while not, and the thread ending when told, once what it sent has run.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Keeping, aside_for, keep, keeping_of, program};

/// Unset and anything but 0 or `turns` keep the card awake always, 0
/// never, `turns` by turns.
#[test]
fn reads_the_switch() {
    for text in [None, Some("1"), Some(""), Some("on")] {
        assert_eq!(keeping_of(text), Keeping::Always, "{text:?}");
    }
    assert_eq!(keeping_of(Some("0")), Keeping::Never);
    assert_eq!(keeping_of(Some(" turns")), Keeping::ByTurns);
}

/// The keep-awake work stands aside only while structure work flies, with
/// the switch on and host structures built, and asks what flies only then.
#[test]
fn stands_aside_while_structure_work_flies() {
    assert!(aside_for(true, true, || 1));
    assert!(!aside_for(true, true, || 0));
    assert!(!aside_for(false, true, || panic!(
        "asked with the switch off"
    )));
    assert!(!aside_for(true, false, || panic!(
        "asked without host structures"
    )));
}

/// On the card, in the tests' turn at it and with the program compiled
/// first: while wanted the counting program is sent and runs, and, told to
/// stop, the thread waits for what it sent and ends; while not wanted
/// nothing is sent. The thread is told to stop only once it asked twice
/// whether it is wanted, within ten seconds, then a while after, as
/// making its queue and lists can take longer than the while itself when
/// other work loads the machine.
#[test]
fn the_card_is_kept_busy_while_wanted() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host().filter(|host| !host.software()) else {
        return;
    };
    assert!(program().is_ok());
    for (wanted, time) in [(true, 300), (false, 50)] {
        let stop = Arc::new(AtomicBool::new(false));
        let told = Arc::clone(&stop);
        let asked = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&asked);
        let wants = move || {
            counted.fetch_add(1, Ordering::Relaxed);
            wanted
        };
        let kept = std::thread::spawn(move || keep(host, &wants, &told));
        let deadline = Instant::now() + Duration::from_secs(10);
        while asked.load(Ordering::Relaxed) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(time));
        stop.store(true, Ordering::Relaxed);
        let sent = kept.join().unwrap();
        match sent {
            Ok(sent) => assert_eq!(sent > 0, wanted, "{sent} sent"),
            Err(error) => panic!("the card was not kept busy: {error}"),
        }
    }
}
