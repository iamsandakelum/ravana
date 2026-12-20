//! Split sending, spec 03 3.11: with flights on and the landing's fetches
//! on a copy queue of their own, a submission is prepared on the line's
//! thread and sent by a thread of its own, `ravana-send`, so the next one
//! is prepared meanwhile. While it prepares, the line's thread collects
//! every call that would put lists on the queue, in order, and the
//! constant views its steps on the card point at; then it publishes the
//! submission under the host's submission lock with the value of the
//! submit fence taken for it, and puts its flight in the landing line at
//! once, so whatever is prepared next finds it in the air. The sender, in
//! the order published, writes those constant views
//! (`RAVANA_OFF_LINE`), waits for the submission's record round, makes
//! again the slots that waited for textures, puts the collected calls on
//! the queue one by one and signals the value. Every other submission to
//! the queue first waits, under the same lock, until every published one
//! is sent, so it comes after them with a higher value. A submission
//! prepared within the one collected goes with it: its lists among the
//! calls and its signal after them, every other submission waiting for
//! that value as for a published one. The sender never takes the
//! submissions' turn nor waits for a landing, so a holder of the turn may
//! wait for published flights to land.
//! `RAVANA_SUBMIT_SPLIT=0` prepares and sends on one thread.
//!
//! The fed heap's copies a submission's lists read go up from the sender
//! too (`RAVANA_FEED_SENT_APART`): the line's thread notes how far the
//! cuts reached when it prepared them, and the sender, before it waits
//! for the record round, makes sure every copy cut before that is on the
//! copy queue, sending what the early sends have not, so the lists it puts
//! on the queue go behind them. Where the fed heap's passes are promised
//! to submissions (`RAVANA_FEED_PROMISED`), the line's thread notes the
//! value of the pass the lists wait for instead, and the sender puts each
//! call behind a wait on the card for exactly that pass. Where a round
//! marked slots of the view heaps' images after the line's thread took
//! that pass, the sender, once the round is done, puts the calls behind
//! the pass promised for those marks too, or sends them first
//! (`crate::descriptor::heap_image::after_round`).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, ID3D12CommandList,
};

use crate::descriptor::aside::Ticket;
use crate::host::{Host, HostQueue};
use crate::resource::copies::PcTexture;

/// Whether submissions are sent apart while flights are on:
/// `RAVANA_SUBMIT_SPLIT`, on unless 0.
static SPLIT: Flag = Flag::new("RAVANA_SUBMIT_SPLIT", Rule::OnUnlessZero);

/// Whether the constant views the steps on the card point at are written
/// by the sender, with split sending: `RAVANA_OFF_LINE`, on unless 0.
static OFF_LINE: Flag = Flag::new("RAVANA_OFF_LINE", Rule::OnUnlessZero);

thread_local! {
    /// Whether this thread is the sender.
    static SENDER: Cell<bool> = const { Cell::new(false) };

    /// What this thread collects in place of putting it on the queue while
    /// it prepares a submission to be sent apart.
    static COLLECTED: RefCell<Option<Collected>> = const { RefCell::new(None) };
}

/// What a submission prepared to be sent apart puts on the queue and
/// points at, in order.
#[derive(Debug, Default)]
pub struct Collected {
    /// What would have gone on the queue, in order.
    puts: Vec<Put>,
    /// The constant views its steps on the card point at: each slot's
    /// processor handle, the bytes' card address and their size.
    views: Vec<(usize, u64, u32)>,
    /// The values of the submit fence taken meanwhile for signals of its
    /// own, among `puts`.
    signals: u64,
    /// The number below which the fed heap's copies its lists may read
    /// were cut, which go on the copy queue ahead of them; 0 for none.
    fed: u64,
    /// The value of the pass of the fed heap's lane its lists wait for on
    /// the card, where its passes are promised to submissions; none
    /// otherwise.
    promised: Option<u64>,
    /// The rounds that had marked slots of the view heaps' images when the
    /// first of its submissions took its copies' pass; none where it took
    /// none.
    rounds: Option<u64>,
}

