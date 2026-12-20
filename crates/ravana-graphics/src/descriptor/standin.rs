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
//! as its upload ahead lands, on the thread that saw it land, or before
//! the next submission's lists once its copy is on the card, gone, or held
//! 120 frames. The runtime holds slots so unless `RAVANA_SHOW_AFTER=0`,
//! which shows every copy at once, before it is filled; until it starts,
//! as in tests, nothing is held. A held slot that shows nothing, nothing
//! alike shown before, is made over its copy as soon as the copy's first
//! upload is ahead of every list sent from then on: the moment the
//! submission whose lead-in records that upload goes to the card, as no
//! list sent before the title wrote such a slot names it. The slots left
//! showing nothing for want of their texture's copy are kept by title
//! handle until they show something, 120 frames at most, and counted as
//! each submission goes to the card, as its lists may read them. Slots of
//! streamed textures whose first texture is not made yet are counted apart,
//! not as misses: the console reads unloaded memory there too. One whose
//! heap went or that shows something by then is let go. A line a second
//! tells the views made over copies not on the card where other lists may
//! read them, which holds keep at none, the slots made again, the blank
//! slots a submission met and the slots the game gave to another streamed
//! texture while one alike showed there, which show the new texture at
//! once unless `RAVANA_KEEP_SAME_TEXTURE=0` keeps the other's picture;
//! another the holds. Image handles are held alike and made again at the
//! same moments (`super::image_handles`), their views counted in none of
//! these counts.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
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

/// Slots the game rewrote with a streamed texture's view not ahead of its
/// readers while they showed another texture alike enough to stand in for
/// it, so far.
static OTHERS: AtomicU64 = AtomicU64::new(0);

/// What [`OTHERS`] held when the line last told it.
static OTHERS_TOLD: AtomicU64 = AtomicU64::new(0);

/// The slots showing nothing for want of their texture's copy, by title
/// handle, with the frame each was first left so and whether it is a view
/// of a streamed levels' token.
static BLANK: LazyLock<Mutex<HashMap<usize, (u64, bool)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// How many slots [`BLANK`] holds, read with no lock.
static BLANK_NOW: AtomicUsize = AtomicUsize::new(0);

/// A bit for each of 4,096 buckets of title handles, set as a slot of the
/// bucket is noted blank and cleared, all of them, once none is: a making
/// whose bucket's bit is clear takes no lock to find its slot not blank.
static BLANK_BITS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// The word of [`BLANK_BITS`] and the bit in it for title handle `handle`,
/// slots 32 bytes apart spread over the buckets.
fn blank_bit(handle: usize) -> (usize, u64) {
    let bucket = ((handle >> 5) ^ (handle >> 17)) & 4_095;
    (bucket >> 6, 1 << (bucket & 63))
}

/// Since the line last told them: the submissions sent to the GPU, the
/// missed slots they met in total, the most missed slots one submission
/// met, and the blank slots of streamed textures they met in total.
static SENDS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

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

    /// Whether the views this thread makes now are counted in none of the
    /// slots' counts: an image handle's.
    static QUIET: Cell<bool> = const { Cell::new(false) };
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

