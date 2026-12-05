//! The card kept awake: the switch's texts, the counting program sent
//! while it is wanted and nothing while not, and the thread ending when
//! told, once what it sent has run.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Keeping, keep, keeping_of, program};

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

/// On the card, in the tests' turn at it and with the program compiled
/// first: while wanted the counting program is sent and runs, and, told to
/// stop, the thread waits for what it sent and ends; while not wanted
/// nothing is sent.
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
        let kept = std::thread::spawn(move || keep(host, &move || wanted, &told));
        std::thread::sleep(Duration::from_millis(time));
        stop.store(true, Ordering::Relaxed);
        let sent = kept.join().unwrap();
        match sent {
            Ok(sent) => assert_eq!(sent > 0, wanted, "{sent} sent"),
            Err(error) => panic!("the card was not kept busy: {error}"),
        }
    }
}