/// One thing that would have gone on a queue.
#[derive(Debug)]
enum Put {
    /// A call putting lists on the queue named, behind a wait for the
    /// other queue's submissions numbered up to the number given, or for
    /// none, Ravana's own work, those before the submission's own.
    Lists(HostQueue, Option<u64>, Vec<Option<ID3D12CommandList>>),
    /// A signal of the queue named's fence to a value taken for a
    /// submission prepared within this one, which goes with it.
    Signal(HostQueue, u64),
}

/// A submission published, for the sender.
#[derive(Debug)]
pub struct Sending {
    /// The value of its queue's fence signalled behind its lists.
    value: u64,
    /// The queue its lists go to.
    queue: HostQueue,
    /// The record round its lists wait for.
    round: Ticket,
    /// What it puts on the queue and points at.
    collected: Collected,
    /// The copies whose first upload its lead-ins record.
    firsts: Vec<Arc<PcTexture>>,
}

/// SAFETY: Direct3D 12's objects are free-threaded; a submission is
/// touched by the thread that publishes it, then by the sender alone.
unsafe impl Send for Sending {}

impl Sending {
    /// A submission published with `value` to `queue`, waiting for `round`
    /// and putting `collected` on the queues, its lead-ins recording the
    /// first uploads of `firsts`.
    pub fn new(
        (value, queue): (u64, HostQueue),
        round: Ticket,
        collected: Collected,
        firsts: Vec<Arc<PcTexture>>,
    ) -> Self {
        Self {
            value,
            queue,
            round,
            collected,
            firsts,
        }
    }

    /// Sends it on `host`, spec 03 3.11: the constant views written, the
    /// fed heap's copies its lists may read put on the copy queue where
    /// they are not yet, its record round waited for and what rounds marked
    /// in the view heaps' images since sent or waited for, the slots that
    /// waited for textures made again and the held slots showing nothing
    /// whose copies its lead-ins fill made over them, the calls put on the
    /// queue in order, each behind the pass of the fed heap's lane promised
    /// to it where one was, the value signalled.
    fn send(self, host: &Host) {
        at(Stage::Views, self.value);
        let device = host.device();
        for (slot, address, size) in self.collected.views {
            let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                BufferLocation: address,
                SizeInBytes: size,
            };
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: slot };
            unsafe { device.CreateConstantBufferView(Some(&raw const description), handle) };
        }
        at(Stage::Feeding, self.value);
        let feeding = Instant::now();
        if crate::memory::feed::send_through(host, self.collected.fed) {
            tally(Count::FedMicros, feeding);
            COUNTS[Count::FedSends as usize].fetch_add(1, Ordering::Relaxed);
        }
        at(Stage::Round, self.value);
        let waiting = Instant::now();
        self.round.wait();
        tally(Count::RoundMicros, waiting);
        let promised = match self.collected.rounds {
            Some(noted) => crate::descriptor::heap_image::after_round(
                host,
                noted,
                self.collected.promised,
                false,
            ),
            None => self.collected.promised,
        };
        at(Stage::Slots, self.value);
        super::handoff::remake_slots_sending(host, &self.firsts);
        at(Stage::Lists, self.value);
        for put in &self.collected.puts {
            match put {
                Put::Lists(which, after, lists) => {
                    let own = self.value.saturating_sub(1);
                    host.queue_lists_needing((*which, Some(after.unwrap_or(own))), lists, promised);
                }
                Put::Signal(which, value) => {
                    if let Err(error) = host.signal_value_on(*which, *value) {
                        crate::failure::fail(&format!("a published submission's signal: {error}"));
                    }
                    signaled();
                }
            }
        }
        at(Stage::Signal, self.value);
        crate::output::keepalive::submitted();
        if let Err(error) = host.signal_value_on(self.queue, self.value) {
            crate::failure::fail(&format!("a published submission's signal: {error}"));
        }
    }
}

/// What the thread sending submissions apart does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// It waits for a submission to be published.
    Idle,
    /// It writes the constant views the steps on the card point at.
    Views,
    /// It puts the fed heap's copies the lists read on the copy queue.
    Feeding,
    /// It waits for the submission's record round.
    Round,
    /// It makes again the slots that waited for textures.
    Slots,
    /// It puts the lists on the queue.
    Lists,
    /// It signals the submission's value.
    Signal,
}

