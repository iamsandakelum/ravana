//! The records' census, `RAVANA_RECORD_CENSUS=1`: four lines a second on
//! the descriptor records the game writes and its draws read, for sizing
//! a card that reads the records itself.
//!
//! - **Reads** (`reads`): buffer records the draws read, a frame, by the
//!   memory they show as the memory table would answer for their bytes:
//!   the fed graphics heap (`fed`), buffer objects the processor writes
//!   (`objects`, with `objects_open` those under an open write lock),
//!   buffers taken as the card's (`taken`), the alias pool as the card's
//!   own (`owned`), read-back buffers (`read_back`), Ravana's allotments
//!   (`allotted`), any other buffer object, its copy kept by the write log
//!   (`logged`), memory outside buffer objects (`windows`) and anything
//!   else (`other`). Each class's field is its shader-resource views read
//!   raw, as structures and through a format, then its unordered views
//!   so, then its megabytes, joined by slashes. Then the distinct 64 KiB
//!   pages the second's reads touched (`pages`), those more than one copy
//!   may answer for (`split_pages`), and the reads touching one a frame
//!   (`split_reads`) and in hundredths of all (`split_share`).
//! - **Writes** (`writes`): the view records the game's device methods
//!   wrote in the second (`records`), the buffer records among them
//!   (`buffers`), by class as above, a second.
//! - **Textures** (`textures`): texture records read a frame through
//!   shader-resource and unordered views, the records read a frame whose
//!   kind word names an image handle (`read_handled`), the handles live,
//!   the most live at once and those refused for a full region since the
//!   start (`super::handles`), their distinct views in the last
//!   frame, the most in a frame so far, in the second and since the start,
//!   and the views of resource objects the view table holds live, taken
//!   every fifth second; the texture uploads staged in the second, those a
//!   draw's readying alone asked since the copy's last upload, by the
//!   memory the texture lies in, those asked otherwise (the texture
//!   events, the pass over textures picked by index, title copies, bakes),
//!   and those none asked the census saw.
//! - **Slots** (`slots`): the view slots the draws read a frame, the
//!   records among them, those naming no view and, where the device
//!   methods write shader words (`super::shader_words`), those with no
//!   kind word after them; the slots holding no record of Ravana's:
//!   nothing past the first word, a record under the slot pool's link, or
//!   bytes no device method wrote, the first 16 of those and 8 of the
//!   freed logged whole; by heap; and the game's shader-visible heaps by
//!   kind, slots, address and place. Where shader words are written, a
//!   slot with no record is told freed or foreign by the kind word's magic
//!   alone, which the pool's link leaves; else by its record's words.
//!
//! A record is sorted once a second on each thread that meets it, kept in
//! 8,192 places by a hash of its words, so the memory a buffer shows may
//! change within that second unseen; whether its object's write lock is
//! open is asked at every count. A buffer read's pages are looked at as it
//! is sorted, a page's copies counted once a second. Distinct views are
//! counted from the bits their hashes set. Off, nothing is read.

use std::cell::RefCell;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::native::ResourceKind;

use super::pc::{BufferView, view_bytes};
use super::record::{KIND_DWORD, Kind, VIEW_TAG, kind_of, marked};
use super::view::{TitleView, placed_address};
use super::{SAMPLERS, VIEWS};
use crate::draw::plan::SlotPlan;
use crate::draw::words::BoundHeap;
use crate::memory::address::{ENTRIES, PAGE};
use crate::output::tally::{self, Held};

/// Whether the census is taken: `RAVANA_RECORD_CENSUS`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests take the census only as each test says")
)]
static RECORD_CENSUS: Flag = Flag::new("RAVANA_RECORD_CENSUS", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the census is taken, `RAVANA_RECORD_CENSUS=1`; in tests only as
/// the test on the thread says. Inlined into the writes and binds that
/// ask, so off it costs them a load and a test.
#[inline]
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        RECORD_CENSUS.on()
    }
}

/// The bytes of a view slot.
const SLOT_BYTES: u64 = 32;

/// A buffer, as a description's or a resource's dimension.
const BUFFER: u32 = 1;

/// The end of the title memory the directory reaches: 128 GiB.
const TITLE_END: u64 = ENTRIES * PAGE;

/// The bytes of a mebibyte, for the lines.
const MIB: f64 = 1_048_576.0;

/// The memory a buffer record shows, as the memory table would answer for
/// its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// The title's graphics heap fed on the card.
    Fed = 0,
    /// A buffer object the processor writes and the card reads, uploaded
    /// whole.
    Objects = 1,
    /// A buffer taken as the card's.
    Taken = 2,
    /// A buffer in the alias pool, the card's own.
    Owned = 3,
    /// A buffer the card writes and the processor reads back.
    ReadBack = 4,
    /// An allotment of Ravana's for a buffer in streamed memory.
    Allotted = 5,
    /// Any other buffer object, its copy kept by the write log.
    Logged = 6,
    /// Memory outside buffer objects, read through windows.
    Windows = 7,
    /// No title memory: no buffer known behind the view, or memory past
    /// the directory.
    Other = 8,
}

/// How many classes there are.
const CLASSES: usize = 9;

/// How a buffer view reads its memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Raw 32-bit words.
    Raw = 0,
    /// Structures of a stride.
    Structured = 1,
    /// Elements of a format.
    Typed = 2,
}

/// A buffer view as the census sorts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buffer {
    /// Whether it is an unordered view.
    pub unordered: bool,
    /// How it reads.
    pub form: Form,
    /// The title memory it shows, first byte and bytes; nothing where its
    /// buffer is not known.
    pub range: (u64, u64),
}

/// What the census asks the memory tables of title memory, nothing made
/// for the asking; the tests answer from a state of their own.
pub(crate) trait Memory {
    /// Whether `at` lies in the range of Ravana's allotments.
    fn allotted(&self, at: u64) -> bool;

    /// Whether `[at, at + bytes)` lies in the fed graphics heap.
    fn fed(&self, at: u64, bytes: u64) -> bool;

    /// Whether a write lock is open on the object the processor writes
    /// that holds all of `[at, at + bytes)`; none where no such object
    /// does.
    fn object(&self, at: u64, bytes: u64) -> Option<bool>;

    /// Whether a buffer taken as the card's holds all of `[at, at + bytes)`.
    fn taken(&self, at: u64, bytes: u64) -> bool;

    /// Whether a read-back buffer holds all of `[at, at + bytes)`.
    fn read_back(&self, at: u64, bytes: u64) -> bool;

