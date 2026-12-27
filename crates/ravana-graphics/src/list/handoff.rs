//! Handing title lists to a queue: each list's PC side is taken out and a
//! fresh one, left open for the title's next reset, put in its place. A
//! list cut at its waits gives its parts in order, the waits before each;
//! submitted lists become runs of PC lists done in order, each part
//! behind the waits gathered before it. At submission each list does what
//! it asked of title memory and gets a lead-in list with the uploads that
//! are due and the moves of the copies it names, and what it did to the
//! book of ray-tracing structures is sent, in the order the lists go to
//! the queue (`structures::book`). A run done gives its
//! lists' writes when they have run, its upload memory back, and its PC
//! lists to the pool. With `RAVANA_THIN` a submission's lists give their
//! PC sides from their streams, once the calls before it are applied, into
//! what the submission gathers, which the line holds until they have.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12Resource};

use super::beside::Reach;
use super::fills_after::behind::InFront;
use super::flights::{Reached, Why};
use super::host::{HostList, Noted, Step};
use super::object::{List, ListState};
use super::pending::Phase;
use super::upload::{self, Blocks};
use super::wait::ValueWait;
use crate::descriptor::aside::Ticket;
use crate::host::{Host, HostQueue};
use crate::object::Object;
use crate::output::card_times::Program;
use crate::output::costs::{self, Cost, Part};
use crate::resource::copies::{self, PcTexture, Staged};

/// The turn of submissions: one runs at a time, from its lists' steps to
/// the write-back after them, spec 03 3.7.
static SUBMITTING: Mutex<()> = Mutex::new(());

thread_local! {
    /// Whether this thread is inside a submission already.
    static INSIDE: Cell<bool> = const { Cell::new(false) };

    /// The record round the submission the line runs next on this thread
    /// needs, its mark, `RAVANA_HEAP_SYNC_AT_SUBMIT`; 0 for none known.
    static MARK: Cell<u64> = const { Cell::new(0) };
}

/// The line is about to run on this thread a submission that needs record
/// round `mark`, taken as the title submitted it.
pub fn give_mark(mark: u64) {
    MARK.with(|kept| kept.set(mark));
}

/// The round a submission that waited for flights to land waits for: one
/// asked now, in place of `early`, as what it reads may have been written
/// since that was asked.
fn after_waiting(early: Option<Ticket>) -> Option<Ticket> {
    let Some(fresh) = crate::descriptor::aside::ask_early() else {
        return early;
    };
    Some(match early {
        Some(early) => early.superseded(fresh),
        None => fresh,
    })
}

/// Whether a submission whose steps the card cannot take waits for the
/// flights its processor steps reach list by list, just before each list's
/// steps, and for those its uploads and snapshots reach just before its
/// lead-ins, rather than for all of them before any step:
/// `RAVANA_LATE_READ_WAIT`, on unless 0.
static LATE_READ_WAIT: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_LATE_READ_WAIT",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// A part of a take copied into another copy refreshed over it: the copy
/// refreshed and where in it, the take's copy and where in it, and the
/// bytes.
type Overlay = (
    Arc<crate::memory::copy::Copy>,
    u64,
    Arc<crate::memory::copy::Copy>,
    u64,
    u64,
);

/// Since its line last spoke, the microseconds each part of clearing the
/// way took: the staging room and the levels settled, the refreshes looked
/// at against the card's copies with the flights waited for there, the
/// reach worked out, what flights or the card alone hold looked at, and
/// the steps on the card planned and recorded.
static CLEARING: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Whether the clearing's line was given to the meter.
static CLEARING_SPEAKING: AtomicBool = AtomicBool::new(false);

/// Adds the times of the parts of a submission's clearing, in
/// [`CLEARING`]'s order.
fn clearing_spent(parts: [std::time::Duration; 5]) {
    if !CLEARING_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_clearing);
    }
    for (total, part) in CLEARING.iter().zip(parts) {
        total.fetch_add(
            u64::try_from(part.as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
}

/// Tells once a meter second, a frame of `frames`, the milliseconds each
/// part of clearing the way took, waits for flights within them included,
/// when any did.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds are far below 2^52"
)]
fn speak_clearing(frames: u64, _long: bool) {
    let spent: [u64; 5] = std::array::from_fn(|at| CLEARING[at].swap(0, Ordering::Relaxed));
    if spent.iter().all(|&micros| micros == 0) {
        return;
    }
    let ms = |at: usize| format!("{:.1}", spent[at] as f64 / frames.max(1) as f64 / 1000.0);
    tracing::info!(target: "host", room_and_levels_ms = ms(0), card_copies_ms = ms(1), reach_ms = ms(2), touches_ms = ms(3), steps_ms = ms(4), "clearing the way, a frame, waits for flights within included: the staging room and the levels settled, the refreshes against the card's copies, the reach, what flights or the card alone hold, and the steps on the card planned and recorded");
}

/// Lead-in counters since the line last spoke. In order: microseconds
/// staging uploads, microseconds recording lists, lead-in lists made,
/// lists that could have had one, uploads to stage, uploads answered by
/// one batched write-log query, lead-ins joined into a shared list,
/// state-only lists left out, lists queued, queue calls, lead-ins that
/// started a new shared list, then staging: microseconds asking the write
/// log in one batch, microseconds of the wide round, checks on the wide
/// helpers, their summed microseconds, the longest check, and microseconds
/// staging the uploads that may wait; last, the state-only lists whose
/// lead-ins were left out with them.
static LEAD_INS: [AtomicU64; 18] = [const { AtomicU64::new(0) }; 18];

/// Whether the lead-ins' line was given to the meter.
static LEAD_INS_SPEAKING: AtomicBool = AtomicBool::new(false);

/// Adds one submission's lead-in counts. `(staging, recording)` is the
/// time spent. `(made, lists, joined)` counts the lead-in lists made, the
/// lists that could have had one, and the lead-ins joined into a shared
/// list. `again` counts the lead-ins that started a new shared list.
fn lead_ins_spent(
    (staging, recording): (std::time::Duration, std::time::Duration),
    (made, lists, joined): (usize, usize, usize),
    again: usize,
) {
    if !LEAD_INS_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_lead_ins);
    }
    let micros = |spent: std::time::Duration| u64::try_from(spent.as_micros()).unwrap_or(u64::MAX);
    LEAD_INS[0].fetch_add(micros(staging), Ordering::Relaxed);
    LEAD_INS[1].fetch_add(micros(recording), Ordering::Relaxed);
    LEAD_INS[2].fetch_add(u64::try_from(made).unwrap_or(0), Ordering::Relaxed);
    LEAD_INS[3].fetch_add(u64::try_from(lists).unwrap_or(0), Ordering::Relaxed);
    LEAD_INS[6].fetch_add(u64::try_from(joined).unwrap_or(0), Ordering::Relaxed);
    LEAD_INS[10].fetch_add(u64::try_from(again).unwrap_or(0), Ordering::Relaxed);
    #[cfg(test)]
    LAST_LEAD_INS.with(|last| last.set((made, lists, joined)));
    #[cfg(test)]
    LAST_AGAIN.with(|last| last.set(again));
}

#[cfg(test)]
thread_local! {
    /// The lead-ins of the last submission this thread ran, as
    /// [`lead_ins_spent`] takes them.
    static LAST_LEAD_INS: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };

    /// The lists the last submission this thread ran left out of its queue
    /// call as they recorded nothing but state.
    static LAST_STATE_ONLY: Cell<usize> = const { Cell::new(0) };

    /// The lead-ins of the last submission this thread ran that started a
    /// new shared list.
    static LAST_AGAIN: Cell<usize> = const { Cell::new(0) };
}

/// The lead-ins of the last submission this thread ran that started a new
/// shared list.
#[cfg(test)]
pub(crate) fn last_again() -> usize {
    LAST_AGAIN.with(Cell::get)
}

/// Adds `count` lists a submission left out of its queue call as they
/// recorded nothing but state, `unled` of them with their lead-ins.
fn state_only_left_out(count: usize, unled: usize) {
    LEAD_INS[7].fetch_add(u64::try_from(count).unwrap_or(0), Ordering::Relaxed);
    LEAD_INS[17].fetch_add(u64::try_from(unled).unwrap_or(0), Ordering::Relaxed);
    #[cfg(test)]
    LAST_STATE_ONLY.with(|last| last.set(count));
}

/// The lists the last submission this thread ran left out of its queue
/// call as they recorded nothing but state.
#[cfg(test)]
pub(crate) fn last_state_only() -> usize {
    LAST_STATE_ONLY.with(Cell::get)
}

/// The lead-in lists made, the lists that might have had one and those
/// whose lead-in went into the one their part shares, of the last
/// submission this thread ran.
#[cfg(test)]
pub(crate) fn last_lead_ins() -> (usize, usize, usize) {
    LAST_LEAD_INS.with(Cell::get)
}

/// Adds a submission's `uploads` to stage and of them those whose title
/// memory one batched question to the write log answered for, `batched`.
fn staging_asked(uploads: usize, batched: usize) {
    LEAD_INS[4].fetch_add(u64::try_from(uploads).unwrap_or(0), Ordering::Relaxed);
    LEAD_INS[5].fetch_add(u64::try_from(batched).unwrap_or(0), Ordering::Relaxed);
}

/// Adds the microseconds since `since` to lead-in counter `at`.
fn lead_in_time(at: usize, since: Instant) {
    let micros = u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX);
    if let Some(counter) = LEAD_INS.get(at) {
        counter.fetch_add(micros, Ordering::Relaxed);
    }
}

/// Counts one staging check on a wide helper that took `micros`.
fn wide_check_counted(micros: u64) {
    LEAD_INS[13].fetch_add(1, Ordering::Relaxed);
    LEAD_INS[14].fetch_add(micros, Ordering::Relaxed);
    LEAD_INS[15].fetch_max(micros, Ordering::Relaxed);
}

/// Counts one queue call of a submission and the `lists` it queued.
fn queue_call_counted(lists: usize) {
    LEAD_INS[8].fetch_add(u64::try_from(lists).unwrap_or(0), Ordering::Relaxed);
    LEAD_INS[9].fetch_add(1, Ordering::Relaxed);
}

/// Logs the lead-in counters once per meter second, per frame of
/// `frames`, when there were any. The longest staging check is the
/// longest of the second. Sends the queued lists, the queue calls and the
/// staging figures to the overlay while it shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak_lead_ins(frames: u64, _long: bool) {
    let counts: [u64; 18] = std::array::from_fn(|at| LEAD_INS[at].swap(0, Ordering::Relaxed));
    if counts[3] == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    let each = |at: usize| counts[at] as f64 / frames;
    crate::output::overlay::queued_second(each(8), each(2), each(9));
    let longest = counts[15] as f64 / 1000.0;
    crate::output::overlay::staging_second(each(0) / 1000.0, each(13), longest);
    let ms = |at: usize| format!("{:.1}", each(at) / 1000.0);
    let per = |at: usize| format!("{:.1}", each(at));
    tracing::info!(target: "host", staging_ms = ms(0), recording_ms = ms(1), made = per(2), lists = per(3), uploads = per(4), batched = per(5), joined = per(6), state_only = per(7), state_unled = per(17), queued = per(8), queue_calls = per(9), again = per(10), batch_ms = ms(11), wide_ms = ms(12), checks = per(13), check_ms = ms(14), longest_check_ms = format!("{longest:.1}"), waiting_ms = ms(16), "lead-ins per frame: staging and recording time, lead-in lists made, lists that could have had one, uploads, uploads answered by one batched write-log query, lead-ins joined into a shared list, state-only lists left out and of them those whose lead-ins were left out too (RAVANA_STATE_LEAD_INS_OUT), lists queued (title lists, lead-ins and Ravana's own lists), queue calls, lead-ins that started a new shared list (RAVANA_LEAD_INS_AGAIN), and staging: the batched write-log query, the wide round, its checks with their summed and longest time (longest in the second), and the uploads that may wait");
}

/// Queues `lists` on `host`'s queue `which` after `after`, like
/// [`Host::queue_lists_on`], and counts the call and its lists.
fn queue_counted(
    host: &Host,
    which: HostQueue,
    after: Option<u64>,
    lists: &[Option<ID3D12CommandList>],
) {
    host.queue_lists_on(which, after, lists);
    queue_call_counted(lists.len());
}

/// Since its line last spoke, the microseconds the rest of the landings
/// took: the lead-ins recycled, the steps done on the card and the lists
/// spent, the upload memory given back, and the lists recycled.
static REST: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether the rest's line was given to the meter.
static REST_SPEAKING: AtomicBool = AtomicBool::new(false);

/// Adds the times of the parts of a landing's rest, in [`REST`]'s order.
fn rest_spent(parts: [std::time::Duration; 4]) {
    if !REST_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_rest);
    }
    for (total, part) in REST.iter().zip(parts) {
        total.fetch_add(
            u64::try_from(part.as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
}

/// Tells once a meter second, a frame of `frames`, the milliseconds each
/// part of the landings' rest took, when any did.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds are far below 2^52"
)]
fn speak_rest(frames: u64, _long: bool) {
    let spent: [u64; 4] = std::array::from_fn(|at| REST[at].swap(0, Ordering::Relaxed));
    if spent.iter().all(|&micros| micros == 0) {
        return;
    }
    let ms = |at: usize| format!("{:.1}", spent[at] as f64 / frames.max(1) as f64 / 1000.0);
    tracing::info!(target: "host", leads_ms = ms(0), steps_and_spent_ms = ms(1), uploads_ms = ms(2), lists_ms = ms(3), "the rest of the landings, a frame: the lead-ins recycled, the steps done on the card and the lists spent, the upload memory given back, and the lists recycled");
}

/// The pieces of what goes ahead of a submission's lists, timed for their
/// line, in its order.
#[derive(Debug, Clone, Copy)]
enum Ahead {
    /// Each list's budget of clamps.
    Clamps = 0,
    /// The buffer objects its lists used under open locks taken.
    OpenUses = 1,
    /// The buffer objects' uploads sent, or their sweep alone where the
    /// sender sends them.
    Objects = 2,
    /// The fed heap's copies sent, or the sender's next pass promised.
    Feed = 3,
    /// The streamed buffers' allotments' bytes sent.
    Allotments = 4,
    /// The texture registry's drain.
    Registry = 5,
    /// The streamed levels' tokens' drain.
    Tokens = 6,
    /// What the lists did to the book of ray-tracing structures sent.
    Structures = 7,
    /// The uploads of the buffer objects' write locks' closes made so far
    /// taken or waited for.
    Closes = 8,
}

/// How many pieces [`AHEAD`] times.
const AHEADS: usize = 9;

/// Since its line last spoke, the microseconds each piece of what goes
/// ahead of a submission's lists took.
static AHEAD: [AtomicU64; AHEADS] = [const { AtomicU64::new(0) }; AHEADS];

/// Whether the buffer objects the lists of a preparation used under open
/// locks are taken once each for all of them: `RAVANA_OPEN_USES_ONCE`,
/// on unless 0. Every list of a preparation goes to the card after what
/// goes ahead of them all, so one take of an object's bytes serves each.
static OPEN_USES_ONCE: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_OPEN_USES_ONCE",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Since the ahead line last spoke: the uses of a buffer object under an
/// open lock by a list of a preparation whose object another list of it
/// used already.
static OPEN_REPEATS: AtomicU64 = AtomicU64::new(0);

/// What `uses` names, each once in the order first named, by the address
/// it names, and how many namings repeat one before: the buffer objects a
/// preparation's lists used under open locks, to be taken once each.
pub(crate) fn once_each<'a, T: 'a>(
    uses: impl IntoIterator<Item = &'a Arc<T>>,
) -> (Vec<Arc<T>>, u64) {
    let mut once: Vec<Arc<T>> = Vec::new();
    let mut repeats = 0;
    for used in uses {
        if once.iter().any(|known| Arc::ptr_eq(known, used)) {
            repeats += 1;
        } else {
            once.push(Arc::clone(used));
        }
    }
    (once, repeats)
}

/// Whether the line was given to the meter.
static AHEAD_SPEAKING: AtomicBool = AtomicBool::new(false);

/// Waits for `round`, then has what rounds marked in the view heaps'
/// images since `noted` sent on `host` before the lists of the submission
/// prepared here, its time counted with the round's wait.
fn round_then_images(host: &Host, round: Ticket, noted: u64) {
    round.wait();
    crate::descriptor::heap_image::after_round(host, noted, None, true);
}

/// Runs `work`, its time counted as `piece` of what goes ahead of a
/// submission's lists; what it gives.
fn timed_ahead<T>(piece: Ahead, work: impl FnOnce() -> T) -> T {
    if !AHEAD_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_ahead);
    }
    let started = Instant::now();
    let result = work();
    let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    AHEAD[piece as usize].fetch_add(micros, Ordering::Relaxed);
    match piece {
        Ahead::Tokens => ravana_core::held::add(ravana_core::held::Held::TokenDrains, micros),
        Ahead::Allotments => ravana_core::held::add(ravana_core::held::Held::Allotments, micros),
        _ => {}
    }
    result
}

