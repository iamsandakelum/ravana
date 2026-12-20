//! Buffers read through their records, the draws' side of
//! `RAVANA_BUFFER_RECORDS`: at `1`, with the address map, the view heaps'
//! images, the fed graphics heap and the slots' shader words on, the whole
//! stage turns on together
//! (`ravana_programs::emit::switches::buffer_records`).
//!
//! A program translated so reads a table entry's buffer through the entry's
//! slot in the image of the view heap bound: where the slot's kind word says
//! by address, through the address map, never through the entry's list
//! word. So a bind gives such an entry the null slot in the table's list,
//! makes no view of it and readies nothing for it, and the list's key leaves
//! its record out and names the entry instead: a list whose other records
//! stand is found where it lies though the buffers such records name moved.
//! The map's places are kept current at each submission instead
//! (`crate::memory::address::keep`). In a heap whose image is not on the
//! card yet no entry reads by address, and each takes its word as before.
//! Textures read through their records are given alike where their kind
//! words name image handles and nothing is readied for them
//! (`super::images::unreadied`), noted apart, as their slots stay with the
//! texture pass.
//!
//! A stage reading records binds the image at t246 of space 1, or 64 KiB of
//! zeros where there is none, the directory, the fault list and the copies
//! run, and four words: each table's byte in the image, the fed heap's
//! start and bytes as value 1 reads it, and the image's slots. A line a
//! second counts the stages bound for records, those whose programs also
//! guess addresses, the entries read by address and those through views,
//! and the views of placed buffers the game wrote whose staged views were
//! left to records rather than made ahead.

use std::sync::Once;
#[cfg(not(test))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_programs::emit::binding::{BY_ADDRESS, FED_START_SHIFT};

use super::plan::SlotPlan;
use super::tables::Inline;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::heap_image::{self, SLOT};
use crate::descriptor::record::KIND_DWORD;
use crate::memory::address::PART;
use crate::output::tally;

/// Whether the stage is on, the switches read once.
#[cfg(not(test))]
static ON: OnceLock<bool> = OnceLock::new();

/// Whether the tests of this process read records: off unless one turns it
/// on, as the kinds of the views every test writes follow it.
#[cfg(test)]
pub(crate) static TESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether programs read buffers through their records and draws bind what
/// they read: `RAVANA_BUFFER_RECORDS` at `1` with what it stands on; in
/// tests as a test of the process says.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        *ON.get_or_init(|| {
            ravana_programs::emit::switches::buffer_records(|name| std::env::var(name).ok())
        })
    }
}

/// The kind word of the view slot at `handle`.
///
/// # Safety
///
/// `handle` is a view slot: 32 readable bytes.
pub unsafe fn kind_at(handle: usize) -> u32 {
    let at = std::ptr::with_exposed_provenance::<u32>(handle + KIND_DWORD * 4);
    unsafe { at.read_unaligned() }
}

/// Whether the view slot at `handle` holds a buffer's record whose kind
/// word says it reads by address.
///
/// # Safety
///
/// `handle` is a view slot: 32 readable bytes.
pub unsafe fn by_address(handle: usize) -> bool {
    unsafe { kind_at(handle) == BY_ADDRESS }
}

/// Whether `heap`'s image is on the card, as a stage reading records binds
/// it, with buffers or textures read through records.
pub fn imaged(heap: &DescriptorHeap) -> bool {
    (on() || super::images::on()) && heap_image::placement(heap).is_some()
}

/// The seed of the key of the entries a list gives by address.
const GIVEN_SEED: u64 = 0x6A09_E667_F3BC_C909;

/// The entries of a table a bind reads through their records with no view,
/// by number, ascending: those its program reads buffers of through records
/// whose slots' kind words say by address, and, where nothing is readied for
/// them, those it reads textures of through records whose kind words name
/// image handles, in a view heap whose image is on the card; beside them,
/// the texture entries among them.
#[derive(Debug, Clone, Default)]
pub struct Given(Inline<u32, 16>, Inline<u32, 16>);

/// A descriptor a program reads through its record: its number and
/// whether it is a texture's.
type Read = (u32, bool);

/// A descriptor whose reads [`Given::of`] has met so far: its number,
/// whether they all need no view, and whether one is a texture's.
#[derive(Debug, Clone, Copy)]
struct Pending {
    /// Its number.
    number: u32,
    /// Whether every read of it met needs no view.
    viewless: bool,
    /// Whether one is a texture's.
    image: bool,
}