    /// The buffer object holding all of `[at, at + bytes)`, as its start
    /// and end.
    fn buffer(&self, at: u64, bytes: u64) -> Option<(u64, u64)>;

    /// Whether the buffer object over `[start, end)` lies in the alias pool
    /// the card owns.
    fn owned(&self, start: u64, end: u64) -> bool;

    /// The extents of the buffer objects sharing a byte with `[start, end)`.
    fn extents(&self, start: u64, end: u64) -> Vec<(u64, u64)>;

    /// The title memory of the buffer object at `resource`, start and
    /// bytes; none for a texture or no object.
    fn object_memory(&self, resource: usize) -> Option<(u64, u64)>;
}

/// The memory tables as they stand.
#[derive(Debug, Clone, Copy)]
struct Live;

impl Memory for Live {
    fn allotted(&self, at: u64) -> bool {
        crate::memory::allotted::holds(at)
    }

    fn fed(&self, at: u64, bytes: u64) -> bool {
        crate::memory::feed::on() && crate::memory::feed::holds(at, bytes.max(1))
    }

    fn object(&self, at: u64, bytes: u64) -> Option<bool> {
        crate::memory::uploaded::held(at, bytes)
    }

    fn taken(&self, at: u64, bytes: u64) -> bool {
        crate::memory::taken::holds(at, bytes)
    }

    fn read_back(&self, at: u64, bytes: u64) -> bool {
        crate::memory::readbacks::holds(at, bytes)
    }

    fn buffer(&self, at: u64, bytes: u64) -> Option<(u64, u64)> {
        crate::memory::table::containing(at, bytes).map(|(start, end, _)| (start, end))
    }

    fn owned(&self, start: u64, end: u64) -> bool {
        crate::memory::owned::wanted()
            && crate::memory::owned::in_pool(start, end.saturating_sub(start))
    }

    fn extents(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        crate::memory::table::extents_meeting(start, end)
    }

    fn object_memory(&self, resource: usize) -> Option<(u64, u64)> {
        unsafe { crate::resource::objects::buffer_memory_at(resource) }
    }
}

/// The class of the title memory `[at, at + bytes)` as `memory` answers
/// for it, looked at in the order the memory table looks: an allotment,
/// the fed heap, an object the processor writes, a take, a read-back
/// buffer, a buffer object in the owned pool or any other, then memory
/// outside them all. Anything else for no bytes, address 0, or memory past
/// the directory's 128 GiB that is no allotment.
fn class_of(memory: &dyn Memory, (at, bytes): (u64, u64)) -> Class {
    if at == 0 || bytes == 0 {
        return Class::Other;
    }
    if memory.allotted(at) {
        return Class::Allotted;
    }
    if at.saturating_add(bytes) > TITLE_END {
        return Class::Other;
    }
    if memory.fed(at, bytes) {
        Class::Fed
    } else if memory.object(at, bytes).is_some() {
        Class::Objects
    } else if memory.taken(at, bytes) {
        Class::Taken
    } else if memory.read_back(at, bytes) {
        Class::ReadBack
    } else {
        match memory.buffer(at, bytes) {
            Some((start, end)) if memory.owned(start, end) => Class::Owned,
            Some(_) => Class::Logged,
            None => Class::Windows,
        }
    }
}

/// The buffer view `view` is, the title memory it shows as `memory` finds
/// its object's; none for a view of no buffer. A view of a resource
/// object is a buffer's where the object's memory is a buffer's or its
/// description's dimension is, a placed view where its resource is a
/// buffer. One with no buffer description reads its buffer whole, as raw
/// words.
fn buffer_of(memory: &dyn Memory, view: &TitleView) -> Option<Buffer> {
    let (unordered, description, whole) = match view {
        TitleView::Resource {
            resource,
            description,
        } => (false, *description, memory.object_memory(*resource)),
        TitleView::Unordered {
            resource,
            description,
            ..
        } => (true, *description, memory.object_memory(*resource)),
        TitleView::Placed {
            unordered,
            resource,
            view,
        } if resource[0] == BUFFER => {
            let words: [u32; 10] = std::array::from_fn(|at| view[at]);
            let width = u64::from(resource[4]) | u64::from(resource[5]) << 32;
            (*unordered, Some(words), Some((placed_address(view), width)))
        }
        _ => return None,
    };
    let described = description.filter(|words| words[1] == BUFFER);
    if whole.is_none() && described.is_none() {
        return None;
    }
    let form = described
        .as_ref()
        .map_or(Form::Raw, |words| form_of(words, unordered));
    let range = whole.map_or((0, 0), |whole| {
        view_bytes(whole, described.as_ref(), unordered)
    });
    Some(Buffer {
        unordered,
        form,
        range,
    })
}

/// How the buffer view described by `words`, the PC's layout, an
/// unordered one's when `unordered`, reads its memory.
fn form_of(words: &[u32; 10], unordered: bool) -> Form {
    let view = BufferView::of(words, unordered);
    if view.raw {
        Form::Raw
    } else if view.stride != 0 {
        Form::Structured
    } else {
        Form::Typed
    }
}

/// Whether `view`, no buffer's, is a texture's, and unordered: a view of a
/// resource object or of placed memory; none for constants and samplers.
const fn texture_of(view: &TitleView) -> Option<bool> {
    match view {
        TitleView::Resource { .. } => Some(false),
        TitleView::Unordered { .. } => Some(true),
        TitleView::Placed { unordered, .. } => Some(*unordered),
        TitleView::Constant { .. } | TitleView::PcSampler(_) | TitleView::ConsoleSampler(_) => None,
    }
}

/// Whether `view`, as the view table holds it, shows a texture by its
/// description: a resource or unordered view whose description names no
/// buffer.
fn shows_texture(view: &TitleView) -> bool {
    match view {
        TitleView::Resource { description, .. } | TitleView::Unordered { description, .. } => {
            description.is_none_or(|words| words[1] != BUFFER)
        }
        _ => false,
    }
}

/// What a record names, as the census sorts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sorted {
    /// A buffer view, the class of the memory it shows, and whether it
    /// touches a split page: none until a read looks.
    Buffer {
        /// The view.
        buffer: Buffer,
        /// Its memory's class.
        class: Class,
        /// Whether it touches a split page, once looked at.
        split: Option<bool>,
    },
    /// A texture view.
    Texture {
        /// Whether it is unordered.
        unordered: bool,
    },
    /// A constant view or a sampler.
    Other,
    /// Nothing: an entry of an old generation, or an unknown pattern.
    Gone,
}

