//! Shader words: what a view slot holds past its record, for a card that
//! reads the game's records itself (`super::record` lays the slot out).
//! The device methods write them with the record, the slot whole in one
//! store (`RAVANA_SHADER_WORDS`, on unless 0; 0 writes the record alone):
//!
//! - a constant view, a shader-resource view of a buffer object with a
//!   buffer description, and a shader-resource view of placed buffer
//!   memory carry the console's buffer descriptor in dwords 4 to 7. Their
//!   kind is read by address where the descriptor's whole range reads
//!   exactly by address now, and not exact anywhere else. While programs
//!   read buffers through their records (`crate::draw::records`), that is
//!   the address map's word: the fed graphics heap once the map placed it,
//!   any other memory once the map's helper placed it, a range not exact
//!   asked of the helper, with no lock but the asks' own; else a range in
//!   the fed heap alone. With `RAVANA_BUFFER_HANDLES=1` a shader-resource
//!   view of a buffer read through a format, or one not exact, names a
//!   buffer handle instead ([`handled`], `super::buffer_handles`);
//! - every other view carries a kind word of none, its dwords 4 to 7 zero;
//! - a sampler, whose slot is 16 bytes, carries none.
//!
//! A record's kind is decided at its write and never changed, as the game
//! copies records into its tables at once. Programs reading buffers
//! through their records read the words, and the draws give a list no
//! word for a record read by address.
//!
//! A buffer descriptor is the console's: the base address in dword 0 and
//! the low 16 bits of dword 1, the stride in bits 16 to 29 of dword 1, the
//! records in dword 2; in dword 3 the channel selects in bits 0 to 11, the
//! format in 12 to 18, the resource level at 24 and the out-of-range select
//! in 28 and 29. A constant view's is the one the game's own code writes
//! where the device lets it write one itself: the stride of 16 added at bit
//! 48 of the address, the 16-byte rows its size reaches, and a fixed dword
//! 3. A raw view counts bytes, its select 3; a structured or typed one
//! counts elements of its stride, its select 1; formats are numbered as
//! the console's buffer formats are. An image's fields, dwords 4 and 5 of a
//! slot of the image kind, are laid out here for the handles to come.

use ravana_core::switches::{Flag, Rule};

use super::pc::BufferView;
use super::record::{self, Kind, kind_word};
use super::view::{BufferShown, TitleView};
use crate::resource::formats::element;

/// Whether view slots get their shader words: `RAVANA_SHADER_WORDS`, on
/// unless 0.
static SHADER_WORDS: Flag = Flag::new("RAVANA_SHADER_WORDS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`on`] says on a test's thread; the switch where none.
    pub(crate) static TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether view slots get their shader words: `RAVANA_SHADER_WORDS`, where
/// anything reads the records on the card ([`super::records_read`]), or
/// what a test on this thread says. Inlined into the writes, so it costs
/// them a load and a test.
#[inline]
pub fn on() -> bool {
    #[cfg(test)]
    if let Some(tested) = TESTED.get() {
        return tested;
    }
    SHADER_WORDS.on() && super::records_read()
}

/// The bytes of a constant view's rows.
const ROW: u64 = 16;

/// Dword 3 of a constant view's descriptor, as the game's own writes of
/// one give it.
pub const CONSTANT_DWORD3: u32 = 0x0002_403C;

/// The identity channel selects of a dword 3: X, Y, Z, W.
pub const IDENTITY: u32 = 0xFAC;

/// The console's buffer format of 32-bit unsigned words.
const WORDS_FORMAT: u32 = 20;

/// The resource level bit of a buffer descriptor's dword 3.
const RESOURCE_LEVEL: u32 = 1 << 24;

/// The out-of-range select of a view counting bytes.
pub const RAW_RANGE: u32 = 3;

/// The out-of-range select of a view counting elements.
pub const INDEX_RANGE: u32 = 1;

/// The bits of a stride.
const STRIDE_MASK: u32 = 0x3FFF;

/// The bits of a channel select.
const SELECT_MASK: u32 = 7;

/// The select of a channel read as 0.
const ZERO: u32 = 0;

/// The select of a channel read as 1.
const ONE: u32 = 1;

/// The channels of a format with four: X, Y, Z, W.
const XYZW: [u32; 4] = [4, 5, 6, 7];

/// The channels of one with three, alpha 1.
const XYZ1: [u32; 4] = [4, 5, 6, ONE];

/// The channels of one with two, blue 0 and alpha 1.
const XY01: [u32; 4] = [4, 5, ZERO, ONE];

/// The channels of one with one, green and blue 0 and alpha 1.
const X001: [u32; 4] = [4, ZERO, ZERO, ONE];

/// The channels of a blue-first format with four.
const ZYXW: [u32; 4] = [6, 5, 4, 7];

/// The channels of a blue-first format with alpha unused, alpha 1.
const ZYX1: [u32; 4] = [6, 5, 4, ONE];

/// The channels of an alpha-only format.
const ALPHA: [u32; 4] = [ZERO, ZERO, ZERO, 4];

/// The low word of `value`.
fn low(value: u64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0)
}

