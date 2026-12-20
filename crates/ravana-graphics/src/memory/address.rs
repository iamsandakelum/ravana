//! Title memory by address, spec 02 3.7: translated programs that read
//! title memory through 40-bit addresses look each 64 KiB page up in a
//! directory the card reads, and read the copy of title memory the entry
//! names through a raw view in a run of views of the bound view heap.
//! A page found nowhere reads as zeros, and its number goes into the
//! fault buffer. Stores by address reach a window, where they stay on the
//! card, and a title buffer only once a program that stores by address
//! was given it as a written root view, spec 02 3.7.10; until then a
//! buffer's entries are read-only and its stores dropped. The directory
//! lives in the card's own memory the processor maps, where the card has
//! such memory, unless `RAVANA_DIRECTORY_ON_CARD=0`, the processor reading
//! a copy of its own; otherwise in upload memory.
//!
//! **The address map**, `RAVANA_ADDRESS_MAP`, on unless 0, keeps the
//! directory so every draw can lean on it:
//!
//! - **Entries.** Each page below 128 GiB has two dwords: a value, bit 31
//!   set where stores through it are dropped, and the byte the page
//!   starts at in what the value shows, wrapping where that starts inside
//!   the page. Value 0 is no place. Any other value `v` names slot
//!   `CopiesBase + v` of the run, `RAVANA_ADDRESS_RUN` views, 16,384
//!   unless set, each a raw view of 512 MiB of a copy at most, `2^27`
//!   words: `D3D12_REQ_BUFFER_RESOURCE_TEXEL_COUNT_2_TO_EXP`, the largest
//!   buffer view every driver must take, though the debug layer refuses
//!   none larger that fits its buffer. A larger copy takes a value for
//!   each 512 MiB of it, and a range across two is never exact. Value 1
//!   is the fed heap's first 512 MiB. Where buffers are read through
//!   their descriptor records, each view has a twin for reading the run's
//!   length past it, a raw view for reading of the same words, which those
//!   loads read.
//! - **Split pages.** A page more than one copy answers takes a value of
//!   the run's last eighth, from [`split_first`]. Its entry's offset and
//!   guard, and the view at its value, are those of the piece at the
//!   page's start, so a program reading the entry alone reads that piece
//!   as before. Its slot lies `ENTRIES * 8 + (v - split_first) *
//!   SPLIT_BYTES` into the directory: 16 entries of two dwords as above,
//!   entry 0 naming nothing, then a nibble for each 16-byte sub-page,
//!   sub-page `s` at bits `4 * (s % 8)` of the dword `s / 8` past the
//!   entries, naming the entry its bytes read through. A program reads
//!   the page's entry, and where its value is a split value, the nibble
//!   of its sub-page and the entry it names, then reads as through any
//!   entry. A sub-page holding bytes of two pieces reads the one holding
//!   its first byte and is never exact; more than 15 copies in a page
//!   leave the rest reading nothing.
//! - **Readers take no lock.** [`exact`] reads entries and slots from the
//!   processor's copy; [`bind`] finds the heap's run in a table read with
//!   no lock. Places are made by the binds of programs that guess
//!   addresses, as before, and by the helper, never on a draw's binding
//!   path.
//! - **Retirement.** A value no page names is retired and given again only
//!   once every list live at its retirement has run: a list joins the
//!   map's order of lists at its first bind and leaves once the card has
//!   run it ([`Live`]).
//! - **Places** cover any page, below 4 GiB too, but for the guesses of
//!   addresses in root constants, which keep the 4 GiB floor; the fed heap
//!   is placed whole once made; entries follow the memory table's moves.
//! - **Faults** stay as a counted safety net.
//! - **Places kept current**, `RAVANA_ADDRESS_KEPT`: a submission whose
//!   lists bound the map for programs reading descriptor records by
//!   address ([`bind_records`]) brings up every run of a window or other
//!   copy the write log keeps that the map names, asked of the write log
//!   with the rest of its question, and sends up the buffer objects under
//!   an open write lock whose copies the map names, as no readying per
//!   draw asks for either ([`keep`]).
//!
//! With `RAVANA_ADDRESS_MAP=0` the directory is kept as it was before the
//! map: one lock for every by-address draw, 4,095 copies numbered once,
//! a run of 4,096 views, no page below 4 GiB, an entry written once and
//! one copy a page.