/// What the record of words `(i, g)` names, as `memory` answers for a
/// buffer's bytes.
fn sort(memory: &dyn Memory, (i, g): (u32, u32)) -> Sorted {
    super::table::decode(i, g).map_or(Sorted::Gone, |view| sort_view(memory, &view))
}

/// What `view` is, as `memory` answers for a buffer's bytes.
fn sort_view(memory: &dyn Memory, view: &TitleView) -> Sorted {
    if let Some(buffer) = buffer_of(memory, view) {
        return Sorted::Buffer {
            buffer,
            class: class_of(memory, buffer.range),
            split: None,
        };
    }
    texture_of(view).map_or(Sorted::Other, |unordered| Sorted::Texture { unordered })
}

/// The cells of a section of counts: for each class its shader-resource
/// views read raw, as structures and through a format, then its unordered
/// views so.
const CELLS: usize = CLASSES * 6;

/// Where a section counts its classes' bytes, after its cells.
const BYTES: usize = CELLS;

/// Where a section counts its records of objects under an open write lock.
const OPEN: usize = BYTES + CLASSES;

/// The counts of a section.
const SECTION: usize = OPEN + 1;

/// The first count of the buffer records read.
const READS: usize = 0;

/// The first count of the buffer records written.
const WRITES: usize = SECTION;

/// Where buffer reads touching a split page are counted.
const SPLIT_READS: usize = 2 * SECTION;

/// Where the view tables the draws read are counted.
const TABLES: usize = SPLIT_READS + 1;

/// Where the view slots the draws read are counted.
const DESCRIPTORS: usize = TABLES + 1;

/// Where the records among them are counted.
const RECORDS: usize = DESCRIPTORS + 1;

/// Where the records naming no view are counted.
const GONE: usize = RECORDS + 1;

/// Where texture records read through shader-resource views are counted.
const TEXTURES: usize = GONE + 1;

/// Where texture records read through unordered views are counted.
const UNORDERED_TEXTURES: usize = TEXTURES + 1;

/// Where the view records written are counted.
const WRITTEN: usize = UNORDERED_TEXTURES + 1;

/// Where the records read with no kind word after them are counted.
const UNMARKED: usize = WRITTEN + 1;

/// Where the records read whose kind word names an image handle are
/// counted.
const HANDLED: usize = UNMARKED + 1;

/// The counts kept.
const COUNTED: usize = HANDLED + 1;

/// The counts, by the places above.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: Held<COUNTED> = const { Held::new() };
}

#[cfg(test)]
thread_local! {
    /// What this thread counted, for the tests.
    static TESTED_COUNTS: RefCell<[u64; COUNTED]> = const { RefCell::new([0; COUNTED]) };
}

/// What this thread counted so far, for the tests.
#[cfg(test)]
fn counted() -> [u64; COUNTED] {
    TESTED_COUNTS.with_borrow(|counts| *counts)
}

/// Counts `amount` at `which`, held on this thread a while.
fn add(which: usize, amount: u64) {
    if amount == 0 {
        return;
    }
    #[cfg(test)]
    TESTED_COUNTS.with_borrow_mut(|counts| counts[which] += amount);
    tally::add_many(&HELD, &COUNTS, which, amount);
}

/// The cell of a section counting a buffer record of `class` read as
/// `form`, unordered or not.
const fn cell(class: Class, unordered: bool, form: Form) -> usize {
    let side = if unordered { 3 } else { 0 };
    class as usize * 6 + side + form as usize
}

/// Counts the buffer record `buffer` of `class` in the section from
/// `section`: its cell, its bytes, and one more under an open write lock
/// when `memory` says a lock on its object is open now.
fn count_buffer(section: usize, memory: &dyn Memory, (buffer, class): (&Buffer, Class)) {
    add(section + cell(class, buffer.unordered, buffer.form), 1);
    add(section + BYTES + class as usize, buffer.range.1);
    if class == Class::Objects && memory.object(buffer.range.0, buffer.range.1) == Some(true) {
        add(section + OPEN, 1);
    }
}

/// The census seconds spoken so far: what a record sorted is kept for.
static SECOND: AtomicU64 = AtomicU64::new(0);

/// The places a thread keeps sorted records in, as a power of two.
const KEPT: usize = 8192;

/// A record a thread sorted.
#[derive(Debug, Clone, Copy)]
struct Kept {
    /// The record's words as one key, `g` high and `i` low.
    key: u64,
    /// The census second it was sorted in; `u64::MAX` for none.
    second: u64,
    /// What it names.
    sorted: Sorted,
}

