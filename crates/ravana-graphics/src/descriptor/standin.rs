//! What a slot programs may pick by index shows while the copy of the
//! texture its record names is not on the card yet, spec 05 3.20. Such a
//! slot is read by every list that names it by index, those already on the
//! card among them, so it shows a copy only once every list that may read
//! it finds the copy's picture there: the submission that ran the copy's
//! first upload has finished, or its upload ahead of the lists has landed.
//! Until then it keeps what it showed, its old picture where the new view
//! reads alike or nothing, never a stand-in of its own: a grey texel at
//! half cover drew an alpha-cut card's whole quad, trees and signs flashing
//! as half-white boxes at night. A slot is held so when the texture pass or
//! a table's view made in place for programs that pick by index makes it
//! for a copy not on the card, or when anything else makes it for a copy
//! whose first upload is on its way; a draw's own slots, a bake's and those
//! a list readies for itself show their copies at once, as their lists'
//! own submissions fill them before they run. A held slot is made again
//! before the next submission's lists once its copy is on the card, gone,
//! or held 120 frames. The runtime holds slots so unless
//! `RAVANA_SHOW_AFTER=0`, which shows every copy at once, before it is
//! filled; until it starts, as in tests, nothing is held. A line a second
//! tells the views made over copies not on the card where other lists may
//! read them, which holds keep at none, and the slots made again; another
//! the holds.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::pc;
use crate::host::Host;
use crate::resource::copies::{self, PcTexture};

/// Whether slots wait for their copies to be on the card:
/// `RAVANA_SHOW_AFTER`, on unless 0.
static SHOW_AFTER: Flag = Flag::new("RAVANA_SHOW_AFTER", Rule::OnUnlessZero);

/// Whether slots wait for their copies, as the runtime set them.
static ON: AtomicBool = AtomicBool::new(false);

/// Views made over copies not on the card where other lists may read them,
/// and held slots made again once their copies were on the card.
static COUNTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// What [`COUNTS`] held when the line last told them.
static TOLD: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

thread_local! {
    /// The copy the view this thread made last was held back for.
    static NOTED: RefCell<Option<Weak<PcTexture>>> = const { RefCell::new(None) };

    /// Whether the slots this thread makes now are made for programs that
    /// pick them by index, the copies' uploads asked right after, and
    /// whether only copies made within the last second wait so; none
    /// outside such makings.
    static HOLDING: Cell<Option<bool>> = const { Cell::new(None) };

    /// Whether the slots this thread makes now are read only by lists
    /// recorded from now on: a draw's table made afresh, a staged view, a
    /// kept table.
    static OWN: Cell<bool> = const { Cell::new(false) };
}

/// Turns the waits for copies on or off for every slot made after.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Release);
}

/// Whether slots wait for their copies to be on the card.
pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// Turns the waits for copies on as `RAVANA_SHOW_AFTER` says, as the
/// runtime starts, and their lines a second on either way, so a run with
/// them off tells the views it showed over copies not on the card.
pub fn set_by_switch() {
    set_on(SHOW_AFTER.on());
    crate::output::meter::add_speaker(speak);
}

/// Runs `work` with the slots it makes made for programs that pick them by
/// index, their copies' uploads asked right after: a slot whose copy is
/// not on the card keeps what it showed, only for copies made within the
/// last second when `fresh`.
pub fn holding<T>(fresh: bool, work: impl FnOnce() -> T) -> T {
    let before = HOLDING.replace(Some(fresh));
    let done = work();
    HOLDING.set(before);
    done
}

/// Runs `work` with the slots it makes read only by lists recorded from
/// now on, whose submissions bring their copies up before they run.
pub fn own<T>(work: impl FnOnce() -> T) -> T {
    let before = OWN.replace(true);
    let done = work();
    OWN.set(before);
    done
}

/// Whether the slots this thread makes now are read only by lists recorded
/// from now on.
pub fn owned() -> bool {
    OWN.get()
}

