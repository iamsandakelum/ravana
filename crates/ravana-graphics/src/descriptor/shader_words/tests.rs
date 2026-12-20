//! Shader words: the console's buffer descriptors encoded and decoded per
//! view kind, the kind word's fields, the kind each view's slot takes by
//! where its range lies, the words the device methods write and leave
//! alone, slots copied whole, the pool's link over a freed slot leaving
//! them, an image's fields, and a bench of what the words cost a write.

use std::ffi::c_void;
use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::{
    CONSTANT_DWORD3, Decoded, IDENTITY, INDEX_RANGE, ImageFields, Memory, RAW_RANGE, TESTED,
    buffer, constant, raw, structured, typed, words_in,
};
use crate::descriptor::VIEWS;
use crate::descriptor::copy;
use crate::descriptor::record::{
    self, INDEX_MASK, Kind, MAGIC, VIEW_TAG, kind_of, kind_word, marked,
};
use crate::descriptor::view::TitleView;
use crate::descriptor::write;
use crate::object::{S_OK, release};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::{Resource, create_at};

/// A buffer, as a description's or a resource's dimension.
const BUFFER: u32 = 1;

/// D3D12's default component mapping: red, green, blue and alpha as they
/// are.
const IDENTITY_MAPPING: u32 = 0x1688;

/// The fed heap of the tests' memory.
const FED: (u64, u64) = (0xE000_0000, 0xF000_0000);

/// A state of the memory tables of the tests' own: the fed heap and the
/// buffer objects' memory by resource.
#[derive(Debug, Default)]
struct Fake {
    /// The fed heap, `[start, end)`.
    fed: Option<(u64, u64)>,
    /// Buffer objects: object, start, bytes.
    objects: Vec<(usize, u64, u64)>,
}

impl Memory for Fake {
    fn exact(&self, at: u64, bytes: u64) -> bool {
        self.fed
            .is_some_and(|(start, end)| at >= start && at.saturating_add(bytes.max(1)) <= end)
    }

    fn buffer(&self, resource: usize) -> Option<(u64, u64)> {
        self.objects
            .iter()
            .find(|&&(object, ..)| object == resource)
            .map(|&(_, start, bytes)| (start, bytes))
    }
}

/// The low word of `value`.
fn low(value: u64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap()
}

/// The high word of `value`.
fn high(value: u64) -> u32 {
    u32::try_from(value >> 32).unwrap()
}

/// A shader-resource view description of a buffer, the PC's layout:
/// `format`, from element `first`, `count` elements of `stride` bytes, raw
/// where `raw`, with the identity mapping.
fn srv(format: u32, (first, count, stride): (u32, u32, u32), raw: bool) -> [u32; 10] {
    [
        format,
        BUFFER,
        IDENTITY_MAPPING,
        0,
        first,
        0,
        count,
        stride,
        u32::from(raw),
        0,
    ]
}

/// A placed view of buffer memory at `address`, described by `words`,
/// unordered where `unordered`.
fn placed(unordered: bool, address: u64, words: [u32; 10]) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = BUFFER;
    resource[4] = 0x10_0000;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&words);
    view[10] = low(address);
    view[11] = high(address);
    TitleView::Placed {
        unordered,
        resource,
        view,
    }
}

/// A placed view of a 2D texture at `address`.
fn placed_texture(address: u64) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = 3;
    resource[4] = 256;
    resource[6] = 256;
    let mut view = [0_u32; 16];
    view[0] = 28;
    view[1] = 4;
    view[2] = IDENTITY_MAPPING;
    view[5] = 1;
    view[10] = low(address);
    view[11] = high(address);
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// The shader words of a buffer of `kind` described by `descriptor`.
fn buffer_words(kind: Kind, descriptor: [u32; 4]) -> [u32; 5] {
    let [first, second, third, fourth] = descriptor;
    [kind_word(kind, 0), first, second, third, fourth]
}

/// The shader words of a slot of no descriptor.
const NONE: [u32; 5] = [kind_word(Kind::None, 0), 0, 0, 0, 0];