/// Tells once a meter second, a frame of `frames`, the milliseconds each
/// piece of what goes ahead of a submission's lists took, when any did,
/// with the parts of the objects' and the fed heap's sends spent waiting
/// for bytes other threads were still taking and of the fed heap's for a
/// sender pass that had the turn of sends, besides the same wait of the
/// fed heap's every other send and pass, the allotments' split into the
/// waits for their lock and for bytes other threads were still taking, the
/// tile mappings worked out and the send, the uses under open locks that
/// repeated an object another list of the same preparation used, the
/// sender's passes that sent anything in the second and the milliseconds a
/// frame its passes took; the objects' and the fed heap's handed to
/// Ravana's panels too while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds are far below 2^52"
)]
fn speak_ahead(frames: u64, _long: bool) {
    let spent: [u64; AHEADS] = std::array::from_fn(|at| AHEAD[at].swap(0, Ordering::Relaxed));
    let millis = |piece: Ahead| spent[piece as usize] as f64 / frames.max(1) as f64 / 1000.0;
    crate::output::overlay::sends_second(millis(Ahead::Objects), millis(Ahead::Feed));
    if spent.iter().all(|&micros| micros == 0) {
        return;
    }
    let ms = |piece: Ahead| {
        format!(
            "{:.1}",
            spent[piece as usize] as f64 / frames.max(1) as f64 / 1000.0
        )
    };
    let waited = |micros: u64| format!("{:.1}", micros as f64 / frames.max(1) as f64 / 1000.0);
    let objects_waited = waited(crate::memory::uploaded::waited_micros());
    let feed_waited = waited(crate::memory::feed::waited_micros());
    let feed_others_waited = waited(crate::memory::feed::others_waited_micros());
    let feed_turn = waited(crate::memory::feed::turn_waited_micros());
    let [
        allotments_lock,
        allotments_waited,
        allotments_mapped,
        allotments_sent,
    ] = crate::memory::allotted::split_micros_taken().map(waited);
    let open_repeats = format!(
        "{:.1}",
        OPEN_REPEATS.swap(0, Ordering::Relaxed) as f64 / frames.max(1) as f64
    );
    let early_passes = crate::memory::sender::passes_taken();
    let early_ms = waited(crate::memory::sender::pass_micros_taken());
    let aside = crate::memory::sender::aside();
    tracing::info!(target: "host", aside, clamps_ms = ms(Ahead::Clamps), open_uses_ms = ms(Ahead::OpenUses), open_repeats = %open_repeats, objects_ms = ms(Ahead::Objects), objects_waited_ms = %objects_waited, feed_ms = ms(Ahead::Feed), feed_waited_ms = %feed_waited, feed_turn_ms = %feed_turn, feed_others_waited_ms = %feed_others_waited, allotments_ms = ms(Ahead::Allotments), allotments_lock_ms = %allotments_lock, allotments_waited_ms = %allotments_waited, allotments_mapped_ms = %allotments_mapped, allotments_sent_ms = %allotments_sent, registry_ms = ms(Ahead::Registry), tokens_ms = ms(Ahead::Tokens), structures_ms = ms(Ahead::Structures), closes_ms = ms(Ahead::Closes), early_passes, early_ms = %early_ms, "what goes ahead of a submission's lists, a frame: the clamps' budgets, the buffer objects used under open locks taken and of those uses the ones repeating an object another list of the same preparation used, the objects' uploads and of them the wait for bytes other threads were taking, the fed heap's copies, or where the submission is sent apart the pass of their lane promised to it or made for it (RAVANA_FEED_PROMISED) or how far their cuts reach (RAVANA_FEED_SENT_APART), and of them the same wait and the wait for the turn of sends a sender pass held, and the same wait of the fed heap's every other send and pass, the sender's, the sending thread's and those made before a wait for the card, the submitting thread's waits for flights among them, and the allotments' bytes sent, those the sender's passes did not send between submissions (RAVANA_ALLOTMENTS_EARLY), and of them the wait for the allotments' lock, the wait for bytes other threads were taking, the tile mappings worked out and the send, the texture registry's and the streamed levels' drains, and what the lists did to the book of ray-tracing structures sent with their top levels' tables filled, and the buffer objects' closes made so far that helpers had not taken, taken or waited for (RAVANA_CLOSES_ASIDE); and the sender's passes between submissions that sent anything, in the second, and the milliseconds a frame all its passes took; with the sender doing all of the sending (RAVANA_SENDS_ASIDE), the objects' sweep alone, its pass promised in the fed heap's place, the waits its own and no allotments");
}

/// The fed heap's copies ahead of a submission's lists on `host`: where
/// it is sent apart and the fed heap's passes are promised to submissions
/// (`RAVANA_FEED_PROMISED`), the value of the pass its lists wait for on
/// the card noted for the thread that sends it, the pass promised or made
/// here, [`crate::memory::feed::promised_for`], but while
/// `RAVANA_RACED_CONSTANTS=1` takes the constants' bytes as a submission's
/// own send goes; else where sent apart how far the cuts reach noted for
/// that thread, which puts them on the copy queue ahead of its lists
/// (`RAVANA_FEED_SENT_APART`); else sent now. Whether any went now.
fn send_fed(host: &Host) -> bool {
    if super::send::collecting() {
        if crate::memory::sender::promised() && !crate::list::raced::on() {
            super::send::collect_promised(crate::memory::feed::promised_for(host));
            return false;
        }
        if crate::memory::feed::sent_apart()
            && super::send::collect_fed(crate::memory::feed::cut_until())
        {
            return false;
        }
    }
    crate::memory::feed::send(host)
}

/// Sends what goes up ahead of a submission's lead-ins on `host`, the
/// sender started at the first: the buffer
/// objects' uploads, the fed heap's copies, or where the submission is
/// sent apart how far their cuts reach ([`send_fed`]), the streamed
/// buffers' allotments' bytes, the texture registry's drain
/// and the tokens' drain, each timed for its line; the registry's drain
/// list, when it copies anything, and the tokens' drain. Where the sender
/// does all of the sending, the objects' sweep alone, and the sender's
/// next pass promised and asked for in place of the fed heap's copies.
fn send_ahead(host: &Host) -> (Option<HostList>, Option<crate::resource::tokens::Drained>) {
    crate::memory::sender::start();
    if crate::memory::sender::aside() {
        timed_ahead(Ahead::Objects, crate::memory::uploaded::ahead);
        timed_ahead(Ahead::Feed, || crate::memory::sender::promise(host));
    } else {
        timed_ahead(Ahead::Objects, || crate::memory::uploaded::send(host));
        timed_ahead(Ahead::Feed, || send_fed(host));
        timed_ahead(Ahead::Allotments, || crate::memory::allotted::send(host));
    }
    let registry = timed_ahead(Ahead::Registry, || {
        crate::resource::events::placing::drain(host)
    });
    (
        registry,
        timed_ahead(Ahead::Tokens, || {
            let started = Instant::now();
            let sent = crate::resource::tokens::send(host);
            crate::output::frame_records::add(
                crate::output::frame_records::Event::Drain,
                started.elapsed(),
            );
            sent
        }),
    )
}

#[cfg(test)]
/// Whether the tests leave read waits to the lists whatever the switch
/// says.
pub(crate) static LATE_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether read waits are left to the lists: `RAVANA_LATE_READ_WAIT`, or
/// a test that turned it on.
fn late_read_wait() -> bool {
    #[cfg(test)]
    if LATE_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    LATE_READ_WAIT.on()
}

/// Whether a list named twice whose second naming was dropped was said.
static DROPPED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a lead-in list that could not be made was said.
static LEAD_REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the lead-ins of a part of a submission go into one list in
/// front of the part where the order lets them: `RAVANA_JOIN_LEAD_INS`, on
/// unless 0.
static JOIN_LEAD_INS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_JOIN_LEAD_INS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether the flights count only the lists a submission queued against
/// the most lists in the air, leaving out state-only lists that never go
/// to the queue. `RAVANA_CAP_QUEUED_LISTS`, on unless 0.
static CAP_QUEUED_LISTS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_CAP_QUEUED_LISTS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether a lead-in that cannot join the shared lead-in starts a new
/// shared list in front of its own list. Later lead-ins can join that
/// list. `RAVANA_LEAD_INS_AGAIN`, on unless 0.
static LEAD_INS_AGAIN: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_LEAD_INS_AGAIN",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether the lead-ins joined go into one list in front of the whole
/// submission, all its parts' together, rather than one in front of each
/// part: `RAVANA_LEAD_INS_WHOLE`, on unless 0.
static LEAD_INS_WHOLE: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_LEAD_INS_WHOLE",
    ravana_core::switches::Rule::OnUnlessZero,
);

#[cfg(test)]
thread_local! {
    /// A test's word on joining lead-ins across a submission's parts, for
    /// its own thread alone; none as the switch says.
    pub(crate) static WHOLE_TESTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether the lead-ins joined go into one list in front of the whole
/// submission, `RAVANA_LEAD_INS_WHOLE`, a test's word first.
fn lead_ins_whole() -> bool {
    #[cfg(test)]
    if let Some(whole) = WHOLE_TESTED.with(Cell::get) {
        return whole;
    }
    LEAD_INS_WHOLE.on()
}

/// Whether a list that recorded nothing but state stays out of its
/// submission's queue call, as it does nothing on the card:
/// `RAVANA_STATE_LISTS_OUT`, on unless 0.
static STATE_LISTS_OUT: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_STATE_LISTS_OUT",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether such a list's lead-in stays out with it where it would only
/// move copies, `RAVANA_STATE_LEAD_INS_OUT`, on unless 0: the list never
/// runs, and the copies stay as the lists before left them, and the
/// lead-ins of the lists after it join the shared lead-in as though it
/// named none. A lead-in that makes a transition of the title's own stays
/// in, [`HostList::leads_title_moves`]: a list holding only the title's
/// transitions is one of state alone, and only its lead-in moves the
/// copies they name.
static STATE_LEAD_INS_OUT: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_STATE_LEAD_INS_OUT",
    ravana_core::switches::Rule::OnUnlessZero,
);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on leaving out the lead-ins
    /// of lists of state alone: none as `RAVANA_STATE_LEAD_INS_OUT` says.
    pub(crate) static STATE_LEAD_INS_TESTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether the lead-in of a list of state alone left out of its queue call
/// stays out with it: `RAVANA_STATE_LEAD_INS_OUT`, a test's word first.
fn state_lead_ins_out() -> bool {
    #[cfg(test)]
    if let Some(out) = STATE_LEAD_INS_TESTED.with(Cell::get) {
        return out;
    }
    STATE_LEAD_INS_OUT.on()
}

/// A list's PC side taken out for a submission: the PC list and the
/// upload memory its commands read.
#[derive(Debug)]
pub struct Side {
    /// The PC list, closed.
    pub host: HostList,
    /// The upload memory it reads, given back once it has run.
    pub uploads: Vec<Blocks>,
}

/// PC lists to run in an order, a list named twice running twice.
#[derive(Debug, Default)]
pub struct Run {
    /// The sides.
    pub sides: Vec<Side>,
    /// The order they run in, by index.
    pub order: Vec<usize>,
}

impl Run {
    /// Whether nothing is to run.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Hands the uploads its lists ask, each copy once, to be read ahead
    /// of its lead-ins where their copies hold a picture, as
    /// `crate::resource::ahead::read_asked` says.
    pub fn read_uploads_ahead(&self) {
        let mut seen = HashSet::new();
        for upload in self.sides.iter().flat_map(|side| side.host.uploads()) {
            if seen.insert(upload.copy.serial()) {
                crate::resource::ahead::read_asked(upload);
            }
        }
    }

    /// The card's nanoseconds its lists' ray-tracing structure work is
    /// estimated to take, and whether any of it holds an item that goes to
    /// the card only alone.
    pub fn structure_work(&self) -> (u64, bool) {
        self.sides
            .iter()
            .map(|side| side.host.structure_work())
            .fold((0, false), |(nanos, alone), (more, one)| {
                (nanos.saturating_add(more), alone || one)
            })
    }

    /// Notes on every list `went`, the write log's stamp of the last wait of
    /// their queue's that went before the line took them, which an answer
    /// asked ahead must have begun after to stand for them.
    pub fn waits_went(&mut self, went: u64) {
        for side in &mut self.sides {
            side.host.waits_went(went);
        }
    }

    /// Notes the game's queue at `queue` as the one its lists are sent on,
    /// for the card's time by queue; nothing while the card's time is not
    /// stamped.
    pub fn sent_on(&mut self, queue: usize) {
        if !crate::output::card_times::on() {
            return;
        }
        for side in &mut self.sides {
            side.host.sent_on(queue);
        }
    }

    /// The game's queue its lists were noted as sent on, 0 for none.
    fn sent_queue(&self) -> usize {
        self.sides
            .iter()
            .map(|side| side.host.sent_queue())
            .find(|&queue| queue != 0)
            .unwrap_or(0)
    }

    /// Notes the game's queue its lists were sent on for `lists`, Ravana's
    /// own sent for them; nothing while the card's time is not stamped.
    fn sent_with(&self, lists: &mut [HostList]) {
        if !crate::output::card_times::on() {
            return;
        }
        let queue = self.sent_queue();
        for list in lists {
            list.sent_on(queue);
        }
    }

    /// Runs the lists in order on `host`'s queue and waits for them: what
    /// heap buffer passes begun at their binds as jobs found is asked of
    /// them first, each job waited for while it runs; a
    /// round over the title's own writes into its placed descriptor heaps
    /// is asked as the submission comes, and runs aside while it waits its
    /// turn; the write log is asked once about everything the lists bring
    /// up to date, spec 01 3.22's submission query, which stands while they
    /// do; each first does what it asked of title memory, a fresh round
    /// asked only where those copies wrote a placed heap's memory; once the
    /// sends are taken, the steps done on the card go on the queue, what
    /// the copies the card does at their place put
    /// into title memory goes to what their copies are compared with after
    /// the lists, and the round is waited for before the lists run, each
    /// behind its lead-in, with the card clock's stamps in front of them
    /// and behind their compare when `RAVANA_CARD_STAMPS` is 1; what
    /// shaders wrote is brought back after them;
    /// then each does the writes it deferred, gives its upload memory back
    /// and goes to the pool, and the slots of copies grown copies replaced
    /// are made again once those are filled, rounds kept off meanwhile.
    /// A signal or event the card refuses is logged and the submission goes
    /// on, as nothing waits for it then.
    pub fn run(self, host: &Host) {
        self.run_parts(host, &[]);
    }

    /// Runs the lists as [`Run::run`] does, submissions prepared together
    /// as one, spec 03's joined parts: another begins at each place of
    /// `order` in `parts`, and each part's lists go to the queue in a call
    /// of their own, in order; the round waited for is the one the line's
    /// mark for them names, the highest of the parts'.
    pub fn run_parts(mut self, host: &Host, parts: &[usize]) {
        self.take_pass_finds();
        let mark = MARK.with(|mark| mark.replace(0));
        let early =
            crate::descriptor::aside::after(mark).or_else(crate::descriptor::aside::ask_early);
        if INSIDE.with(Cell::get) {
            self.run_in_turn(host, early, parts);
            return;
        }
        let _turn = SUBMITTING.lock().unwrap_or_else(PoisonError::into_inner);
        INSIDE.with(|inside| inside.set(true));
        self.run_cut(host, early, parts);
        INSIDE.with(|inside| inside.set(false));
    }

    /// Runs the lists as [`Run::run_in_turn`] does, with
    /// `RAVANA_FILLS_AFTER_WRITES` cut before each list whose fills read
    /// bytes an earlier list of it is declared to write,
    /// [`Run::first_reader`]: the lists before it run first as a run of
    /// their own, with the round `early`, and the rest after them, cut
    /// again where they hold such a list, each with a round asked as it
    /// comes; so such a fill meets the lists writing its bytes as flights,
    /// copied on the card behind them or taken once they have landed, as
    /// the console's card reads what they wrote. The places of `order` in
    /// `parts` begin parts of submissions prepared together, as there. A
    /// submission prepared within another is never cut, as what it puts on
    /// the queue may go out only with that one, so its second part would
    /// wait for a first the card has not been given.
    fn run_cut(self, host: &Host, early: Option<Ticket>, parts: &[usize]) {
        let (mut run, mut early, mut parts) = (self, early, parts.to_vec());
        while let Some(at) = run.first_reader() {
            let ((head, head_parts), tail) = run.cut_at(at, &parts);
            super::fills_after::cut();
            head.run_in_turn(host, early, &head_parts);
            early = crate::descriptor::aside::ask_early();
            (run, parts) = tail;
        }
        run.run_in_turn(host, early, &parts);
    }