thread_local! {
    /// The records this thread sorted lately, each at the place its key's
    /// hash gives.
    static SORTED: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

/// The multiplier of the census's hashes, odd and of mixed bits.
const MIX: u64 = 0x9E37_79B9_7F4A_7C15;

/// The place of `key`'s hash among `places`, a power of two.
fn hashed(key: u64, places: usize) -> usize {
    usize::try_from(key.wrapping_mul(MIX) >> (u64::BITS - places.trailing_zeros())).unwrap_or(0)
}

/// What this thread sorted the record of `key` as in census second
/// `second`, when it did.
fn kept(key: u64, second: u64) -> Option<Sorted> {
    SORTED.with_borrow(|kept| {
        kept.get(hashed(key, KEPT))
            .filter(|kept| kept.key == key && kept.second == second)
            .map(|kept| kept.sorted)
    })
}

/// Keeps `sorted` as what the record of `key` names in census second
/// `second`, in the place of the record kept there.
fn keep(key: u64, second: u64, sorted: Sorted) {
    SORTED.with_borrow_mut(|kept| {
        if kept.is_empty() {
            kept.resize(
                KEPT,
                Kept {
                    key: 0,
                    second: u64::MAX,
                    sorted: Sorted::Gone,
                },
            );
        }
        if let Some(place) = kept.get_mut(hashed(key, KEPT)) {
            *place = Kept {
                key,
                second,
                sorted,
            };
        }
    });
}

/// The words `(i, g)` of a record as one key, `g` high.
fn key_of((i, g): (u32, u32)) -> u64 {
    u64::from(g) << 32 | u64::from(i)
}

/// `index` as a place in a slice; past every slice when it does not fit.
fn as_index(index: u64) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

/// Whether bit `which` of `map` is set.
fn bit(map: &[AtomicU64], which: u64) -> bool {
    map.get(as_index(which / 64))
        .is_some_and(|word| word.load(Ordering::Relaxed) & 1 << (which % 64) != 0)
}

/// Sets bit `which` of `map`; whether it was set before, as a bit past the
/// map counts.
fn set_bit(map: &[AtomicU64], which: u64) -> bool {
    let Some(word) = map.get(as_index(which / 64)) else {
        return true;
    };
    let mask = 1 << (which % 64);
    word.load(Ordering::Relaxed) & mask != 0 || word.fetch_or(mask, Ordering::Relaxed) & mask != 0
}

/// Sets bits `first` to `last` of `map`, a word at a time.
fn set_bits(map: &[AtomicU64], first: u64, last: u64) {
    let mut at = first;
    while at <= last {
        let word = at / 64;
        let high = if last / 64 == word { last % 64 } else { 63 };
        let mask = (u64::MAX >> (63 - (high - at % 64))) << (at % 64);
        if let Some(cell) = map.get(as_index(word))
            && cell.load(Ordering::Relaxed) & mask != mask
        {
            cell.fetch_or(mask, Ordering::Relaxed);
        }
        at = (word + 1) * 64;
    }
}

/// A map of `bits` bits, all clear.
fn map_of(bits: u64) -> Box<[AtomicU64]> {
    (0..bits.div_ceil(64)).map(|_| AtomicU64::new(0)).collect()
}

/// The bits set in `map`, each word cleared.
fn taken(map: &[AtomicU64]) -> u64 {
    map.iter()
        .map(|word| u64::from(word.swap(0, Ordering::Relaxed).count_ones()))
        .sum()
}

/// The bits set in `map`, left as they are.
fn set_in(map: &[AtomicU64]) -> u64 {
    map.iter()
        .map(|word| u64::from(word.load(Ordering::Relaxed).count_ones()))
        .sum()
}

/// The directory pages the second's buffer reads touched, the copies that
/// may answer for each, and those found split.
#[derive(Debug)]
struct Pages {
    /// A bit for each page touched.
    touched: Box<[AtomicU64]>,
    /// A bit for each page found split.
    split: Box<[AtomicU64]>,
    /// Two bits for each page: 0 when not looked at this second, else one
    /// more than the copies that may answer for it, counted to 2.
    holders: Box<[AtomicU64]>,
}

impl Pages {
    /// None touched.
    fn new() -> Self {
        Self {
            touched: map_of(ENTRIES),
            split: map_of(ENTRIES),
            holders: map_of(ENTRIES * 2),
        }
    }

    /// The copies that may answer for `page`, counted to 2: from `count`
    /// the first time it is asked this second, then as kept.
    fn holders(&self, page: u64, count: impl FnOnce() -> u8) -> u8 {
        let shift = (page % 32) * 2;
        let Some(word) = self.holders.get(as_index(page / 32)) else {
            return 0;
        };
        let held = (word.load(Ordering::Relaxed) >> shift) & 3;
        if held != 0 {
            return u8::try_from(held - 1).unwrap_or(2);
        }
        let counted = count().min(2);
        word.fetch_or(u64::from(counted + 1) << shift, Ordering::Relaxed);
        counted
    }

    /// The pages touched and those found split since the last take, both
    /// cleared, with the copies kept for each page.
    fn take(&self) -> (u64, u64) {
        let counts = (taken(&self.touched), taken(&self.split));
        for word in &self.holders {
            word.store(0, Ordering::Relaxed);
        }
        counts
    }
}

/// The pages, made at the first buffer read.
static PAGES: LazyLock<Pages> = LazyLock::new(Pages::new);

/// The most pages of one record looked at for splits: 256 MiB of them.
const MOST_PAGES: u64 = 4096;

/// The copies that may answer for directory page `page`, as `memory`
/// tells, counted to 2.
fn page_holders(memory: &dyn Memory, page: u64) -> u8 {
    let start = page.saturating_mul(PAGE);
    let end = start.saturating_add(PAGE);
    crate::memory::address::page_holders(
        (start, end),
        |at, bytes| memory.fed(at, bytes),
        |at| memory.allotted(at),
        || memory.extents(start, end),
    )
}

/// Whether a buffer record showing `[at, at + bytes)` of `class` touches a
/// split page: one more than one copy may answer for, one any copy answers
/// for beside a window that reads it, or one found split before; its pages
/// marked touched in `pages` and those found split marked. A record of the
/// fed heap or an allotment is looked at only at its first and last pages,
/// as one copy answers for every page between; any other at its first
/// 4,096. None for memory of no class or past the directory.
fn touches_split(
    memory: &dyn Memory,
    pages: &Pages,
    (at, bytes): (u64, u64),
    class: Class,
) -> bool {
    if bytes == 0 || class == Class::Other {
        return false;
    }
    let first = at / PAGE;
    let last = at.saturating_add(bytes - 1) / PAGE;
    if last >= ENTRIES {
        return false;
    }
    set_bits(&pages.touched, first, last);
    let mut split = false;
    let mut look = |page: u64| {
        let holders = pages.holders(page, || page_holders(memory, page));
        let here =
            holders >= 2 || (class == Class::Windows && holders >= 1) || bit(&pages.split, page);
        if here {
            set_bit(&pages.split, page);
        }
        split |= here;
    };
    if matches!(class, Class::Fed | Class::Allotted) {
        look(first);
        if last != first {
            look(last);
        }
    } else {
        (first..=last.min(first + MOST_PAGES - 1)).for_each(&mut look);
    }
    split
}

/// The bits of each map of a frame's or a second's keys.
const FRAME_BITS: u64 = 1 << 21;

/// The bits of the map of the run's keys.
const RUN_BITS: u64 = 1 << 24;

/// Distinct keys, counted from the bits their hashes set in maps: one for
/// each of two frames in turn, the second's and the run's.
#[derive(Debug)]
struct Keys {
    /// The frames' maps, the frame's number picking one.
    frames: [Box<[AtomicU64]>; 2],
    /// The second's map.
    second: Box<[AtomicU64]>,
    /// The run's map.
    run: Box<[AtomicU64]>,
    /// The frame keys go to; `u64::MAX` before the first.
    turned: AtomicU64,
    /// The distinct keys of the last frame counted.
    last: AtomicU64,
    /// The most distinct keys in a frame so far.
    most: AtomicU64,
}

impl Keys {
    /// No key noted.
    fn new() -> Self {
        Self {
            frames: [map_of(FRAME_BITS), map_of(FRAME_BITS)],
            second: map_of(FRAME_BITS),
            run: map_of(RUN_BITS),
            turned: AtomicU64::new(u64::MAX),
            last: AtomicU64::new(0),
            most: AtomicU64::new(0),
        }
    }

    /// Notes `key` read in `frame`: in the frame's map, then the second's
    /// and the run's where the frame's did not hold it.
    fn note(&self, key: u64, frame: u64) {
        self.turn(frame);
        let hash = |bits: u64| u64::try_from(hashed(key, as_index(bits))).unwrap_or(0);
        let map = &self.frames[usize::from(frame % 2 == 1)];
        if set_bit(map, hash(FRAME_BITS)) || set_bit(&self.second, hash(FRAME_BITS)) {
            return;
        }
        set_bit(&self.run, hash(RUN_BITS));
    }

    /// Turns the maps to `frame` when it is later than the one they hold:
    /// the map of the frame before counted and cleared, by the one thread
    /// that turns them; a thread late with an earlier frame turns nothing.
    fn turn(&self, frame: u64) {
        let seen = self.turned.load(Ordering::Acquire);
        if seen != u64::MAX && frame <= seen {
            return;
        }
        let turned = self
            .turned
            .compare_exchange(seen, frame, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if !turned || seen == u64::MAX {
            return;
        }
        let counted = distinct(taken(&self.frames[usize::from(seen % 2 == 1)]), FRAME_BITS);
        self.last.store(counted, Ordering::Relaxed);
        self.most.fetch_max(counted, Ordering::Relaxed);
    }

    /// The distinct keys of the second, its map cleared, and of the run.
    fn take(&self) -> (u64, u64) {
        (
            distinct(taken(&self.second), FRAME_BITS),
            distinct(set_in(&self.run), RUN_BITS),
        )
    }
}

/// The texture views' keys, made at the first texture read.
static KEYS: LazyLock<Keys> = LazyLock::new(Keys::new);

/// The distinct keys `set` bits of a map of `bits` stand for, by linear
/// counting: the bits a hash leaves clear tell how many hashes fell.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "counts far below 2^52, the estimate positive and below 2^63"
)]
fn distinct(set: u64, bits: u64) -> u64 {
    let bits = bits as f64;
    let clear = (bits - set as f64).max(1.0);
    (-bits * (clear / bits).ln()).round() as u64
}