/// A constant view's descriptor is the one the game's own code writes:
/// the address with 16 at bit 48, the 16-byte rows its size reaches and
/// dword 3 fixed, the null one at 0 of no size alike; it reaches its rows
/// whole.
#[test]
fn constant_descriptors_are_the_game_s_own() {
    let address = 0x0001_2345_6780_u64;
    assert_eq!(
        constant(address, 257),
        [0x2345_6780, 0x0010_0001, 17, 0x0002_403C]
    );
    assert_eq!(constant(0, 0), [0, 0x0010_0000, 0, CONSTANT_DWORD3]);
    assert_eq!(constant(address, 256)[2], 16);
    assert_eq!(constant(address, 1)[2], 1);
    assert_eq!(constant(address, u32::MAX)[2], 0x1000_0000);
    let decoded = Decoded::of(constant(address, 257));
    assert_eq!(
        (
            decoded.base,
            decoded.stride,
            decoded.records,
            decoded.reach()
        ),
        (address, 16, 17, 272)
    );
    assert_eq!(
        (decoded.range, decoded.level, decoded.format),
        (0, false, 36)
    );
}

/// A raw view counts bytes with no stride and is in range below them; a
/// structured one counts structures of its stride, held to 14 bits, and is
/// in range below them; both read 32-bit words through the identity
/// selects with the resource level set; the address keeps 48 bits.
#[test]
fn raw_and_structured_descriptors_count_bytes_and_structures() {
    let address = 0x0002_1000_0040_u64;
    let raw_view = raw(address, 512);
    assert_eq!(raw_view, [0x1000_0040, 0x0000_0002, 512, 0x3101_4FAC]);
    let decoded = Decoded::of(raw_view);
    assert_eq!(
        (
            decoded.base,
            decoded.stride,
            decoded.records,
            decoded.reach()
        ),
        (address, 0, 512, 512)
    );
    assert_eq!(
        (
            decoded.selects,
            decoded.format,
            decoded.level,
            decoded.range
        ),
        ([4, 5, 6, 7], 20, true, RAW_RANGE)
    );
    let structures = structured(address, 64, 48);
    assert_eq!(structures, [0x1000_0040, 0x0030_0002, 64, 0x1101_4FAC]);
    let decoded = Decoded::of(structures);
    assert_eq!(
        (
            decoded.stride,
            decoded.records,
            decoded.reach(),
            decoded.range
        ),
        (48, 64, 64 * 48, INDEX_RANGE)
    );
    assert_eq!(Decoded::of(structured(address, 1, 0x1_4000)).stride, 0);
    assert_eq!(
        Decoded::of(raw(0xFFFF_1234_5678_9ABC, 4)).base,
        0x1234_5678_9ABC
    );
}