impl Stage {
    /// Every stage, in the order of their numbers.
    const ALL: [Self; 7] = [
        Self::Idle,
        Self::Views,
        Self::Feeding,
        Self::Round,
        Self::Slots,
        Self::Lists,
        Self::Signal,
    ];

    /// What the thread does at it, as a line tells it.
    const fn words(self) -> &'static str {
        match self {
            Self::Idle => "waits for a submission to send",
            Self::Views => "writes its constant views",
            Self::Feeding => "sends the fed heap's copies its lists read",
            Self::Round => "waits for its record round",
            Self::Slots => "makes again the slots that waited for textures",
            Self::Lists => "puts its lists on the queue",
            Self::Signal => "signals its value",
        }
    }
}

/// What the sending thread does, by its number among [`Stage::ALL`].
static STAGE: AtomicU8 = AtomicU8::new(0);

/// The value of the submission it sends; 0 while it waits for one.
static STAGE_VALUE: AtomicU64 = AtomicU64::new(0);

/// When it began what it does, in microseconds of the card waits' clock.
static STAGE_SINCE: AtomicU64 = AtomicU64::new(0);

/// Notes the sending thread at `stage` of the submission of `value`.
fn at(stage: Stage, value: u64) {
    STAGE_VALUE.store(value, Ordering::Relaxed);
    STAGE_SINCE.store(crate::card_waits::now_micros(), Ordering::Relaxed);
    STAGE.store(stage as u8, Ordering::Release);
}

/// The submissions sent apart as a wait for the card that stands long
/// tells them: those published, sent and waiting to be sent, by value, and
/// what the sending thread does, for which submission and for how long;
/// no lock waited for.
pub(crate) fn told() -> String {
    let sends = crate::card_waits::unless_busy(
        &SENDS,
        |sends| {
            let waiting: Vec<String> = sends
                .waiting
                .iter()
                .map(|sending| sending.value.to_string())
                .collect();
            let waiting = if waiting.is_empty() {
                String::from("none")
            } else {
                waiting.join(" ")
            };
            format!(
                "{} published, {} sent, waiting to be sent {waiting}",
                sends.published, sends.sent
            )
        },
        String::from("the sends' lock held"),
    );
    let stage = Stage::ALL
        .get(usize::from(STAGE.load(Ordering::Acquire)))
        .copied()
        .unwrap_or(Stage::Idle);
    let value = STAGE_VALUE.load(Ordering::Relaxed);
    let since = crate::card_waits::millis_since(STAGE_SINCE.load(Ordering::Relaxed));
    let of = if stage == Stage::Idle {
        String::new()
    } else {
        format!(", submission {value},")
    };
    format!(
        "{sends}; the sending thread {}{of} for {since} ms",
        stage.words()
    )
}

/// What the sender counts.
#[derive(Debug, Clone, Copy)]
enum Count {
    /// Submissions sent.
    Sent,
    /// Microseconds it worked.
    Micros,
    /// Microseconds of them it waited for record rounds.
    RoundMicros,
    /// Microseconds other submissions waited for it.
    WaitedMicros,
    /// Microseconds it sent the fed heap's copies submissions needed.
    FedMicros,
    /// Its sends of the fed heap's copies.
    FedSends,
}

/// What the sender counted since its last line, in the order of
/// [`Count`].
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// The submissions published and not yet sent, oldest first, how many
/// were published and how many sent.
#[derive(Debug)]
struct Sends {
    /// Those waiting for the sender.
    waiting: VecDeque<Sending>,
    /// Published so far.
    published: u64,
    /// Sent so far.
    sent: u64,
}

/// The sends.
static SENDS: Mutex<Sends> = Mutex::new(Sends {
    waiting: VecDeque::new(),
    published: 0,
    sent: 0,
});

/// Told when a submission is published or sent.
static MOVED: Condvar = Condvar::new();

/// Whether anything was ever published: until then nothing waits for the
/// sender and the sends are never locked.
static EVER: AtomicBool = AtomicBool::new(false);

/// Whether the sender's thread started.
static STARTED: OnceLock<bool> = OnceLock::new();