/// What a reading of slots counts with: the memory tables, the pages and
/// keys maps, the frame, and whether the device methods write shader words.
#[derive(Clone, Copy)]
struct Context<'a> {
    /// The memory tables.
    memory: &'a dyn Memory,
    /// The pages the reads touch.
    pages: &'a Pages,
    /// The texture views' keys.
    keys: &'a Keys,
    /// The frame begun.
    frame: u64,
    /// Whether every view slot a device method writes has a kind word.
    marked: bool,
}

/// Notes the descriptors the stage's program `program` reads from the
/// table at title `handle`, as `plan` plans them, `heap` being the view
/// heap bound: each slot read, its record sorted and counted; nothing for
/// a table outside the heap or a sampler.
pub fn table(handle: u64, plan: &SlotPlan, heap: BoundHeap, program: &str) {
    let context = Context {
        memory: &Live,
        pages: &PAGES,
        keys: &KEYS,
        frame: crate::frames_begun(),
        marked: super::shader_words::on(),
    };
    table_in(context, (handle, plan), heap, program);
}

/// [`table`] with `context`.
fn table_in(
    context: Context<'_>,
    (handle, plan): (u64, &SlotPlan),
    heap: BoundHeap,
    program: &str,
) {
    if heap.descriptor != SLOT_BYTES || heap.offset(handle).is_none() {
        return;
    }
    speak_once();
    add(TABLES, 1);
    for &(number, first) in &plan.descriptors {
        if plan
            .entries
            .get(first)
            .is_none_or(|entry| entry.kind == ResourceKind::Sampler)
        {
            continue;
        }
        let Some(at) = handle.checked_add(u64::from(number) * SLOT_BYTES) else {
            continue;
        };
        if heap.offset(at.saturating_add(SLOT_BYTES - 1)).is_none() {
            continue;
        }
        if let Some(words) = unsafe { slot_words(at) } {
            read_slot(context, words, (heap, at), program);
        }
    }
}

/// The eight words of the view slot at `at`; none where `at` is no
/// address.
///
/// # Safety
///
/// `at` is 32 readable bytes.
unsafe fn slot_words(at: u64) -> Option<[u32; 8]> {
    let at = usize::try_from(at).ok()?;
    Some(unsafe { std::ptr::with_exposed_provenance::<[u32; 8]>(at).read_unaligned() })
}

/// Notes the view slot at `at` of `heap` holding `words`, read by a draw of
/// `program`: a record of Ravana's sorted and counted, and counted apart
/// where kind words are written and it has none; any other slot by what
/// it holds.
fn read_slot(context: Context<'_>, words: [u32; 8], (heap, at): (BoundHeap, u64), program: &str) {
    add(DESCRIPTORS, 1);
    if words[0] == VIEW_TAG {
        add(RECORDS, 1);
        if context.marked && !marked(words[KIND_DWORD]) {
            add(UNMARKED, 1);
        }
        if kind_of(words[KIND_DWORD]).is_some_and(|(kind, _)| kind == Kind::Image) {
            add(HANDLED, 1);
        }
        read_record(context, (words[1], words[2]));
    } else {
        unrecorded(&words, (heap, at), program, context.marked);
    }
}

/// Notes a read of the record of words `(i, g)`: a buffer's by its view
/// and class, those touching a split page apart; a texture's by its view's
/// key; one naming no view counted.
fn read_record(context: Context<'_>, words: (u32, u32)) {
    let key = key_of(words);
    let second = SECOND.load(Ordering::Relaxed);
    let mut sorted = kept(key, second).unwrap_or_else(|| sort(context.memory, words));
    match &mut sorted {
        Sorted::Gone => add(GONE, 1),
        Sorted::Other => {}
        Sorted::Texture { unordered } => {
            add(
                if *unordered {
                    UNORDERED_TEXTURES
                } else {
                    TEXTURES
                },
                1,
            );
            context.keys.note(key, context.frame);
        }
        Sorted::Buffer {
            buffer,
            class,
            split,
        } => {
            let touches = *split.get_or_insert_with(|| {
                touches_split(context.memory, context.pages, buffer.range, *class)
            });
            count_buffer(READS, context.memory, (buffer, *class));
            if touches {
                add(SPLIT_READS, 1);
            }
        }
    }
    keep(key, second, sorted);
}

