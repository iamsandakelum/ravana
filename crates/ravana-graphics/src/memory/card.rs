//! Card sides: a copy that shaders read most is given a buffer in the
//! card's own memory, which shaders bind, beside its PC buffer, which the
//! processor fills; what changed on the PC side is sent across before each
//! submission's lists. How much card memory copies may take, and from
//! what size, is decided once from the card's local budget; a side is
//! granted while the card stays under its fill line and the copies' total
//! under their maximum, and refused, counted and told, otherwise.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use ravana_core::switches::{Flag, Number, Rule};

use super::copy::Copy;
use super::factory::{self, Buffer, Kind};
use crate::host::Host;
use crate::list::host::HostList;

/// A mebibyte.
const MIB: u64 = 1 << 20;

/// A gibibyte.
const GIB: u64 = 1 << 30;

/// The least size of a copy given a card side, PLAN decision 6.1.28's and
/// the spec's launcher's `RAVANA_CARD_BUFFERS_MIN_KB` of 64: every buffer
/// copy, as copies are whole pages of 64 KiB.
const LEAST: u64 = 64 << 10;

/// The largest card side: the compare counts in 32 bits.
pub const LARGEST_SIDE: u64 = GIB;

/// Whether copies get card sides: `RAVANA_CARD_BUFFERS`, on unless 0.
static CARD_BUFFERS: Flag = Flag::new("RAVANA_CARD_BUFFERS", Rule::OnUnlessZero);

/// The least size of a copy given a card side, in MiB:
/// `RAVANA_CARD_BUFFERS_MIN_MB`.
static LEAST_MB: Number = Number::new("RAVANA_CARD_BUFFERS_MIN_MB");

/// The least size in KiB, replacing the MiB one when above 0:
/// `RAVANA_CARD_BUFFERS_MIN_KB`.
static LEAST_KB: Number = Number::new("RAVANA_CARD_BUFFERS_MIN_KB");

/// The most all card sides of buffer copies may take, in MiB:
/// `RAVANA_CARD_BUFFERS_MB`.
static MOST_MB: Number = Number::new("RAVANA_CARD_BUFFERS_MB");

/// Every copy gets a side, however small: `RAVANA_CARD_ALL=1`.
static CARD_ALL: Flag = Flag::new("RAVANA_CARD_ALL", Rule::OnlyIfOne);

/// Whether room is kept on the card for copies not made yet:
/// `RAVANA_CARD_ROOM_FOR_BUFFERS`, on unless 0.
static ROOM_FOR_BUFFERS: Flag = Flag::new("RAVANA_CARD_ROOM_FOR_BUFFERS", Rule::OnUnlessZero);

/// The most windows' card sides may take, in MiB:
/// `RAVANA_CARD_WINDOWS_MB`.
static WINDOWS_MB: Number = Number::new("RAVANA_CARD_WINDOWS_MB");

/// The bytes of card sides of buffer copies alive.
static LIVE: AtomicU64 = AtomicU64::new(0);

/// Sends numbered so far while flights are on, spec 01 2.2's send log:
/// each send of changed runs to card sides takes the next number.
static SENDS: AtomicU64 = AtomicU64::new(0);

/// The send every fetch still to be merged came after, raised as flights
/// land: the send logs keep only later sends.
static LANDED_BEHIND: AtomicU64 = AtomicU64::new(0);

/// The bytes of card sides of windows alive.
static LIVE_WINDOWS: AtomicU64 = AtomicU64::new(0);

/// Card sides refused for want of room, and their bytes.
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// The bytes of the card sides refused for want of room.
static REFUSED_BYTES: AtomicU64 = AtomicU64::new(0);

/// The limits, decided once.
static LIMITS: OnceLock<Limits> = OnceLock::new();

/// A copy and offset ranges of it.
pub type Ranges = (Arc<Copy>, Vec<(u64, u64)>);

