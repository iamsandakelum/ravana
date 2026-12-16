//! The copies of title memory a list's binds found by address, kept for
//! the list's later binds while what the memory table answers has not
//! moved, with `RAVANA_FIND_MEMO=1`: a popular buffer is found many times
//! in a list, and each finding takes the table's locks and the copy's
//! own, which the threads recording lists meet on. An answer is kept in
//! one of 64 places by its address and bytes, a later one taking the
//! place; the kept answers go when the table's answers move, read before
//! a kept one is trusted, and when the list is reset, so a window of
//! memory outside buffers is held no longer than the list's own refreshes
//! hold it. With `RAVANA_ANSWERS_BY_REGION=1` the kept answers stay
//! through the table's moves and each stands while none came over its own
//! memory, `table::kept`, or while it is the fed heap's and the heap is
//! fed; with that check one standing so alone is found again and
//! compared. With `RAVANA_FIND_MEMO_CHECK=1`
//! every kept answer used is found again, the found one used, and a
//! difference counted and said. With `RAVANA_FED_FIRST`, on unless 0, an
//! address the title's graphics heap holds while it is fed, and no
//! streamed buffer's allotment holds, is answered first by the heap's one
//! copy, borrowed where it lies, as the table would answer it: no place
//! taken, no count of the copy taken and no lock of the table met, where
//! each draw's own constants and records, at addresses of their own,
//! missed the kept answers and were asked of the table one by one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use crate::host::Host;
use crate::memory::copy::Copy;
use crate::memory::table;

/// The places answers are kept in.
const PLACES: usize = 64;

/// Whether a list keeps the copies its binds found: `RAVANA_FIND_MEMO`, on
/// unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep found copies only as each test says")
)]
static MEMO: Flag = Flag::new("RAVANA_FIND_MEMO", Rule::OnUnlessZero);

/// Whether every kept answer used is found again and compared:
/// `RAVANA_FIND_MEMO_CHECK`, only with 1.
static CHECK: Flag = Flag::new("RAVANA_FIND_MEMO_CHECK", Rule::OnlyIfOne);

/// Whether the fed graphics heap answers first, by its one copy borrowed
/// where it lies: `RAVANA_FED_FIRST`, on unless 0.
static FED_FIRST: Flag = Flag::new("RAVANA_FED_FIRST", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What [`fed_first`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static FED_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether the fed graphics heap answers first, `RAVANA_FED_FIRST`; in
/// tests the test thread's word first.
fn fed_first() -> bool {
    #[cfg(test)]
    if let Some(tested) = FED_TESTED.get() {
        return tested;
    }
    FED_FIRST.on()
}

/// The fed graphics heap's one copy, borrowed, where [`table::find`] gives
/// it for `length` bytes from `address`: where no streamed buffer's
/// allotment holds the address, which the table asks first, and the heap
/// is fed and holds the bytes; none otherwise.
fn fed_answer(address: u64, length: u64) -> Option<&'static Arc<Copy>> {
    if crate::memory::allotted::holds(address) || !crate::memory::feed::on() {
        return None;
    }
    crate::memory::feed::copy_holding(address, length.max(1))
}

/// Whether lists keep the copies their binds found: `RAVANA_FIND_MEMO`,
/// on unless 0; in tests only as the test on the thread says, so each test
/// binds the way it means.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        MEMO.on()
    }
}

/// Answers kept and used, answers found, kept answers a check found to
/// differ, and answers the fed heap gave first, by [`KEPT`], [`ASKED`],
/// [`DIFFERED`] and [`FED`].
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The place in [`COUNTS`] of kept answers used.
const KEPT: usize = 0;

/// The place in [`COUNTS`] of answers found in the table.
const ASKED: usize = 1;

/// The place in [`COUNTS`] of kept answers a check found to differ.
const DIFFERED: usize = 2;

/// The place in [`COUNTS`] of answers the fed heap gave first.
const FED: usize = 3;

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<4> = const { crate::output::tally::Held::new() };
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Kept differences said so far.
static SAID: AtomicU64 = AtomicU64::new(0);

/// The most kept differences said.
const MOST_SAID: u64 = 16;

/// Counts one at `which` of [`COUNTS`].
fn count(which: usize) {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    crate::output::tally::add(&HELD, &COUNTS, which);
}

/// The line each meter second: kept answers used, answers found and
/// answers the fed heap gave first a frame, and kept answers a check found
/// to differ.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [kept, asked, differed, fed] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if kept + asked + fed == 0 {
        return;
    }
    tracing::info!(target: "host", kept = format_args!("{:.1}", kept as f64 / frames), asked = format_args!("{:.1}", asked as f64 / frames), fed = format_args!("{:.1}", fed as f64 / frames), differed, "copies of title memory binds found, kept by their lists and asked of the table, a frame (RAVANA_FIND_MEMO), and those the fed graphics heap gave first (RAVANA_FED_FIRST)");
}

/// An answer kept: the address and bytes asked, the copy found, and the
/// moves of the table's answers it was found after.
type Kept = (u64, u64, Arc<Copy>, u64);

