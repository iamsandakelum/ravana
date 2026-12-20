//! View slots the title gives back to its view heap's pool of single
//! views, held back from the pool until no list in flight can name
//! them, unless `RAVANA_FREED_SLOTS_WAIT=0` while the registry does not
//! serve slots. The pool hands out the slot freed last at once, with no
//! frame count or fence, and the free stores the pool's link over the
//! record's first word, while lists recorded before the free, and some
//! recorded after it in the frame being made, still pick the slot by an
//! index in their data. On the console the card has run them by then;
//! here it runs frames behind, and the slot's card side, made again for
//! the next view the title wrote there or as a record that names
//! nothing, showed those lists another object's texture, one not filled
//! yet, or the null: objects flashed brighter or darker for a frame or
//! two. So a freed slot goes back to the pool once three frames have
//! begun since its free and the card has finished every submission
//! given a value by then, those published to be sent and not yet
//! signalled among them; its card side shows what it showed until then
//! and is made null just before. Slots go back at each free and at each
//! frame's first graphics draw (`crate::draw::bake`), not at each
//! submission, as giving one back makes its card side and lets its
//! texture go, and its image handle with `RAVANA_IMAGE_HANDLES=1`. Past
//! 65,536 slots waiting the oldest go back early, counted and said once,
//! as the pool keeps no count and hands out nothing once empty. A line a
//! second tells the slots held back and given back.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};

use crate::resource::events::placing;

/// Whether freed slots are held back while the registry does not serve
/// slots: `RAVANA_FREED_SLOTS_WAIT`, on unless 0.
static WAIT: Flag = Flag::new("RAVANA_FREED_SLOTS_WAIT", Rule::OnUnlessZero);

/// The frames that begin between a slot's free and the value it waits for.
const FRAMES: u64 = 3;

/// The slots held back at most; past it the oldest go back early.
const LIMIT: usize = 65_536;

/// The call that gives a slot back to the title's pool: the title's
/// function as it was.
static PUSH: OnceLock<fn(usize)> = OnceLock::new();

/// A slot held back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waiting {
    /// Its record's address.
    handle: usize,
    /// The frames begun at its free.
    frame: u64,
    /// The highest value of the submit fence handed out once [`FRAMES`]
    /// frames had begun since its free; 0 until then.
    stamp: u64,
}

/// The slots held back, oldest first, and how many at the front have their
/// values: every one past those has none yet.
#[derive(Debug)]
struct Queue {
    /// The slots, oldest first.
    entries: VecDeque<Waiting>,
    /// How many at the front are stamped.
    stamped: usize,
}

impl Queue {
    /// An empty queue.
    const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            stamped: 0,
        }
    }

    /// Holds back the slot at `handle`, freed with `frame` frames begun.
    fn push(&mut self, handle: usize, frame: u64) {
        self.entries.push_back(Waiting {
            handle,
            frame,
            stamp: 0,
        });
    }

    /// With `frame` frames begun, stamps `numbered` on the slots freed
    /// [`FRAMES`] frames before or earlier, then takes off the front those
    /// whose stamp the card has `finished`, and the oldest past [`LIMIT`]:
    /// their handles, and how many of them went early.
    fn take_due(&mut self, frame: u64, numbered: u64, finished: u64) -> (Vec<usize>, u64) {
        let stamp = numbered.max(1);
        while let Some(entry) = self.entries.get_mut(self.stamped) {
            if frame < entry.frame.saturating_add(FRAMES) {
                break;
            }
            entry.stamp = stamp;
            self.stamped += 1;
        }
        let mut due = Vec::new();
        let mut early = 0;
        while let Some(&entry) = self.entries.front() {
            let ready = entry.stamp != 0 && finished >= entry.stamp;
            if !ready && self.entries.len() <= LIMIT {
                break;
            }
            early += u64::from(!ready);
            due.push(entry.handle);
            self.entries.pop_front();
            if entry.stamp != 0 {
                self.stamped = self.stamped.saturating_sub(1);
            }
        }
        (due, early)
    }
}

/// The slots held back.
static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());

/// Whether any slot is held back, read with no lock.
static ANY: AtomicBool = AtomicBool::new(false);

/// Where [`COUNTS`] counts slots held back.
const HELD: usize = 0;

/// Where it counts slots given back.
const GIVEN: usize = 1;

/// Where it counts slots given back early for [`LIMIT`].
const EARLY: usize = 2;

/// Slots held back, given back and given back early, since the start.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// What [`COUNTS`] held when the line last told them.
static TOLD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The most slots held back at once since the start.
static MOST: AtomicU64 = AtomicU64::new(0);

/// Whether a slot given back early was said.
static EARLY_SAID: AtomicBool = AtomicBool::new(false);