/// Adds the microseconds since `since` to what the sender counted of
/// `kind`.
fn tally(kind: Count, since: Instant) {
    let micros = u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX);
    COUNTS[kind as usize].fetch_add(micros, Ordering::Relaxed);
}

/// Whether submissions prepared on `host` now are sent apart: with
/// `RAVANA_SUBMIT_SPLIT`, flights on and the landing's fetches on a copy
/// queue of their own, which keeps them off the queue the published wait
/// to reach.
pub fn on(host: &Host) -> bool {
    SPLIT.on() && super::flights::on() && crate::memory::fetch::own_queue(host)
}

/// Begins collecting on this thread for a submission prepared on `host`
/// to be sent apart; false, collecting nothing, when they are not sent
/// apart or this thread collects already, as a submission prepared within
/// another is sent with it.
pub fn begin(host: &Host) -> bool {
    if !on(host) {
        return false;
    }
    COLLECTED.with_borrow_mut(|collected| {
        if collected.is_some() {
            return false;
        }
        *collected = Some(Collected::default());
        true
    })
}

/// Collects `lists` in place of putting them on the queue `which` behind
/// a wait for the other's submissions numbered up to `after`, or for none,
/// as Ravana's own work, when this thread collects; whether it did.
pub fn collect(which: HostQueue, after: Option<u64>, lists: &[Option<ID3D12CommandList>]) -> bool {
    COLLECTED.with_borrow_mut(|collected| {
        collected.as_mut().is_some_and(|collected| {
            collected
                .puts
                .push(Put::Lists(which, after, lists.to_vec()));
            true
        })
    })
}

/// Whether this thread collects.
pub fn collecting() -> bool {
    COLLECTED.with_borrow(Option::is_some)
}

/// Notes for the submission this thread collects for that the fed heap's
/// copies its lists may read were all cut before the one numbered
/// `needed`, for the sender to put on the copy queue ahead of them;
/// whether this thread collects.
pub fn collect_fed(needed: u64) -> bool {
    COLLECTED.with_borrow_mut(|collected| {
        collected.as_mut().is_some_and(|collected| {
            collected.fed = collected.fed.max(needed);
            true
        })
    })
}

/// Notes for the submission this thread collects for that `noted` rounds
/// had marked slots of the view heaps' images as it took its copies' pass,
/// the fewest noted for a submission prepared within it among them;
/// whether this thread collects.
pub fn collect_rounds(noted: u64) -> bool {
    COLLECTED.with_borrow_mut(|collected| {
        collected.as_mut().is_some_and(|collected| {
            collected.rounds = Some(collected.rounds.map_or(noted, |held| held.min(noted)));
            true
        })
    })
}

/// Notes for the submission this thread collects for that its lists wait
/// on the card for the pass of the fed heap's lane of `value`, the highest
/// noted for a submission prepared within it among them; whether this
/// thread collects.
pub fn collect_promised(value: u64) -> bool {
    COLLECTED.with_borrow_mut(|collected| {
        collected.as_mut().is_some_and(|collected| {
            collected.promised = Some(collected.promised.unwrap_or(0).max(value));
            true
        })
    })
}

/// Collects the signal of `value` on the queue `which`, taken under the
/// host's submission lock for a submission prepared within the one this
/// thread collects for, so it goes after the lists collected before it;
/// every other submission waits for it as for one published. Called under
/// that lock.
pub fn collect_signal(value: u64, which: HostQueue) {
    COLLECTED.with_borrow_mut(|collected| {
        if let Some(collected) = collected.as_mut() {
            collected.puts.push(Put::Signal(which, value));
            collected.signals += 1;
        }
    });
    SENDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .published += 1;
    EVER.store(true, Ordering::Release);
}

/// Collects the constant view of `size` bytes at card address `address`
/// for the slot at processor handle `slot`, for the sender to write, when
/// this thread collects and `RAVANA_OFF_LINE` is on; whether it did.
pub fn collect_view(slot: usize, address: u64, size: u32) -> bool {
    OFF_LINE.on()
        && COLLECTED.with_borrow_mut(|collected| {
            collected.as_mut().is_some_and(|collected| {
                collected.views.push((slot, address, size));
                true
            })
        })
}