/// Copies whose card sides have changes to send; one may be here twice.
static TOUCHED: Mutex<Vec<Weak<Copy>>> = Mutex::new(Vec::new());

/// Puts `copy` on the touched list.
pub fn touch(copy: Weak<Copy>) {
    TOUCHED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(copy);
}

/// Whether card copies are on: `RAVANA_CARD_BUFFERS`, on unless 0.
pub fn on() -> bool {
    CARD_BUFFERS.on()
}

/// How small a copy may be and still get a card side, and how much all
/// card sides of buffer copies and of windows may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The least size, in bytes.
    pub least: u64,
    /// The most all buffer copies' sides take, in bytes.
    pub most: u64,
    /// The most all windows' sides take, in bytes.
    pub windows: u64,
}

/// The limits for a card whose local budget is `budget` bytes, `None` when
/// it is not known, before the switches: by spec 01 3.16's table, but
/// with a card side from 64 KiB on every card, its budget known or not, as
/// PLAN decision 6.1.28 makes the launcher's value the default, within the
/// table's most.
pub const fn limits_for(budget: Option<u64>) -> Limits {
    let Some(budget) = budget else {
        return Limits {
            least: LEAST,
            most: 512 * MIB,
            windows: 0,
        };
    };
    let (least, most) = if budget <= 12 * GIB {
        let share = budget / 100 * 18;
        let most = if share < 512 * MIB {
            512 * MIB
        } else if share > 2048 * MIB {
            2048 * MIB
        } else {
            share
        };
        (LEAST, most)
    } else if budget < 20 * GIB {
        (LEAST, 2048 * MIB)
    } else {
        let quarter = budget / 4;
        (
            LEAST,
            if quarter > 8192 * MIB {
                8192 * MIB
            } else {
                quarter
            },
        )
    };
    let windows = if budget < 8 * GIB {
        0
    } else {
        let share = budget / 100 * 9;
        if share > 1024 * MIB {
            1024 * MIB
        } else {
            share
        }
    };
    Limits {
        least,
        most,
        windows,
    }
}

/// A switch's MiB as bytes, when it is set to a positive number.
fn mib(number: &Number) -> Option<u64> {
    number
        .get()
        .and_then(|value| u64::try_from(value).ok())
        .map(|value| value * MIB)
}

/// The limits for `budget` with the switches applied, logged the first
/// time they are decided.
pub fn limits(budget: Option<u64>) -> Limits {
    *LIMITS.get_or_init(|| {
        let mut limits = limits_for(budget);
        if let Some(least) = mib(&LEAST_MB) {
            limits.least = least.max(MIB);
        }
        if let Some(kib) = LEAST_KB.get().and_then(|value| u64::try_from(value).ok())
            && kib > 0
        {
            limits.least = kib << 10;
        }
        if CARD_ALL.on() {
            limits.least = 0;
        }
        if let Some(most) = mib(&MOST_MB) {
            limits.most = most;
        }
        if let Some(windows) = mib(&WINDOWS_MB) {
            limits.windows = windows;
        }
        tracing::info!(target: "d3d12", budget_mib = budget.map_or(0, |budget| budget >> 20), least_kib = limits.least >> 10, most_mib = limits.most >> 20, windows_mib = limits.windows >> 20, "card sides of copies");
        limits
    })
}

/// Whether a side of `size` bytes fits a card using `used` of `budget`
/// under `line` hundredths of the budget: refused when it would pass it.
pub const fn under_line(used: u64, budget: u64, size: u64, line: u64) -> bool {
    used.saturating_add(size) <= budget / 100 * line
}

/// Adds `[from, to)` to `runs`: joined with the last run when they overlap
/// or touch, else after it.
pub fn join_last(runs: &mut Vec<(u64, u64)>, from: u64, to: u64) {
    match runs.last_mut() {
        Some(last) if from <= last.1 && last.0 <= to => {
            *last = (last.0.min(from), last.1.max(to));
        }
        _ => runs.push((from, to)),
    }
}

