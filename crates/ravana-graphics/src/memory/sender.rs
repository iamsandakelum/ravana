//! The sender: a thread of Ravana's that sends the fed heap's copies and
//! the buffer objects' uploads up on the copy queue as they come, every
//! two milliseconds while any wait, so a submission finds most of them
//! gone up already and sends only what came since, ahead of its lists as
//! before. Each memory's sends take their turn, the bytes of one cut
//! before another going up no later, and a submission waits for a send the
//! sender has begun before its lists go behind the copy queue's fence.
//! Its passes can hold the fed heap's small writes until the next
//! submission's send, so more of them merge (`RAVANA_FEED_HOLD`). On unless
//! `RAVANA_EARLY_SENDS=0`; started at the first submission's sends.
//!
//! With `RAVANA_SENDS_ASIDE=1`, the sender does all of the
//! sending, the allotments' bytes too, in passes the copy queue's fence is
//! signalled behind once: a submission sends nothing, is promised the
//! value of the next pass and wakes the sender for it, and its lists wait
//! for that pass on the card.
//!
//! With `RAVANA_SENDER_KEEPS_UP`, on unless 0, the sender keeps up with
//! the fed heap's cuts so a submission's send finds little left: it runs
//! as Ravana's other helpers do, above normal on the fast cores, the cuts
//! wake it for a pass of the fed heap's once 256 copies or a mebibyte wait,
//! the buffer objects' uploads still going every two milliseconds, and its
//! passes send every copy, holding no small write for the next submission.
//! Such a pass never waits for the fed heap's turn of sends: it leaves the
//! copies to a submission's send that wants the turn or has it. It takes
//! at most 1,024 copies or 4 MiB, so a submission's send never waits out a
//! long one, and goes again at once where 256 copies or a mebibyte are
//! left.
//!
//! After the fed heap's copies each pass sends the streamed buffers'
//! allotments' copies whose bytes are in, in the order cut up to the first
//! a thread is still taking, unless `RAVANA_ALLOTMENTS_EARLY=0`: never
//! waiting for those bytes nor for the allotments' lock, it leaves what is
//! not ready, or held, to the submission's send.
//!
//! With `RAVANA_FEED_PROMISED`, on unless 0, and `RAVANA_SENDS_ASIDE` off,
//! the fed heap's passes go in a lane of the copy queue's own and a
//! submission sent apart is promised the next, which wakes the sender for
//! it (`super::feed::promised_for`); decided once as the sender starts,
//! before its first pass, and never changed. With a pass owed, the
//! sender's pass makes it before the buffer objects' uploads. A thread
//! about to wait for the card leaves an owed pass to the sender where
//! another thread has the fed heap's turn of sends, so a panic in the
//! sender ends the run, as a promised pass it would have made may be
//! waited for.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::copy_queue;
use crate::host::Host;

/// Whether the sender runs: `RAVANA_EARLY_SENDS`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests send as submissions do, with no sender")
)]
static EARLY: Flag = Flag::new("RAVANA_EARLY_SENDS", Rule::OnUnlessZero);

/// Whether the sender does all of the sending: `RAVANA_SENDS_ASIDE`, only
/// at 1.
static ASIDE: Flag = Flag::new("RAVANA_SENDS_ASIDE", Rule::OnlyIfOne);

/// Whether the sender keeps up with the fed heap's cuts: placed as a
/// helper, rung by the cuts and holding nothing for the next submission,
/// `RAVANA_SENDER_KEEPS_UP`, on unless 0.
static KEEPS_UP: Flag = Flag::new("RAVANA_SENDER_KEEPS_UP", Rule::OnUnlessZero);

/// Whether the fed heap's passes go in a lane of their own, promised to
/// submissions: `RAVANA_FEED_PROMISED`, on unless 0.
static FEED_PROMISED: Flag = Flag::new("RAVANA_FEED_PROMISED", Rule::OnUnlessZero);

/// Whether the fed heap's passes go in the copy queue's lane of their own,
/// promised to submissions: decided once, as the sender starts, and never
/// changed, as upload memory noted taken by a value of a lane is free again
/// only past that lane's fence.
static PROMISED: OnceLock<bool> = OnceLock::new();

/// The time between the sender's passes.
const EVERY: Duration = Duration::from_millis(2);

/// Whether the sender was started, decided once.
static STARTED: OnceLock<bool> = OnceLock::new();

/// The sender's passes that sent anything since the last ask.
static PASSES: AtomicU64 = AtomicU64::new(0);

/// The microseconds the sender's passes took since the last ask.
static PASS_MICROS: AtomicU64 = AtomicU64::new(0);

/// Whether a submission asked the sender for a pass since its last.
static ASKED: Mutex<bool> = Mutex::new(false);

/// Rung when a submission asks the sender for a pass.
static BELL: Condvar = Condvar::new();