/// Notes a view record written with the words `(i, g)` by one of the
/// game's device methods: a buffer's counted by its view and class.
pub fn written(words: (u32, u32)) {
    written_in(&Live, words);
}

/// [`written`] with the memory tables `memory`.
fn written_in(memory: &dyn Memory, words: (u32, u32)) {
    speak_once();
    add(WRITTEN, 1);
    let key = key_of(words);
    let second = SECOND.load(Ordering::Relaxed);
    let sorted = kept(key, second).unwrap_or_else(|| sort(memory, words));
    if let Sorted::Buffer { buffer, class, .. } = &sorted {
        count_buffer(WRITES, memory, (buffer, *class));
    }
    keep(key, second, sorted);
}

/// What a view slot holding no record of Ravana's holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unrecorded {
    /// Nothing past its first word: never written, or only linked into
    /// the slot pool.
    Unwritten = 0,
    /// A record of Ravana's under the slot pool's link over its tag.
    Freed = 1,
    /// Bytes no device method wrote.
    Foreign = 2,
}

/// The names of what slots with no record hold, in the order of
/// [`Unrecorded`].
const UNRECORDED_NAMES: [&str; 3] = ["unwritten", "freed", "foreign"];

/// What the slot `words`, holding no record of Ravana's, holds: nothing
/// past its first word; a record under the pool's link, told by the kind
/// word's magic, or where kind words are not written, `marked_slots`
/// false, by words after the first naming a view; or anything else.
fn held_by(words: &[u32; 8], marked_slots: bool) -> Unrecorded {
    if words[1..].iter().all(|&word| word == 0) {
        Unrecorded::Unwritten
    } else if marked(words[KIND_DWORD])
        || (!marked_slots && super::table::decode(words[1], words[2]).is_some())
    {
        Unrecorded::Freed
    } else {
        Unrecorded::Foreign
    }
}

/// The heaps told apart among the slots read with no record.
const HEAPS: usize = 8;

/// The heaps holding slots the draws read with no record, each its first
/// slot's address, 0 for none yet, its slots, and its slots read by what
/// they held.
#[derive(Debug)]
struct ByHeap {
    /// The heaps' first slots' addresses.
    starts: [AtomicU64; HEAPS],
    /// Their slots.
    slots: [AtomicU64; HEAPS],
    /// Their slots read, by [`Unrecorded`].
    counts: [[AtomicU64; 3]; HEAPS],
}

/// The heaps holding slots read with no record.
static BY_HEAP: ByHeap = ByHeap {
    starts: [const { AtomicU64::new(0) }; HEAPS],
    slots: [const { AtomicU64::new(0) }; HEAPS],
    counts: [const { [const { AtomicU64::new(0) }; 3] }; HEAPS],
};

/// The place of `heap` among [`BY_HEAP`]'s, taken when it has none; none
/// once every place is taken.
fn heap_place(heap: BoundHeap) -> Option<usize> {
    for (at, start) in BY_HEAP.starts.iter().enumerate() {
        let known = start.load(Ordering::Acquire);
        if known == heap.start {
            return Some(at);
        }
        if known != 0 {
            continue;
        }
        match start.compare_exchange(0, heap.start, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                BY_HEAP.slots[at].store(heap.count, Ordering::Relaxed);
                return Some(at);
            }
            Err(now) if now == heap.start => return Some(at),
            Err(_) => {}
        }
    }
    None
}

/// The slots with no record logged whole so far, foreign and freed.
static SAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most foreign slots logged whole.
const MOST_FOREIGN_SAID: u64 = 16;

/// The most freed slots logged whole.
const MOST_FREED_SAID: u64 = 8;

/// Notes the view slot at `at` of `heap` holding `words`, no record of
/// Ravana's, read by a draw of `program`: counted by its heap and by what
/// it holds, as [`held_by`] tells it with `marked_slots`, the first
/// foreign and freed ones logged whole.
fn unrecorded(words: &[u32; 8], (heap, at): (BoundHeap, u64), program: &str, marked_slots: bool) {
    let held = held_by(words, marked_slots);
    if let Some(place) = heap_place(heap) {
        BY_HEAP.counts[place][held as usize].fetch_add(1, Ordering::Relaxed);
    }
    let (said, most) = match held {
        Unrecorded::Unwritten => return,
        Unrecorded::Freed => (&SAID[1], MOST_FREED_SAID),
        Unrecorded::Foreign => (&SAID[0], MOST_FOREIGN_SAID),
    };
    if said.fetch_add(1, Ordering::Relaxed) < most {
        tracing::info!(
            target: "d3d12",
            program,
            held = UNRECORDED_NAMES[held as usize],
            heap = format_args!("{:#x}", heap.start),
            slot = at.saturating_sub(heap.start) / SLOT_BYTES,
            words = %hex_words(words),
            "a view slot a draw reads holds no record of Ravana's (RAVANA_RECORD_CENSUS)"
        );
    }
}