/// A card side's PC-side runs not sent yet, and with flights the runs
/// each send took, spec 01 2.2.
#[derive(Debug, Default)]
struct Unsent {
    /// PC-side offsets changed and not sent, in the order they came,
    /// joined with the last where they touch.
    runs: Vec<(u64, u64)>,
    /// Each send's number with the runs it took, oldest first, kept while
    /// a fetch still to be merged may have run ahead of it.
    sent: VecDeque<(u64, Vec<(u64, u64)>)>,
}

/// What a copy's card side holds: the card's buffer, which shaders bind,
/// and the runs of the PC side changed and not sent yet.
#[derive(Debug)]
pub struct CardSide {
    /// The buffer in the card's own memory.
    pub card: Buffer,
    /// The runs not sent and the send log.
    dirty: Mutex<Unsent>,
    /// Whether it is a window's.
    window: bool,
    /// Landings' fetches that read it so far, each once it had run.
    fetched: AtomicU64,
}

impl CardSide {
    /// Notes that a landing's fetch, which reads it as the card holds it
    /// then, later flights' bytes among them, has read it.
    pub fn note_fetched(&self) {
        self.fetched.fetch_add(1, Ordering::AcqRel);
    }

    /// Landings' fetches that read it so far.
    pub fn fetched(&self) -> u64 {
        self.fetched.load(Ordering::Acquire)
    }

    /// Notes `[from, to)` of the PC side changed: joined with the last run
    /// when they overlap or touch.
    pub fn changed(&self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        join_last(
            &mut self
                .dirty
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .runs,
            from,
            to,
        );
    }

    /// Takes the runs changed since the last take, joined; with `number`,
    /// the send taking them, they go into the send log under it, sends
    /// every fetch still to be merged came after leaving it.
    pub fn take(&self, number: Option<u64>) -> Vec<(u64, u64)> {
        let mut unsent = self.dirty.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = super::pieces::join_ranges(&std::mem::take(&mut unsent.runs));
        if let Some(number) = number {
            let landed = LANDED_BEHIND.load(Ordering::Acquire);
            while unsent.sent.front().is_some_and(|(sent, _)| *sent <= landed) {
                unsent.sent.pop_front();
            }
            if !taken.is_empty() {
                unsent.sent.push_back((number, taken.clone()));
            }
        }
        taken
    }

    /// The PC-side runs within `[from, to)` whose bytes the card may not
    /// hold when a fetch that ran behind send `behind` read it, spec 01
    /// 3.13: runs not sent yet, and those of every later send; cut to the
    /// range, sorted and joined.
    pub fn left_out(&self, from: u64, to: u64, behind: u64) -> Vec<(u64, u64)> {
        let unsent = self.dirty.lock().unwrap_or_else(PoisonError::into_inner);
        let later = unsent
            .sent
            .iter()
            .filter(|(number, _)| *number > behind)
            .flat_map(|(_, runs)| runs.iter());
        let cut: Vec<(u64, u64)> = unsent
            .runs
            .iter()
            .chain(later)
            .map(|&(low, high)| (low.max(from), high.min(to)))
            .filter(|&(low, high)| low < high)
            .collect();
        drop(unsent);
        super::pieces::join_ranges(&cut)
    }
}

/// The number of the last send while flights are on: a fetch made after a
/// submission's lists ran behind every send up to it.
pub fn sends() -> u64 {
    SENDS.load(Ordering::Acquire)
}

/// Notes that every fetch still to be merged came after send `number`, as
/// a flight that ran behind it has landed.
pub fn landed_behind(number: u64) {
    LANDED_BEHIND.fetch_max(number, Ordering::AcqRel);
}

impl Drop for CardSide {
    /// Gives its bytes back to the totals.
    fn drop(&mut self) {
        let total = if self.window { &LIVE_WINDOWS } else { &LIVE };
        total.fetch_sub(self.card.size, Ordering::Relaxed);
    }
}