mod directory;
mod kept;
mod legacy;
mod live;
mod map;
mod pieces;
mod state;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_REQ_BUFFER_RESOURCE_TEXEL_COUNT_2_TO_EXP,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

pub use directory::{SPLIT_BYTES, SUB_PAGE};
pub use kept::keep;
#[cfg(test)]
pub(crate) use kept::{MODE_TESTED, Mode, counted_tested};
pub use live::Live;

use super::factory::Buffer;
use crate::descriptor::pc::PcHeap;
use crate::host::Host;
use crate::list::host::HostList;

/// The bytes of a page.
pub const PAGE: u64 = 64 << 10;

/// Directory entries: the pages below 128 GiB.
pub const ENTRIES: u64 = 1 << 21;

/// Copies numbered at most with `RAVANA_ADDRESS_MAP=0`.
pub const COPIES: usize = 4095;

/// Dwords of the fault buffer.
pub const FAULTS: usize = 4096;

/// Bytes of the fault buffer.
const FAULT_BYTES: u64 = 4096 * 4;

/// Slots of the run of raw copy views with `RAVANA_ADDRESS_MAP=0`.
pub const RUN: u32 = 4096;

/// The bit of an entry's first dword that drops stores by address.
pub const READ_ONLY: u32 = 1 << 31;

/// The value of the fed heap's first 512 MiB.
pub const FED_VALUE: u32 = 1;

/// The words of 32 bits a raw view reaches at most.
pub const VIEW_ELEMENTS: u64 = 1 << D3D12_REQ_BUFFER_RESOURCE_TEXEL_COUNT_2_TO_EXP;

/// The bytes of a copy one value shows at most: 512 MiB.
pub const PART: u64 = VIEW_ELEMENTS * 4;

/// The first page given a place with `RAVANA_ADDRESS_MAP=0`, and by the
/// guesses of addresses in root constants: pages below 4 GiB.
const LOWEST_PAGE: u64 = 0x1_0000;

/// The directory's last page, never given a place: programs read pages
/// past the directory there, so its entry stays empty and they read
/// zeros.
const LAST_PAGE: u64 = ENTRIES - 1;

/// What a program prepared from a root view reads: 64 KiB.
const READ_REACH: u64 = 64 << 10;

/// What a program that stores by address prepared from a root view
/// reads: 256 KiB.
const BUILD_REACH: u64 = 256 << 10;

/// What a program that stores by address prepared from a root view it
/// stores to outside buffer objects reaches: 4 MiB.
const WRITTEN_REACH: u64 = 4 << 20;

/// Pages given places from faults in one frame at most.
const FAULTS_PER_FRAME: usize = 128;

/// Pages given places from faults in all at most, spec 02 3.7.6, and with
/// the address map standing at once: a ray in a structure that is not
/// right goes anywhere, and with no bound the faults would take every
/// page there is in the first seconds.
const FAULTS_IN_ALL: usize = 2048;

/// The largest title buffer whose stores by address come back: 256 KiB.
const BACK: u64 = 256 << 10;

/// How a draw or dispatch uses title memory by address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// It reads.
    Reads,
    /// It stores by address as well, and is readied as the builder is.
    Writes,
    /// It is the ray-tracing structure builder.
    Builds,
}

/// What the binder hands over for a stage that reads title memory by
/// address.
#[derive(Debug, Clone, Copy)]
pub struct ReadyInputs<'a> {
    /// The title addresses of every root view the stage reads; 0 for none.
    pub roots: &'a [u64],
    /// The root unordered views it may store to.
    pub written: &'a [u64],
    /// Each root constant slot's dwords.
    pub constants: &'a [&'a [u32]],
    /// The title addresses of the buffer views its user words name.
    pub views: &'a [u64],
    /// How it uses title memory.
    pub used: Use,
    /// A dispatch's thread-group size; zeros for draws.
    pub group: [u32; 3],
}

/// What the binder binds for such a stage: the directory as root view
/// `t254` of space 1, the fault buffer as root view `u253`, and the slot
/// of the run's null view in the user words that ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    /// The directory's card address.
    pub directory: u64,
    /// The fault buffer's card address.
    pub faults: u64,
    /// The run's first slot in the view heap.
    pub slot_base: u32,
}

/// Whether the directory lives in the card's own memory the processor
/// maps, the processor reading a copy of its own:
/// `RAVANA_DIRECTORY_ON_CARD`, on unless 0.
static DIRECTORY_ON_CARD: Flag = Flag::new("RAVANA_DIRECTORY_ON_CARD", Rule::OnUnlessZero);