/// What the sender does, by its number among [`Doing::ALL`].
static DOING: AtomicU8 = AtomicU8::new(0);

/// When it began what it does, in microseconds of the card waits' clock.
static DOING_SINCE: AtomicU64 = AtomicU64::new(0);

/// What the sender does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    /// It rests between passes.
    Resting,
    /// It sends the buffer objects' uploads.
    Objects,
    /// It sends the fed heap's copies.
    Fed,
    /// It sends the allotments' copies whose bytes are in.
    Allotted,
    /// It makes a pass of all of the sending.
    Aside,
}

impl Doing {
    /// Every kind, in the order of their numbers.
    const ALL: [Self; 5] = [
        Self::Resting,
        Self::Objects,
        Self::Fed,
        Self::Allotted,
        Self::Aside,
    ];

    /// What the sender does, as a line tells it.
    const fn words(self) -> &'static str {
        match self {
            Self::Resting => "rests",
            Self::Objects => "sends the buffer objects' uploads",
            Self::Fed => "sends the fed heap's copies",
            Self::Allotted => "sends the allotments' copies",
            Self::Aside => "makes a pass of all of the sending",
        }
    }
}

/// Notes the sender doing `what` from now.
fn doing(what: Doing) {
    DOING_SINCE.store(crate::card_waits::now_micros(), Ordering::Relaxed);
    DOING.store(what as u8, Ordering::Release);
}

/// The sender as a wait for the card that stands long tells it: whether
/// it started, whether the fed heap's passes are promised, whether a pass
/// was asked of it, and what it does and for how long.
pub(crate) fn told() -> String {
    let started = STARTED.get().copied().unwrap_or(false);
    let asked = crate::card_waits::unless_busy(&ASKED, |asked| *asked, false);
    let what = Doing::ALL
        .get(usize::from(DOING.load(Ordering::Acquire)))
        .copied()
        .unwrap_or(Doing::Resting);
    let since = crate::card_waits::millis_since(DOING_SINCE.load(Ordering::Relaxed));
    format!(
        "started {started}, passes promised {}, a pass asked {asked}, it {} for {since} ms",
        promised(),
        what.words()
    )
}

#[cfg(test)]
/// Whether a test does the sending aside, making the passes itself.
pub(crate) static ASIDE_TESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the sender runs: the switch, never in tests, which send as
/// submissions do.
fn wanted() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        EARLY.on()
    }
}

/// Starts the sender once, where it runs, and decides whether the fed
/// heap's passes are promised to submissions: where it started, with
/// `RAVANA_FEED_PROMISED` on and `RAVANA_SENDS_ASIDE` off; nothing after
/// the first call.
pub fn start() {
    STARTED.get_or_init(|| {
        if !wanted() {
            let _ = PROMISED.set(false);
            return false;
        }
        let started = std::thread::Builder::new()
            .name(String::from("ravana sender"))
            .spawn(run)
            .is_ok();
        let promised = started && FEED_PROMISED.on() && !ASIDE.on();
        let _ = PROMISED.set(promised);
        tracing::info!(target: "d3d12", started, every_ms = EVERY.as_millis(), aside = ASIDE.on(), keeps_up = KEEPS_UP.on(), promised, "the fed heap's copies and the buffer objects' uploads go up as they come, the fed heap's in passes promised to submissions where promised (RAVANA_FEED_PROMISED)");
        started
    });
}

/// Whether the fed heap's passes go in the copy queue's lane of their own,
/// promised to submissions, as decided when the sender started; not
/// before.
pub fn promised() -> bool {
    PROMISED.get().copied().unwrap_or(false)
}

/// Decides for a test in a process of its own, before its first send,
/// whether the fed heap's passes are promised to submissions, as the
/// switches say, with no sender: the passes owed are made by the threads
/// that wait for the card. What was decided, first or before.
#[cfg(test)]
pub(crate) fn decide_lane_tested() -> bool {
    *PROMISED.get_or_init(|| FEED_PROMISED.on() && !ASIDE.on())
}

/// Whether the sender does all of the sending: started, with
/// `RAVANA_SENDS_ASIDE` on, or a test doing it aside.
pub fn aside() -> bool {
    #[cfg(test)]
    if ASIDE_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    STARTED.get().copied().unwrap_or(false) && ASIDE.on()
}

/// Whether the sender keeps up with the cuts: started, with
/// `RAVANA_SENDER_KEEPS_UP` on; in tests, which make the passes
/// themselves, the switch alone.
pub fn keeps_up() -> bool {
    #[cfg(test)]
    {
        KEEPS_UP.on()
    }
    #[cfg(not(test))]
    {
        STARTED.get().copied().unwrap_or(false) && KEEPS_UP.on()
    }
}