    /// With `RAVANA_FILLS_AFTER_WRITES`, the place in its order of the
    /// first list whose fills read bytes an earlier list of it is declared
    /// to write, which title memory holds only once that list has run and
    /// landed: none when no list does, when no list but the last is
    /// declared to write anything, or when a list is named twice, as its
    /// places could not go apart.
    fn first_reader(&self) -> Option<usize> {
        if !super::fills_after::on() || self.order.len() < 2 {
            return None;
        }
        let writes = self
            .order
            .iter()
            .rev()
            .skip(1)
            .filter_map(|&index| self.sides.get(index))
            .any(|side| !side.host.declared().is_empty());
        let mut named = HashSet::with_capacity(self.order.len());
        if !writes || !self.order.iter().all(|&index| named.insert(index)) {
            return None;
        }
        super::fills_after::first_reader(self.order.iter().map(|&index| {
            self.sides
                .get(index)
                .map_or_else(Default::default, |side| reads_and_writes(&side.host))
        }))
    }

    /// It cut before place `at` of its order: the lists before that place,
    /// then those from it, each with the places of `parts` that fall in
    /// it, counted from its own start, where parts of submissions prepared
    /// together begin. Each side goes with the part whose order names it,
    /// no side being named in both.
    fn cut_at(self, at: usize, parts: &[usize]) -> ((Self, Vec<usize>), (Self, Vec<usize>)) {
        let at = at.min(self.order.len());
        let mut first = vec![false; self.sides.len()];
        for &index in self.order.iter().take(at) {
            if let Some(named) = first.get_mut(index) {
                *named = true;
            }
        }
        let (mut head, mut tail) = (Self::default(), Self::default());
        let mut placed = Vec::with_capacity(self.sides.len());
        for (side, &before) in self.sides.into_iter().zip(&first) {
            let into = if before { &mut head } else { &mut tail };
            placed.push(into.sides.len());
            into.sides.push(side);
        }
        let (before, after) = self.order.split_at(at);
        head.order = before
            .iter()
            .filter_map(|&index| placed.get(index).copied())
            .collect();
        tail.order = after
            .iter()
            .filter_map(|&index| placed.get(index).copied())
            .collect();
        let head_parts = parts.iter().copied().filter(|&part| part < at).collect();
        let tail_parts = parts
            .iter()
            .filter_map(|&part| part.checked_sub(at))
            .filter(|&part| part > 0)
            .collect();
        ((head, head_parts), (tail, tail_parts))
    }

    /// Asks of each of its lists what the heap buffer passes begun at their
    /// binds as jobs found, [`HostList::take_pass_finds`], before anything of
    /// its preparing reads their steps.
    fn take_pass_finds(&mut self) {
        for side in &mut self.sides {
            side.host.take_pass_finds();
        }
    }

    /// Joins `more`, the next submission of the same queue, behind its
    /// lists, to be prepared with them as one: where in `order` it begins.
    pub fn join(&mut self, more: Self) -> usize {
        let begins = self.order.len();
        let offset = self.sides.len();
        self.order
            .extend(more.order.into_iter().map(|index| index + offset));
        self.sides.extend(more.sides);
        begins
    }

    /// Whether `next`, the following submission of the same queue, may be
    /// prepared together with this one, spec 03's joined parts: it does no
    /// title copy on the processor, and nothing it reaches in title memory
    /// at submission is written by this one's shaders or by the values
    /// written behind its lists, which come only once those have run.
    pub fn joins(&self, next: &Self) -> bool {
        let copies = next.sides.iter().any(|side| {
            side.host
                .steps()
                .iter()
                .any(|step| matches!(step, Step::Copy { .. }))
        });
        if copies {
            return false;
        }
        let mut written: Vec<(u64, u64)> = Vec::new();
        for side in &self.sides {
            written.extend(written_by(&side.host));
            written.extend(side.host.deferred().iter().map(|write| {
                let from = u64::try_from(write.address).unwrap_or(u64::MAX);
                (
                    from,
                    from.saturating_add(u64::try_from(write.bytes).unwrap_or(0)),
                )
            }));
        }
        let written = crate::memory::pieces::join_ranges(&written);
        !next.reach().iter().any(|&(_, (from, to))| {
            let at = written.partition_point(|&(_, end)| end <= from);
            from < to && written.get(at).is_some_and(|&(start, _)| start < to)
        })
    }

    /// Whether `wait`, standing between this run and the work behind it,
    /// is met once this run's lists have run: the last value they write
    /// over its place decides; not when their shaders may write the place;
    /// else as memory, or the flights in the air once landed, meet it.
    pub fn meets_behind(&self, wait: &ValueWait) -> bool {
        let width = if wait.wide { 8 } else { 4 };
        let place = (wait.address, wait.address.saturating_add(width));
        let shaders = self
            .sides
            .iter()
            .flat_map(|side| written_by(&side.host))
            .any(|(from, to)| from < place.1 && place.0 < to);
        if shaders {
            return false;
        }
        let values: Vec<super::host::Deferred> = self
            .order
            .iter()
            .filter_map(|&index| self.sides.get(index))
            .flat_map(|side| side.host.deferred().iter().copied())
            .collect();
        wait.left_by(&values).unwrap_or_else(|| wait.met_or_ahead())
    }

    /// Whether its lists, once run, may write the place `wait` looks at: a
    /// value one writes behind it over the place, or the shaders of one
    /// declared to write it.
    pub fn writes(&self, wait: &ValueWait) -> bool {
        self.sides.iter().any(|side| writes_place(&side.host, wait))
    }

    /// Whether a list's own copies of title memory wrote the memory of a
    /// placed descriptor heap, whose records a round asked before them may
    /// have read half written.
    fn copies_wrote_heaps(&self) -> bool {
        self.sides.iter().any(|side| {
            side.host.steps().iter().any(|step| match step {
                Step::Copy { to, length, .. } => crate::descriptor::heap::in_placed(*to, *length),
                Step::Placed(placed) => {
                    crate::descriptor::heap::in_placed(placed.to, placed.length)
                }
                _ => false,
            })
        })
    }

    /// Begins the submission's question to the write log as its preparing
    /// starts, when submissions fly: answered from the questions asked
    /// ahead with `RAVANA_ASK_AHEAD` on, the rest asked here, its time the
    /// question's; else begun on the thread kept for it. The question begun
    /// there, and whether it was answered ahead.
    fn begin_question(&self, flying: bool) -> (Option<ravana_watch::ask::Early>, bool) {
        if flying && super::ahead::on() {
            costs::timed(Part::WatchAsk, || {
                super::pending::timed(Phase::Question, || {
                    super::ahead::cover(&self.sides, &self.lists());
                });
            });
            return (None, true);
        }
        let begun = flying
            .then(|| ravana_watch::ask::begin_submission(super::pending::asked(&self.lists())));
        (begun, false)
    }

    /// Runs the lists as [`Run::run`] says, the turn of submissions held,
    /// with the round `early` asked as the submission came, each part of
    /// its preparing counted, a part of submissions prepared together
    /// beginning at each place of `order` in `parts`. Before anything asks
    /// what its lists bring up, the fills the card copies in front of their
    /// lists are planned and recorded,
    /// [`super::fills_after::behind::take`], and the steps on the card
    /// leave those fills. The rounds that marked the view heaps' images are
    /// noted as it takes its copies' pass, and what rounds marked since goes
    /// before its lists once its round is done
    /// (`crate::descriptor::heap_image::after_round`).
    fn run_in_turn(mut self, host: &Host, early: Option<Ticket>, parts: &[usize]) {
        let started = Instant::now();
        let mut behind = costs::timed(Part::Clearing, || self.fills_in_front(host));
        let flying = super::flights::on();
        let apart = flying && super::send::begin(host);
        let (begun, ahead) = self.begin_question(flying);
        let (drained, mut steps, late) =
            costs::timed_outer(Part::Clearing, || self.clear_the_way(host, flying));
        let mut early = if drained { after_waiting(early) } else { early };
        let lists = self.lists();
        let awake = crate::memory::wide::hot();
        let calm = costs::timed(Part::RoundWait, crate::descriptor::aside::hold_off);
        sweep(host, flying);
        let refreshing = Instant::now();
        ask_write_log(&lists, begun, drained, ahead);
        if flying && under_flights(&lists) {
            costs::timed(Part::WatchAsk, || {
                ravana_watch::ask::submission(&super::pending::asked(&lists));
            });
        }
        let mut handed = Vec::new();
        let ((refreshed, copied), late_waits) =
            super::pending::prepare_waiting(&lists, &mut handed, late);
        let brought = refreshed + copied + crate::memory::address::keep(&lists);
        costs::timed(Part::WatchAsk, ravana_watch::ask::end_standing);
        let copying = refreshing
            .elapsed()
            .saturating_sub(late_waits.unwrap_or_default());
        costs::add(Cost::Copies, copying, brought);
        drop(calm);
        let tail_waited = late && self.wait_for_uploads();
        if late_waits.is_some() || tail_waited {
            early = after_waiting(early);
        }
        let round = self.round_for(host, early);
        let (plan, spans) =
            costs::timed_outer(Part::Plans, || self.plans(host, steps.as_mut(), handed));
        let ((registry, drained), noted) = costs::timed_outer(Part::Ahead, || self.ahead(host));
        let ahead_on_main = super::beside::routing().1 == HostQueue::Second
            && host.has_second()
            && self.structure_work().0 == 0;
        let LeadIns {
            mut leads,
            mut lists,
            mut cuts,
            firsts,
        } = costs::timed(Part::LeadIns, || self.lead_ins(host, parts, &mut behind));
        costs::timed_outer(Part::Ahead, || {
            if let Some(overlay) = self.overlay_takes(host) {
                leads.push(overlay);
            }
            if ahead_on_main {
                send_on_main(host, registry, drained.as_ref(), &mut leads);
            } else {
                put_ahead(registry, &mut leads, &mut lists, &mut cuts);
            }
        });
        let readbacks = costs::timed_outer(Part::Plans, || self.read_back(host, &spans));
        let mut landing = Landing {
            sides: self.sides,
            order: self.order,
            leads,
            firsts,
            plan: Some(plan),
            steps,
            tokens: drained,
            readbacks,
            spent: Vec::new(),
        };
        if apart {
            costs::add(Cost::Preparing, started.elapsed(), 0);
            drop(awake);
            let place = place_run(host, ahead_on_main, &landing);
            landing.placed_on(place.queue);
            costs::timed_outer(Part::Queueing, || {
                queue_stamped(host, &place, &mut lists, &cuts, &mut landing);
                landing.publish(host, round, place);
            });
            return;
        }
        costs::timed(Part::RoundWait, || round_then_images(host, round, noted));
        costs::timed(Part::Remakes, || {
            remake_slots_sending(host, &landing.firsts);
        });
        costs::add(Cost::Preparing, started.elapsed(), 0);
        drop(awake);
        let running = Instant::now();
        let place = place_run(host, ahead_on_main, &landing);
        landing.placed_on(place.queue);
        costs::timed_outer(Part::Queueing, || {
            queue_stamped(host, &place, &mut lists, &cuts, &mut landing);
        });
        if flying {
            costs::timed_outer(Part::Queueing, || landing.fly(host, place));
            return;
        }
        if let Err(error) = host.run_now(&[]) {
            tracing::warn!(target: "d3d12", %error, lists = lists.len(), "a submission was not waited for");
        }
        costs::add(Cost::Card, running.elapsed(), 0);
        landing.land(host);
    }

    /// Keeps on `host` the textures the image handles show for its lists,
    /// on the first of them in the order they run that is live among the
    /// lists reading handles, before the lead-ins take its uploads
    /// (`crate::descriptor::image_handles::keep`).
    fn keep_handles(&mut self, host: &Host) {
        let reading = self.order.iter().copied().find(|&index| {
            self.sides
                .get(index)
                .is_some_and(|side| side.host.handles.is_live())
        });
        if let Some(side) = reading.and_then(|index| self.sides.get_mut(index)) {
            crate::descriptor::image_handles::keep(host, &mut side.host);
        }
    }

    /// The lists on `host` copying its lists' fills on the card in front of
    /// them, behind what wrote their bytes where title memory does not see
    /// it, [`super::fills_after::behind::take`].
    fn fills_in_front(&mut self, host: &Host) -> InFront {
        super::fills_after::behind::take(host, &mut self.sides, &self.order)
    }

    /// What goes ahead of its lists on `host` before their lead-ins: the
    /// uploads of the buffer objects' write locks' closes made so far,
    /// taken or waited for; what each list did to the book of ray-tracing
    /// structures, sent in the order they go to the queue; each list's
    /// budget of clamps, the buffer
    /// objects its lists used under open locks, each taken once for all of
    /// them, or once for each list with `RAVANA_OPEN_USES_ONCE=0`, the
    /// repeats counted either way, the textures image handles show kept for
    /// its lists ([`Run::keep_handles`]), and the registry's and the
    /// streamed levels' sends, as [`send_ahead`] gives them. With
    /// `RAVANA_RACED_CONSTANTS=1`, the bytes of the constants each list
    /// reads through the fed heap are taken once the copies are sent. Also
    /// the rounds that had marked the view heaps' images as its copies'
    /// pass was taken, noted for a submission sent apart too.
    fn ahead(
        &mut self,
        host: &Host,
    ) -> (
        (Option<HostList>, Option<crate::resource::tokens::Drained>),
        u64,
    ) {
        timed_ahead(Ahead::Closes, crate::memory::uploaded::closes_ahead);
        timed_ahead(Ahead::Structures, || self.send_structures());
        timed_ahead(Ahead::Clamps, || {
            for side in &self.sides {
                crate::draw::clamped::budget(side.host.submitting());
            }
        });
        timed_ahead(Ahead::OpenUses, || {
            let (once, repeats) =
                once_each(self.sides.iter().flat_map(|side| side.host.open_uses()));
            OPEN_REPEATS.fetch_add(repeats, Ordering::Relaxed);
            if OPEN_USES_ONCE.on() {
                crate::memory::uploaded::submitting(&once);
                return;
            }
            for side in &self.sides {
                crate::memory::uploaded::submitting(side.host.open_uses());
            }
        });
        let noted = crate::descriptor::heap_image::rounds();
        super::send::collect_rounds(noted);
        self.keep_handles(host);
        let sent = send_ahead(host);
        if crate::list::raced::on() {
            for side in &mut self.sides {
                side.host.raced.take();
            }
        }
        (sent, noted)
    }

    /// What its lists' shaders, and the title copies `steps` did on the
    /// card in front of them, are declared to write, planned on `host` for
    /// the compare after the lists with the bytes `handed` on; and the spans
    /// they declared written in read-back objects.
    fn plans(
        &self,
        host: &Host,
        steps: Option<&mut super::card_steps::Done>,
        handed: Vec<crate::memory::back::Handed>,
    ) -> (
        crate::memory::back::Plan,
        Vec<crate::memory::readbacks::Span>,
    ) {
        let mut declared: Vec<crate::memory::back::Declared> = self
            .sides
            .iter()
            .flat_map(|side| side.host.declared().iter().cloned())
            .collect();
        if let Some(steps) = steps {
            declared.extend(steps.take_declared());
        }
        let mut plan = crate::memory::back::before(host, declared);
        crate::memory::back::hand_on(&mut plan, handed);
        let spans: Vec<crate::memory::readbacks::Span> = self
            .sides
            .iter()
            .flat_map(|side| side.host.read_back().iter().cloned())
            .collect();
        (plan, spans)
    }

    /// The list on `host` copying behind its lists `spans` of read-back
    /// objects and the textures its lists wrote that the game reads on the
    /// processor, as their lead-ins leave them, and the copies to land once
    /// it has run. Where its lists are parts of game submissions cut at
    /// their waits, the textures go as [`crate::resource::read_backs::through`]
    /// says: held for a last part still to come, or copied with those the
    /// parts before held for it.
    fn read_back(&self, host: &Host, spans: &[crate::memory::readbacks::Span]) -> Option<Behind> {
        let lists: Vec<&HostList> = self.sides.iter().map(|side| &side.host).collect();
        let textures = crate::resource::read_backs::written(&lists);
        let textures = crate::resource::read_backs::through(&self.read_back_parts(), textures);
        crate::memory::readbacks::behind(host, spans, textures)
    }

    /// The game submissions cut at their waits its lists are parts of, each
    /// once, with whether it holds the last part.
    fn read_back_parts(&self) -> Vec<(Arc<crate::resource::read_backs::Held>, bool)> {
        let mut parts: Vec<(Arc<crate::resource::read_backs::Held>, bool)> = Vec::new();
        for (held, last) in self
            .sides
            .iter()
            .filter_map(|side| side.host.read_backs_held())
        {
            match parts.iter_mut().find(|(known, _)| Arc::ptr_eq(known, held)) {
                Some((_, known_last)) => *known_last |= last,
                None => parts.push((Arc::clone(held), last)),
            }
        }
        parts
    }