/// `words` in hexadecimal, eight digits each, joined by spaces.
fn hex_words(words: &[u32]) -> String {
    words
        .iter()
        .map(|word| format!("{word:08x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The bits of each map of texture copies asked for uploads.
const ASKED_BITS: u64 = 1 << 22;

/// The texture copies asked for an upload since their last staging, by the
/// bits their serials' hashes set: by a draw's readying, and otherwise.
#[derive(Debug)]
struct Asked {
    /// Copies a draw's readying asked.
    readied: Box<[AtomicU64]>,
    /// Copies anything else asked.
    otherwise: Box<[AtomicU64]>,
}

impl Asked {
    /// None asked.
    fn new() -> Self {
        Self {
            readied: map_of(ASKED_BITS),
            otherwise: map_of(ASKED_BITS),
        }
    }
}

/// The texture copies asked for uploads, made at the first ask.
static ASKED: LazyLock<Asked> = LazyLock::new(Asked::new);

/// The bit of the copy numbered `serial` in a map of copies asked.
fn serial_bit(serial: u64) -> u64 {
    u64::try_from(hashed(serial, as_index(ASKED_BITS))).unwrap_or(0)
}

/// Clears the bit of the copy numbered `serial` in `map`; whether it was
/// set.
fn clear_serial(map: &[AtomicU64], serial: u64) -> bool {
    let bit = serial_bit(serial);
    let Some(word) = map.get(as_index(bit / 64)) else {
        return false;
    };
    let mask = 1 << (bit % 64);
    word.load(Ordering::Relaxed) & mask != 0 && word.fetch_and(!mask, Ordering::Relaxed) & mask != 0
}

/// A draw's readying asked an upload of the texture copy numbered
/// `serial`.
pub fn upload_readied(serial: u64) {
    set_bit(&ASKED.readied, serial_bit(serial));
}

/// Something other than a draw's readying asked an upload of the texture
/// copy numbered `serial`: a texture event, the pass over textures picked
/// by index, a title copy or a bake.
pub fn upload_asked(serial: u64) {
    set_bit(&ASKED.otherwise, serial_bit(serial));
}

/// What asked the uploads of a copy staged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// A draw's readying alone.
    Readying,
    /// Something else, with or without a readying.
    Otherwise,
    /// Nothing the census saw.
    Unseen,
}

/// What asked the uploads staged for the copy numbered `serial` since its
/// last staging, as `asked` holds it, both of its bits cleared for the
/// next.
fn asker(asked: &Asked, serial: u64) -> Asker {
    let readied = clear_serial(&asked.readied, serial);
    let otherwise = clear_serial(&asked.otherwise, serial);
    match (readied, otherwise) {
        (_, true) => Asker::Otherwise,
        (true, false) => Asker::Readying,
        (false, false) => Asker::Unseen,
    }
}

/// The places textures' memory lies, in the line's order: the title's
/// graphics heap, its alias pool, the streaming pager's pool, its
/// write-combined heap, a coherent heap, Ravana's arena of streamed
/// memory, and the rest.
const TEXTURE_PLACES: [&str; 7] = [
    "heap",
    "pool",
    "pager",
    "write_combined",
    "coherent",
    "arena",
    "other",
];

/// Where the texture memory `[address, address + bytes)` lies, by
/// [`TEXTURE_PLACES`].
fn texture_place(address: u64, bytes: u64) -> usize {
    use crate::memory::census::Class as Reserved;
    if crate::memory::streamed::in_arena(address) {
        return 5;
    }
    match crate::memory::census::of(address, bytes, false) {
        Reserved::Heap => 0,
        Reserved::Pool => 1,
        Reserved::Pager => 2,
        Reserved::WriteCombined => 3,
        Reserved::Coherent => 4,
        Reserved::Window | Reserved::Other | Reserved::ArenaWindow => 6,
    }
}

/// Where [`UPLOADS`] counts the uploads staged.
const STAGED: usize = 0;

/// Where it counts those asked otherwise.
const ELSEWHERE: usize = 1;

/// Where it counts those none asked that the census saw.
const UNASKED: usize = 2;

/// Where it counts those a draw's readying alone asked, by
/// [`TEXTURE_PLACES`].
const READYING_ONLY: usize = 3;

/// The uploads counted.
const UPLOAD_COUNTS: usize = READYING_ONLY + TEXTURE_PLACES.len();

/// The texture uploads staged since the line last spoke, by the places
/// above.
static UPLOADS: [AtomicU64; UPLOAD_COUNTS] = [const { AtomicU64::new(0) }; UPLOAD_COUNTS];

/// An upload was staged for the texture copy numbered `serial` of the
/// title memory `[address, address + bytes)`: counted by what asked it
/// since the copy's last staging, one a draw's readying alone asked by
/// where its texture lies.
pub fn upload_staged(serial: u64, (address, bytes): (u64, u64)) {
    speak_once();
    let asked = asker(&ASKED, serial);
    UPLOADS[STAGED].fetch_add(1, Ordering::Relaxed);
    let at = match asked {
        Asker::Readying => READYING_ONLY + texture_place(address, bytes),
        Asker::Otherwise => ELSEWHERE,
        Asker::Unseen => UNASKED,
    };
    UPLOADS[at].fetch_add(1, Ordering::Relaxed);
}

/// The live views of textures of resource objects the view table held
/// when last counted.
static VIEWS_LIVE: AtomicU64 = AtomicU64::new(0);

/// Whether the live views were counted once.
static VIEWS_COUNTED: AtomicBool = AtomicBool::new(false);

/// Whether the lines were given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Gives the lines to the meter, the first time.
fn speak_once() {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// A class's field: its six cells in `cells`, shader-resource views read
/// raw, as structures and through a format then unordered views so, and
/// its `bytes` in megabytes, each over `per`, joined by slashes, the
/// counts with `decimals` places and the megabytes with two.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn class_field(cells: &[u64], bytes: u64, per: f64, decimals: usize) -> String {
    cells
        .iter()
        .map(|&count| format!("{:.*}", decimals, count as f64 / per))
        .chain(std::iter::once(format!("{:.2}", bytes as f64 / per / MIB)))
        .collect::<Vec<_>>()
        .join("/")
}

/// The field of `class` in the section of `counts` from `section`, over
/// `per` with `decimals` places, as [`class_field`] gives it.
fn section_field(
    counts: &[u64; COUNTED],
    section: usize,
    class: Class,
    (per, decimals): (f64, usize),
) -> String {
    let first = section + class as usize * 6;
    class_field(
        &counts[first..first + 6],
        counts[section + BYTES + class as usize],
        per,
        decimals,
    )
}

/// A heap as the slots line names it: its kind, slots, first slot's
/// address, and whether it lies where the game placed it or in Ravana's
/// own memory.
fn heap_named(kind: u32, count: u32, start: usize, placed: bool) -> String {
    let kind = match kind {
        VIEWS => "views",
        SAMPLERS => "samplers",
        _ => "other",
    };
    let place = if placed { "placed" } else { "own" };
    format!("{kind} {count} at {start:#x} {place}")
}

/// The game's shader-visible heaps as one field, as [`heap_named`] names
/// each, joined by semicolons.
fn heaps_field() -> String {
    let mut heaps = Vec::new();
    super::heap::each_visible(|heap| {
        heaps.push(heap_named(
            heap.kind(),
            heap.count(),
            heap.start(),
            heap.placed(),
        ));
    });
    heaps.join("; ")
}

/// A heap's slots read with no record, a frame over `frames`, as the slots
/// line gives them: its first slot's address and slots, then the counts
/// by what the slots held that are not 0.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn heap_counted((start, slots): (u64, u64), counts: [u64; 3], frames: f64) -> String {
    let held: Vec<String> = UNRECORDED_NAMES
        .iter()
        .zip(counts)
        .filter(|&(_, count)| count > 0)
        .map(|(name, count)| format!("{name} {:.1}", count as f64 / frames))
        .collect();
    format!("{start:#x}/{slots}: {}", held.join(" "))
}

/// The heaps holding slots read with no record as one field, those read
/// this second each as [`heap_counted`] gives it, joined by semicolons,
/// with the counts of all, by [`Unrecorded`]; the counts taken.
fn by_heap_field(frames: f64) -> (String, [u64; 3]) {
    let mut totals = [0; 3];
    let mut heaps = Vec::new();
    for (at, start) in BY_HEAP.starts.iter().enumerate() {
        let start = start.load(Ordering::Acquire);
        if start == 0 {
            continue;
        }
        let counts = BY_HEAP.counts[at]
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed));
        if counts.iter().all(|&count| count == 0) {
            continue;
        }
        for (total, count) in totals.iter_mut().zip(counts) {
            *total += count;
        }
        let slots = BY_HEAP.slots[at].load(Ordering::Relaxed);
        heaps.push(heap_counted((start, slots), counts, frames));
    }
    (heaps.join("; "), totals)
}