/// Whether a slot this thread makes now over `copy`, a copy of a texture
/// the title fills, keeps what it showed rather than show the copy: waits
/// on, a slot other lists may read, made for no bake and readied by no
/// list for itself, and the copy not on the card while the texture pass
/// or a table made in place brings it up, only one made within the last
/// second for the latter, or while its first upload is on its way. Such a
/// copy, made for the texture pass, is noted as asked, as the pass asks it
/// right after.
pub fn holds_back(copy: &PcTexture, readied: bool) -> bool {
    if !on() || OWN.get() || readied || copies::baking() || copies::on_card(copy) {
        return false;
    }
    let frame = crate::queue::presents();
    match HOLDING.get() {
        Some(fresh) if !fresh || copy.fresh() => {
            copy.note_asked(frame);
            true
        }
        _ => copy.asked_within(frame),
    }
}

/// Counts a view made over `copy`, a copy of a texture the title fills, in
/// a slot other lists may read, made for no bake and readied by no list
/// for itself, while its first upload is on its way and it is not on the
/// card: a view standing in for an upload to come, which the waits keep
/// at none.
pub fn count_shown(copy: &PcTexture, readied: bool) {
    if OWN.get() || readied || copies::baking() || copies::on_card(copy) {
        return;
    }
    if copy.asked_within(crate::queue::presents()) {
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
    }
}

/// Notes that the view this thread made was held back for `copy`.
pub fn note(copy: &Arc<PcTexture>) {
    NOTED.with(|noted| *noted.borrow_mut() = Some(Arc::downgrade(copy)));
}

/// Whether the view this thread made last was held back, the note kept.
pub fn noted() -> bool {
    NOTED.with(|noted| noted.borrow().is_some())
}

/// Takes the copy the view this thread made last was held back for, if
/// any.
pub fn take_noted() -> Option<Weak<PcTexture>> {
    NOTED.with(|noted| noted.borrow_mut().take())
}

/// What [`HOLD_COUNTS`] held when the line last told them.
static HOLDS_TOLD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The microseconds the holds that ended once their copies were on the
/// card lasted, summed and at most, since the line last told them.
static HELD_FOR: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The slots held when the line last counted them, which no second without
/// a hold begun or ended changes.
static HELD_TOLD: AtomicU64 = AtomicU64::new(0);

/// Tells the holds of the last second when there were any: slots held,
/// those made again once their copies were on the card, with the
/// milliseconds those holds lasted on average and at most, those made
/// again as their time ran out or their copies went, and the slots held
/// now; the slots held handed to Ravana's panels every second while one
/// shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds are far below 2^52"
)]
fn speak_holds() {
    let [begun, filled, out] = hold_counts();
    let begun = begun.saturating_sub(HOLDS_TOLD[0].swap(begun, Ordering::Relaxed));
    let filled = filled.saturating_sub(HOLDS_TOLD[1].swap(filled, Ordering::Relaxed));
    let out = out.saturating_sub(HOLDS_TOLD[2].swap(out, Ordering::Relaxed));
    let slots = |held: u64| f64::from(u32::try_from(held).unwrap_or(u32::MAX));
    if begun + filled + out == 0 {
        crate::output::overlay::holds_second(slots(HELD_TOLD.load(Ordering::Relaxed)));
        return;
    }
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner).len();
    let counted = u64::try_from(held).unwrap_or(u64::MAX);
    HELD_TOLD.store(counted, Ordering::Relaxed);
    crate::output::overlay::holds_second(slots(counted));
    let [sum, most] = HELD_FOR
        .each_ref()
        .map(|time| time.swap(0, Ordering::Relaxed));
    let mean_ms = sum as f64 / filled.max(1) as f64 / 1_000.0;
    let most_ms = most as f64 / 1_000.0;
    tracing::info!(target: "d3d12", begun, on_the_card = filled, mean_ms = format_args!("{mean_ms:.1}"), most_ms = format_args!("{most_ms:.1}"), given_up = out, held, "slots kept on what they showed while their new copies go up to the card, in the last second");
}

/// Tells, a frame over the second's `frames`, the views made over copies
/// not on the card where other lists may read them and the held slots made
/// again once their copies were on the card, handing both to Ravana's
/// panels every second while one shows, and the line of holds; no line in
/// a second without either.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's views are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    speak_holds();
    let (shown, remade) = counts();
    let shown = shown.saturating_sub(TOLD[0].swap(shown, Ordering::Relaxed));
    let remade = remade.saturating_sub(TOLD[1].swap(remade, Ordering::Relaxed));
    let frames = frames.max(1) as f64;
    let (shown, remade) = (shown as f64 / frames, remade as f64 / frames);
    crate::output::overlay::standing_second(shown, remade);
    if shown + remade == 0.0 {
        return;
    }
    tracing::info!(
        target: "d3d12",
        shown = format_args!("{shown:.1}"),
        made_again = format_args!("{remade:.1}"),
        "texture views standing in for uploads to come, a frame"
    );
}