    /// Brings what the card wrote into buffers taken as the card's into the
    /// other copies its lists refresh over them, windows and exact copies
    /// of views, whose refreshes leave those bytes alone: a list of its
    /// own, put on the queue in a call of its own ahead of the
    /// submission's lists, so the buffers take it from their common
    /// states, copies each take's part from its copy into the buffer
    /// shaders bind of the copy refreshed, each part once, counted. The
    /// list, to keep with the lead-ins until the submission has landed,
    /// noted as sent on its lists' queue; none when there is nothing to copy
    /// or no list can be had.
    fn overlay_takes(&self, host: &Host) -> Option<HostList> {
        let mut parts: Vec<Overlay> = Vec::new();
        for step in self.sides.iter().flat_map(|side| side.host.steps()) {
            let Step::Refresh { copy, from, to } = step else {
                continue;
            };
            if copy.is_fed() {
                continue;
            }
            let (start, length) = copy.range();
            for (taken, bytes, take) in crate::memory::taken::copies_meeting(*from, to - from) {
                let low = (*from).max(taken).max(start);
                let high = (*to).min(taken + bytes).min(start + length);
                let known = parts
                    .iter()
                    .any(|(into, at, _, _, _)| Arc::ptr_eq(into, copy) && *at == low - start);
                if low < high && !known {
                    parts.push((Arc::clone(copy), low - start, take, low - taken, high - low));
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        let mut list = HostList::fresh(host).ok()?;
        list.time_work(host, Program::Own("taken overlays"));
        let mut bytes = 0;
        for (into, at, take, offset, length) in &parts {
            unsafe {
                list.list().CopyBufferRegion(
                    &into.shader_buffer().resource,
                    into.shader_buffer().at + *at,
                    &take.shader_buffer().resource,
                    take.shader_buffer().at + *offset,
                    *length,
                );
            }
            bytes += length;
        }
        let count = u64::try_from(parts.len()).unwrap_or(u64::MAX);
        for (into, _, take, _, _) in parts {
            list.keep_alive(into);
            list.keep_alive(take);
        }
        list.close().ok()?;
        host.queue_lists(&[list.command_list()]);
        crate::memory::taken::overlaid(count, bytes);
        self.sent_with(std::slice::from_mut(&mut list));
        Some(list)
    }

    /// With the cap on lead-ins' staging set and passed by the bytes they
    /// hold on the card, `RAVANA_STAGING_CAP_MB`, and a list of its asking
    /// an upload that may not wait: the flights in the air waited for until
    /// the bytes held are back under the cap, as [`super::staging`] says,
    /// first of what clears its way; whether it waited.
    fn make_room_to_stage(&self) -> bool {
        if !super::staging::passed_now() {
            return false;
        }
        let must = self
            .sides
            .iter()
            .flat_map(|side| side.host.uploads())
            .any(|upload| !may_wait(upload));
        must && super::staging::make_room(|still| wait_for_flights(Why::Staging, still))
    }

    /// With structure work paced, `RAVANA_STRUCTURE_PACING`: the flights in
    /// the air waited for while its ray-tracing structure work would pass
    /// the cap beside theirs, or for all of them where it holds an item
    /// that goes to the card alone, as [`super::pacing`] says; whether it
    /// waited.
    fn make_room_for_structures(&self) -> bool {
        super::pacing::make_room(self.structure_work(), |still| {
            wait_for_flights(Why::Structure, still)
        })
    }

    /// Its lists' lead-ins on `host`, each submission's uploads staged once,
    /// and the lists in the order they run, each behind its lead-in, a part
    /// of submissions prepared together beginning at each place of `order`
    /// in `parts`. With `RAVANA_JOIN_LEAD_INS` a part's lead-ins go into
    /// one list in front of its first list where the order lets them,
    /// [`Shared`], and with `RAVANA_LEAD_INS_WHOLE` too those of every
    /// part into one list in front of the whole submission, as no list
    /// before one that joins names what it uploads, brings up or moves,
    /// whatever part it is in, each part still beginning a queue call of
    /// its own behind it; any other stays in front of its own list. The
    /// lead-ins are noted as sent on its lists' queue. A list that
    /// recorded nothing but state is left out, unless
    /// `RAVANA_STATE_LISTS_OUT=0`, and with `RAVANA_STATE_LEAD_INS_OUT` its
    /// lead-in too where it would only move copies, [`Needs::moves_only`],
    /// and makes no transition of the title's own,
    /// [`HostList::leads_title_moves`]: nothing is named, moved or settled
    /// for it. The list copying a list's fills in front of it, of
    /// `behind`, goes right in front of it, behind its lead-in, and is
    /// kept with the lead-ins until the submission has landed.
    fn lead_ins(&self, host: &Host, parts: &[usize], behind: &mut InFront) -> LeadIns {
        let mut made = LeadIns::default();
        let placed: Vec<(usize, usize, &HostList)> = self
            .order
            .iter()
            .enumerate()
            .filter_map(|(position, &index)| Some((position, index, &self.sides.get(index)?.host)))
            .collect();
        let running: Vec<&HostList> = placed.iter().map(|&(_, _, side)| side).collect();
        let staging = Instant::now();
        let staged = stage_once(host, copies::carried(), &running);
        let recording = Instant::now();
        let joining = joins_lead_ins();
        let whole = joining && lead_ins_whole();
        let again = joining && LEAD_INS_AGAIN.on();
        let leaving = STATE_LISTS_OUT.on();
        let unleading = leaving && state_lead_ins_out();
        let mut shared = Shared::at(0);
        let (mut leads, mut joined, mut began, mut state_only) = (0, 0, 0, 0);
        let mut unled = 0;
        for (&(position, index, side), staged) in placed.iter().zip(staged) {
            if parts.contains(&position) {
                if !whole {
                    let ended = std::mem::replace(&mut shared, Shared::at(0));
                    leads += ended.finish(&mut made);
                    shared.at = made.lists.len();
                }
                made.cuts.push(made.lists.len());
            }
            let needs = Needs::of(side, staged);
            if unleading
                && !side.card_work()
                && needs.moves_only()
                && side.laid().is_empty()
                && !side.leads_title_moves()
            {
                state_only += 1;
                unled += 1;
                continue;
            }
            let mut joins = joining && shared.takes(side, &needs);
            let anew = again && !joins && !needs.is_empty();
            if anew {
                let ended = std::mem::replace(&mut shared, Shared::at(0));
                leads += ended.finish(&mut made);
                shared.at = made.lists.len();
                joins = true;
            }
            if joining {
                shared.name(side, &needs);
            }
            let lead = if joins {
                shared.join(host, side, needs, &mut made.firsts)
            } else {
                lead_in(host, side, needs, &mut made.firsts)
            };
            match lead {
                Lead::Made(lead) => {
                    made.lists.push(lead.command_list());
                    made.leads.push(*lead);
                    leads += 1;
                }
                Lead::Joined if anew => began += 1,
                Lead::Joined => joined += 1,
                Lead::Unneeded => {}
                Lead::LeftOut => continue,
            }
            if leaving && !side.card_work() {
                state_only += 1;
                continue;
            }
            if let Some(fills) = behind.front_of(index) {
                made.lists.push(fills.command_list());
                made.leads.push(fills);
            }
            made.lists.push(side.command_list());
        }
        state_only_left_out(state_only, unled);
        leads += shared.finish(&mut made);
        lead_ins_spent(
            (recording - staging, recording.elapsed()),
            (leads, placed.len(), joined),
            began,
        );
        self.sent_with(&mut made.leads);
        made
    }

    /// Its lists in the order they run, a list named twice twice.
    fn lists(&self) -> Vec<&HostList> {
        self.order
            .iter()
            .filter_map(|&index| self.sides.get(index))
            .map(|side| &side.host)
            .collect()
    }

    /// Sends what each of its lists did to the book of ray-tracing
    /// structures, in the order they go to the queue, each once: the lists
    /// recorded after then find it, and the card runs them after these.
    fn send_structures(&mut self) {
        let mut sent = Vec::with_capacity(self.order.len());
        for &index in &self.order {
            if sent.contains(&index) {
                continue;
            }
            sent.push(index);
            if let Some(side) = self.sides.get_mut(index) {
                crate::structures::book::submitted(&mut side.host);
            }
        }
    }

    /// The record round the submission waits on: `early`, asked as the
    /// submission came, unless its own copies wrote the memory of a placed
    /// heap, when a fresh one is asked in its place.
    fn round_for(&self, host: &Host, early: Option<Ticket>) -> Ticket {
        let wrote = self.copies_wrote_heaps();
        if wrote {
            crate::descriptor::aside::copies_wrote_heaps();
        }
        match early {
            Some(early) if !wrote => early,
            early => {
                let fresh = costs::timed(Part::RoundWait, || crate::descriptor::aside::ask(host));
                match early {
                    Some(early) => early.superseded(fresh),
                    None => fresh,
                }
            }
        }
    }

    /// Clears the way for a submission while flights are on, spec 03 3.9:
    /// first, while the cap on lead-ins' staging is passed, the flights
    /// waited for until there is room, as [`Run::make_room_to_stage`] says,
    /// and while its ray-tracing structure work would crowd the card beside
    /// theirs, as [`Run::make_room_for_structures`] says;
    /// the slots of grown copies the relay left due made again, rounds kept
    /// off meanwhile; then, while its lists reach title memory flights in
    /// the air may write, or a fill or title copy of theirs reaches a
    /// buffer taken as the card's, [`Run::reaches_card_only`], what does so
    /// done on the card when all of it can be, spec 03's steps on the card,
    /// else the line waited for until the
    /// flights that may write it have landed, those after them left in the
    /// air, spec 03 3.7 step 7, or, with `RAVANA_LATE_READ_WAIT`, nothing
    /// waited for here, each list waiting for its own reach just before its
    /// steps; with `RAVANA_CARD_STEP_EACH` too, the groups of steps that can
    /// go done on the card and the lists waiting for the rest. Whether it
    /// waited, as what landed meanwhile is title memory written, the steps
    /// done on the card, and whether the waits were left to the lists;
    /// nothing when not `flying`.
    fn clear_the_way(
        &mut self,
        host: &Host,
        flying: bool,
    ) -> (bool, Option<super::card_steps::Done>, bool) {
        if !flying {
            return (false, None, false);
        }
        let started = Instant::now();
        let staged = self.make_room_to_stage();
        let made_room = self.make_room_for_structures() || staged;
        if super::flights::take_levels_due() {
            let calm = crate::descriptor::aside::hold_off();
            crate::resource::levels::settle(host);
            drop(calm);
        }
        let levels = started.elapsed();
        let refreshes = self.refreshes();
        let crossed = wait_for_flights(Why::Read, || {
            super::flights::refreshes_meet_card_copies(&refreshes)
        }) || made_room;
        let crossing = started.elapsed();
        let reach = self.reach();
        let ranges: Vec<(u64, u64)> = reach.iter().map(|&(_, range)| range).collect();
        let reaching = started.elapsed();
        if !super::flights::touches(&ranges) && !self.reaches_card_only() {
            clearing_spent([
                levels,
                crossing.saturating_sub(levels),
                reaching.saturating_sub(crossing),
                started.elapsed().saturating_sub(reaching),
                std::time::Duration::ZERO,
            ]);
            return (crossed, None, false);
        }
        let touched = started.elapsed();
        let late = late_read_wait();
        let taken = super::card_steps::take(host, &mut self.sides, &self.order, &reach, late);
        clearing_spent([
            levels,
            crossing.saturating_sub(levels),
            reaching.saturating_sub(crossing),
            touched.saturating_sub(reaching),
            started.elapsed().saturating_sub(touched),
        ]);
        if let Some(steps) = taken {
            let left = steps.left() > 0;
            return (made_room, Some(steps), left);
        }
        if late {
            return (crossed, None, true);
        }
        super::flights::count_read_waits(&reach);
        let waited = wait_for_flights(Why::Read, || super::flights::touches(&ranges));
        (waited || crossed, None, false)
    }

    /// Whether a fill or a title copy of its lists reads bytes only the
    /// card has, a buffer taken as the card's or the alias pool the card
    /// owns, or a title copy writes such bytes, which the steps on the card
    /// then read or write in the card's copy there.
    fn reaches_card_only(&self) -> bool {
        let card_only =
            |at: u64, length: u64| super::card_steps::card_only(at, at.saturating_add(length));
        self.sides.iter().any(|side| {
            side.host.steps().iter().any(|step| match step {
                Step::Fill { from, into, length } => {
                    card_only(*from, side.host.fill_read(*into, *length))
                }
                Step::Copy { to, from, length } => {
                    card_only(*from, *length) || card_only(*to, *length)
                }
                _ => false,
            })
        })
    }

    /// With its read waits left to its lists, `RAVANA_LATE_READ_WAIT`: the
    /// flights in the air that may write what its lead-ins upload or its
    /// snapshots take, waited for until none does, just before those, the
    /// kinds counted; whether it waited.
    fn wait_for_uploads(&self) -> bool {
        let tail: Vec<(Reached, (u64, u64))> = self
            .reach()
            .into_iter()
            .filter(|&(kind, _)| matches!(kind, Reached::Upload | Reached::Snapshot))
            .collect();
        let ranges: Vec<(u64, u64)> = tail.iter().map(|&(_, range)| range).collect();
        if !super::flights::touches(&ranges) {
            return false;
        }
        super::flights::count_read_waits(&tail);
        wait_for_flights(Why::Read, || super::flights::touches(&ranges))
    }

    /// What its refresh steps bring up: each copy, by serial, with the
    /// title range.
    fn refreshes(&self) -> Vec<super::flights::Through> {
        self.sides
            .iter()
            .flat_map(|side| side.host.steps())
            .filter_map(|step| match step {
                Step::Refresh { copy, from, to } => Some((copy.serial(), (*from, *to))),
                _ => None,
            })
            .collect()
    }

    /// The title memory its lists read or write at submission, or whose
    /// bytes their shaders' writes are compared with, spec 03 3.9 point 2:
    /// what their steps copy, fill or expand, the textures their lead-ins
    /// upload, theirs and those carried from submissions before, and what
    /// their shaders are declared to write into copies without a card
    /// side, which take a snapshot at submission that a flight's shaders
    /// writing the same bytes would leave stale. Refreshes are left out:
    /// they leave alone what flights may write (spec 01 3.9 step 3), and
    /// are looked at after the submission's question to the write log
    /// instead; so are writes declared into copies with a card side, whose
    /// compare on the card flags only what changed since the compare
    /// before it, however many flights write the same bytes. Each range
    /// comes with the kind of step that reaches it, for the read waits'
    /// counts.
    fn reach(&self) -> Vec<(Reached, (u64, u64))> {
        let mut out = Vec::new();
        for side in &self.sides {
            for step in side.host.steps() {
                match step {
                    Step::Refresh { .. } => {}
                    Step::Copy { to, from, length } => {
                        out.push((Reached::Copy, (*to, to + length)));
                        out.push((Reached::Copy, (*from, from + length)));
                    }
                    Step::Placed(placed) => {
                        out.push((Reached::Placed, (placed.to, placed.to + placed.length)));
                        out.push((Reached::Placed, (placed.from, placed.from + placed.length)));
                    }
                    Step::Fill { from, into, length } => {
                        let read = side.host.fill_read(*into, *length);
                        out.push((Reached::Fill, (*from, from + read)));
                    }
                    Step::Expand(expansion) => {
                        let bytes = expansion.rectangles * 3 * expansion.stride;
                        out.push((
                            Reached::Expand,
                            (expansion.from, expansion.from + bytes as u64),
                        ));
                    }
                }
            }
            out.extend(
                side.host
                    .uploads()
                    .iter()
                    .filter_map(copies::upload_span)
                    .map(|range| (Reached::Upload, range)),
            );
            out.extend(snapshotted_by(&side.host).map(|range| (Reached::Snapshot, range)));
        }
        out.extend(
            copies::carried_spans()
                .into_iter()
                .map(|range| (Reached::Upload, range)),
        );
        out
    }
}

/// Asks the write log what the submission's `lists` reach, and puts their
/// guards on: through the question `begun` as the submission came, or the
/// one answered from questions asked ahead, `ahead`, asked again whole when
/// the way was cleared, `drained`; asked as before otherwise.
fn ask_write_log(
    lists: &[&HostList],
    begun: Option<ravana_watch::ask::Early>,
    drained: bool,
    ahead: bool,
) {
    costs::timed(Part::WatchAsk, || {
        super::pending::timed(Phase::Question, || {
            let asked = super::pending::asked(lists);
            match begun {
                Some(begun) => {
                    begun.wait();
                    if drained {
                        ravana_watch::ask::submission(&asked);
                    } else {
                        ravana_watch::ask::more(&asked);
                    }
                }
                None if ahead && drained => ravana_watch::ask::submission(&asked),
                None => {
                    ravana_watch::ask::more(&asked);
                }
            }
        });
        super::pending::timed(Phase::Guards, || {
            ravana_watch::guards::guard_batch(&super::pending::guarded(lists));
        });
        super::pending::speak_guards_once();
    });
}

/// Sweeps idle memory on `host`, spec 03 3.7 step 11, as [`sweep_turn`]
/// says when submissions fly, `flying`, as the sweep may let go of what
/// flights in the air use; with `RAVANA_SWEEP_IN_AIR` the turn that would
/// wait for them to land sweeps at once, what it lets go waiting on the
/// releasing thread for the card instead.
fn sweep(host: &Host, flying: bool) {
    let idle = super::flights::idle();
    let now = crate::resource::room::now_ms();
    let due = crate::resource::room::sweep_due()
        && settle_due(
            now,
            SETTLED_AT.load(Ordering::Relaxed),
            settle_every(SWEEP_SETTLE_MS.get()),
        );
    match sweep_turn(flying, idle, super::flights::stage(), due) {
        Turn::Not => return,
        Turn::Landed => {
            if !crate::resource::release::in_air() {
                wait_for_flights(Why::Sweep, || true);
            }
            SETTLED_AT.store(now.max(1), Ordering::Relaxed);
        }
        Turn::Now => {}
    }
    costs::timed(Part::Sweep, || crate::resource::room::sweep(host));
}

/// The least milliseconds between the sweep's waits for every flight in
/// the air to land: `RAVANA_SWEEP_SETTLE_MS`; unset, five seconds, as
/// [`settle_every`] gives; 0, whenever the sweep is due, about once a
/// second.
static SWEEP_SETTLE_MS: ravana_core::switches::Number =
    ravana_core::switches::Number::new("RAVANA_SWEEP_SETTLE_MS");

/// The least milliseconds between the sweep's waits for every flight in
/// the air to land with `RAVANA_SWEEP_SETTLE_MS` unset: five seconds, the
/// reference's value. Each wait stalls the submitting thread until the
/// card has run every submission in the air, 18 to 28 ms on the user's
/// save, where it came once a second. The cost of the wider spacing: while
/// submissions fly, the sweep, which lets idle copies go, trims the pools
/// and gives memory back, runs only at these waits or when nothing is in
/// the air, so idle memory is let go up to five seconds later than it was
/// and the card can stand over its line that much longer before the sweep
/// trims it.
const SWEEP_SETTLE_DEFAULT: i64 = 5_000;

/// The least milliseconds between the sweep's waits for every flight in
/// the air that `asked`, `RAVANA_SWEEP_SETTLE_MS`, gives:
/// [`SWEEP_SETTLE_DEFAULT`] unset, else as set, 0 or less waiting
/// whenever the sweep is due.
pub(crate) const fn settle_every(asked: Option<i64>) -> Option<i64> {
    match asked {
        None => Some(SWEEP_SETTLE_DEFAULT),
        set => set,
    }
}

/// When the sweep last waited for the flights, by the room's clock; 0
/// before the first.
static SETTLED_AT: AtomicU64 = AtomicU64::new(0);

/// Whether the sweep may wait for the flights at `now`, its last wait at
/// `last`, 0 for none: always, unless `every` gives the least milliseconds
/// between the waits and they have not passed.
pub(crate) const fn settle_due(now: u64, last: u64, every: Option<i64>) -> bool {
    match every {
        Some(every) if every > 0 && last != 0 => now >= last.saturating_add(every.unsigned_abs()),
        _ => true,
    }
}

/// Waits for flights in the air to land for `why` until `still` says no
/// more, as [`super::flights::settle`] does, the time counted as
/// preparing's flight waits; whether it waited.
fn wait_for_flights(why: Why, still: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    let waited = costs::timed(Part::FlightWaits, || super::flights::settle(why, still));
    ravana_core::held::since(ravana_core::held::Held::FlightWaits, began);
    waited
}

/// What a submission does for the sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// It sweeps now.
    Now,
    /// It waits for the flights to land, then sweeps.
    Landed,
    /// It leaves the sweep to a later one.
    Not,
}

/// What a submission does for the sweep, spec 03 3.9: with submissions
/// waited for, `flying` false, or none in the air, `idle`, it sweeps now;
/// below `stage` 3 a present's wait lands the flights, and the submission
/// after it sweeps; at stage 3, where presents wait for nothing, the one
/// that finds the sweep `due` waits for the flights to land, then sweeps.
pub(crate) const fn sweep_turn(flying: bool, idle: bool, stage: u8, due: bool) -> Turn {
    if !flying || idle {
        Turn::Now
    } else if stage >= 3 && due {
        Turn::Landed
    } else {
        Turn::Not
    }
}

/// The most changed runs a submission merges under flights' writes, spec
/// 03 3.9's budget, as each goes to the card side as a copy of its own.
const UNDER_BUDGET: usize = 4096;

/// Spec 03 3.9 point 3, for the refreshes of `lists` reaching what flights
/// may write: at stage 1, while one would leave stale bytes under a
/// flight's writes, the line waited for until the flights writing them
/// have landed; at stage 2 the game's bytes merged under the writes
/// instead, spec 01 3.14, over one span a copy with a budget of changed
/// runs for the submission, and the line waited for only where that
/// cannot be done, until no flight in the air may write those spans.
/// Whether it waited, as what landed meanwhile is title memory written.
fn under_flights(lists: &[&HostList]) -> bool {
    if super::flights::stage() < 2 {
        return wait_for_flights(Why::Stale, || stale_under_flights(lists));
    }
    let mut spans = super::pending::Pending::default();
    for step in lists.iter().flat_map(|list| list.steps()) {
        if let Step::Refresh { copy, from, to } = step
            && copy.pending_overlaps(*from, *to)
        {
            spans.join(copy, *from, *to);
        }
    }
    let mut budget = UNDER_BUDGET;
    let waiting: Vec<_> = spans
        .spans()
        .iter()
        .filter(|(copy, from, to)| copy.merge_under_writes(*from, *to, &mut budget).is_some())
        .collect();
    !waiting.is_empty()
        && wait_for_flights(Why::Stale, || {
            waiting
                .iter()
                .any(|(copy, from, to)| copy.pending_overlaps(*from, *to))
        })
}

/// Whether a refresh of `lists` would leave stale bytes for their shaders,
/// spec 03 3.9 point 3 at stage 1: it reaches a range of a copy that the
/// shaders of a flight may write, which the refresh leaves alone, and the
/// title wrote there since the copy took it.
fn stale_under_flights(lists: &[&HostList]) -> bool {
    let reading = ravana_watch::reading();
    lists.iter().flat_map(|list| list.steps()).any(|step| {
        let Step::Refresh { copy, from, to } = step else {
            return false;
        };
        let start = copy.range().0;
        copy.pending().iter().any(|&(low, high)| {
            let (low, high) = ((start + low).max(*from), (start + high).min(*to));
            low < high && copy.written_since_taken(&reading, low, high)
        })
    })
}

/// The title memory the shaders of `list` are declared to write into
/// copies without a card side, whose bytes are snapshotted at submission.
fn snapshotted_by(list: &HostList) -> impl Iterator<Item = (u64, u64)> + '_ {
    list.declared()
        .iter()
        .filter(|(copy, _, _)| copy.card().is_none())
        .map(|(copy, from, to)| {
            let start = copy.range().0;
            (start + from, start + to)
        })
}

/// Where a run goes: the game's queue it is of, by its address, the host
/// queue, the number of the other queue's submission it waits behind, 0
/// for none, what it reaches, and whether the streamed levels' drain ahead
/// of it went on the main queue already.
struct Place {
    /// The game's queue.
    title: usize,
    /// The host queue.
    queue: HostQueue,
    /// The other queue's number it waits behind.
    after: u64,
    /// What it reaches.
    reach: Reach,
    /// Whether its drain went on the main queue.
    drained: bool,
}

/// Puts Ravana's own sends ahead of a run going to the second queue on the
/// main queue in its place, as its own work, counted: the registry's list,
/// kept with the lead-ins until the run has landed, then the streamed
/// levels' drain. The signal of the main queue the run goes behind comes
/// after them.
fn send_on_main(
    host: &Host,
    registry: Option<HostList>,
    drained: Option<&crate::resource::tokens::Drained>,
    leads: &mut Vec<HostList>,
) {
    if registry.is_some() || drained.is_some() {
        super::beside::ahead_on_main();
    }
    if let Some(list) = registry {
        host.queue_lists_on(HostQueue::Main, None, &[list.command_list()]);
        leads.insert(0, list);
    }
    if let Some(drained) = drained {
        host.queue_lists_on(HostQueue::Main, None, &[drained.command_list()]);
    }
}

/// Where the run landing `landing` goes on `host`: the host queue the line
/// chose for its game queue, the main one where the main queue refuses the
/// signal a second-queue run goes behind, so it comes after everything the
/// main queue was given; behind what [`super::beside::behind`] says,
/// counted, what it reaches looked at only where the host has a second
/// queue; the main queue for a run holding ray-tracing structure work, as
/// [`super::beside::placed`] says. Its drain went on the main queue already
/// where `drained`.
fn place_run(host: &Host, drained: bool, landing: &Landing) -> Place {
    let (title, routed) = super::beside::routing();
    let reach = if host.has_second() {
        Reach::of(
            landing.sides.iter().map(|side| &side.host),
            &landing.written(),
        )
    } else {
        Reach::default()
    };
    let mut queue = super::beside::placed(routed, &reach);
    if queue == HostQueue::Second && host.signal_next_on(HostQueue::Main).is_err() {
        queue = HostQueue::Main;
    }
    let (after, why) = super::beside::behind(host, queue, title, &reach);
    if let Some(why) = why {
        super::beside::waited(why);
    }
    Place {
        title,
        queue,
        after,
        reach,
        drained,
    }
}

/// Puts a submission's `lists` on `host`'s queue, the streamed levels'
/// drain list first and the list of the steps
/// `landing` did on the card next in the call of the first lists, with
/// the compare of `landing` behind them, in the call of the last lists, as
/// the spec sends its compare, and the card clock's pair in front of the
/// lists and behind
/// the compare when `RAVANA_CARD_STAMPS` asks for it, the card kept awake
/// from then on: the lists from each place in `cuts` on, where a part of
/// submissions prepared together begins, go in a call of their own, and
/// the copies behind them of what they declared written in read-back
/// objects, and with `RAVANA_FETCH_WITH_FLIGHT` of what they declared
/// written in copies with card sides, in a call of their own after all of
/// them, so the buffers those read have left the state of their writes.
/// The upscalings frame generation noted from the lists are submitted
/// with them. Every call goes to the host queue `place` names, the first
/// behind its wait for the other queue's submissions.
fn queue_stamped(
    host: &Host,
    place: &Place,
    lists: &mut Vec<Option<ID3D12CommandList>>,
    cuts: &[usize],
    landing: &mut Landing,
) {
    let steps = landing
        .steps
        .as_ref()
        .map(super::card_steps::Done::command_list);
    if let Some(steps) = &steps {
        lists.insert(0, steps.clone());
    }
    let drain = landing
        .tokens
        .as_ref()
        .filter(|_| !place.drained)
        .map(crate::resource::tokens::Drained::command_list);
    if let Some(drain) = &drain {
        lists.insert(0, drain.clone());
    }
    let stamps = crate::output::card_clock::pair(host);
    if let Some([front, _]) = &stamps {
        lists.insert(0, Some(front.clone()));
    }
    if let Some(compare) = landing.compare_list(host) {
        lists.push(Some(compare));
    }
    let copies = landing.copies_list(host);
    if let Some([_, back]) = &stamps {
        lists.push(Some(back.clone()));
    }
    let shift =
        usize::from(stamps.is_some()) + usize::from(steps.is_some()) + usize::from(drain.is_some());
    let (which, mut behind) = (place.queue, Some(place.after));
    let mut from = 0;
    for &cut in cuts {
        let at = (cut + shift).min(lists.len());
        if at > from {
            queue_counted(host, which, behind.take().or(Some(0)), &lists[from..at]);
            from = at;
        }
    }
    if from < lists.len() {
        queue_counted(host, which, behind.take().or(Some(0)), &lists[from..]);
    }
    let mut behind_lists = Vec::new();
    if let Some((list, _, _)) = &landing.readbacks {
        behind_lists.push(list.command_list());
    }
    if copies.is_some() {
        crate::memory::back::copies_queued(behind_lists.is_empty());
        behind_lists.push(copies);
    }
    if !behind_lists.is_empty() {
        queue_counted(host, which, behind.take().or(Some(0)), &behind_lists);
    }
    for side in &landing.sides {
        if let Some(number) = side.host.upscale() {
            crate::upscale::generation::submitted(number);
        }
        if let Some(number) = side.host.hudless() {
            crate::upscale::hudless::submitted(number);
        }
    }
    crate::output::keepalive::submitted();
}

/// Whether `list`, once run, may write the place `wait` looks at: a value
/// written behind it over the place, or its shaders declared to write it.
fn writes_place(list: &HostList, wait: &ValueWait) -> bool {
    let width = if wait.wide { 8 } else { 4 };
    let place = (wait.address, wait.address.saturating_add(width));
    let over = |(from, to): (u64, u64)| from < place.1 && place.0 < to;
    written_by(list).any(over)
        || list.deferred().iter().any(|write| {
            let from = u64::try_from(write.address).unwrap_or(u64::MAX);
            over((
                from,
                from.saturating_add(u64::try_from(write.bytes).unwrap_or(0)),
            ))
        })
}

/// The title memory the fills of `list` read, and the title memory its
/// shaders are declared to write.
fn reads_and_writes(list: &HostList) -> super::fills_after::ReadsAndWrites {
    let fills = list
        .steps()
        .iter()
        .filter_map(|step| match step {
            Step::Fill { from, into, length } => {
                Some((*from, from.saturating_add(list.fill_read(*into, *length))))
            }
            _ => None,
        })
        .collect();
    (fills, written_by(list).collect())
}

/// The title memory the shaders of `list` are declared to write.
fn written_by(list: &HostList) -> impl Iterator<Item = (u64, u64)> + '_ {
    list.declared().iter().map(|(copy, from, to)| {
        let start = copy.range().0;
        (start + from, start + to)
    })
}