/// A typed view reads through its format's number and channels, mapped as
/// the view's component mapping says, elements of its stride counted and
/// in range below them; a format no buffer format reads is the invalid 0.
#[test]
fn typed_descriptors_read_through_their_formats() {
    let address = 0x0003_0000_0100_u64;
    let floats = typed(address, 128, 16, (2, IDENTITY_MAPPING));
    assert_eq!(floats, [0x0000_0100, 0x0010_0003, 128, 0x1104_DFAC]);
    let decoded = Decoded::of(floats);
    assert_eq!(
        (
            decoded.format,
            decoded.selects,
            decoded.range,
            decoded.reach()
        ),
        (77, [4, 5, 6, 7], INDEX_RANGE, 128 * 16)
    );
    let single = Decoded::of(typed(address, 8, 4, (41, IDENTITY_MAPPING)));
    assert_eq!((single.format, single.selects), (22, [4, 0, 0, 1]));
    let blue_first = Decoded::of(typed(address, 8, 4, (87, IDENTITY_MAPPING)));
    assert_eq!((blue_first.format, blue_first.selects), (56, [6, 5, 4, 7]));
    let no_alpha = Decoded::of(typed(address, 8, 4, (88, IDENTITY_MAPPING)));
    assert_eq!(no_alpha.selects, [6, 5, 4, 1]);
    let alpha = Decoded::of(typed(address, 8, 1, (65, IDENTITY_MAPPING)));
    assert_eq!((alpha.format, alpha.selects), (1, [0, 0, 0, 4]));
    let swapped = 1 | 4 << 6 | 5 << 9 | 1 << 12;
    let pairs = Decoded::of(typed(address, 8, 8, (16, swapped)));
    assert_eq!((pairs.format, pairs.selects), (64, [5, 4, 0, 1]));
    let unknown = Decoded::of(typed(address, 8, 4, (98, IDENTITY_MAPPING)));
    assert_eq!(unknown.format, 0);
    let formats = [
        (3, 75),
        (6, 74),
        (10, 71),
        (11, 65),
        (24, 50),
        (26, 36),
        (28, 56),
        (34, 29),
        (35, 23),
        (42, 20),
        (43, 21),
        (49, 14),
        (54, 13),
        (56, 7),
        (61, 1),
        (62, 5),
    ];
    for (dxgi, number) in formats {
        assert_eq!(
            Decoded::of(typed(address, 1, 4, (dxgi, IDENTITY_MAPPING))).format,
            number,
            "{dxgi}"
        );
    }
}

/// A buffer view's description gives its descriptor from its first
/// element: four bytes an element read raw, its stride as structures, its
/// format's element typed, four where the format has none.
#[test]
fn descriptions_give_their_descriptors() {
    let address = 0x0004_0000_0000_u64;
    assert_eq!(
        buffer(address, &srv(39, (4, 16, 0), true)),
        raw(address + 16, 64)
    );
    assert_eq!(
        buffer(address, &srv(0, (2, 10, 48), false)),
        structured(address + 96, 10, 48)
    );
    assert_eq!(
        buffer(address, &srv(2, (3, 8, 0), false)),
        typed(address + 48, 8, 16, (2, IDENTITY_MAPPING))
    );
    let mut mapped = srv(16, (1, 4, 0), false);
    mapped[2] = 1 | 4 << 6 | 5 << 9 | 1 << 12;
    assert_eq!(
        buffer(address, &mapped),
        typed(address + 8, 4, 8, (16, mapped[2]))
    );
    assert_eq!(
        buffer(address, &srv(98, (1, 4, 0), false)),
        typed(address + 4, 4, 4, (98, IDENTITY_MAPPING))
    );
}

/// A kind word holds the magic in its top byte and its kind in bits 20 to
/// 23, a heap index in its low 20 bits only for the kinds read through a
/// view made once, and gives them back; no descriptor of the console's
/// nor a word of another kind is one.
#[test]
fn kind_words_hold_their_fields() {
    let kinds = [
        (Kind::None, 0),
        (Kind::ByAddress, 1),
        (Kind::ByHandle, 2),
        (Kind::Image, 3),
        (Kind::Inexact, 4),
    ];
    for (kind, number) in kinds {
        let word = kind_word(kind, 0xABCDE);
        assert_eq!(word >> 24, MAGIC);
        assert_eq!(word >> 20 & 0xF, number);
        let index = if kind.indexed() { 0xABCDE } else { 0 };
        assert_eq!(word & INDEX_MASK, index);
        assert_eq!(kind_of(word), Some((kind, index)));
        assert!(marked(word));
    }
    assert_eq!(kind_word(Kind::Image, 0x12_3456) & INDEX_MASK, 0x2_3456);
    assert_eq!(kind_word(Kind::ByAddress, 0), 0x5210_0000);
    assert_eq!(kind_word(Kind::Inexact, 0), 0x5240_0000);
    assert_eq!(kind_of(MAGIC << 24 | 5 << 20), None);
    for console in [
        0,
        CONSTANT_DWORD3,
        0x3101_4FAC,
        0x1101_4FAC,
        0x9200_0FAC,
        0xF000_0000,
    ] {
        assert!(!marked(console), "{console:#x}");
        assert_eq!(kind_of(console), None);
    }
}