/// The room kept on the card for buffer copies not made yet, spec 01
/// 3.16, of a maximum of `most` bytes with `live` bytes of card sides
/// alive and `refused` bytes refused for want of room: the maximum up to
/// 1 GiB less both, as a refused copy is not asked for again.
pub const fn kept_for(most: u64, live: u64, refused: u64) -> u64 {
    let most = if most < 1 << 30 { most } else { 1 << 30 };
    most.saturating_sub(live.saturating_add(refused))
}

/// The room the copies of the title's textures keep on a card of `budget`
/// bytes for buffer copies not made yet, spec 07 3.13: with card copies
/// on and room kept for them, [`kept_for`] the copies' maximum; else none.
pub fn room_kept(budget: Option<u64>) -> u64 {
    if !CARD_BUFFERS.on() || !ROOM_FOR_BUFFERS.on() {
        return 0;
    }
    kept_for(
        limits(budget).most,
        LIVE.load(Ordering::Relaxed),
        REFUSED_BYTES.load(Ordering::Relaxed),
    )
}

/// A card side of `size` bytes for a copy, a window's when `window`, when
/// the card has room for it, spec 01 3.16: card copies on, the size at
/// least the least and below 1 GiB, a maximum above none, the card under
/// its fill line with it (97 hundredths for buffer copies with room kept
/// for them, else 80; 80 for windows), and the copies' total within the
/// maximum; its bytes are then counted in the card's account. A buffer
/// copy refused for want of room is counted and told, the first 64 and
/// then every 32nd.
pub fn grant(host: &Host, size: u64, window: bool) -> Option<CardSide> {
    if !CARD_BUFFERS.on() || size >= LARGEST_SIDE {
        return None;
    }
    let memory = host.adapter().and_then(crate::video::video_memory);
    let budget = memory
        .map(|memory| memory.budget)
        .filter(|&budget| budget > 0);
    let limits = limits(budget);
    let (most, total) = if window {
        (limits.windows, &LIVE_WINDOWS)
    } else {
        (limits.most, &LIVE)
    };
    if (size < limits.least && !window) || most == 0 {
        return None;
    }
    if let (Some(memory), Some(budget)) = (memory, budget) {
        let line = if !window && ROOM_FOR_BUFFERS.on() {
            97
        } else {
            80
        };
        if !under_line(memory.used, budget, size, line) {
            if !window {
                let refused = REFUSED.fetch_add(1, Ordering::Relaxed);
                REFUSED_BYTES.fetch_add(size, Ordering::Relaxed);
                if refused < 64 || refused.is_multiple_of(32) {
                    tracing::info!(target: "d3d12", size, used_mib = memory.used >> 20, budget_mib = budget >> 20, line, live_mib = LIVE.load(Ordering::Relaxed) >> 20, most_mib = most >> 20, "a copy's card side was refused: the card is full to its line");
                }
            }
            return None;
        }
    }
    if total.fetch_add(size, Ordering::Relaxed) + size > most {
        total.fetch_sub(size, Ordering::Relaxed);
        return None;
    }
    let Some(card) = factory::make(host, Kind::Unordered, size) else {
        total.fetch_sub(size, Ordering::Relaxed);
        return None;
    };
    crate::resource::room::count_card(size);
    Some(CardSide {
        card,
        dirty: Mutex::new(Unsent::default()),
        window,
        fetched: AtomicU64::new(0),
    })
}

/// The bytes card sides of buffer copies and of windows take, and the
/// sides refused for want of room with their bytes.
pub fn totals() -> (u64, u64, u64, u64) {
    (
        LIVE.load(Ordering::Relaxed),
        LIVE_WINDOWS.load(Ordering::Relaxed),
        REFUSED.load(Ordering::Relaxed),
        REFUSED_BYTES.load(Ordering::Relaxed),
    )
}