/// Makes again on `host`, before a submission's lists run, the slots that
/// waited for textures copied since, those of streamed levels' tokens
/// whose newest texture is ahead of every reader now, those kept on what
/// they showed whose copies are on the card now and those made on the
/// copies of buffer objects and of buffers taken as the card's that left
/// their class; and the buffer handles' views whose memory the memory
/// table's answers moved over.
pub(super) fn remake_slots(host: &Host) {
    crate::resource::tokens::settle(host);
    crate::descriptor::waits::release();
    crate::descriptor::standin::swap(host);
    crate::descriptor::buffer_handles::keep(host);
    let mut left = crate::memory::uploaded::take_left();
    left.extend(crate::memory::taken::take_left());
    if !left.is_empty() {
        crate::descriptor::pc::remake_holding_memory(host, |copy| {
            left.iter().any(|gone| Arc::ptr_eq(gone, copy))
        });
    }
}

/// [`remake_slots`] on `host` for a submission whose lead-ins record the
/// first uploads of `firsts`, then the held slots showing nothing whose
/// copies those are made over them, as its lists run behind those
/// lead-ins; then counts the slots still showing nothing for want of
/// their texture's copy, which the submission's lists may read, those the
/// submission's own uploads just made no longer among them.
pub(super) fn remake_slots_sending(host: &Host, firsts: &[Arc<PcTexture>]) {
    remake_slots(host);
    crate::descriptor::standin::sent(firsts, host);
    crate::descriptor::standin::note_send();
}

/// A submission's lead-ins and lists as [`Run::lead_ins`] makes them.
#[derive(Default)]
struct LeadIns {
    /// The lead-in lists.
    leads: Vec<HostList>,
    /// The lists in the order they run, each behind its lead-in.
    lists: Vec<Option<ID3D12CommandList>>,
    /// Where each part after the first begins among `lists`.
    cuts: Vec<usize>,
    /// The copies whose first upload a lead-in recorded.
    firsts: Vec<Arc<PcTexture>>,
}

/// What a submission does once the card has run its lists, spec 03 3.10's
/// landing: its PC lists with the order they ran in, the lead-ins recorded
/// ahead of them, the texture copies whose first upload those carry, the
/// plan of what shaders wrote to compare and the copies of read-back
/// objects behind it.
struct Landing {
    /// The sides, given back once they have run.
    sides: Vec<Side>,
    /// The order they ran in, by index.
    order: Vec<usize>,
    /// The lead-in lists.
    leads: Vec<HostList>,
    /// The copies whose first upload a lead-in recorded.
    firsts: Vec<Arc<PcTexture>>,
    /// What shaders wrote, to compare after the lists, until the relay
    /// takes it for its batch.
    plan: Option<crate::memory::back::Plan>,
    /// The steps done on the card in front of its lists.
    steps: Option<super::card_steps::Done>,
    /// What the streamed levels' drain sent in front of everything else.
    tokens: Option<crate::resource::tokens::Drained>,
    /// The list copying what its lists declared written in read-back
    /// objects behind them, and the copies to land once it has run.
    readbacks: Option<Behind>,
    /// Lists whose work has landed, recycled with the rest.
    spent: Vec<HostList>,
}

/// A list copying what a submission's lists declared written in read-back
/// objects behind them, and the copies to land once it has run,
/// `crate::memory::readbacks`.
type Behind = (
    HostList,
    Vec<crate::memory::readbacks::Landing>,
    Vec<crate::resource::read_backs::Behind>,
);