/// The high word of `value`.
fn high(value: u64) -> u32 {
    u32::try_from(value >> 32).unwrap_or(0)
}

/// Dword 1 of a descriptor of `address` with structures of `stride` bytes:
/// the address's bits 32 to 47, the stride's 14 bits above them.
fn high_and_stride(address: u64, stride: u32) -> u32 {
    high(address) & 0xFFFF | (stride & STRIDE_MASK) << 16
}

/// Dword 3 of a buffer descriptor reading through channel selects
/// `selects` and format `format` with out-of-range select `range`.
const fn dword3(selects: u32, format: u32, range: u32) -> u32 {
    selects | format << 12 | RESOURCE_LEVEL | range << 28
}

/// The console's descriptor of a constant view of `size` bytes at
/// `address`: the address with the stride of 16 added at bit 48, the
/// 16-byte rows the size reaches, and [`CONSTANT_DWORD3`]; a null one at 0
/// of no size.
pub fn constant(address: u64, size: u32) -> [u32; 4] {
    let first = address.wrapping_add(ROW << 48);
    let rows = u64::from(size).div_ceil(ROW);
    [low(first), high(first), low(rows), CONSTANT_DWORD3]
}

/// The console's descriptor of a raw view of `bytes` bytes at `address`.
pub fn raw(address: u64, bytes: u32) -> [u32; 4] {
    [
        low(address),
        high_and_stride(address, 0),
        bytes,
        dword3(IDENTITY, WORDS_FORMAT, RAW_RANGE),
    ]
}

/// The console's descriptor of a view of `records` structures of `stride`
/// bytes at `address`.
pub fn structured(address: u64, records: u32, stride: u32) -> [u32; 4] {
    [
        low(address),
        high_and_stride(address, stride),
        records,
        dword3(IDENTITY, WORDS_FORMAT, INDEX_RANGE),
    ]
}

/// The console's descriptor of a view of `records` elements `stride`
/// bytes apart at `address`, read through the DXGI `format` with the
/// component mapping `mapping`.
pub fn typed(address: u64, records: u32, stride: u32, (format, mapping): (u32, u32)) -> [u32; 4] {
    let (number, channels) = buffer_format(format);
    [
        low(address),
        high_and_stride(address, stride),
        records,
        dword3(selects(channels, mapping), number, INDEX_RANGE),
    ]
}

