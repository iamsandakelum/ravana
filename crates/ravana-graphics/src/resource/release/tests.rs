//! Spec 07 3.14's sweep letting go on a thread of its own, and waiting
//! there for the card to run the submissions in the air.

use std::sync::PoisonError;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use super::{after, awaited, elsewhere, takes};
use crate::host::Host;

/// Tells, as it is dropped, the name of the thread that drops it.
struct Told(Sender<Option<String>>);

impl Drop for Told {
    /// Sends the dropping thread's name.
    fn drop(&mut self) {
        let _ = self
            .0
            .send(std::thread::current().name().map(str::to_owned));
    }
}

/// What is let go is dropped on the releasing thread, not the caller's,
/// in the order it was let go.
#[test]
fn objects_let_go_drop_on_their_own_thread() {
    let (tell, heard) = mpsc::channel();
    let (order, ordered) = mpsc::channel();
    for number in 0..3_u8 {
        let told = Told(tell.clone());
        let order = order.clone();
        elsewhere((told, Numbered(number, order)));
    }
    for _ in 0..3 {
        let name = heard
            .recv_timeout(Duration::from_secs(5))
            .expect("nothing was dropped");
        assert_eq!(name.as_deref(), Some("ravana-release"));
    }
    let numbers: Vec<u8> = (0..3)
        .map(|_| ordered.recv_timeout(Duration::from_secs(5)).unwrap())
        .collect();
    assert_eq!(numbers, [0, 1, 2]);
}

/// Sends its number as it is dropped.
struct Numbered(u8, Sender<u8>);

impl Drop for Numbered {
    /// Sends the number.
    fn drop(&mut self) {
        let _ = self.1.send(self.0);
    }
}

/// On the card: what is let go behind a submission numbered past those the
/// card has run, as one published and not yet signalled is, waits on the
/// releasing thread until the card has run it, then drops there.
#[test]
fn objects_let_go_wait_for_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let number = host.number_ahead();
    let (tell, heard) = mpsc::channel();
    after(number, Told(tell));
    let waited = waits_for(number);
    let early = heard.try_recv().is_ok();
    let ran = ran_until(host, number);
    let name = heard.recv_timeout(Duration::from_secs(5)).ok().flatten();
    assert!(waited);
    assert!(!early);
    assert!(ran);
    assert_eq!(name.as_deref(), Some("ravana-release"));
}

/// Whether the releasing thread came to what waits for the card to run
/// `number` within five seconds.
fn waits_for(number: u64) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while awaited() != number {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Runs empty submissions on `host` until its card has finished `value`,
/// each taking the next value of its fence and waiting for the card to run
/// it; whether every one could.
fn ran_until(host: &Host, value: u64) -> bool {
    while host.finished() < value {
        if host.run_now(&[]).is_err() {
            return false;
        }
    }
    true
}

/// The releasing thread takes no more past 65,536 objects waiting, and
/// with the bound none past 512 MiB: with 600 MiB waiting the next caller
/// drops its own, where without the bound the thread takes it.
#[test]
fn past_512_mib_waiting_callers_drop_their_own() {
    let mib = 1_u64 << 20;
    assert!(takes(0, 0, true));
    assert!(takes(10, 511 * mib, true));
    assert!(!takes(10, 512 * mib, true));
    assert!(!takes(10, 600 * mib, true));
    assert!(takes(10, 600 * mib, false));
    assert!(!takes(1 << 16, 0, false));
    assert!(!takes(1 << 16, 0, true));
}