/// Runs `work` with the views it makes counted in none of the slots'
/// counts: an image handle's, made beside the slots that name it.
pub fn quietly<T>(work: impl FnOnce() -> T) -> T {
    let before = QUIET.replace(true);
    let done = work();
    QUIET.set(before);
    done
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
/// a slot other lists may read, made for no bake, readied by no list for
/// itself and no image handle's, while its first upload is on its way and
/// it is not on the card: a view standing in for an upload to come, which
/// the waits keep at none.
pub fn count_shown(copy: &PcTexture, readied: bool) {
    if QUIET.get() || OWN.get() || readied || copies::baking() || copies::on_card(copy) {
        return;
    }
    if copy.asked_within(crate::queue::presents()) {
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts a slot the game rewrote with a streamed texture's view not ahead
/// of its readers while it showed another texture alike enough to stand in
/// for it: shown the new texture at once, or kept on the other's picture
/// with `RAVANA_KEEP_SAME_TEXTURE=0`.
pub fn note_other() {
    OTHERS.fetch_add(1, Ordering::Relaxed);
}

/// Slots counted by [`note_other`] so far.
pub fn others() -> u64 {
    OTHERS.load(Ordering::Relaxed)
}

/// Notes the slot at title handle `handle` left showing nothing for want
/// of its texture's copy: one that waits for a copy not on the card and
/// showed nothing alike, one the title wrote with a texture no copy is
/// made of yet, or a token's with no texture for it yet, `token`; it stays
/// noted from the first frame it was left so until it shows something.
pub fn blank(handle: usize, token: bool) {
    let frame = crate::queue::presents();
    let mut blank = BLANK.lock().unwrap_or_else(PoisonError::into_inner);
    blank.entry(handle).or_insert((frame, token));
    let (word, bit) = blank_bit(handle);
    if let Some(word) = BLANK_BITS.get(word) {
        word.fetch_or(bit, Ordering::Release);
    }
    BLANK_NOW.store(blank.len(), Ordering::Release);
}

/// Stores how many slots `blank` holds, the set of blank slots locked,
/// clearing every bucket's bit once it holds none.
fn note_count(blank: &HashMap<usize, (u64, bool)>) {
    if blank.is_empty() {
        for word in &BLANK_BITS {
            word.store(0, Ordering::Release);
        }
    }
    BLANK_NOW.store(blank.len(), Ordering::Release);
}

/// Notes the slot at title handle `handle` made showing something, or
/// nothing for no want of a copy: no longer blank. Two atomic loads and no
/// lock while no slot of its bucket is blank.
pub fn settled(handle: usize) {
    if BLANK_NOW.load(Ordering::Acquire) == 0 {
        return;
    }
    let (word, bit) = blank_bit(handle);
    if BLANK_BITS
        .get(word)
        .is_none_or(|word| word.load(Ordering::Acquire) & bit == 0)
    {
        return;
    }
    let mut blank = BLANK.lock().unwrap_or_else(PoisonError::into_inner);
    if blank.remove(&handle).is_some() {
        note_count(&blank);
    }
}

/// How many slots are noted blank now.
pub fn blank_count() -> usize {
    BLANK_NOW.load(Ordering::Acquire)
}

/// Whether the slot at title handle `handle` is noted blank.
pub fn is_blank(handle: usize) -> bool {
    BLANK_NOW.load(Ordering::Acquire) != 0
        && BLANK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&handle)
}

/// The missed slots the submissions met since the line last told them,
/// for the tests.
#[cfg(test)]
pub(crate) fn met() -> u64 {
    SENDS[1].load(Ordering::Relaxed)
}

/// Counts the blank slots a submission meets as it goes to the GPU. Slots
/// waiting for a texture copy are counted as misses. Slots of streamed
/// textures whose first texture is not made yet are counted apart: the
/// console reads unloaded memory there too. Slots left blank for 120 frames
/// or more, slots whose heap is gone and slots that show something now are
/// dropped first. The set's lock is not held while the slots are checked.
pub fn note_send() {
    let (met, tokens) = if BLANK_NOW.load(Ordering::Acquire) == 0 {
        (0, 0)
    } else {
        let frame = crate::queue::presents();
        let blanks: Vec<(usize, u64, bool)> = BLANK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(&handle, &(since, token))| (handle, since, token))
            .collect();
        let (still, gone): (Vec<_>, Vec<_>) =
            blanks.into_iter().partition(|&(handle, since, _)| {
                frame < since.saturating_add(HOLD_FRAMES)
                    && super::heap::holding(handle, |heap, slot| {
                        heap.made_card_side().is_some_and(|card| !card.holds(slot))
                    }) == Some(true)
            });
        if !gone.is_empty() {
            let mut blank = BLANK.lock().unwrap_or_else(PoisonError::into_inner);
            for (handle, ..) in gone {
                blank.remove(&handle);
            }
            note_count(&blank);
        }
        let tokens = still.iter().filter(|&&(.., token)| token).count();
        (
            u64::try_from(still.len() - tokens).unwrap_or(u64::MAX),
            u64::try_from(tokens).unwrap_or(u64::MAX),
        )
    };
    SENDS[0].fetch_add(1, Ordering::Relaxed);
    SENDS[1].fetch_add(met, Ordering::Relaxed);
    SENDS[2].fetch_max(met, Ordering::Relaxed);
    SENDS[3].fetch_add(tokens, Ordering::Relaxed);
}

/// Makes over its copy on `host` each held slot showing nothing whose copy
/// is among `copies`, those whose first upload the lead-ins of the
/// submission going to the card now record: its lists, and every list sent
/// after them, run behind those lead-ins, and no list sent before the
/// title wrote such a slot names it, so the slot is made readied, as a
/// draw's own slot is. Each such hold ends as made again once its copy was
/// on the card, its time counted. The image handles held showing nothing
/// for those copies are made alike.
pub fn sent(copies: &[Arc<PcTexture>], host: &Host) {
    super::image_handles::sent(copies, host);
    if copies.is_empty() || BLANK_NOW.load(Ordering::Acquire) == 0 {
        return;
    }
    let ready: Vec<usize> = {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ready = Vec::new();
        held.retain(|entry| {
            let sent = entry
                .copy
                .upgrade()
                .is_some_and(|copy| copies.iter().any(|carried| Arc::ptr_eq(carried, &copy)))
                && is_blank(entry.handle);
            if sent {
                HOLD_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                COUNTS[1].fetch_add(1, Ordering::Relaxed);
                let micros = u64::try_from(entry.began.elapsed().as_micros()).unwrap_or(u64::MAX);
                HELD_FOR[0].fetch_add(micros, Ordering::Relaxed);
                HELD_FOR[1].fetch_max(micros, Ordering::Relaxed);
                ready.push(entry.handle);
            }
            !sent
        });
        ready
    };
    for handle in ready {
        super::heap::holding(handle, |heap, slot| {
            if let Some(card) = heap.made_card_side() {
                pc::readied_by_list(|| pc::rebuild_slot(host, &card, heap, slot, true));
            }
        });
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

/// Logs the second's figures and hands them to the panels while one shows.
/// Per frame: views made over copies not yet on the GPU where other lists
/// may read them, held slots made again, and slots the game gave to
/// another streamed texture while an alike one showed there. Per
/// submission: missed slots on average and at most, and blank slots of
/// streamed textures on average. Also logs the holds. Writes no line in a
/// second with nothing to tell.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's views are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    speak_holds();
    let (shown, remade) = counts();
    let shown = shown.saturating_sub(TOLD[0].swap(shown, Ordering::Relaxed));
    let remade = remade.saturating_sub(TOLD[1].swap(remade, Ordering::Relaxed));
    let others = others();
    let others = others.saturating_sub(OTHERS_TOLD.swap(others, Ordering::Relaxed));
    let [sends, met, most, tokens] = SENDS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let frames = frames.max(1) as f64;
    let (shown, remade) = (shown as f64 / frames, remade as f64 / frames);
    let others = others as f64 / frames;
    let sends = sends.max(1) as f64;
    let (blank, tokens) = (met as f64 / sends, tokens as f64 / sends);
    crate::output::overlay::standing_second((shown, remade, others), (blank, most as f64, tokens));
    if shown + remade + blank + others == 0.0 {
        return;
    }
    tracing::info!(
        target: "d3d12",
        shown = format_args!("{shown:.1}"),
        made_again = format_args!("{remade:.1}"),
        blank_at_sends = format_args!("{blank:.2}"),
        blank_most = most,
        blank_tokens = format_args!("{tokens:.2}"),
        other_textures = format_args!("{others:.2}"),
        same_only = super::kin::same_texture_only(),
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

/// Makes again for a draw on `host`, before a submission's lists run or as
/// uploads ahead land, the held slots whose copies are on the card now,
/// gone or held too long, from their records, each in the first registered
/// heap holding it while it has its card side; each hold is taken by one
/// caller alone. The image handles held alike are made again too.
pub fn swap(host: &Host) {
    let over = holds_over();
    for handle in over {
        super::heap::holding(handle, |heap, slot| {
            if let Some(card) = heap.made_card_side() {
                pc::rebuild_slot(host, &card, heap, slot, true);
            }
        });
    }
    super::image_handles::swap(host);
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