/// The frames a test has begun, read in place of the frames begun when
/// not 0.
#[cfg(test)]
pub(crate) static FRAMES_TESTED: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// What a test on this thread takes `RAVANA_FREED_SLOTS_WAIT` to say,
    /// none for the switch.
    pub(crate) static WAIT_TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The frames begun, or a test's.
fn frames() -> u64 {
    #[cfg(test)]
    {
        let tested = FRAMES_TESTED.load(Ordering::Relaxed);
        if tested != 0 {
            return tested;
        }
    }
    crate::frames_begun()
}

/// Whether freed slots are held back: while the registry serves slots, and
/// otherwise as `RAVANA_FREED_SLOTS_WAIT` says, or a test on this thread.
pub fn wanted() -> bool {
    if placing::serving() {
        return true;
    }
    #[cfg(test)]
    if let Some(tested) = WAIT_TESTED.get() {
        return tested;
    }
    WAIT.on()
}

/// Sets the call that gives a slot back to the title's pool, the function
/// as it was, and gives the meter the line a second; false when one was
/// set already.
pub fn set_push(push: fn(usize)) -> bool {
    let set = PUSH.set(push).is_ok();
    if set {
        crate::output::meter::add_speaker(speak);
    }
    set
}

/// The slots held back, given back and given back early for the limit,
/// since the start.
pub fn counts() -> [u64; 3] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// The slots held back now.
pub fn waiting() -> usize {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entries
        .len()
}

/// The title gives back the view slot whose record is at `handle`: held
/// back as [`wanted`] says, its card side left showing what it showed,
/// else given back at once; then the slots whose time has come go back, as
/// [`give_back`] says.
pub fn freeing(handle: usize) {
    let Some(&push) = PUSH.get() else {
        return;
    };
    if !wanted() {
        push(handle);
        return;
    }
    let held = {
        let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        queue.push(handle, frames());
        ANY.store(true, Ordering::Release);
        queue.entries.len()
    };
    COUNTS[HELD].fetch_add(1, Ordering::Relaxed);
    MOST.fetch_max(u64::try_from(held).unwrap_or(u64::MAX), Ordering::Relaxed);
    give_back();
}

/// Gives back to the title's pool, oldest first, the slots held back whose
/// time has come: once three frames have begun since a slot's free, the
/// highest value of the submit fence handed out then, those published and
/// not yet signalled among them, is the one it waits for, and it goes back
/// once the card has finished that value; past 65,536 held back the
/// oldest go back early, counted and said once. Each one's card side is made null
/// first, as the title may write another view in it the moment it is
/// back, and it names no image handle, its kind word the kind of none.
/// Nothing, with no lock taken, while none is held.
pub fn give_back() {
    let Some(&push) = PUSH.get() else {
        return;
    };
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let host = crate::host::made();
    let finished = host.map_or(0, crate::host::Host::finished);
    let (due, early) = {
        let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = queue.take_due(frames(), crate::host::numbered(), finished);
        ANY.store(!queue.entries.is_empty(), Ordering::Release);
        taken
    };
    if early > 0 {
        COUNTS[EARLY].fetch_add(early, Ordering::Relaxed);
        if !EARLY_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", limit = LIMIT, "more freed view slots wait than the limit: the oldest go back to the game's pool before the lists that may name them have run");
        }
    }
    for handle in due {
        if let Some(host) = host {
            super::heap::holding(handle, |heap, slot| {
                if let Some(pc) = heap.card_side() {
                    super::pc::null_slot(host, &pc, slot, None, pc.built_key(slot));
                }
            });
        }
        unsafe { super::image_handles::freed(handle) };
        unsafe { super::buffer_handles::freed(handle) };
        push(handle);
        COUNTS[GIVEN].fetch_add(1, Ordering::Relaxed);
    }
}

/// Tells, in a second when slots were held back or given back, those held
/// back and given back a frame, those given back early for the limit, the
/// slots held back now and the most held back at once since the start.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's slots are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let now = counts();
    let [held, given, early] = [HELD, GIVEN, EARLY]
        .map(|place| now[place].saturating_sub(TOLD[place].swap(now[place], Ordering::Relaxed)));
    if held + given == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    tracing::info!(
        target: "d3d12",
        held = format_args!("{:.1}", held as f64 / frames),
        given_back = format_args!("{:.1}", given as f64 / frames),
        early,
        waiting = waiting(),
        most = MOST.load(Ordering::Relaxed),
        "view slots the game freed, held back from its pool until no list in flight can name them, a frame (RAVANA_FREED_SLOTS_WAIT)"
    );
}

#[cfg(test)]
pub(crate) mod tests;