/// A buffer's slot is read by address where the whole range its descriptor
/// reaches lies in the fed heap and not exact anywhere else, a constant
/// view's, a buffer object's and placed memory's alike, the null
/// descriptor's too; a view of no buffer, an unordered view and a
/// texture's carry no descriptor, and a sampler no words.
#[test]
fn buffers_in_the_fed_heap_are_read_by_address() {
    let memory = Fake {
        fed: Some(FED),
        objects: vec![(0x1000, FED.0 + 0x100, 4096), (0x2000, 0x5_0000_0000, 4096)],
    };
    let words = |view: &TitleView| words_in(&memory, view);
    let inside = TitleView::Constant {
        address: FED.0 + 0x200,
        size: 256,
    };
    assert_eq!(
        words(&inside),
        Some(buffer_words(Kind::ByAddress, constant(FED.0 + 0x200, 256)))
    );
    let across = TitleView::Constant {
        address: FED.1 - 0x80,
        size: 0x100,
    };
    assert_eq!(
        words(&across),
        Some(buffer_words(Kind::Inexact, constant(FED.1 - 0x80, 0x100)))
    );
    let null = TitleView::Constant {
        address: 0,
        size: 0,
    };
    assert_eq!(
        words(&null),
        Some(buffer_words(
            Kind::Inexact,
            [0, 0x0010_0000, 0, CONSTANT_DWORD3]
        ))
    );
    let fed_object = TitleView::Resource {
        resource: 0x1000,
        description: Some(srv(0, (2, 8, 32), false)),
    };
    assert_eq!(
        words(&fed_object),
        Some(buffer_words(
            Kind::ByAddress,
            structured(FED.0 + 0x100 + 64, 8, 32)
        ))
    );
    let far_object = TitleView::Resource {
        resource: 0x2000,
        description: Some(srv(42, (0, 16, 0), false)),
    };
    assert_eq!(
        words(&far_object),
        Some(buffer_words(
            Kind::Inexact,
            typed(0x5_0000_0000, 16, 4, (42, IDENTITY_MAPPING))
        ))
    );
    let no_object = TitleView::Resource {
        resource: 0x3000,
        description: Some(srv(0, (0, 8, 32), false)),
    };
    assert_eq!(words(&no_object), Some(buffer_words(Kind::Inexact, [0; 4])));
    let fed_placed = placed(false, FED.0 + 0x1_0000, srv(39, (1, 64, 0), true));
    assert_eq!(
        words(&fed_placed),
        Some(buffer_words(Kind::ByAddress, raw(FED.0 + 0x1_0004, 256)))
    );
    let typed_placed = placed(false, 0x7_0000_0000, srv(2, (0, 4, 0), false));
    assert_eq!(
        words(&typed_placed),
        Some(buffer_words(
            Kind::Inexact,
            typed(0x7_0000_0000, 4, 16, (2, IDENTITY_MAPPING))
        ))
    );
    let mut texture_words = srv(28, (0, 1, 0), false);
    texture_words[1] = 4;
    let views_of_none = [
        TitleView::Resource {
            resource: 0x1000,
            description: Some(texture_words),
        },
        TitleView::Resource {
            resource: 0x1000,
            description: None,
        },
        TitleView::Unordered {
            resource: 0x1000,
            counter: 0,
            description: Some(srv(0, (0, 8, 32), false)),
        },
        placed(true, FED.0 + 0x1_0000, srv(39, (0, 64, 0), true)),
        placed_texture(FED.0 + 0x2_0000),
    ];
    for view in &views_of_none {
        assert_eq!(words(view), Some(NONE), "{view:?}");
    }
    assert_eq!(words(&TitleView::PcSampler([0; 13])), None);
    assert_eq!(words(&TitleView::ConsoleSampler([0; 27])), None);
}