/// Wakes the sender for a pass before its time, where it keeps up with the
/// cuts: enough copies wait.
pub fn ring() {
    if !keeps_up() {
        return;
    }
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
    BELL.notify_one();
}

/// Promises a submission on `host` the sender's next pass, which takes
/// everything cut before now, and wakes the sender for it: the value of
/// the copy queue's fence the pass signals, none without a copy queue.
pub fn promise(host: &Host) -> Option<u64> {
    let value = copy_queue::promise(host);
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
    BELL.notify_one();
    value
}

/// Promises a submission on `host` the next pass of the fed heap's lane,
/// which takes every copy cut before now, and wakes the sender for it: the
/// value of the lane's fence the pass signals, the one owed while one is,
/// none without a copy queue.
pub fn promise_fed(host: &Host) -> Option<u64> {
    let value = copy_queue::promise_fed(host);
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
    BELL.notify_one();
    value
}

/// The sender's thread: once its start has decided whether the fed heap's
/// passes are promised to submissions, [`serve`]; a panic in it ends the
/// run, as a pass promised to a submission may be waited for.
fn run() {
    STARTED.wait();
    if std::panic::catch_unwind(serve).is_err() {
        crate::failure::fail("the sender of the fed heap's copies panicked");
    }
}

/// The sender's loop: a pass every two milliseconds, or sooner when asked
/// for one, while the host is there, ending once its device is lost. With
/// `RAVANA_SENDS_ASIDE` on its passes do all of the sending from the
/// first, before the submission that started it is told it runs. Where it
/// keeps up with the cuts it is placed as a helper first, and the cuts ask
/// for passes too, the buffer objects' uploads sent in those two
/// milliseconds or more after the last that sent them; where the fed
/// heap's passes are promised to submissions, the promises ask for passes.
fn serve() {
    let aside = ASIDE.on();
    let keeps_up = KEEPS_UP.on();
    if keeps_up {
        ravana_watch::place_helper();
    }
    let mut objects_sent = Instant::now();
    loop {
        doing(Doing::Resting);
        rest(aside || keeps_up || promised());
        let Some(host) = crate::host::made() else {
            continue;
        };
        if host.removed().is_some() {
            return;
        }
        let objects = !keeps_up || objects_sent.elapsed() >= EVERY;
        if objects {
            objects_sent = Instant::now();
        }
        pass_as(host, aside, objects);
    }
}

/// Waits for the sender's next pass: two milliseconds, or, where passes
/// are `asked_for`, as when it does all of the sending or keeps up with the
/// cuts, until one is asked for if that is sooner.
fn rest(asked_for: bool) {
    if !asked_for {
        std::thread::sleep(EVERY);
        return;
    }
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if !*asked {
        asked = BELL
            .wait_timeout(asked, EVERY)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    *asked = false;
}

/// One pass on `host` as the sender makes it, doing all of the sending
/// where it does.
pub fn pass(host: &Host) {
    pass_as(host, aside(), true);
}

/// One pass on `host`: the buffer objects' uploads, where `objects`, the
/// fed heap's copies waiting now and the allotments' copies whose bytes
/// are in sent up on the copy queue, each memory's in its turn, the fed
/// heap's first where a pass of their lane promised to a submission is
/// owed, as that submission's lists may wait on the card for it while the
/// objects' send waits for bytes or its turn; and when it does all of the
/// sending, `aside`, the uploads and every allotments' copy too, in one
/// pass of the copy queue's; timed, and counted when any sent anything.
fn pass_as(host: &Host, aside: bool, objects: bool) {
    let began = Instant::now();
    let went = if aside {
        doing(Doing::Aside);
        let mut went = false;
        copy_queue::pass(host, |pass| {
            let objects = super::uploaded::send_in(pass, host);
            let fed = super::feed::send_in(pass, host);
            let allotted = super::allotted::send_in(pass, host);
            went = objects || fed || allotted;
        });
        went
    } else {
        let owed = copy_queue::owed_fed() != 0;
        doing(Doing::Fed);
        let fed_first = owed && super::feed::send_early(host);
        doing(Doing::Objects);
        let objects = objects && super::uploaded::send_queued(host);
        doing(Doing::Fed);
        let fed = fed_first || (!owed && super::feed::send_early(host));
        doing(Doing::Allotted);
        let allotted = super::allotted::send_early(host);
        objects || fed || allotted
    };
    PASS_MICROS.fetch_add(
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    if went {
        PASSES.fetch_add(1, Ordering::Relaxed);
    }
}

/// The sender's passes that sent anything since the last ask, taken.
pub fn passes_taken() -> u64 {
    PASSES.swap(0, Ordering::Relaxed)
}

/// The microseconds the sender's passes took since the last ask, taken.
pub fn pass_micros_taken() -> u64 {
    PASS_MICROS.swap(0, Ordering::Relaxed)
}