impl super::flights::Lands for Landing {
    /// The plan of what its shaders wrote, taken out for the relay's batch.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        self.plan.take()
    }

    /// Hands the scratch slots of its lists, which the card has run, to
    /// `returns`, given back before the lander recycles them.
    fn ran(&mut self, returns: &mut super::host::SlotReturns) {
        for side in &mut self.sides {
            side.host.hand_back_slots(returns);
        }
        for list in self.leads.iter_mut().chain(&mut self.spent) {
            list.hand_back_slots(returns);
        }
        if let Some((list, _, _)) = self.readbacks.as_mut() {
            list.hand_back_slots(returns);
        }
    }

    /// Lands what title memory and the next binds find of it once its
    /// batch's plans are merged, before the signals behind it are set.
    fn land_memory(&mut self, host: &Host) {
        self.land_shown(host);
    }

    /// Lands the rest on the lander, the slots of grown copies left due for
    /// the submitting side.
    fn land(self: Box<Self>, _host: &Host) {
        self.land_rest();
        super::flights::levels_due();
    }

    /// The writes its lists deferred, in the order they ran, as its landing
    /// does them.
    fn values(&self) -> Vec<super::host::Deferred> {
        self.order
            .iter()
            .filter_map(|&index| self.sides.get(index))
            .flat_map(|side| side.host.deferred().iter().copied())
            .collect()
    }

    /// The copies its shaders are declared to write, with each range.
    fn through(&self) -> Vec<super::flights::Through> {
        self.plan
            .as_ref()
            .map_or_else(Vec::new, crate::memory::back::Plan::writes_through)
    }

    /// The copies its shaders are declared to write.
    fn copies(&self) -> Vec<Arc<crate::memory::copy::Copy>> {
        self.plan
            .as_ref()
            .map_or_else(Vec::new, crate::memory::back::Plan::copies_written)
    }

    /// The title copies done on the card in front of its lists, by the
    /// destination copy's serial, with each range.
    fn copied(&self) -> Vec<super::flights::Through> {
        self.steps
            .as_ref()
            .map_or_else(Vec::new, |steps| steps.copied().to_vec())
    }

    /// Its lists' ray-tracing structure work, estimated, which the line
    /// counts as in the air until it lands.
    fn structure(&self) -> u64 {
        self.sides
            .iter()
            .map(|side| side.host.structure_work().0)
            .fold(0, u64::saturating_add)
    }
}

impl Landing {
    /// Publishes the submission collected on this thread to be sent apart,
    /// spec 03 3.11: what it collected, its record round, `round`, and the
    /// copies whose first upload its lead-ins record go to the sender with
    /// the value of the submit fence taken for it; then its
    /// flight goes into the line behind that value, so the next submission
    /// finds it in the air, and while the line holds the most lists it lets
    /// fly the landings are waited for, counted as a flight wait.
    fn publish(mut self, host: &Host, round: Ticket, place: Place) {
        let collected = super::send::finish();
        let written = self.written();
        let lists = self.lists_in_air();
        let firsts = self.firsts.clone();
        let value = host.publish_on(place.queue, |value| {
            super::send::Sending::new((value, place.queue), round, collected, firsts)
        });
        super::beside::sent(place.title, value, place.queue, place.reach);
        self.sent_under(value);
        super::flights::fly(value, &written, lists, Box::new(self));
        wait_for_flights(Why::Most, super::flights::crowded);
    }

    /// The lists it puts in the air for the flights' count: its lead-ins
    /// and the title lists it queued. With `RAVANA_CAP_QUEUED_LISTS=0`, or
    /// when state-only lists are queued, every title list named counts.
    fn lists_in_air(&self) -> usize {
        let named = if CAP_QUEUED_LISTS.on() && STATE_LISTS_OUT.on() {
            self.order
                .iter()
                .filter(|&&index| {
                    self.sides
                        .get(index)
                        .is_some_and(|side| side.host.card_work())
                })
                .count()
        } else {
            self.order.len()
        };
        self.leads.len() + named
    }

    /// Notes on its lists and lead-ins the host queue `which` their runs
    /// go to, for their stamps of the card's clock.
    fn placed_on(&mut self, which: HostQueue) {
        for side in &mut self.sides {
            side.host.placed_on(which);
        }
        for lead in &mut self.leads {
            lead.placed_on(which);
        }
    }

    /// Notes on every list it puts on the queue the value of the submit
    /// fence its submission was given, for their resets.
    fn sent_under(&mut self, value: u64) {
        for side in &mut self.sides {
            side.host.sent_under(value);
        }
        for lead in &mut self.leads {
            lead.sent_under(value);
        }
        if let Some(steps) = self.steps.as_mut() {
            steps.sent_under(value);
        }
        if let Some(tokens) = self.tokens.as_mut() {
            tokens.sent_under(value);
        }
        if let Some((list, _, _)) = self.readbacks.as_mut() {
            list.sent_under(value);
        }
        if let Some(plan) = self.plan.as_mut() {
            plan.sent_under(value);
        }
    }

    /// Sends the submission, its lists on the queue, into the flights'
    /// line behind the next value of the host's fence, landed by the relay
    /// once the card has run it, the slots of grown copies left due for
    /// the submitting side, and while the line holds the most lists it lets
    /// fly the landings waited for, counted as a flight wait; landed at once
    /// when the queue refuses the signal.
    fn fly(mut self, host: &Host, place: Place) {
        match host.signal_next_on(place.queue) {
            Ok(value) => {
                super::beside::sent(place.title, value, place.queue, place.reach);
                self.sent_under(value);
                let written = self.written();
                let lists = self.lists_in_air();
                super::flights::fly(value, &written, lists, Box::new(self));
                wait_for_flights(Why::Most, super::flights::crowded);
            }
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, "a flight's signal was refused");
                self.land(host);
            }
        }
    }

    /// The compare on the card of what its lists' shaders are declared to
    /// write, for the call of its last lists; none when nothing is
    /// compared.
    fn compare_list(&mut self, host: &Host) -> Option<ID3D12CommandList> {
        crate::memory::back::compare_list(host, self.plan.as_mut()?)
    }

    /// The copies of what its lists' shaders are declared to write, for a
    /// call of its own behind its lists, `RAVANA_FETCH_WITH_FLIGHT`; none
    /// when nothing is copied.
    fn copies_list(&mut self, host: &Host) -> Option<ID3D12CommandList> {
        crate::memory::back::copies_list(host, self.plan.as_mut()?)
    }

    /// The title memory its lists' shaders, and the title copies done on
    /// the card in front of them, are declared to write.
    fn written(&self) -> Vec<(u64, u64)> {
        let copied = self
            .steps
            .iter()
            .flat_map(|steps| steps.copied().iter().map(|&(_, range)| range));
        self.sides
            .iter()
            .flat_map(|side| written_by(&side.host))
            .chain(copied)
            .collect()
    }

    /// Lands the submission on `host` once the card has run it, as
    /// [`Landing::land_parts`] does, then makes again the slots of copies
    /// grown copies replaced once those are filled, rounds kept off
    /// meanwhile.
    fn land(self, host: &Host) {
        self.land_parts(host);
        let calm = crate::descriptor::aside::hold_off();
        crate::resource::levels::settle(host);
        drop(calm);
    }

    /// Lands the submission on `host` once the card has run it, as
    /// [`Landing::land_shown`] and then [`Landing::land_rest`] do.
    fn land_parts(mut self, host: &Host) {
        self.land_shown(host);
        self.land_rest();
    }

    /// Lands what title memory and the binds after it find of the
    /// submission on `host`, once the card has run it: the first uploads
    /// noted finished, what the streamed levels' drain sent noted sent if
    /// no value was given and its list recycled, the copies of read-back
    /// objects written into title memory, what shaders wrote brought back
    /// unless the relay took its plan for its batch, with
    /// `RAVANA_RACED_CONSTANTS=1` the constants each list read through the
    /// fed heap compared with their bytes at its submission, and each
    /// list's deferred writes done in the order the lists ran.
    fn land_shown(&mut self, host: &Host) {
        let finished = host.finished();
        for copy in self.firsts.drain(..) {
            copy.note_uploaded(finished);
        }
        if let Some(tokens) = self.tokens.take() {
            tokens.landed(host);
        }
        if let Some((list, landings, _textures)) = self.readbacks.take() {
            crate::memory::readbacks::land(landings);
            self.spent.push(list);
        }
        if let Some(plan) = self.plan.take() {
            let bringing_back = Instant::now();
            crate::memory::back::after(host, plan);
            costs::add(Cost::CopyBack, bringing_back.elapsed(), 0);
        }
        if crate::list::raced::on() {
            for side in &mut self.sides {
                side.host.raced.compare();
            }
        }
        for &index in &self.order {
            if let Some(side) = self.sides.get(index) {
                side.host.finish();
            }
        }
    }

    /// The rest of the submission's landing, once what it shows has landed:
    /// the lead-ins, the steps done on the card and the lists spent
    /// recycled, its lists' upload memory given back and the lists to the
    /// pool, each part timed for its line.
    fn land_rest(self) {
        let started = Instant::now();
        for lead in self.leads {
            lead.recycle();
        }
        let leads = started.elapsed();
        if let Some(steps) = self.steps {
            steps.landed();
        }
        for list in self.spent {
            list.recycle();
        }
        let spent = started.elapsed();
        let mut uploads = std::time::Duration::ZERO;
        for side in self.sides {
            let giving = Instant::now();
            for blocks in side.uploads {
                upload::give_back(blocks);
            }
            uploads += giving.elapsed();
            side.host.recycle();
        }
        let all = started.elapsed();
        rest_spent([
            leads,
            spent.saturating_sub(leads),
            uploads,
            all.saturating_sub(spent).saturating_sub(uploads),
        ]);
    }
}

/// Whether `upload` may wait for a later submission once the staging
/// window is spent: only the texture pass's first upload of a texture
/// other than a video plane, whose slots keep what they showed meanwhile.
/// A
/// draw's or a title copy's own upload never waits, as the spec records
/// it in the list's prelude: the draw reads the texture in that very
/// submission. A copy that was given a picture before still holds it, so
/// an upload of it that waits leaves an older picture on screen, a whole
/// ring of frames old for a video's buffers; and a video plane shows its
/// frame or none. Neither waits, as spec 07 3.8 has it: a ring of video
/// buffers never shows an older picture.
pub fn may_wait(upload: &copies::Upload) -> bool {
    !upload.now && !upload.kept && !upload.copy.filled() && !upload.description.is_plane()
}

/// What a submission's lead-ins upload, spec 07 3.8, staged once ahead of
/// them: each upload the ones `carried` from submissions before and the
/// lists of `sides`, in running order, name, once, for the first list
/// that names it, as the lists behind it find the copy filled, its asks
/// joined as [`copies::Upload::join`] joins them, none whose upload is on
/// its way ahead of the lists but those [`landed_unfilled`] stages; those
/// that may not wait for the staging
/// budget staged on the wide helpers together; a first upload that may
/// wait sent ahead of the lists on the copy queue when it may go, as the
/// spec sends first uploads, its slots then waiting for it to land,
/// and else staged while the budget allows and the cap on lead-ins'
/// staging, `RAVANA_STAGING_CAP_MB`, is not passed, the rest carried to
/// the next submission, as all are when there is no list. With
/// `RAVANA_PASS_LOOKS` at 0 a copy's first ask stands and nothing goes
/// ahead from here, as before. A list that reads a copy in its own
/// submission whose upload staged nothing, its memory not there yet,
/// records the copy's blank once, so it reads a neutral surface rather
/// than black. Per list, its uploads with what was staged.
fn stage_once(
    host: &Host,
    carried: Vec<copies::Upload>,
    sides: &[&HostList],
) -> Vec<Vec<(copies::Upload, Staged)>> {
    if sides.is_empty() {
        for upload in &carried {
            copies::carry(upload);
        }
        return Vec::new();
    }
    let staging = Instant::now();
    let looks = copies::pass_looks();
    let mut named: Vec<ListUpload> = Vec::new();
    let mut places: HashMap<usize, usize> = HashMap::new();
    let firsts = carried.into_iter().map(|upload| (0, upload));
    let rest = sides.iter().enumerate().flat_map(|(index, side)| {
        side.uploads()
            .iter()
            .map(move |upload| (index, upload.clone()))
    });
    for (index, upload) in firsts.chain(rest) {
        let key = Arc::as_ptr(&upload.copy).addr();
        if let Some((_, known)) = places.get(&key).and_then(|&place| named.get_mut(place)) {
            if looks {
                known.join(&upload);
            }
        } else if !crate::resource::ahead::on_way(&upload.copy) || landed_unfilled(&upload) {
            places.insert(key, named.len());
            named.push((index, upload));
        }
    }
    let asking = Instant::now();
    let batched = staging_batch().then(|| ask_staged_together(&upload_spans(&named)));
    lead_in_time(11, asking);
    staging_asked(named.len(), batched.unwrap_or(0));
    let (waiting, wide): (Vec<_>, Vec<_>) =
        named.into_iter().partition(|(_, upload)| may_wait(upload));
    let waiting: Vec<ListUpload> = waiting
        .into_iter()
        .filter(|(_, upload)| !(looks && went_ahead(upload)))
        .collect();
    let mut staged: Vec<Vec<(copies::Upload, Staged)>> =
        std::iter::repeat_with(Vec::new).take(sides.len()).collect();
    let widening = Instant::now();
    let checked = stage_wide(wide);
    lead_in_time(12, widening);
    for ((index, upload), found) in checked {
        let found = found.or_else(|| copies::staged_blank_for(host, &upload));
        if let (Some(found), Some(side)) = (found, staged.get_mut(index)) {
            side.push((upload, found));
        }
    }
    let mut bytes: u64 = staged
        .iter()
        .flatten()
        .map(|(_, found)| found.buffer.size)
        .sum();
    let waited = Instant::now();
    stage_waiting(host, waiting, &mut staged, &mut bytes);
    lead_in_time(16, waited);
    if batched.is_some() {
        ravana_watch::ask::end_batch();
    }
    costs::add(Cost::Textures, staging.elapsed(), bytes);
    staged
}

/// The title memory each upload of `named` reads, as staging asks the
/// write log about it.
pub(crate) fn upload_spans(named: &[ListUpload]) -> Vec<(usize, usize)> {
    named
        .iter()
        .filter_map(|(_, upload)| copies::upload_span(upload))
        .filter_map(|(from, to)| Some((usize::try_from(from).ok()?, usize::try_from(to).ok()?)))
        .collect()
}

/// Asks the write log about `spans` in one batch, spans near each other in
/// one kernel call, so the question staging asks for each upload, after
/// the submission's own question has ended, is answered from the log until
/// the batch ends; how many of them it covers, none where it asked nothing,
/// as fewer than two needed the kernel.
pub(crate) fn ask_staged_together(spans: &[(usize, usize)]) -> usize {
    let _caller = ravana_watch::ask::asking_for("staged batch");
    ravana_watch::ask::batch(spans);
    spans
        .iter()
        .filter(|&&(from, to)| ravana_watch::ask::covered(from, to))
        .count()
}

/// Whether the uploads the lead-ins stage are asked of the write log in
/// one batch before they are staged, so the question staging asks for
/// each, one 64 KiB block at a time and after the submission's own
/// question has ended, is answered from the log: `RAVANA_STAGING_BATCH`,
/// on unless 0.
static STAGING_BATCH: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_STAGING_BATCH",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether the uploads the lead-ins stage are asked in one batch, unless
/// `RAVANA_STAGING_BATCH=0`.
fn staging_batch() -> bool {
    STAGING_BATCH.on()
}

/// The uploads that may wait staged together on the wide helpers in one
/// round, with `RAVANA_STAGING_WIDE=1`.
const STAGING_ROUND: usize = 8;

/// Stages `waiting`, uploads that may wait for a later submission, in their
/// order while the staging budget allows and the cap on lead-ins' staging
/// is not passed, what each staged put among its list's in `staged` and its
/// bytes added to `bytes`, the rest carried: one at a time on this thread,
/// or with `RAVANA_STAGING_WIDE=1` a round of [`STAGING_ROUND`] at a time on
/// the wide helpers, the budget and the cap looked at before each round, so
/// the submitting thread waits for the slowest of a round, not for all.
pub(crate) fn stage_waiting(
    host: &Host,
    waiting: Vec<ListUpload>,
    staged: &mut [Vec<(copies::Upload, Staged)>],
    bytes: &mut u64,
) {
    if !staging_wide() {
        for (index, upload) in waiting {
            if !copies::may_stage() || super::staging::carries(*bytes) {
                copies::carry(&upload);
                continue;
            }
            let began = Instant::now();
            if let Some(found) = copies::staged(host, &upload) {
                copies::spend(found.buffer.size, began.elapsed());
                *bytes += found.buffer.size;
                if let Some(side) = staged.get_mut(index) {
                    side.push((upload, found));
                }
            }
        }
        return;
    }
    let mut left = waiting.into_iter();
    loop {
        let round: Vec<ListUpload> = if copies::may_stage() && !super::staging::carries(*bytes) {
            left.by_ref().take(STAGING_ROUND).collect()
        } else {
            Vec::new()
        };
        if round.is_empty() {
            break;
        }
        for ((index, upload), found) in stage_wide(round) {
            let Some(found) = found else {
                continue;
            };
            *bytes += found.buffer.size;
            if let Some(side) = staged.get_mut(index) {
                side.push((upload, found));
            }
        }
    }
    for (_, upload) in left {
        copies::carry(&upload);
    }
}