/// The descriptors `plan` reads through records, buffers' and textures'
/// merged by number, ascending; one read both ways comes as a buffer's and
/// then a texture's.
fn read_through(plan: &SlotPlan) -> impl Iterator<Item = Read> + '_ {
    let mut buffers = plan.records.iter().copied().peekable();
    let mut images = plan.images.iter().copied().peekable();
    std::iter::from_fn(
        move || match (buffers.peek().copied(), images.peek().copied()) {
            (Some(buffer), Some(image)) if image < buffer => {
                images.next().map(|number| (number, true))
            }
            (Some(_), _) => buffers.next().map(|number| (number, false)),
            (None, Some(_)) => images.next().map(|number| (number, true)),
            (None, None) => None,
        },
    )
}

impl Given {
    /// The entries of the table of `plan` from title slot `first_title` of
    /// `heap` read through their records with no view, among the first
    /// `inside`, counted for the lines with those its program reads through
    /// records that read through views. A descriptor read both as a buffer
    /// and as a texture is given only where both reads need no view.
    pub fn of(plan: &SlotPlan, heap: &DescriptorHeap, (first_title, inside): (u32, u32)) -> Self {
        let mut given = Self::default();
        let images = !plan.images.is_empty() && super::images::unreadied();
        if (plan.records.is_empty() && !images) || !imaged(heap) {
            return given;
        }
        let mut tally = super::images::Tally::of(if images { super::images::handles() } else { 0 });
        let (mut buffers, mut through) = (0, 0);
        let mut pending: Option<Pending> = None;
        for (number, image) in read_through(plan).filter(|&(_, image)| images || !image) {
            if number >= inside {
                break;
            }
            let Some(handle) = heap.handle(first_title.saturating_add(number)) else {
                break;
            };
            let word = unsafe { kind_at(handle) };
            let viewless = if image {
                tally.read(word)
            } else {
                let viewless = word == BY_ADDRESS;
                if viewless {
                    buffers += 1;
                } else {
                    through += 1;
                }
                viewless
            };
            pending = match pending {
                Some(held) if held.number == number => Some(Pending {
                    viewless: held.viewless && viewless,
                    image: held.image || image,
                    ..held
                }),
                held => {
                    given.settle(held);
                    Some(Pending {
                        number,
                        viewless,
                        image,
                    })
                }
            };
        }
        given.settle(pending);
        count(Counted::Given, buffers);
        count(Counted::Through, through);
        tally.told();
        given
    }

    /// Adds the descriptor `pending` holds where all its reads need no view.
    fn settle(&mut self, pending: Option<Pending>) {
        let Some(held) = pending.filter(|held| held.viewless) else {
            return;
        };
        self.0.push(held.number);
        if held.image {
            self.1.push(held.number);
        }
    }

    /// The entries, ascending.
    pub fn numbers(&self) -> &[u32] {
        self.0.as_slice()
    }

    /// The texture entries among them, ascending.
    pub fn images(&self) -> &[u32] {
        self.1.as_slice()
    }

    /// Whether texture entry `number` is among them.
    pub fn has_image(&self, number: u32) -> bool {
        self.images().binary_search(&number).is_ok()
    }

    /// A key of the entries, which the list of the table folds into its
    /// own, as it gives them the null slot and hashes no record of theirs:
    /// 0 for none, so a list giving none is keyed as before.
    pub fn key(&self) -> u64 {
        self.numbers().iter().fold(0, |key, &number| {
            (key ^ (u64::from(number) + GIVEN_SEED)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        })
    }

    /// A walk of the entries asked in ascending order.
    pub fn walk(&self) -> Walk<'_> {
        Walk {
            left: self.numbers(),
        }
    }
}

/// A walk of the entries a bind reads by address, asked of entries in
/// ascending order, each answer with no search.
#[derive(Debug, Clone)]
pub struct Walk<'a> {
    /// The entries not passed yet.
    left: &'a [u32],
}

impl Walk<'_> {
    /// Whether entry `number` is read by address, `number` no lower than
    /// any asked before.
    pub fn at(&mut self, number: u32) -> bool {
        while let Some((&first, rest)) = self.left.split_first()
            && first < number
        {
            self.left = rest;
        }
        self.left.first() == Some(&number)
    }
}