/// Eight view slots, each word `0xAAAA_AAAA` at first, and the address of
/// the first.
fn slots() -> (Vec<[u32; 8]>, usize) {
    let mut slots = vec![[0xAAAA_AAAA_u32; 8]; 8];
    let start = slots.as_mut_ptr().expose_provenance();
    (slots, start)
}

/// A buffer object of `memory`'s bytes over it, made by the device with no
/// card; the object.
fn buffer_object(memory: &mut [u8]) -> *mut c_void {
    ravana_sys::probe::install();
    let description = ResourceDescription {
        dimension: 1,
        width: u64::try_from(memory.len()).unwrap(),
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        ..ResourceDescription::default()
    };
    let mut object = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            memory.as_mut_ptr().expose_provenance() as u64,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut object,
        )
    };
    assert_eq!(made, S_OK);
    object
}

/// Writes a constant view of `size` bytes at `address` at `handle` through
/// the device.
fn write_constant(handle: usize, address: u64, size: u32) {
    let description = [low(address), high(address), size, 0];
    unsafe { write::constant(std::ptr::null_mut(), &raw const description, handle) };
}

/// Writes a placed shader-resource view of buffer memory at `address`
/// described by `words` at `handle` through the device.
fn write_placed(handle: usize, address: u64, words: [u32; 10]) {
    let TitleView::Placed { resource, view, .. } = placed(false, address, words) else {
        unreachable!("a placed view");
    };
    unsafe {
        write::placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    };
}

/// Writes a shader-resource view of `resource` described by `words` at
/// `handle` through the device.
fn write_resource(handle: usize, resource: *mut c_void, words: [u32; 10]) {
    unsafe { write::shader_resource(std::ptr::null_mut(), resource, &raw const words, handle) };
}

/// The device's writes put each view's shader words after its record, the
/// slot whole: a constant view's descriptor, a buffer object's from its
/// memory, placed memory's, a texture's view none; not exact where no fed
/// heap is made. A sampler's slot of 16 bytes keeps what lies past its
/// record. With the words off, every slot keeps what lay past its record.
#[test]
fn device_writes_put_the_words_after_the_record() {
    let mut memory = vec![0_u8; 4096];
    let start = memory.as_ptr().expose_provenance() as u64;
    let object = buffer_object(&mut memory);
    let mut texture = srv(28, (0, 1, 0), false);
    texture[1] = 4;
    let write_all = |at: usize| {
        write_constant(at, 0x2_0000_0100, 512);
        write_resource(at + 32, object, srv(0, (1, 8, 64), false));
        write_placed(at + 64, 0x2_0001_0000, srv(39, (2, 32, 0), true));
        write_resource(at + 96, std::ptr::null_mut(), texture);
        let sampler = [0x15_u32, 3, 3, 3, 0, 16, 0, 0, 0, 0, 0, 0, 0];
        unsafe { write::sampler(std::ptr::null_mut(), &raw const sampler, at + 128) };
    };
    let (on, at) = slots();
    TESTED.set(Some(true));
    write_all(at);
    let (off, off_at) = slots();
    TESTED.set(Some(false));
    write_all(off_at);
    TESTED.set(None);
    assert_eq!(unsafe { release::<Resource>(object) }, 0);
    let after = |slot: &[u32; 8]| -> [u32; 5] { std::array::from_fn(|at| slot[3 + at]) };
    assert!(on[..5].iter().all(|slot| slot[0] == VIEW_TAG));
    assert_eq!(
        after(&on[0]),
        buffer_words(Kind::Inexact, constant(0x2_0000_0100, 512))
    );
    assert_eq!(
        after(&on[1]),
        buffer_words(Kind::Inexact, structured(start + 64, 8, 64))
    );
    assert_eq!(
        after(&on[2]),
        buffer_words(Kind::Inexact, raw(0x2_0001_0008, 128))
    );
    assert_eq!(after(&on[3]), NONE);
    assert_eq!(on[4][3..], [0xAAAA_AAAA; 5]);
    assert_eq!(on[5], [0xAAAA_AAAA; 8]);
    for slot in &off[..5] {
        assert_eq!(slot[0], VIEW_TAG);
        assert_eq!(slot[3..], [0xAAAA_AAAA; 5]);
    }
    for (with, without) in on.iter().zip(&off) {
        assert_eq!(with[..3], without[..3]);
    }
    drop(memory);
}