/// Whether uploads that may wait are staged a round at a time on the wide
/// helpers, `RAVANA_STAGING_WIDE=1`.
fn staging_wide() -> bool {
    #[cfg(test)]
    if let Some(forced) = STAGING_WIDE_FORCED.get() {
        return forced;
    }
    STAGING_WIDE.on()
}

/// Has the calling test's uploads that may wait staged on the wide helpers
/// or not, whatever `RAVANA_STAGING_WIDE` says; none goes back to it.
#[cfg(test)]
pub(crate) fn force_staging_wide(forced: Option<bool>) {
    STAGING_WIDE_FORCED.set(forced);
}

/// Puts the registry's drain list `drained`, when there is one, ahead of
/// every list of the submission, `lists` in the order they run, the places
/// where its parts begin `cuts` moved behind it, and among its lead-ins
/// `leads`, recycled once the submission has run.
fn put_ahead(
    drained: Option<HostList>,
    leads: &mut Vec<HostList>,
    lists: &mut Vec<Option<ID3D12CommandList>>,
    cuts: &mut [usize],
) {
    let Some(drain) = drained else {
        return;
    };
    lists.insert(0, drain.command_list());
    for cut in cuts {
        *cut += 1;
    }
    leads.insert(0, drain);
}

/// A list's place in its submission and an upload for it.
pub(crate) type ListUpload = (usize, copies::Upload);

/// Whether uploads that may wait are staged a round at a time on the wide
/// helpers: `RAVANA_STAGING_WIDE`, on unless 0.
static STAGING_WIDE: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_STAGING_WIDE",
    ravana_core::switches::Rule::OnUnlessZero,
);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on staging uploads that
    /// may wait on the wide helpers: none as `RAVANA_STAGING_WIDE` says.
    static STAGING_WIDE_FORCED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether `upload`, whose copy's first upload is on its way ahead of the
/// lists, is staged in its own submission all the same: one a draw or a
/// title copy reads there, or work done once, waits for that upload to
/// land, a second at most, as its list would otherwise read the copy
/// unfilled, black or another texture's bytes, and is staged when it
/// landed without filling the copy; one that may wait never is.
fn landed_unfilled(upload: &copies::Upload) -> bool {
    if !upload.kept && !upload.now {
        return false;
    }
    crate::resource::ahead::wait_for(&upload.copy);
    !crate::resource::ahead::on_way(&upload.copy) && !upload.copy.filled()
}

/// Whether `upload`, a first upload that may wait, went ahead of the lists
/// on the copy queue, `crate::resource::ahead`, the slots waiting for its
/// copy made once it has landed.
fn went_ahead(upload: &copies::Upload) -> bool {
    crate::resource::ahead::take(upload)
}

/// The uploads of `named`, each with the list it is for, staged on the
/// wide helpers together, each spent from the staging budget: each with
/// what was staged, none where nothing was due.
fn stage_wide(named: Vec<ListUpload>) -> Vec<(ListUpload, Option<Staged>)> {
    let uploads: Arc<Vec<copies::Upload>> =
        Arc::new(named.iter().map(|(_, upload)| upload.clone()).collect());
    let found: Arc<Vec<Mutex<Option<Staged>>>> = Arc::new(
        std::iter::repeat_with(|| Mutex::new(None))
            .take(uploads.len())
            .collect(),
    );
    let (shared, into) = (Arc::clone(&uploads), Arc::clone(&found));
    crate::memory::wide::each(uploads.len(), move |index| {
        let (Some(host), Some(upload), Some(slot)) =
            (crate::host::made(), shared.get(index), into.get(index))
        else {
            return;
        };
        let began = Instant::now();
        let found = copies::staged(host, upload);
        wide_check_counted(u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX));
        if let Some(staged) = found {
            copies::spend(staged.buffer.size, began.elapsed());
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(staged);
        }
    });
    named
        .into_iter()
        .zip(found.iter())
        .map(|(named, slot)| {
            let staged = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            (named, staged)
        })
        .collect()
}

/// What a list's lead-in came to.
enum Lead {
    /// Nothing to upload, bring up or move: the list goes alone.
    Unneeded,
    /// The lead-in, closed, to go in front of the list.
    Made(Box<HostList>),
    /// The lead-in went into the one its part shares.
    Joined,
    /// The lead-in that would move the list's copies to the states it takes
    /// them in could not be made or closed: the list stays out of the
    /// submission, as its barriers start from states the copies are not in.
    LeftOut,
}

/// What a list's lead-in does: the uploads staged for it, the sides of
/// depth copies with twins it brings up, each with whether the twins are
/// given the depth side's texels, and whether it moves a copy the list
/// names.
struct Needs {
    /// The uploads staged for the list.
    staged: Vec<(copies::Upload, Staged)>,
    /// The depth copies whose sides it brings up.
    brought: Vec<(Arc<PcTexture>, bool)>,
    /// Whether a copy the list names is in another state or layout than the
    /// list takes it in.
    moving: bool,
    /// The moves of laid copies it records: to where the list's own work
    /// took them in, and back to where the title last stated those an
    /// earlier list's own work left elsewhere
    /// (`crate::list::barrier::laid::lead`).
    laid: Vec<crate::list::barrier::laid::lead::Move>,
}

impl Needs {
    /// The lead-in the PC list `side` needs with the uploads `staged` for
    /// it, the sides of its depth copies to bring up worked out now, once,
    /// as that notes where they stand.
    fn of(side: &HostList, staged: Vec<(copies::Upload, Staged)>) -> Self {
        let brought = side.twins_at_submission();
        let laid = crate::list::barrier::laid::lead::moves(side.laid(), side.chose_any());
        let moving = !laid.is_empty()
            || side
                .noted()
                .iter()
                .any(|noted| noted.copy.state() != noted.start);
        Self {
            staged,
            brought,
            moving,
            laid,
        }
    }

    /// Whether it does nothing.
    fn is_empty(&self) -> bool {
        self.staged.is_empty() && self.brought.is_empty() && !self.moving
    }

    /// Whether it at most moves copies: it uploads nothing and brings no
    /// depth copy's sides up.
    fn moves_only(&self) -> bool {
        self.staged.is_empty() && self.brought.is_empty()
    }

    /// The families of the copies it uploads, brings up or moves for the
    /// list `side`, [`family`].
    fn touched<'a>(&'a self, side: &'a HostList) -> impl Iterator<Item = usize> + 'a {
        let uploads = self.staged.iter().map(|(upload, _)| family(&upload.copy));
        let brought = self.brought.iter().map(|(depth, _)| family(depth));
        let moved = side
            .noted()
            .iter()
            .filter(|noted| noted.copy.state() != noted.start)
            .map(|noted| family(&noted.copy));
        let laid = self.laid.iter().map(|moved| family(&moved.copy));
        uploads.chain(brought).chain(moved).chain(laid)
    }
}

/// A texture copy's family, by address: the depth copy a twin or plane
/// belongs to, else the copy itself, as bringing up a depth copy's sides
/// touches all of them.
fn family(copy: &Arc<PcTexture>) -> usize {
    copy.depth_of().map_or_else(
        || Arc::as_ptr(copy).addr(),
        |depth| Arc::as_ptr(&depth).addr(),
    )
}

/// Whether a part's lead-ins go into one list where the order lets them:
/// `RAVANA_JOIN_LEAD_INS`, unless the title's barriers are passed with
/// their textures' layouts, whose copies the lists use without naming
/// them.
fn joins_lead_ins() -> bool {
    JOIN_LEAD_INS.on() && !crate::list::barrier::with_layouts()
}

/// The lead-in a part of a submission shares, spec 03's lead-ins joined:
/// one list in front of the part's first list, made at its first use,
/// holding the lead-in of every list of the part none of whose uploaded,
/// brought up or moved copies a list before it in the part names, as
/// nothing between the two then reads or moves them; the families of the
/// copies the part's lists name so far. The moves of its lists' copies go
/// in one barrier call at its end, as no two of them move one copy.
struct Shared {
    /// Where the part begins among the lists.
    at: usize,
    /// The list, open, once a lead-in went into it.
    list: Option<HostList>,
    /// The families of the copies the part's lists so far name, uploaded
    /// or brought up for them, [`family`].
    named: HashSet<usize>,
    /// The copies whose first upload went into it.
    firsts: Vec<Arc<PcTexture>>,
    /// The moves of its lists' copies, recorded as it closes.
    pending: Vec<Move>,
}

impl Shared {
    /// The shared lead-in of a part beginning at `at` among the lists.
    fn at(at: usize) -> Self {
        Self {
            at,
            list: None,
            named: HashSet::new(),
            firsts: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// Whether the lead-in `needs` of the PC list `side` may go into it: a
    /// list before it in the part names none of the copies it uploads,
    /// brings up or moves.
    fn takes(&self, side: &HostList, needs: &Needs) -> bool {
        needs
            .touched(side)
            .all(|family| !self.named.contains(&family))
    }

    /// Notes the families of the copies `side` names and its lead-in
    /// `needs` uploads or brings up for it.
    fn name(&mut self, side: &HostList, needs: &Needs) {
        let noted = side.noted().iter().map(|noted| family(&noted.copy));
        let laid = side.laid().iter().map(|lay| family(&lay.copy));
        self.named
            .extend(noted.chain(laid).chain(needs.touched(side)));
    }

    /// Records the lead-in `needs` of the PC list `side` into it, made on
    /// `host` at its first use and stamped as a lead-in with
    /// `RAVANA_CARD_TIMES=1`; each copy the list names then known in the
    /// state the list leaves it in, as [`lead_in`] leaves it. As a lead-in
    /// of its own, [`lead_in`], when it cannot be made.
    fn join(
        &mut self,
        host: &Host,
        side: &HostList,
        needs: Needs,
        firsts: &mut Vec<Arc<PcTexture>>,
    ) -> Lead {
        if needs.is_empty() {
            settle(side.noted());
            side.lay_submitted(&[]);
            return Lead::Unneeded;
        }
        if self.list.is_none() {
            let Ok(mut list) = HostList::fresh(host) else {
                return lead_in(host, side, needs, firsts);
            };
            list.time_work(host, Program::Own(crate::output::card_times::LEAD_IN));
            self.list = Some(list);
        }
        let Some(list) = self.list.as_mut() else {
            return lead_in(host, side, needs, firsts);
        };
        let recorded = record_lead(list, side, needs, &mut self.pending);
        self.firsts.extend(recorded.firsts);
        settle(side.noted());
        side.lay_submitted(&recorded.laid);
        Lead::Joined
    }

    /// Closes the shared list if a lead-in went into it, and returns how
    /// many lead-in lists it made, 0 or 1. It records the moves of its
    /// lists' copies first. The list goes in front of the first list whose
    /// lead-in it holds, in `made`, with the copies whose first upload it
    /// carries. A queue call that starts at that place starts with it, and
    /// later queue calls move one place. A list the GPU refuses to close
    /// ends the run, because the copies are already marked in the states
    /// the lists expect.
    fn finish(self, made: &mut LeadIns) -> usize {
        let Some(mut list) = self.list else {
            return 0;
        };
        record_moves(&list, &self.pending);
        if let Err(error) = list.close() {
            crate::failure::fail(&format!(
                "a part's shared lead-in list was refused as it closed: {error}"
            ));
        }
        made.lists.insert(self.at, list.command_list());
        for cut in &mut made.cuts {
            if *cut > self.at {
                *cut += 1;
            }
        }
        made.leads.push(list);
        made.firsts.extend(self.firsts);
        1
    }
}

/// What recording a lead-in noted: each uploaded copy's state before, the
/// textures the twins' bring-up moved with the states they were known in,
/// and the copies whose first upload it carries.
struct Recorded {
    /// The uploaded copies' states before.
    uploaded: Vec<copies::Before>,
    /// The textures moved for the twins, with their states before.
    moved: Vec<(Arc<PcTexture>, u32)>,
    /// The copies whose first upload it carries.
    firsts: Vec<Arc<PcTexture>>,
    /// The moves of laid copies it recorded.
    laid: Vec<crate::list::barrier::laid::lead::Move>,
}

/// Records into `lead` the lead-in `needs` of the PC list `side`: the
/// uploads staged for it, each copy moved to copy-dest for it; then the
/// sides of depth copies with twins it brings up; then the moves of laid
/// copies, in one call; and adds to `pending` the move of each copy it
/// names from its tracked state to the state it takes it in, for
/// [`record_moves`] to record after.
fn record_lead(
    lead: &mut HostList,
    side: &HostList,
    needs: Needs,
    pending: &mut Vec<Move>,
) -> Recorded {
    let mut recorded = Recorded {
        uploaded: Vec::new(),
        moved: Vec::new(),
        firsts: Vec::new(),
        laid: Vec::new(),
    };
    let mut common = false;
    for (upload, staged) in needs.staged {
        if !upload.copy.filled() {
            recorded.firsts.push(Arc::clone(&upload.copy));
        }
        common |= upload.copy.by_title() && upload.copy.laid().is_none();
        recorded
            .uploaded
            .push(copies::record_staged(lead, &upload.copy, staged));
    }
    if common {
        crate::list::barrier::laid::copies_seen(lead.list());
    }
    for (depth, into_twins) in &needs.brought {
        recorded.moved.extend(lead.bring_twins(depth, *into_twins));
    }
    if !needs.laid.is_empty() {
        let barriers = crate::list::barrier::laid::lead::barriers(&needs.laid);
        crate::list::barrier::laid::record_textures(lead.list(), &barriers);
        recorded.laid = needs.laid;
    }
    moves(side.noted(), pending);
    recorded
}

/// Lists left out of their submissions since the start, as their lead-ins
/// could not be made.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// The lead-in list of the PC list `side`, spec 03 and spec 07 3.8: a
/// fresh PC list, closed, recording first the uploads `staged` for it,
/// each copy moved to copy-dest for it; then the sides of depth copies with
/// twins that `side` takes as it finds them and the lists submitted
/// before it left behind, each given the other side's texels, spec 03
/// 3.6; then moving each copy `side` names from the state the lists
/// submitted before it leave it in to the state `side` takes it in. Once
/// it is made and closed, or none is needed, each named copy's tracked
/// state is the state `side` leaves it in and the copies whose first
/// upload it records join `firsts`. When it cannot be made or closed what
/// its recording noted is put back, the twins' states and the uploaded
/// copies' states, stamps, digests and uploads, as it never goes to the
/// queue and the copies are asked again; said once when the list still
/// goes, its uploads and twins left for later, and told as an error, the
/// list left out, when its copies needed moving. With `RAVANA_CARD_TIMES=1`
/// it stamps itself as a lead-in first. `needs` is what the lead-in does,
/// [`Needs::of`].
fn lead_in(host: &Host, side: &HostList, needs: Needs, firsts: &mut Vec<Arc<PcTexture>>) -> Lead {
    let noted = side.noted();
    if needs.is_empty() {
        settle(noted);
        side.lay_submitted(&[]);
        return Lead::Unneeded;
    }
    let moving = needs.moving;
    let Ok(mut lead) = HostList::fresh(host) else {
        return refused(side, moving);
    };
    lead.time_work(host, Program::Own(crate::output::card_times::LEAD_IN));
    let mut pending = Vec::new();
    let recorded = record_lead(&mut lead, side, needs, &mut pending);
    record_moves(&lead, &pending);
    if lead.close().is_ok() {
        firsts.extend(recorded.firsts);
        settle(noted);
        side.lay_submitted(&recorded.laid);
        return Lead::Made(Box::new(lead));
    }
    for (texture, state) in recorded.moved.into_iter().rev() {
        texture.swap_state(state);
    }
    for before in recorded.uploaded.into_iter().rev() {
        before.put_back();
    }
    refused(side, moving)
}

/// What a lead-in of the PC list `side` that could not be made or closed
/// comes to, what its recording noted put back: told as an error, the list
/// left out, when `moving`, as its copies needed moving; else said once,
/// the list going on its own, its uploads and twins left for later, each
/// copy it names known in the state it leaves it in.
fn refused(side: &HostList, moving: bool) -> Lead {
    if moving {
        let count = LEFT_OUT.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 16 || count.is_power_of_two() {
            tracing::error!(target: "d3d12", count, list = side.number(), "a list is left out of its submission: the lead-in that moves its copies to the states it takes them in could not be made");
        }
        return Lead::LeftOut;
    }
    if !LEAD_REFUSED_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "a lead-in list could not be made: its uploads and twins are left for a later submission");
    }
    settle(side.noted());
    side.lay_submitted(&[]);
    Lead::Unneeded
}

/// Notes each `noted` copy's tracked state as the state its list leaves it
/// in, as the list goes to the queue.
fn settle(noted: &[Noted]) {
    for noted in noted {
        noted.copy.swap_state(noted.end);
    }
}

/// A copy's move a lead-in records: the copy, the state it is known in and
/// the state its list takes it in.
type Move = (Arc<PcTexture>, u32, u32);