/// Whether title memory by address reads through the address map:
/// `RAVANA_ADDRESS_MAP`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep the map on or off as each test says")
)]
static ADDRESS_MAP: Flag = Flag::new("RAVANA_ADDRESS_MAP", Rule::OnUnlessZero);

/// The address map's run of views: `RAVANA_ADDRESS_RUN`.
static ADDRESS_RUN: Number = Number::new("RAVANA_ADDRESS_RUN");

#[cfg(test)]
thread_local! {
    /// Whether the tests on this thread keep the directory as before the
    /// map.
    pub(crate) static OFF_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether title memory by address reads through the address map,
/// `RAVANA_ADDRESS_MAP`, on unless 0; in tests as the test on the thread
/// says, on unless it turns it off.
pub fn on() -> bool {
    #[cfg(test)]
    {
        !OFF_TESTED.get()
    }
    #[cfg(not(test))]
    {
        ADDRESS_MAP.on()
    }
}

/// The address map's run of views, `RAVANA_ADDRESS_RUN`: 16,384 unless
/// set, from 4,096 to 131,072, rounded down to a multiple of 64, as the
/// translator's facts count it
/// ([`ravana_programs::emit::binding::copies_run`]).
pub fn run_slots() -> u32 {
    ravana_programs::emit::binding::copies_run(ADDRESS_RUN.get())
}

/// The first split value of the address map's run: its last eighth's.
pub fn split_first() -> u32 {
    let run = run_slots();
    run - run / 8
}

/// Readies a draw or dispatch of `list` whose program reads title memory
/// by address: through the address map, bound with no lock and, for a
/// program that guesses addresses or stores by address, the pages it
/// names placed and asked to be brought up to date at submission; with
/// `RAVANA_ADDRESS_MAP=0` as before the map. What to bind; none when the
/// directory or the run cannot be had, and the call is then dropped.
pub fn ready(
    host: &Host,
    list: &mut HostList,
    heap: &Arc<PcHeap>,
    inputs: &ReadyInputs<'_>,
) -> Option<Ready> {
    if on() {
        state::ready(host, list, heap, inputs)
    } else {
        legacy::ready(host, list, heap, inputs)
    }
}

/// What a draw or dispatch of `list` binds to read title memory by
/// address in `heap`, nothing placed: the directory, the fault buffer and
/// the heap's run, with no lock once they are made, the list joining the
/// order of the lists that read the map; with `RAVANA_ADDRESS_MAP=0` as
/// [`ready`] with nothing named. None where they cannot be had.
pub fn bind(host: &Host, list: &mut HostList, heap: &Arc<PcHeap>) -> Option<Ready> {
    if on() {
        return state::bind(host, list, heap);
    }
    let inputs = ReadyInputs {
        roots: &[],
        written: &[],
        constants: &[],
        views: &[],
        used: Use::Reads,
        group: [0; 3],
    };
    legacy::ready(host, list, heap, &inputs)
}

/// What a stage of `list` binds to read descriptor records by address in
/// `heap`, as [`bind`] gives it, the list noted as reading records so its
/// submission keeps the map's places current ([`keep`]). None where they
/// cannot be had.
pub fn bind_records(host: &Host, list: &mut HostList, heap: &Arc<PcHeap>) -> Option<Ready> {
    let ready = bind(host, list, heap)?;
    list.address.read_records();
    Some(ready)
}

/// Whether buffer objects under an open write lock are listed as their
/// locks open, for the submissions that keep the map's places current to
/// send up: with the map on, once a list bound it for records, from the
/// start with `RAVANA_ADDRESS_KEPT=1`, never with `0`.
pub fn lists_open_objects() -> bool {
    on() && kept::listing()
}

/// Whether title memory `[base, base + size)` reads exactly by address
/// now: within the fed heap as value 1 reads it, or through one value for
/// every byte, no sub-page of a split page mixed, no value given again
/// meanwhile. No lock taken: two atomic loads for the fed heap, else one
/// a page, with a split page's run looked up. False with
/// `RAVANA_ADDRESS_MAP=0` or before the map is made.
pub fn exact(base: u64, size: u64) -> bool {
    on() && state::shared().is_some_and(|shared| shared.exact(base, size))
}

/// Whether `[base, base + size)` reads exactly by address now, as
/// [`exact`]; where not, the map's helper is asked to place it, so ranges
/// named after read it exactly.
pub fn exact_or_ask(base: u64, size: u64) -> bool {
    if exact(base, size) {
        return true;
    }
    if on() {
        state::ask(base, size);
    }
    false
}

/// The address map's directory on the card and its fault buffer, once the
/// map is made, for a table of views over them; none before, or with
/// `RAVANA_ADDRESS_MAP=0`.
pub fn buffers() -> Option<(Buffer, Buffer)> {
    if !on() {
        return None;
    }
    state::buffers()
}

/// The fed heap's first byte and bytes as value 1 reads it, once placed:
/// what a program reads through value 1's view with no directory read.
pub fn fed() -> Option<(u64, u64)> {
    state::shared().filter(|_| on())?.fed()
}

/// The copies numbered so far: with the map, the copies' parts it names.
pub fn numbered() -> usize {
    if on() {
        state::numbered()
    } else {
        legacy::numbered()
    }
}

/// The directory entry of page `page`: its value, with the read-only bit,
/// and the page's offset in what the value shows; none before the
/// directory is made or past it.
pub fn entry_at(page: u64) -> Option<(u32, u32)> {
    if on() {
        state::entry_at(page)
    } else {
        legacy::entry_at(page)
    }
}

/// One pass of the map's helper on `host`, for the tests that drive it.
#[cfg(test)]
pub(crate) fn pass(host: &Host) {
    state::pass(host);
}

/// The copy and part the map's value `value` shows, for the tests.
#[cfg(test)]
pub(crate) fn named(value: u32) -> Option<(Arc<super::copy::Copy>, u32)> {
    state::named(value)
}

/// Writes page `page` into the map's fault buffer as a program finding it
/// with no place would, for the tests.
#[cfg(test)]
pub(crate) fn fault(page: u32) {
    state::fault(page);
}

/// The address map's directory on the card, for the tests that copy it
/// back.
#[cfg(test)]
pub(crate) fn directory_buffer() -> Option<Buffer> {
    state::shared()?.directory.card().cloned()
}

/// The 40-bit addresses in a slot's root constants: a pair of dwords, the
/// low at least 64 KiB in and the high from 1 to 31; for a program that
/// `builds`, storing by address, also a single dword in `[0x0100_0000,
/// 0x2000_0000)`, an address in 256-byte units.
pub fn constant_addresses(constants: &[u32], builds: bool) -> Vec<u64> {
    let mut found: Vec<u64> = constants
        .windows(2)
        .filter(|pair| pair[0] >= 0x1_0000 && (1..=31).contains(&pair[1]))
        .map(|pair| u64::from(pair[1]) << 32 | u64::from(pair[0]))
        .collect();
    if builds {
        found.extend(
            constants
                .iter()
                .filter(|&&word| (0x0100_0000..0x2000_0000).contains(&word))
                .map(|&word| u64::from(word) << 8),
        );
    }
    found
}

/// What a program of `used` prepared from a root view reads, and whether
/// single dwords of its constants count as addresses: 64 KiB and not for
/// one that only reads; 256 KiB and so for one that stores by address,
/// the builder or any other.
pub const fn reach_of(used: Use) -> (u64, bool) {
    match used {
        Use::Reads => (READ_REACH, false),
        Use::Writes | Use::Builds => (BUILD_REACH, true),
    }
}

/// How many copies of title memory may answer for the bytes `[start, end)`
/// of a directory page, as the memory table answers them, counted to 2:
/// one where the fed heap, as `fed` tells of a range, or the allotments'
/// range, as `allotted` tells of an address, holds all of it; else the fed
/// heap and the allotments' range where either holds a part, and each of
/// the extents of the buffer objects meeting the page, `extents`, that
/// lies outside both, as each has a copy of its own. A page answered by
/// more than one is split.
pub fn page_holders(
    (start, end): (u64, u64),
    fed: impl Fn(u64, u64) -> bool,
    allotted: impl Fn(u64) -> bool,
    extents: impl FnOnce() -> Vec<(u64, u64)>,
) -> u8 {
    let last = end.saturating_sub(1).max(start);
    if fed(start, end.saturating_sub(start)) || (allotted(start) && allotted(last)) {
        return 1;
    }
    let fed_part = fed(start, 1) || fed(last, 1);
    let allotted_part = allotted(start) || allotted(last);
    let mut holders = u8::from(fed_part) + u8::from(allotted_part);
    for (from, to) in extents() {
        if holders >= 2 {
            break;
        }
        let in_fed = fed_part && fed(from, to.saturating_sub(from));
        let in_allotted = allotted_part && allotted(from) && allotted(to.saturating_sub(1));
        holders += u8::from(!in_fed && !in_allotted);
    }
    holders.min(2)
}

/// An entry's eight bytes as its value and offset.
fn halves(both: u64) -> (u32, u32) {
    let value = u32::try_from(both & u64::from(u32::MAX)).unwrap_or(0);
    let offset = u32::try_from(both >> 32).unwrap_or(0);
    (value, offset)
}

/// The two dwords of an entry, its value and the page's offset in the
/// copy, as the eight bytes of one store: the value in the low half, read
/// first, the offset in the high half.
fn both_halves(value: u32, offset: u32) -> u64 {
    (u64::from(offset) << 32) | u64::from(value)
}

/// Stores the entry at `at`, `value` and `offset`, as one aligned 64-bit
/// store: the directory's memory combines the processor's writes and
/// sends them in no set order, so of two dword stores a program could see
/// the value before the offset, and reads the wrong place of the copy;
/// with one store it sees both or neither.
///
/// # Safety
///
/// `at` is eight-byte aligned, writable for eight bytes.
unsafe fn store_entry(at: usize, value: u32, offset: u32) {
    let both = both_halves(value, offset);
    unsafe { std::ptr::with_exposed_provenance_mut::<u64>(at).write_volatile(both) };
}

/// Zeroes the bytes of `buffer` the processor reaches.
fn zeroed(buffer: &Buffer) {
    if buffer.cpu == 0 {
        return;
    }
    let bytes = usize::try_from(buffer.size).unwrap_or(0);
    unsafe {
        std::ptr::write_bytes(
            std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu),
            0,
            bytes,
        );
    };
}

