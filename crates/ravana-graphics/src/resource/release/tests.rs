//! Spec 07 3.14's sweep letting go on a thread of its own, and waiting
//! there for the card to run the submissions in the air.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{after, after_bytes, awaited, elsewhere, priority, takes};
use crate::host::Host;

/// The tests of the line one at a time: one that fills it past its bound
/// would have another's objects dropped by their callers.
static TURN: Mutex<()> = Mutex::new(());

/// The turn of the tests of the line.
fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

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
    let _line = turn();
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
    let _line = turn();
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

/// On the card, the cycle of the hangs at the first world frames: past
/// its bound the releasing thread waits for a submission numbered and not
/// yet on the queue, and the thread that is to send it lets go of
/// something first, as a published submission's send lets go of what the
/// slots it makes again held. That thread hands it over all the same,
/// raising the releasing thread to normal priority, and goes on to send
/// the submission; nothing drops before the card has run it, both drop on
/// the releasing thread after, and it is below normal again. With
/// `RAVANA_RELEASE_NEVER_WAITS=0` the thread waits for the card to run the
/// submission it has yet to send: the test sees it still waiting after
/// five seconds, sends the submission itself so the wait ends, and fails.
#[test]
fn a_thread_past_the_bound_never_waits_for_the_submission_it_sends() {
    use windows::Win32::System::Threading::{THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _line = turn();
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let number = host.number_ahead();
    let (tell, heard) = mpsc::channel();
    after_bytes(number, 600 << 20, Told(tell.clone()));
    assert!(waits_for(number));
    let (let_go, went_on) = mpsc::channel();
    let (go, going) = mpsc::channel::<()>();
    let sender = std::thread::spawn(move || {
        after(number, Told(tell));
        let _ = let_go.send(());
        let _ = going.recv();
        ran_until(host, number)
    });
    let returned = went_on.recv_timeout(Duration::from_secs(5)).is_ok();
    let early = heard.try_recv().is_ok();
    let raised = priority();
    let _ = go.send(());
    if !returned {
        ran_until(host, number);
    }
    let ran = sender.join().unwrap_or(false);
    let names: Vec<Option<String>> = (0..2)
        .map(|_| heard.recv_timeout(Duration::from_secs(5)).ok().flatten())
        .collect();
    let lowered = settles_at(THREAD_PRIORITY_BELOW_NORMAL.0);
    assert!(
        returned,
        "a thread past the bound waited for the card to run the submission it sends"
    );
    assert!(!early);
    assert!(ran);
    assert_eq!(raised, Some(THREAD_PRIORITY_NORMAL.0));
    let releasing = Some(String::from("ravana-release"));
    assert_eq!(names, [releasing.clone(), releasing]);
    assert!(lowered);
}

/// Whether the releasing thread's priority comes to `wanted` within five
/// seconds.
fn settles_at(wanted: i32) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while priority() != Some(wanted) {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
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