/// Adds to `pending` the move of each `noted` copy from its tracked state
/// to the state its list takes it in, where they differ.
fn moves(noted: &[Noted], pending: &mut Vec<Move>) {
    pending.extend(noted.iter().filter_map(|noted| {
        let real = noted.copy.state();
        (real != noted.start).then(|| (Arc::clone(&noted.copy), real, noted.start))
    }));
}

/// Records into `lead` the `pending` moves in one barrier call; nothing
/// when there are none.
fn record_moves(lead: &HostList, pending: &[Move]) {
    if pending.is_empty() {
        return;
    }
    let batch: Vec<(&ID3D12Resource, u32, u32)> = pending
        .iter()
        .map(|(copy, before, after)| (copy.texture(), *before, *after))
        .collect();
    copies::transitions(lead.list(), &batch);
}

/// Lists submitted again since their last reset, and of them those whose
/// first submission since the reset held work.
static AGAIN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Notes that the list whose fields are `state` goes to a submission: one
/// submitted again since its last reset is counted ([`again`]), as only
/// the empty PC list put in place of the first goes with it.
fn note_taken(state: &mut ListState) {
    if std::mem::replace(&mut state.taken, true) {
        again(state.taken_worked);
        return;
    }
    state.taken_worked =
        !state.earlier.is_empty() || state.host.as_ref().is_some_and(HostList::worked);
}

/// Counts a list submitted again since its last reset, `worked` where its
/// first submission since the reset held work: the first sixteen of those
/// are warned of, and the count is said at each power of two.
fn again(worked: bool) {
    let all = AGAIN[0].fetch_add(1, Ordering::Relaxed) + 1;
    let with_work = if worked {
        AGAIN[1].fetch_add(1, Ordering::Relaxed) + 1
    } else {
        AGAIN[1].load(Ordering::Relaxed)
    };
    if worked && with_work <= 16 {
        tracing::warn!(target: "d3d12", again = all, with_work, frame = crate::queue::presents(), "a title list that held work, submitted again since its last reset, goes as an empty list: its calls do not run again");
    } else if all.is_power_of_two() {
        tracing::info!(target: "d3d12", again = all, with_work, frame = crate::queue::presents(), "title lists submitted again since their last reset, and of them those that held work");
    }
}

/// Swaps a fresh PC list, left open, for the list's current one, taken
/// as `what`, closing the current one when it is open, left so itself (a
/// list submitted again without a reset) or still recorded: the current
/// one, or `None` without a PC list or a fresh one.
fn swap_out(current: &mut Option<HostList>, host: &Host, what: &str) -> Option<HostList> {
    let held = current.as_mut()?;
    let mut fresh = HostList::fresh(host).ok()?;
    fresh.leave_open().ok()?;
    let mut taken = std::mem::replace(held, fresh);
    if taken.close_for_submission(what).is_err() {
        return None;
    }
    Some(taken)
}

/// Whether the list at `list` was cut at a wait: it has parts before its
/// current one, or waits before the current one's work.
pub fn is_cut(list: &List) -> bool {
    let state = list.lock();
    !state.earlier.is_empty() || !state.gate.is_empty()
}

/// The PC side of `list` taken out for a submission of it whole, a fresh
/// one put in its place; `None` when it has no PC list or none is fresh.
pub fn detach(list: &List, host: &Host) -> Option<Side> {
    let mut state = list.lock();
    note_taken(&mut state);
    let taken = swap_out(&mut state.host, host, "a title list taken whole")?;
    let uploads = std::mem::take(&mut state.uploads);
    Some(Side {
        host: taken,
        uploads,
    })
}

/// The parts of `list` in order, each with the waits before it: its
/// earlier parts, then its current PC list with the waits gathered before
/// its work and the upload memory, a fresh one put in its place.
pub fn detach_parts(list: &List, host: &Host) -> Vec<(Vec<ValueWait>, Side)> {
    let mut state = list.lock();
    note_taken(&mut state);
    let mut parts: Vec<(Vec<ValueWait>, Side)> = state
        .earlier
        .drain(..)
        .map(|part| {
            let side = Side {
                host: part.host,
                uploads: Vec::new(),
            };
            (part.waits, side)
        })
        .collect();
    let gate = std::mem::take(&mut state.gate);
    let uploads = std::mem::take(&mut state.uploads);
    if let Some(taken) = swap_out(&mut state.host, host, "a title list's last part") {
        parts.push((
            gate,
            Side {
                host: taken,
                uploads,
            },
        ));
    } else {
        drop(state);
        for blocks in uploads {
            upload::give_back(blocks);
        }
    }
    parts
}

/// The addresses of `lists`, which tell a list named again.
fn keys(lists: &[&List]) -> Vec<usize> {
    lists
        .iter()
        .map(|list| std::ptr::from_ref(*list).addr())
        .collect()
}

/// A run of `lists` whole, in order, a list named again running again:
/// what the queue runs at once.
pub fn whole(lists: &[&List], host: &Host) -> Run {
    whole_from(&keys(lists), |place| {
        lists.get(place).and_then(|list| detach(list, host))
    })
}

/// A run of the lists `keys` names, in order, a list named again running
/// again, `side_of` giving the side of the list first named at a place.
fn whole_from(keys: &[usize], mut side_of: impl FnMut(usize) -> Option<Side>) -> Run {
    let mut run = Run::default();
    let mut named: Vec<(usize, usize)> = Vec::new();
    for (place, &key) in keys.iter().enumerate() {
        if let Some(&(_, index)) = named.iter().find(|&&(seen, _)| seen == key) {
            run.order.push(index);
            continue;
        }
        if let Some(side) = side_of(place) {
            named.push((key, run.sides.len()));
            run.order.push(run.sides.len());
            run.sides.push(side);
        }
    }
    run
}

/// A list named in a submission: where its last part went and how many
/// parts it gave.
#[derive(Debug, Clone, Copy)]
struct Named {
    /// What tells the list.
    key: usize,
    /// The entry its last part went to.
    entry: usize,
    /// Its last part's side in that entry's run.
    side: usize,
    /// How many parts it gave.
    parts: usize,
}

/// The entries of `lists` cut at their waits: each the waits before it
/// and a run; a new entry starts at every part with waits, parts without
/// join the entry before them. A list named again runs again only when it
/// had one part, in the entry being filled; else the second naming is
/// dropped, said once. Empty entries are left out.
pub fn in_parts(lists: &[&List], host: &Host) -> Vec<(Vec<ValueWait>, Run)> {
    in_parts_from(&keys(lists), |place| {
        lists
            .get(place)
            .map_or_else(Vec::new, |list| detach_parts(list, host))
    })
}

/// [`in_parts`] of the lists `keys` names, `parts_of` giving the parts of
/// the list first named at a place.
fn in_parts_from(
    keys: &[usize],
    mut parts_of: impl FnMut(usize) -> Vec<(Vec<ValueWait>, Side)>,
) -> Vec<(Vec<ValueWait>, Run)> {
    let mut entries: Vec<(Vec<ValueWait>, Run)> = Vec::new();
    let mut named: Vec<Named> = Vec::new();
    for (place, &key) in keys.iter().enumerate() {
        if let Some(seen) = named.iter().find(|seen| seen.key == key) {
            if seen.parts == 1 && seen.entry + 1 == entries.len() {
                if let Some((_, run)) = entries.last_mut() {
                    run.order.push(seen.side);
                }
            } else if !DROPPED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "a list named twice in one submission across its waits runs once");
            }
            continue;
        }
        let parts = parts_of(place);
        let count = parts.len();
        let mut last = None;
        for (waits, side) in parts {
            if !waits.is_empty() || entries.is_empty() {
                entries.push((waits, Run::default()));
            }
            if let Some((_, run)) = entries.last_mut() {
                last = Some(run.sides.len());
                run.order.push(run.sides.len());
                run.sides.push(side);
            }
        }
        if let Some(side) = last {
            named.push(Named {
                key,
                entry: entries.len() - 1,
                side,
                parts: count,
            });
        }
    }
    entries.retain(|(waits, run)| !waits.is_empty() || !run.is_empty());
    entries
}

/// Takes `runs`, the runs of one game submission cut at its waits in the
/// order they go, as one for the textures read back behind them, with
/// read-backs and `RAVANA_READBACKS_WHOLE` on: the lists of each run but
/// the last hold what they wrote for the last, which copies it behind
/// itself with its own. Nothing for fewer than two runs with lists. Whether
/// the runs were taken as one.
pub fn read_backs_together<'a>(runs: impl IntoIterator<Item = &'a mut Run>) -> bool {
    if !crate::resource::read_backs::wanted() || !crate::resource::read_backs::whole() {
        return false;
    }
    let mut runs: Vec<&mut Run> = runs.into_iter().filter(|run| !run.is_empty()).collect();
    if runs.len() < 2 {
        return false;
    }
    let held = Arc::new(crate::resource::read_backs::Held::default());
    let last = runs.len() - 1;
    for (place, run) in runs.iter_mut().enumerate() {
        for side in &mut run.sides {
            side.host.hold_read_backs(Arc::clone(&held), place == last);
        }
    }
    true
}

/// What a list gives a submission once the calls before it are applied:
/// whether it was cut at a wait, and its parts.
type Given = (bool, Vec<(Vec<ValueWait>, Side)>);

/// The lists of a submission whose calls are still being applied: what
/// each gives, filled in by its stream, and the wake of whoever waits for
/// the last.
pub struct Gathered {
    /// Each list's slot, and how many are still to come.
    slots: Mutex<(Vec<Option<Given>>, usize)>,
    /// Woken as the last comes.
    filled: Condvar,
    /// The write log's stamp of the game's submit, each list's side given
    /// it; 0 when questions are not asked ahead.
    put: u64,
    /// When the last list gave what it gives; none before.
    done_at: OnceLock<Instant>,
}

impl std::fmt::Debug for Gathered {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        formatter
            .debug_struct("Gathered")
            .field("lists", &slots.0.len())
            .field("to_come", &slots.1)
            .finish_non_exhaustive()
    }
}

impl Gathered {
    /// Slots for `count` lists, all to come, of a submission whose submit
    /// took the stamp `put`.
    fn new(count: usize, put: u64) -> Self {
        Self {
            slots: Mutex::new(((0..count).map(|_| None).collect(), count)),
            filled: Condvar::new(),
            put,
            done_at: OnceLock::new(),
        }
    }

    /// Fills slot `index` with what its list gives, each side given the
    /// submit's stamp; the last is timed, and asks ahead what the lists
    /// refresh when none was cut at a wait, before it wakes those waiting
    /// and the line.
    fn fill(&self, index: usize, mut given: Given) {
        if self.put != 0 {
            for (_, side) in &mut given.1 {
                side.host.given_at(self.put);
            }
        }
        let (last, asked) = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            let (filled, left) = &mut *slots;
            if let Some(slot) = filled.get_mut(index) {
                *left = left.saturating_sub(usize::from(slot.is_none()));
                *slot = Some(given);
            }
            let last = *left == 0;
            if last {
                let _ = self.done_at.set(Instant::now());
            }
            let whole = filled.iter().flatten().all(|(cut, _)| !cut);
            let asked = (last && self.put != 0 && whole).then(|| {
                let lists: Vec<&HostList> = filled
                    .iter()
                    .flatten()
                    .flat_map(|(_, parts)| parts.iter().map(|(_, side)| &side.host))
                    .collect();
                super::pending::asked_ahead(&lists)
            });
            (last, asked)
        };
        if let Some(ranges) = asked {
            ravana_watch::ask::ahead(self.put, ranges);
        }
        if last {
            self.filled.notify_all();
            crate::queue::jobs::wake();
        }
    }

    /// Whether every list has given what it gives.
    pub fn done(&self) -> bool {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner).1 == 0
    }

    /// When the last list gave what it gives; none while any is still to
    /// come.
    pub fn done_at(&self) -> Option<Instant> {
        self.done_at.get().copied()
    }

    /// Whether every list has given what it gives and one of the parts
    /// they gave, once run, may write the place `wait` looks at, a value
    /// written behind it over the place or its shaders declared to write
    /// it; false while any is still to come.
    pub fn writes(&self, wait: &ValueWait) -> bool {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        slots.1 == 0
            && slots
                .0
                .iter()
                .flatten()
                .flat_map(|(_, parts)| parts.iter())
                .any(|(_, side)| writes_place(&side.host, wait))
    }

    /// Waits until every list has given what it gives.
    pub fn wait(&self) {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        while slots.1 > 0 {
            slots = self
                .filled
                .wait(slots)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// What the lists gave, each once, in their order.
    fn take(&self) -> Vec<Given> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        slots
            .0
            .iter_mut()
            .map(|slot| slot.take().unwrap_or_default())
            .collect()
    }
}

/// A submission whose lists' calls are still being applied, as the line
/// holds it: what the lists give, and for each naming its list's place
/// among them.
#[derive(Debug)]
pub struct Gathering {
    /// What the lists give.
    pub gathered: Arc<Gathered>,
    /// For each naming, its list's place in `gathered`.
    names: Vec<usize>,
}

impl Gathering {
    /// The runs the submission becomes once its lists have given what they
    /// give, as [`whole`] and [`in_parts`] make them: the lists before the
    /// first one cut at a wait as one run, then the rest part by part, each
    /// behind its waits.
    pub fn runs(self) -> (Run, Vec<(Vec<ValueWait>, Run)>) {
        let mut given = self.gathered.take();
        let first = self
            .names
            .iter()
            .position(|&index| given.get(index).is_some_and(|(cut, _)| *cut))
            .unwrap_or(self.names.len());
        let (before, after) = self.names.split_at(first);
        let run = whole_from(before, |place| {
            let parts = before.get(place).and_then(|&index| given.get_mut(index));
            parts
                .and_then(|(_, parts)| parts.pop())
                .map(|(_, side)| side)
        });
        let parts = in_parts_from(after, |place| {
            let parts = after.get(place).and_then(|&index| given.get_mut(index));
            parts.map_or_default(|(_, parts)| std::mem::take(parts))
        });
        (run, parts)
    }
}

/// Writes into the stream of each of `lists`, by address, a submission's
/// last call, which takes the list's PC side out with the parts it was
/// cut into once the calls before it are applied, into what the
/// submission gathers on `host`, each side given `put`, the write log's
/// stamp of the game's submit (0 for none); the gathering, for the line
/// to hold.
///
/// # Safety
///
/// Each of `lists` is a live list.
pub unsafe fn gather(lists: &[usize], host: &'static Host, put: u64) -> Gathering {
    let mut unique: Vec<usize> = Vec::new();
    let names = lists
        .iter()
        .map(|&list| {
            unique
                .iter()
                .position(|&seen| seen == list)
                .unwrap_or_else(|| {
                    unique.push(list);
                    unique.len() - 1
                })
        })
        .collect();
    let gathered = Arc::new(Gathered::new(unique.len(), put));
    for (index, &list) in unique.iter().enumerate() {
        let filling = Arc::clone(&gathered);
        let given = move |this: *mut c_void| {
            let list = unsafe { Object::<List>::state(this) };
            let cut = is_cut(list);
            filling.fill(index, (cut, detach_parts(list, host)));
        };
        let list = std::ptr::with_exposed_provenance_mut::<c_void>(list);
        unsafe { super::thin::write_submitted(list, given) };
    }
    Gathering { gathered, names }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::once_each;

    /// The open uses of a preparation's lists, gathered across its lists,
    /// name each object once in the order first used, by the object and not
    /// by its value, and count every use repeating one before.
    #[test]
    fn open_uses_are_taken_once_each() {
        let (one, two, twin) = (Arc::new(1_u32), Arc::new(2_u32), Arc::new(1_u32));
        let lists = [
            vec![Arc::clone(&two), Arc::clone(&one)],
            vec![Arc::clone(&one), Arc::clone(&twin)],
            vec![Arc::clone(&two), Arc::clone(&two)],
        ];
        let (taken, repeats) = once_each(lists.iter().flatten());
        assert_eq!(taken.len(), 3);
        assert!(Arc::ptr_eq(&taken[0], &two));
        assert!(Arc::ptr_eq(&taken[1], &one));
        assert!(Arc::ptr_eq(&taken[2], &twin));
        assert_eq!(repeats, 3);
        let (none, no_repeats) = once_each(std::iter::empty::<&Arc<u32>>());
        assert_eq!(none.len(), 0);
        assert_eq!(no_repeats, 0);
    }

    /// A submission's lists tell when the last of them gave what it gives:
    /// nothing while one is still to come, then an instant no earlier than
    /// the first list's, which a list given again does not move.
    #[test]
    fn the_last_list_given_is_timed() {
        let gathered = super::Gathered::new(2, 0);
        let before = std::time::Instant::now();
        gathered.fill(0, (false, Vec::new()));
        let one = gathered.done_at();
        gathered.fill(1, (false, Vec::new()));
        let done = gathered.done_at();
        gathered.fill(1, (false, Vec::new()));
        assert!(one.is_none());
        assert!(done.is_some_and(|at| at >= before));
        assert_eq!(gathered.done_at(), done);
        assert!(gathered.done());
    }
}