/// A raw view of 32-bit words over `length` bytes from byte `at` of a
/// buffer, a multiple of 16, or the null raw view for none.
fn raw_view(at: u64, length: u64) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    raw_words(at / 4, u32::try_from(length / 4).unwrap_or(u32::MAX).max(1))
}

/// A raw view of `elements` 32-bit words from word `first` of a buffer.
fn raw_words(first: u64, elements: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: first,
                NumElements: elements,
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
            },
        },
    }
}

/// The first word and the words of the raw view of part `part` of a copy
/// of `length` bytes from byte `at` of a buffer of `size` bytes: its 512
/// MiB from `part * PART`, the words to the copy's end rounded up but not
/// past the buffer's, at least one and at most `2^27`.
fn part_words(at: u64, size: u64, length: u64, part: u32) -> (u64, u32) {
    let from = u64::from(part) * PART;
    let bytes = length.saturating_sub(from).min(PART);
    let room = size.saturating_sub(from) / 4;
    let words = bytes.div_ceil(4).min(room).clamp(1, VIEW_ELEMENTS);
    ((at + from) / 4, u32::try_from(words).unwrap_or(u32::MAX))
}

/// The raw view of part `part` of a copy of `length` bytes in `buffer`.
fn part_view(buffer: &Buffer, length: u64, part: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    let (first, words) = part_words(buffer.at, buffer.size, length, part);
    raw_words(first, words)
}

/// A raw view for reading of `elements` 32-bit words from word `first` of
/// a buffer.
fn read_words(first: u64, elements: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: first,
                NumElements: elements,
                StructureByteStride: 0,
                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
            },
        },
    }
}

/// The raw view for reading of part `part` of a copy of `length` bytes in
/// `buffer`, the twin of [`part_view`]'s: the same words.
fn part_read_view(buffer: &Buffer, length: u64, part: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    let (first, words) = part_words(buffer.at, buffer.size, length, part);
    read_words(first, words)
}

/// Whether `[at, at + len)` is memory the title mapped that the write log
/// watches: a pointer a program reads by address, or a constant taken for
/// one, may name anything, and only the title's own memory is given a
/// window; Ravana's memory and the rest read as zeros. Memory a book view
/// shows counts though Windows holds only a placeholder there until the
/// title's processor touches it, as the spec's directory takes its book
/// views for committed memory.
fn title_memory(at: usize, len: usize) -> bool {
    let _caller = ravana_watch::ask::asking_for("address");
    ravana_watch::hooks::mapped(at, len)
        && ravana_watch::ask::query(at, at.saturating_add(len), true, &mut Vec::new()).is_some()
}