/// The console's buffer format the DXGI format `format` reads through,
/// with the channels its red, green, blue and alpha come from; the invalid
/// format 0, read as zeros, for one no buffer format reads.
const fn buffer_format(format: u32) -> (u32, [u32; 4]) {
    match format {
        1 | 2 => (77, XYZW),
        3 => (75, XYZW),
        4 => (76, XYZW),
        5 | 6 => (74, XYZ1),
        7 => (72, XYZ1),
        8 => (73, XYZ1),
        9 | 10 => (71, XYZW),
        11 => (65, XYZW),
        12 => (69, XYZW),
        13 => (66, XYZW),
        14 => (70, XYZW),
        15 | 16 => (64, XY01),
        17 => (62, XY01),
        18 => (63, XY01),
        23 | 24 => (50, XYZW),
        25 => (54, XYZW),
        26 => (36, XYZ1),
        27..=29 => (56, XYZW),
        30 => (60, XYZW),
        31 => (57, XYZW),
        32 => (61, XYZW),
        33 | 34 => (29, XY01),
        35 => (23, XY01),
        36 => (27, XY01),
        37 => (24, XY01),
        38 => (28, XY01),
        39 | 41 => (22, X001),
        42 => (WORDS_FORMAT, X001),
        43 => (21, X001),
        48 | 49 => (14, XY01),
        50 => (18, XY01),
        51 => (15, XY01),
        52 => (19, XY01),
        53 | 54 => (13, X001),
        56 => (7, X001),
        57 => (11, X001),
        58 => (8, X001),
        59 => (12, X001),
        60 | 61 => (1, X001),
        62 => (5, X001),
        63 => (2, X001),
        64 => (6, X001),
        65 => (1, ALPHA),
        87 | 90 | 91 => (56, ZYXW),
        88 | 92 | 93 => (56, ZYX1),
        _ => (0, X001),
    }
}

/// The channel selects of a view reading `channels` through the component
/// mapping `mapping`: each of its four 3-bit fields picks one of the
/// format's channels, 0 or 1, as D3D12 encodes them; a field past those
/// keeps its own channel.
fn selects(channels: [u32; 4], mapping: u32) -> u32 {
    let mut selects = 0;
    for (at, own) in (0_u32..).zip(channels) {
        let picked = match mapping >> (3 * at) & SELECT_MASK {
            0 => channels[0],
            1 => channels[1],
            2 => channels[2],
            3 => channels[3],
            4 => ZERO,
            5 => ONE,
            _ => own,
        };
        selects |= (picked & SELECT_MASK) << (3 * at);
    }
    selects
}

/// The bytes of an element of the DXGI format `format` in a buffer: its
/// element's where it has one of a texel, else 4.
fn element_bytes(format: u32) -> u32 {
    match element(format) {
        Some((bytes, 1)) => u32::try_from(bytes).unwrap_or(4),
        _ => 4,
    }
}

/// The console's descriptor of a shader-resource view of buffer memory at
/// `address` described by `words`, the PC's layout: raw words, structures
/// of its stride or elements of its format, from its first element.
pub fn buffer(address: u64, words: &[u32; 10]) -> [u32; 4] {
    let view = BufferView::of(words, false);
    let from = |element: u32| address.wrapping_add(view.first.wrapping_mul(u64::from(element)));
    if view.raw {
        raw(from(4), view.count.saturating_mul(4))
    } else if view.stride != 0 {
        structured(from(view.stride), view.count, view.stride)
    } else {
        let element = element_bytes(view.format);
        typed(from(element), view.count, element, (view.format, words[2]))
    }
}

/// A buffer descriptor's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    /// The base address.
    pub base: u64,
    /// The bytes of a structure; 0 for none.
    pub stride: u32,
    /// Its records: bytes where its stride is 0, else elements.
    pub records: u32,
    /// Its channel selects, X to W.
    pub selects: [u32; 4],
    /// Its format.
    pub format: u32,
    /// Whether its resource level bit is set.
    pub level: bool,
    /// Its out-of-range select.
    pub range: u32,
}

impl Decoded {
    /// The fields of the buffer descriptor `words`.
    pub fn of(words: [u32; 4]) -> Self {
        let [first, second, records, fourth] = words;
        Self {
            base: u64::from(first) | u64::from(second & 0xFFFF) << 32,
            stride: second >> 16 & STRIDE_MASK,
            records,
            selects: [0, 3, 6, 9].map(|shift| fourth >> shift & SELECT_MASK),
            format: fourth >> 12 & 0x7F,
            level: fourth & RESOURCE_LEVEL != 0,
            range: fourth >> 28 & 3,
        }
    }