/// Whether a slot rewritten with a view of the same texture, or one of its
/// description placed elsewhere or in another size, whose copy is not on
/// the card yet keeps showing what it showed until that copy is, as the
/// reference holds such slots: `RAVANA_TEXTURE_HOLDS`, on unless 0.
static HOLDS: Flag = Flag::new("RAVANA_TEXTURE_HOLDS", Rule::OnUnlessZero);

/// The most frames a slot is held before it is made again whatever its
/// copy holds.
const HOLD_FRAMES: u64 = 120;

/// A slot keeping what it showed until a copy is on the card.
#[derive(Debug)]
struct Hold {
    /// Its title handle.
    handle: usize,
    /// The copy its record shows now.
    copy: Weak<PcTexture>,
    /// The frame the hold began in.
    frame: u64,
    /// When it began.
    began: Instant,
}

/// The slots held.
static HELD: Mutex<Vec<Hold>> = Mutex::new(Vec::new());

/// Holds begun, and those made again once their copies were on the card
/// or their time ran out, so far.
static HOLD_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether slots are held while their new copies of the same texture go
/// up to the card.
pub fn holds() -> bool {
    HOLDS.on()
}

/// Notes that the slot at title handle `handle` keeps what it showed while
/// `copy`, the copy its record shows now, goes up to the card: it is made
/// again once that copy is on the card, gone, or 120 frames have passed,
/// once.
pub fn hold(handle: usize, copy: &Arc<PcTexture>) {
    let entry = Hold {
        handle,
        copy: Arc::downgrade(copy),
        frame: crate::queue::presents(),
        began: Instant::now(),
    };
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = held.iter_mut().find(|known| known.handle == handle) {
        if !std::ptr::eq(known.copy.as_ptr(), Arc::as_ptr(copy)) {
            *known = entry;
        }
        return;
    }
    held.push(entry);
    HOLD_COUNTS[0].fetch_add(1, Ordering::Relaxed);
}

/// Holds begun, slots made again once their copies were on the card, and
/// those made again as their time ran out or their copies went, so far.
pub fn hold_counts() -> [u64; 3] {
    HOLD_COUNTS
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

/// The title handles of the held slots whose copies are on the card now,
/// gone, or held 120 frames, taken off the holds.
fn holds_over() -> Vec<usize> {
    let frame = crate::queue::presents();
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut over = Vec::new();
    held.retain(|entry| {
        let there = entry.copy.upgrade().map(|copy| copies::on_card(&copy));
        let late = frame >= entry.frame + HOLD_FRAMES;
        match there {
            Some(false) if !late => true,
            Some(true) => {
                HOLD_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                COUNTS[1].fetch_add(1, Ordering::Relaxed);
                let micros = u64::try_from(entry.began.elapsed().as_micros()).unwrap_or(u64::MAX);
                HELD_FOR[0].fetch_add(micros, Ordering::Relaxed);
                HELD_FOR[1].fetch_max(micros, Ordering::Relaxed);
                over.push(entry.handle);
                false
            }
            _ => {
                HOLD_COUNTS[2].fetch_add(1, Ordering::Relaxed);
                over.push(entry.handle);
                false
            }
        }
    });
    over
}

/// Makes again for a draw on `host`, before a submission's lists run, the
/// held slots whose copies are on the card now, gone or held too long,
/// from their records, each in the first registered heap holding it while
/// it has its card side.
pub fn swap(host: &Host) {
    let over = holds_over();
    for handle in over {
        super::heap::holding(handle, |heap, slot| {
            if let Some(card) = heap.made_card_side() {
                pc::rebuild_slot(host, &card, heap, slot, true);
            }
        });
    }
}

/// Views made over copies not on the card where other lists may read
/// them, and held slots made again once their copies were on the card, so
/// far.
pub fn counts() -> (u64, u64) {
    (
        COUNTS[0].load(Ordering::Relaxed),
        COUNTS[1].load(Ordering::Relaxed),
    )
}