/// A copy found: the one the list keeps, borrowed, or one found with the
/// list keeping none.
#[derive(Debug)]
pub enum Answer<'a> {
    /// Kept by the list.
    Kept(&'a Arc<Copy>),
    /// Found, the list keeping none.
    Found(Arc<Copy>),
}

impl std::ops::Deref for Answer<'_> {
    type Target = Arc<Copy>;

    fn deref(&self) -> &Arc<Copy> {
        match self {
            Self::Kept(copy) => copy,
            Self::Found(copy) => copy,
        }
    }
}

/// The copies a list's binds found, by address and bytes, and the moves
/// of the table's answers they were found at.
#[derive(Debug)]
pub struct Found {
    /// The answers, each in the place its address and bytes pick.
    places: Box<[Option<Kept>; PLACES]>,
    /// How many places hold one.
    filled: usize,
    /// The table's answers' moves when they were found.
    stamp: u64,
}

impl Default for Found {
    fn default() -> Self {
        Self {
            places: Box::new([const { None }; PLACES]),
            filled: 0,
            stamp: 0,
        }
    }
}

/// How the copy `copy` found for `[address, address + length)` after the
/// table's answers' moves were `at` stands, [`table::kept`]: by region too
/// while it is the fed heap's and the heap is fed, as the heap answers
/// every address it holds before any other.
fn standing(copy: &Copy, at: u64, (address, length): (u64, u64)) -> table::Kept {
    match table::kept(at, (address, length)) {
        table::Kept::Moved if table::by_region() && copy.is_fed() && crate::memory::feed::on() => {
            table::Kept::ByRegion
        }
        standing => standing,
    }
}

/// The place `address` and `length` pick.
fn place(address: u64, length: u64) -> usize {
    let mixed =
        (address ^ address >> 17 ^ length.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    usize::try_from(mixed >> 58).unwrap_or(0) % PLACES
}

impl Found {
    /// Lets every kept answer go.
    pub fn clear(&mut self) {
        if self.filled > 0 {
            self.places.iter_mut().for_each(|kept| *kept = None);
            self.filled = 0;
        }
    }

    /// The copy of title memory holding `length` bytes from `address` on
    /// `host`, as [`table::find`] gives it now: kept, when the list keeps
    /// copies and keeps this one while the table's answers stand, else
    /// found and, so keeping, kept.
    pub fn find(&mut self, host: &Host, address: u64, length: u64) -> Option<Arc<Copy>> {
        self.answer(host, address, length)
            .map(|answer| Arc::clone(&answer))
    }

    /// As [`Found::find`], the copy the list keeps borrowed rather than
    /// counted again; with `RAVANA_FED_FIRST` the fed graphics heap's one
    /// copy, borrowed, where the table gives it ([`fed_answer`]).
    pub fn answer(&mut self, host: &Host, address: u64, length: u64) -> Option<Answer<'_>> {
        if fed_first()
            && let Some(fed) = fed_answer(address, length)
        {
            count(FED);
            return Some(Answer::Kept(fed));
        }
        if !on() {
            return table::find(host, address, length).map(Answer::Found);
        }
        let stamp = table::answers();
        if stamp != self.stamp && !table::by_region() {
            self.clear();
            self.stamp = stamp;
        }
        let at = place(address, length);
        let standing = self.places[at]
            .as_ref()
            .filter(|(known, bytes, _, _)| (*known, *bytes) == (address, length))
            .map_or(table::Kept::Moved, |(_, _, copy, found_at)| {
                standing(copy, *found_at, (address, length))
            });
        if standing != table::Kept::Moved {
            count(KEPT);
            let by_region = standing == table::Kept::ByRegion;
            if by_region {
                table::region_used();
            }
            let region_check = by_region && table::checks_by_region();
            if !CHECK.on() && !region_check {
                return self.places[at]
                    .as_ref()
                    .map(|(_, _, copy, _)| Answer::Kept(copy));
            }
            let kept = self.places[at]
                .as_ref()
                .map(|(_, _, copy, _)| Arc::clone(copy));
            let found = table::find(host, address, length);
            let same =
                matches!((&found, &kept), (Some(found), Some(kept)) if Arc::ptr_eq(found, kept));
            if region_check {
                table::region_checked(same, (address, length));
            }
            if !same && CHECK.on() {
                count(DIFFERED);
                if SAID.fetch_add(1, Ordering::Relaxed) < MOST_SAID {
                    tracing::warn!(target: "host", address = format_args!("{address:#x}"), length, kept = ?kept.as_ref().map(|kept| kept.serial()), found = ?found.as_ref().map(|found| found.serial()), stamp, "a list kept another copy of title memory than the table gives now");
                }
            }
            return found.map(Answer::Found);
        }
        count(ASKED);
        let found = table::find(host, address, length)?;
        if self.places[at].is_none() {
            self.filled += 1;
        }
        self.places[at] = Some((address, length, found, stamp));
        self.places[at]
            .as_ref()
            .map(|(_, _, copy, _)| Answer::Kept(copy))
    }
}

#[cfg(test)]
mod tests;