/// What a stage reading records binds of the view heap bound and the fed
/// heap, worked out once a bind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Image {
    /// The card address of the image's slot 0; none where the heap has no
    /// image on the card.
    pub gpu: Option<u64>,
    /// Its slots, `ImageSlots`; 0 without one.
    pub slots: u32,
    /// The fed heap's first byte in units of 256 bytes, `FedStart`.
    pub fed_start: u32,
    /// The fed heap's bytes value 1 reads, at most 512 MiB, `FedLength`; 0
    /// where none.
    pub fed_length: u32,
}

impl Image {
    /// What a stage reading records binds of `heap` and the fed heap; none
    /// of it with neither buffers nor textures read through records, so
    /// every record reads through its view.
    pub fn of(heap: &DescriptorHeap) -> Self {
        if !on() && !super::images::on() {
            return Self::default();
        }
        let (gpu, slots) = heap_image::placement(heap).map_or((None, 0), |(gpu, bytes)| {
            (Some(gpu), u32::try_from(bytes / SLOT).unwrap_or(0))
        });
        let (fed_start, fed_length) = fed_words(crate::memory::address::fed());
        Self {
            gpu,
            slots,
            fed_start,
            fed_length,
        }
    }

    /// The byte of the image a table no bound view heap holds reads its
    /// records from: the image's end, so none is read by address.
    pub const fn end(&self) -> u32 {
        self.slots.saturating_mul(32)
    }
}

/// The words `FedStart` and `FedLength` of the fed heap `fed`, first byte
/// and bytes as value 1 reads it: its start in units of 256 bytes and its
/// bytes, at most 512 MiB; both 0 where it is not placed or its start is
/// not on 256 bytes below 2^40.
pub fn fed_words(fed: Option<(u64, u64)>) -> (u32, u32) {
    let Some((start, bytes)) = fed else {
        return (0, 0);
    };
    let unit = 1_u64 << FED_START_SHIFT;
    match u32::try_from(start >> FED_START_SHIFT) {
        Ok(units) if start.is_multiple_of(unit) => {
            (units, u32::try_from(bytes.min(PART)).unwrap_or(0))
        }
        _ => (0, 0),
    }
}

/// What [`COUNTS`] counts.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Stages bound for records.
    Stages = 0,
    /// Of those, stages whose programs guess addresses too.
    Guessing = 1,
    /// Table entries read by address, given no word.
    Given = 2,
    /// Table entries read through records whose records do not read by
    /// address, given their words.
    Through = 3,
    /// Views of placed buffers the game wrote, left to records rather than
    /// made ahead.
    Left = 4,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 5;

/// What was counted since the line last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

thread_local! {
    /// This thread's counts not yet in [`COUNTS`].
    static HELD: tally::Held<COUNTED> = const { tally::Held::new() };
}

/// Whether the line was given to the meter.
static SPEAKING: Once = Once::new();

/// Counts `amount` of `what`, the line given to the meter the first time.
fn count(what: Counted, amount: u64) {
    if amount == 0 {
        return;
    }
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
    tally::add_many(&HELD, &COUNTS, what as usize, amount);
}

/// A stage bound for records, its program guessing addresses too where
/// `guesses`.
pub fn stage_bound(guesses: bool) {
    count(Counted::Stages, 1);
    count(Counted::Guessing, u64::from(guesses));
}

/// A table entry of a table read where it lies, read through records,
/// read by address where `given`, through its view otherwise.
pub fn entry_read(given: bool) {
    count(
        if given {
            Counted::Given
        } else {
            Counted::Through
        },
        1,
    );
}

/// A view of a placed buffer the game wrote whose staged view was left to
/// records rather than made ahead.
pub fn left_to_records() {
    count(Counted::Left, 1);
}

/// What was counted since the last take, for the tests.
#[cfg(test)]
pub(crate) fn take_counts() -> [u64; COUNTED] {
    std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed))
}

/// The line each meter second it counted anything: a frame, the stages
/// bound for records and those guessing addresses too, the table entries
/// read by address with no word made for them and those read through their
/// views, and the views of placed buffers left to records.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let each =
        |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames.max(1) as f64);
    tracing::info!(
        target: "d3d12",
        stages = each(Counted::Stages),
        guessing = each(Counted::Guessing),
        by_address = each(Counted::Given),
        through_views = each(Counted::Through),
        left_ahead = each(Counted::Left),
        "buffers read through their records, a frame: stages bound for them and those also guessing addresses, table entries read by address with no word or view made and those read through their views, and views of placed buffers left to records rather than made ahead (RAVANA_BUFFER_RECORDS)"
    );
}

#[cfg(test)]
mod tests;