/// The uploads a draw's readying alone asked, by where their textures lie,
/// as one field: each place that had any, `place count`, joined by spaces.
fn readying_field(counts: &[u64; UPLOAD_COUNTS]) -> String {
    TEXTURE_PLACES
        .iter()
        .zip(&counts[READYING_ONLY..])
        .filter(|&(_, &count)| count > 0)
        .map(|(name, count)| format!("{name} {count}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `part` in hundredths of `whole`; none of none.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn share(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

/// The lines each meter second, as the module says, `frames` the second's
/// frames; the live views of textures counted again every fifth second,
/// `long`, and at the first.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, long: bool) {
    let counts = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let uploads = UPLOADS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let (pages, split_pages) = PAGES.take();
    let (keys_second, keys_seen) = KEYS.take();
    SECOND.fetch_add(1, Ordering::Relaxed);
    if long || !VIEWS_COUNTED.swap(true, Ordering::Relaxed) {
        let live = super::table::live_where(shows_texture);
        VIEWS_LIVE.store(u64::try_from(live).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
    let frames = frames.max(1) as f64;
    let each = |which: usize| format!("{:.1}", counts[which] as f64 / frames);
    let read = |class: Class| section_field(&counts, READS, class, (frames, 1));
    let wrote = |class: Class| section_field(&counts, WRITES, class, (1.0, 0));
    let buffers: u64 = counts[READS..READS + CELLS].iter().sum();
    if counts[TABLES] > 0 {
        tracing::info!(
            target: "d3d12",
            tables = %each(TABLES),
            buffers = format_args!("{:.1}", buffers as f64 / frames),
            fed = %read(Class::Fed),
            objects = %read(Class::Objects),
            taken = %read(Class::Taken),
            owned = %read(Class::Owned),
            read_back = %read(Class::ReadBack),
            allotted = %read(Class::Allotted),
            logged = %read(Class::Logged),
            windows = %read(Class::Windows),
            other = %read(Class::Other),
            objects_open = %each(READS + OPEN),
            pages,
            split_pages,
            split_reads = %each(SPLIT_READS),
            split_share = format_args!("{:.1}", share(counts[SPLIT_READS], buffers)),
            "reads: buffer records the draws read, a frame, by the memory they show, each class as SRV raw/structured/typed, UAV raw/structured/typed, then megabytes; the distinct 64 KiB pages the second's reads touched, those more than one copy may answer for, and the reads touching one (RAVANA_RECORD_CENSUS)"
        );
    }
    if counts[WRITTEN] > 0 {
        tracing::info!(
            target: "d3d12",
            records = counts[WRITTEN],
            buffers = counts[WRITES..WRITES + CELLS].iter().sum::<u64>(),
            fed = %wrote(Class::Fed),
            objects = %wrote(Class::Objects),
            taken = %wrote(Class::Taken),
            owned = %wrote(Class::Owned),
            read_back = %wrote(Class::ReadBack),
            allotted = %wrote(Class::Allotted),
            logged = %wrote(Class::Logged),
            windows = %wrote(Class::Windows),
            other = %wrote(Class::Other),
            objects_open = counts[WRITES + OPEN],
            "writes: view records the game's device methods wrote in the second, and the buffer records among them by the memory they show, each class as SRV raw/structured/typed, UAV raw/structured/typed, then megabytes (RAVANA_RECORD_CENSUS)"
        );
    }
    if counts[TEXTURES] + counts[UNORDERED_TEXTURES] + uploads[STAGED] > 0 {
        let readying: u64 = uploads[READYING_ONLY..].iter().sum();
        let handles =
            super::handles::registry().map_or_else(Default::default, |registry| registry.counts());
        tracing::info!(
            target: "d3d12",
            read = %each(TEXTURES),
            read_unordered = %each(UNORDERED_TEXTURES),
            read_handled = %each(HANDLED),
            handles_live = handles.live,
            handles_most = handles.most,
            handles_refused = handles.refused,
            keys_frame = KEYS.last.load(Ordering::Relaxed),
            keys_frame_most = KEYS.most.load(Ordering::Relaxed),
            keys_second,
            keys_seen,
            views_live = VIEWS_LIVE.load(Ordering::Relaxed),
            staged = uploads[STAGED],
            readying_only = readying,
            readying_only_at = %readying_field(&uploads),
            elsewhere = uploads[ELSEWHERE],
            unasked = uploads[UNASKED],
            "textures: texture records the draws read a frame, those naming an image handle, the handles live, the most live at once and those refused for a full region since the start, their distinct views in the last frame, the most in a frame so far, in the second and since the start, the live views of resource objects; texture uploads staged in the second, those a draw's readying alone asked, by where the texture lies, and those asked otherwise (RAVANA_RECORD_CENSUS)"
        );
    }
    if counts[DESCRIPTORS] > 0 {
        let (by_heap, [unwritten, freed, foreign]) = by_heap_field(frames);
        tracing::info!(
            target: "d3d12",
            descriptors = %each(DESCRIPTORS),
            records = %each(RECORDS),
            gone = %each(GONE),
            unmarked = %each(UNMARKED),
            unwritten = format_args!("{:.1}", unwritten as f64 / frames),
            freed = format_args!("{:.1}", freed as f64 / frames),
            foreign = format_args!("{:.1}", foreign as f64 / frames),
            by_heap = %by_heap,
            heaps = %heaps_field(),
            "slots: view slots the draws read a frame, the records of Ravana's among them, those naming no view and those with no kind word where shader words are written; the slots holding none, never written, freed under the slot pool's link or holding bytes no device method wrote, by heap; the game's shader-visible heaps (RAVANA_RECORD_CENSUS)"
        );
    }
}

#[cfg(test)]
mod tests;