/// Descriptor copies move slots whole, the shader words with the record,
/// one at a time and poured over ranges; a slot whose record is the
/// source's but whose words are not is written too.
#[test]
fn copies_move_the_words_with_the_records() {
    let (source, from) = slots();
    TESTED.set(Some(true));
    write_constant(from, 0xE000_1000, 256);
    write_placed(from + 32, 0x2_0001_0000, srv(0, (0, 16, 24), false));
    write_constant(from + 64, 0x3_0000_0000, 64);
    TESTED.set(None);
    let (mut simple, to) = slots();
    simple[1] = source[1];
    simple[1][3] = 0;
    unsafe { copy::simple(std::ptr::null_mut(), 3, to, from, VIEWS) };
    assert_eq!(simple[..3], source[..3]);
    assert_eq!(simple[3], [0xAAAA_AAAA; 8]);
    let (poured, into) = slots();
    let destinations = [into + 32, into + 128];
    let sizes = [2_u32, 1];
    let sources = [from];
    let counts = [3_u32];
    unsafe {
        copy::many(
            std::ptr::null_mut(),
            2,
            destinations.as_ptr(),
            sizes.as_ptr(),
            1,
            sources.as_ptr(),
            counts.as_ptr(),
            VIEWS,
        );
    };
    assert_eq!(poured[1..3], source[..2]);
    assert_eq!(poured[4], source[2]);
    assert_eq!(poured[0], [0xAAAA_AAAA; 8]);
    assert_eq!(poured[3], [0xAAAA_AAAA; 8]);
    assert!(poured[1][3] != 0xAAAA_AAAA && marked(poured[1][3]));
}

/// The game's free of a view slot stores the pool's link over the record's
/// first four bytes alone, as its function does with one 32-bit store;
/// the record's words and the shader words after it stay, the kind word's
/// magic with them. Freed slots held back or given back at once leave its
/// bytes as the link left them.
#[test]
fn the_pool_s_link_leaves_the_words() {
    let (slots, at) = slots();
    TESTED.set(Some(true));
    write_constant(at, 0xE000_2000, 128);
    write_placed(at + 32, 0xE001_0000, srv(39, (0, 64, 0), true));
    TESTED.set(None);
    let written = [slots[0], slots[1]];
    let link = std::ptr::with_exposed_provenance_mut::<u32>(at);
    unsafe { link.write(0x0001_2345) };
    assert_eq!(slots[0][0], 0x0001_2345);
    assert_eq!(slots[0][1..], written[0][1..]);
    assert!(marked(slots[0][record::KIND_DWORD]));
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    crate::descriptor::freed::tests::cleared();
    crate::resource::events::placing::TESTED.store(0, std::sync::atomic::Ordering::Relaxed);
    crate::descriptor::freed::WAIT_TESTED.set(Some(true));
    crate::descriptor::freed::freeing(at);
    let held = slots[0];
    crate::descriptor::freed::WAIT_TESTED.set(Some(false));
    let second = std::ptr::with_exposed_provenance_mut::<u32>(at + 32);
    unsafe { second.write(0x0001_2346) };
    crate::descriptor::freed::freeing(at + 32);
    let handed = crate::descriptor::freed::tests::handed_out();
    crate::descriptor::freed::WAIT_TESTED.set(None);
    crate::descriptor::freed::tests::cleared();
    assert_eq!(held[1..], written[0][1..]);
    assert_eq!(handed, Some(at + 32));
    assert_eq!(slots[1][0], 0x0001_2346);
    assert_eq!(slots[1][1..], written[1][1..]);
}