    /// The bytes it reaches from its base: its records, times its stride
    /// where it has one.
    pub fn reach(&self) -> u64 {
        u64::from(self.records) * u64::from(self.stride.max(1))
    }
}

/// An image's fields, dwords 4 to 7 of a slot of the image kind, for host
/// checks, size reads and nulls of the right class; none are written yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageFields {
    /// The view's dimension as its description numbers it, to 15.
    pub dimension: u32,
    /// Its numeric class: 0 float, 1 unsigned, 2 signed.
    pub class: u32,
    /// Whether it is an unordered view.
    pub unordered: bool,
    /// Whether it shows a depth or stencil plane.
    pub plane: bool,
    /// Its least level of detail above the first level it shows, in 256ths
    /// of a level, to 4,095.
    pub clamp: u32,
    /// The first level it shows, to 15.
    pub first_level: u32,
    /// Its generation's low 16 bits.
    pub generation: u32,
}

impl ImageFields {
    /// Dwords 4 to 7 holding the fields: dword 4 the dimension in bits 0 to
    /// 3, the class in 4 and 5, unordered at 6 and plane at 7; dword 5 the
    /// clamp in bits 0 to 11, the first level in 12 to 15 and the
    /// generation in 16 to 31; dwords 6 and 7 reserved, 0. Each field is
    /// held to its bits.
    pub fn words(self) -> [u32; 4] {
        [
            self.dimension & 0xF
                | (self.class & 3) << 4
                | u32::from(self.unordered) << 6
                | u32::from(self.plane) << 7,
            self.clamp & 0xFFF | (self.first_level & 0xF) << 12 | (self.generation & 0xFFFF) << 16,
            0,
            0,
        ]
    }

    /// The fields dwords 4 to 7 `words` hold.
    pub fn of(words: [u32; 4]) -> Self {
        let [fourth, fifth, ..] = words;
        Self {
            dimension: fourth & 0xF,
            class: fourth >> 4 & 3,
            unordered: fourth & 1 << 6 != 0,
            plane: fourth & 1 << 7 != 0,
            clamp: fifth & 0xFFF,
            first_level: fifth >> 12 & 0xF,
            generation: fifth >> 16,
        }
    }
}

/// What the words ask of the memory tables, nothing made for the asking;
/// the tests answer from a state of their own.
pub(crate) trait Memory {
    /// Whether `[at, at + bytes)` reads exactly by address now.
    fn exact(&self, at: u64, bytes: u64) -> bool;

    /// The title memory of the buffer object at `resource`, start and
    /// bytes; none for a texture or no object of Ravana's.
    fn buffer(&self, resource: usize) -> Option<(u64, u64)>;
}

/// The memory tables as they stand.
#[derive(Debug, Clone, Copy)]
struct Live;

impl Memory for Live {
    /// While programs read records, as the address map answers, a range in
    /// the fed heap the map has not placed yet left to its helper's placing
    /// of the heap whole, any other not exact asked of the helper, none at
    /// address 0; else whether the fed heap holds it.
    fn exact(&self, at: u64, bytes: u64) -> bool {
        let bytes = bytes.max(1);
        if !crate::draw::records::on() {
            return crate::memory::feed::on() && crate::memory::feed::holds(at, bytes);
        }
        if at == 0 || crate::memory::feed::holds(at, bytes) {
            return crate::memory::address::exact(at, bytes);
        }
        crate::memory::address::exact_or_ask(at, bytes)
    }

    fn buffer(&self, resource: usize) -> Option<(u64, u64)> {
        unsafe { crate::resource::objects::buffer_memory_at(resource) }
    }
}

/// The kind of a buffer record whose descriptor is `descriptor`, as
/// `memory` answers: read by address where the whole range it reaches reads
/// exactly by address, not exact anywhere else.
fn buffer_kind<M: Memory>(memory: &M, descriptor: [u32; 4]) -> Kind {
    let decoded = Decoded::of(descriptor);
    if memory.exact(decoded.base, decoded.reach()) {
        Kind::ByAddress
    } else {
        Kind::Inexact
    }
}