/// What this thread collected, collecting no more.
pub fn finish() -> Collected {
    COLLECTED.with_borrow_mut(Option::take).unwrap_or_default()
}

/// Whether a submission to the queue from this thread waits for the
/// published ones to be sent first: not on the sender, and not while none
/// waits but the signals this thread collected, which go out only once it
/// publishes.
pub fn must_wait() -> bool {
    if SENDER.get() || !EVER.load(Ordering::Acquire) {
        return false;
    }
    let own = COLLECTED
        .with_borrow(|collected| collected.as_ref().map_or(0, |collected| collected.signals));
    let sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    sends.published - sends.sent > own
}

/// Waits until every submission published so far is sent, but the
/// signals this thread collected, the wait counted.
pub fn wait_sent() {
    if !EVER.load(Ordering::Acquire) {
        return;
    }
    let own = COLLECTED
        .with_borrow(|collected| collected.as_ref().map_or(0, |collected| collected.signals));
    let started = Instant::now();
    let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    while sends.published - sends.sent > own {
        sends = MOVED.wait(sends).unwrap_or_else(PoisonError::into_inner);
    }
    drop(sends);
    tally(Count::WaitedMicros, started);
}

/// Counts one value signalled by the sender, those waiting told.
fn signaled() {
    SENDS.lock().unwrap_or_else(PoisonError::into_inner).sent += 1;
    MOVED.notify_all();
}

/// Hands `sending` to the sender, its thread started the first time;
/// called under the host's submission lock.
pub fn push(sending: Sending) {
    if !*STARTED.get_or_init(start) {
        crate::failure::fail("no thread to send prepared submissions (RAVANA_SUBMIT_SPLIT)");
    }
    let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    sends.waiting.push_back(sending);
    sends.published += 1;
    EVER.store(true, Ordering::Release);
    drop(sends);
    MOVED.notify_all();
}

/// Starts the sender's thread, said; whether it started.
fn start() -> bool {
    let started = std::thread::Builder::new()
        .name(String::from("ravana-send"))
        .spawn(serve)
        .is_ok();
    if started {
        crate::output::meter::add_speaker(speak);
        tracing::info!(target: "host", "submissions are sent by a thread of their own, the next prepared meanwhile (RAVANA_SUBMIT_SPLIT)");
    }
    started
}

/// The sender's life: each published submission sent in order, on the
/// process's host; a panic ends the run, as a published submission is sent
/// or the host fails.
fn serve() {
    SENDER.set(true);
    ravana_watch::place_helper();
    let Some(host) = crate::host::made() else {
        return;
    };
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        loop {
            let sending = {
                let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(sending) = sends.waiting.pop_front() {
                        break sending;
                    }
                    sends = MOVED.wait(sends).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let working = Instant::now();
            sending.send(host);
            at(Stage::Idle, 0);
            tally(Count::Micros, working);
            COUNTS[Count::Sent as usize].fetch_add(1, Ordering::Relaxed);
            signaled();
        }
    }));
    if ended.is_err() {
        crate::failure::fail(
            "the thread that sends prepared submissions panicked (RAVANA_SUBMIT_SPLIT)",
        );
    }
}

/// The submissions sent so far.
#[cfg(test)]
pub fn sent() -> u64 {
    SENDS.lock().unwrap_or_else(PoisonError::into_inner).sent
}

/// Tells, a frame over `frames`, what the sender did: submissions sent,
/// the milliseconds it worked and of them waited for record rounds and
/// sent the fed heap's copies with its sends of them, and the milliseconds
/// other submissions waited for it; nothing when it sent nothing.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [sent, micros, rounds, waited, fed, fed_sends] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if sent == 0 && waited == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    let ms = |micros: u64| format!("{:.1}", micros as f64 / 1_000.0 / frames);
    tracing::info!(target: "host", sent = format!("{:.1}", sent as f64 / frames), working_ms = ms(micros), rounds_ms = ms(rounds), fed_ms = ms(fed), fed_sends = format!("{:.1}", fed_sends as f64 / frames), waited_for_ms = ms(waited), "submissions sent apart per frame (RAVANA_SUBMIT_SPLIT), and of their work the fed heap's copies they sent (RAVANA_FEED_SENT_APART)");
}