/// Records on `list` the copies of the `runs` of the PC side of `copy`
/// into its card side, read as the list runs: the send of a side whose
/// bytes could not be taken, and of every side with `RAVANA_SEND_OWN=0`.
pub fn from_pc_side(list: &HostList, copy: &Copy, runs: &[(u64, u64)]) {
    let Some(card) = copy.card() else {
        return;
    };
    for &(from, to) in runs {
        unsafe {
            list.list().CopyBufferRegion(
                &card.card.resource,
                card.card.at + from,
                &copy.buffer().resource,
                copy.buffer().at + from,
                to - from,
            );
        }
    }
}

/// Sends what changed on the PC sides of the touched copies to their card
/// sides, before a submission's lists, spec 01 3.8 step 13: the runs'
/// bytes taken now into memory of the send's own, [`super::own::take`],
/// which the send's list holds until it has run, and brought from there to
/// the card sides on a PC list of its own, put on the queue ahead of the
/// lists and not waited for, so the card does it right before them, the
/// bytes being those of this moment however the PC sides are written
/// after; without that memory every run is copied from its PC side. A copy
/// sent for the first time is shown to the first-show meter. Card buffers
/// start common, and the list goes to the queue in a call of its own, so
/// they need no barrier after it. With flights on the send takes the next
/// number and each card side logs its runs under it, spec 01 2.2. The
/// copies sent, with their runs, and the list, kept until the card has run
/// it.
pub fn send(host: &Host) -> (Vec<Ranges>, Option<HostList>) {
    send_then(host, |_, _, _| {})
}

/// [`send`], with `then` recorded on the send's list behind the sends
/// before it goes to the queue, given the copies sent with their runs and
/// the state each card side is left in, in their order: the send and what
/// follows it reach the queue in one call.
pub fn send_then(
    host: &Host,
    then: impl FnOnce(&HostList, &[Ranges], &[u32]),
) -> (Vec<Ranges>, Option<HostList>) {
    let touched = std::mem::take(&mut *TOUCHED.lock().unwrap_or_else(PoisonError::into_inner));
    if touched.is_empty() {
        return (Vec::new(), None);
    }
    let mut copies: Vec<Arc<Copy>> = touched.iter().filter_map(Weak::upgrade).collect();
    copies.sort_by_key(|copy| Arc::as_ptr(copy).addr());
    copies.dedup_by_key(|copy| Arc::as_ptr(copy).addr());
    let Ok(mut list) = HostList::fresh(host) else {
        tracing::warn!(target: "d3d12", "no PC list to send copies to the card with");
        return (Vec::new(), None);
    };
    list.time_work(
        host,
        crate::output::card_times::Program::Own("card sides sent"),
    );
    let number = crate::list::flights::on().then(|| SENDS.load(Ordering::Acquire) + 1);
    let sent: Vec<Ranges> = copies
        .into_iter()
        .filter_map(|copy| {
            let runs = copy.take_changes_sent(number);
            (copy.card().is_some() && !runs.is_empty()).then_some((copy, runs))
        })
        .collect();
    if sent.is_empty() {
        list.recycle();
        return (sent, None);
    }
    let states = if let Some(own) = super::own::take(host, &sent) {
        own.record(&mut list, &sent)
    } else {
        for (copy, runs) in &sent {
            from_pc_side(&list, copy, runs);
        }
        vec![super::own::COPY_DEST; sent.len()]
    };
    then(&list, &sent, &states);
    if let Err(error) = list.close() {
        crate::failure::fail(&format!(
            "the copies sent to the card were refused: {error}"
        ));
    }
    host.queue_lists(&[list.command_list()]);
    if let Some(number) = number {
        SENDS.store(number, Ordering::Release);
    }
    for (copy, runs) in &sent {
        if copy.first_send() {
            super::meter::shown(copy.serial());
        }
        let bytes = runs.iter().map(|&(from, to)| to.saturating_sub(from)).sum();
        super::census::count(copy.class(), super::census::Work::Sent, bytes);
    }
    (sent, Some(list))
}