/// The console's descriptor of `view` where it carries one, as `memory`
/// finds a buffer object's memory: a constant view's, or a
/// shader-resource view's of a buffer, the null descriptor's where its
/// object is no buffer of Ravana's.
fn descriptor_of<M: Memory>(memory: &M, view: &TitleView) -> Option<[u32; 4]> {
    if let TitleView::Constant { address, size } = *view {
        return Some(constant(address, size));
    }
    let (shown, words) = view.buffer_read()?;
    let start = match shown {
        BufferShown::Object(resource) => memory.buffer(resource).map(|(start, _)| start),
        BufferShown::Placed(address) => Some(address),
    };
    Some(start.map_or([0; 4], |start| buffer(start, &words)))
}

/// The shader words of a slot holding a record of `view`, as `memory`
/// answers: the kind word, then the descriptor or zeros; none for a
/// sampler.
pub(crate) fn words_in<M: Memory>(memory: &M, view: &TitleView) -> Option<[u32; 5]> {
    if matches!(view, TitleView::PcSampler(_) | TitleView::ConsoleSampler(_)) {
        return None;
    }
    Some(match descriptor_of(memory, view) {
        Some(descriptor) => {
            let [first, second, third, fourth] = descriptor;
            let kind = kind_word(buffer_kind(memory, descriptor), 0);
            [kind, first, second, third, fourth]
        }
        None => [kind_word(Kind::None, 0), 0, 0, 0, 0],
    })
}

/// The shader words of a slot holding a record of `view`: the kind word,
/// then the descriptor or zeros; none for a sampler, or with
/// `RAVANA_SHADER_WORDS=0`.
#[inline]
pub fn of(view: &TitleView) -> Option<[u32; 5]> {
    if !on() {
        return None;
    }
    words_in(&Live, view)
}

/// The console's descriptor in the shader words `shader` of a slot holding
/// a record of `view`, where the record takes a buffer handle: a
/// shader-resource view of a buffer read through a format, wherever it
/// lies, as a card reads such a view through its format alone; one read
/// raw or as structures whose kind is not read by address. None for any
/// other view, and for no words.
pub fn handled(view: &TitleView, shader: Option<[u32; 5]>) -> Option<[u32; 4]> {
    let [kind, first, second, third, fourth] = shader?;
    let (_, words) = view.buffer_read()?;
    let read = BufferView::of(&words, false);
    let typed = !read.raw && read.stride == 0;
    let exact = record::kind_of(kind).is_some_and(|(kind, _)| kind == Kind::ByAddress);
    (typed || !exact).then_some([first, second, third, fourth])
}

/// The console's descriptor of `view` where its record takes a buffer
/// handle ([`handled`]), as `memory` answers.
#[cfg(test)]
pub(crate) fn handled_in<M: Memory>(memory: &M, view: &TitleView) -> Option<[u32; 4]> {
    handled(view, words_in(memory, view))
}

/// The console's descriptor of `view` where it carries one, as the memory
/// tables stand: a constant view's, or a shader-resource view's of a
/// buffer.
pub fn descriptor(view: &TitleView) -> Option<[u32; 4]> {
    descriptor_of(&Live, view)
}

/// Writes the record of words `(i, g)` with the view tag at `handle`, and
/// the slot's shader words `shader` after it where there are some.
///
/// # Safety
///
/// `handle` is twelve writable bytes, a view slot's 32 where `shader` is
/// some.
pub unsafe fn put(handle: usize, (i, g): (u32, u32), shader: Option<[u32; 5]>) {
    match shader {
        Some(shader) => unsafe { record::write_slot(handle, record::VIEW_TAG, (i, g), shader) },
        None => unsafe { record::write(handle, record::VIEW_TAG, (i, g)) },
    }
}

#[cfg(test)]
mod tests;