/// An image's fields lie in dwords 4 and 5 at their bits, each held to
/// its width, dwords 6 and 7 zero, and are read back as written.
#[test]
fn image_fields_lie_at_their_bits() {
    let fields = ImageFields {
        dimension: 9,
        class: 2,
        unordered: true,
        plane: false,
        clamp: 0x180,
        first_level: 3,
        generation: 0xBEEF,
    };
    let words = fields.words();
    assert_eq!(
        words,
        [9 | 2 << 4 | 1 << 6, 0x180 | 3 << 12 | 0xBEEF << 16, 0, 0]
    );
    assert_eq!(ImageFields::of(words), fields);
    let wide = ImageFields {
        dimension: 0x1F,
        class: 7,
        unordered: false,
        plane: true,
        clamp: 0x1FFF,
        first_level: 0x1F,
        generation: 0x1_FFFF,
    };
    assert_eq!(
        ImageFields::of(wide.words()),
        ImageFields {
            dimension: 0xF,
            class: 3,
            unordered: false,
            plane: true,
            clamp: 0xFFF,
            first_level: 0xF,
            generation: 0xFFFF,
        }
    );
    assert_eq!(IDENTITY, 0xFAC);
}

/// The views the bench writes a round.
const BENCH_WRITES: u32 = 400_000;

/// The rounds of each way.
const BENCH_ROUNDS: u32 = 15;

/// What a bench case writes: the view numbered `number` at `handle`.
type Case<'a> = (&'a str, &'a dyn Fn(usize, u32));

/// A bench, with `--ignored --nocapture` in release: one thread writes
/// [`BENCH_WRITES`] views of each kind through the device's methods into
/// 4,096 slots, constant views, raw views of placed buffer memory,
/// structured views of a buffer object and views of a texture, with the
/// shader words and without in turn, [`BENCH_ROUNDS`] rounds of each; it
/// tells the nanoseconds a write took at the median round of each way and
/// what the words added.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn shader_words_bench() {
    let mut memory = vec![0_u8; 1 << 20];
    let object = buffer_object(&mut memory);
    let mut slots = vec![[0_u32; 8]; 4096];
    let base = slots.as_mut_ptr().expose_provenance();
    let mut texture = srv(28, (0, 1, 0), false);
    texture[1] = 4;
    let constants = |handle: usize, number: u32| {
        write_constant(handle, 0xE000_0000 + u64::from(number % 65_536) * 256, 256);
    };
    let placed_raw = |handle: usize, number: u32| {
        let address = 0xE000_0000 + u64::from(number % 65_536) * 256;
        write_placed(handle, address, srv(39, (0, 64, 0), true));
    };
    let objects = |handle: usize, number: u32| {
        write_resource(handle, object, srv(0, (number % 64, 16, 32), false));
    };
    let textures = |handle: usize, _: u32| write_resource(handle, std::ptr::null_mut(), texture);
    let cases: [Case<'_>; 4] = [
        ("constant", &constants),
        ("placed raw", &placed_raw),
        ("object structured", &objects),
        ("texture", &textures),
    ];
    for (name, write) in cases {
        let mut taken = [Vec::new(), Vec::new()];
        for round in 0..2 * BENCH_ROUNDS {
            let words = round % 2 == 0;
            TESTED.set(Some(words));
            let began = std::time::Instant::now();
            for number in 0..BENCH_WRITES {
                let slot = usize::try_from(number % 4096).unwrap_or(0);
                write(base + 32 * slot, number);
            }
            let nanos = began.elapsed().as_secs_f64() * 1e9 / f64::from(BENCH_WRITES);
            taken[usize::from(words)].push(nanos);
        }
        TESTED.set(None);
        let [off, on] = taken.map(|mut times| {
            times.sort_unstable_by(f64::total_cmp);
            times[times.len() / 2]
        });
        println!(
            "{name} views written: {off:.1} ns a write without the shader words, {on:.1} ns with them, {:+.1} ns",
            on - off
        );
    }
    assert_eq!(unsafe { release::<Resource>(object) }, 0);
    drop(slots);
    drop(memory);
}
