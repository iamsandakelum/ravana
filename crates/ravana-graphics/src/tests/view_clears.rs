//! List slots 53 and 54, the clears of unordered views, with values of
//! their own: both list layouts write them, and on WARP or the card a
//! title list clearing through the views its heaps hold fills or zeroes a
//! buffer's title memory and a texture's copy.

use std::ffi::c_void;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::core::Interface;

use super::copy_slots::{close_and_run, open_list, read_back, release, slot_of};
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::view::TitleView;
use crate::descriptor::write::unordered;
use crate::list::methods::{in_layout, list_table, slot};
use crate::list::object::make_list;
use crate::list::view_clears::{clear_floats, clear_integers, named};
use crate::object::{Kind, Object, S_OK, unwritten};
use crate::resource::copies::{Ask, copy_of};
use crate::resource::formats::{self, ResourceDescription};
use crate::resource::objects::create_at;

/// `ClearUnorderedAccessViewUint(card, processor, resource, values, count,
/// rectangles)`.
type ClearIntegers = unsafe extern "system" fn(
    *mut c_void,
    usize,
    usize,
    *mut c_void,
    *const [u32; 4],
    u32,
    *const RECT,
);

/// `ClearUnorderedAccessViewFloat(card, processor, resource, values, count,
/// rectangles)`.
type ClearFloats = unsafe extern "system" fn(
    *mut c_void,
    usize,
    usize,
    *mut c_void,
    *const [f32; 4],
    u32,
    *const RECT,
);

/// `SetDescriptorHeaps(count, heaps)`.
type SetHeaps = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);

/// The bytes of each title buffer cleared.
const BUFFER_BYTES: usize = 4096;

/// The textures' width and height, as the copy tests read them back.
const SIZE: (u32, u32) = (64, 16);

/// The bytes between rows the copy tests read back.
const PITCH: usize = 256;

/// The view of level 0 of a 2D texture in eight-bit RGBA.
const TEXTURE_WORDS: [u32; 10] = [28, 4, 0, 0, 0, 0, 0, 0, 0, 0];

/// A title list's clear slots and the title's two view heaps they name
/// views in, the shader-visible one bound.
struct Clears {
    /// The list, open, and its allocator.
    list: (*mut c_void, *mut c_void),
    /// The shader-visible view heap.
    card: *mut c_void,
    /// The view heap of the processor's own.
    processor: *mut c_void,
}

impl Clears {
    /// Clears the view in `slot` of both heaps, of `resource`, to
    /// `values` within `rectangles`.
    fn integers(&self, slot: u32, resource: *mut c_void, values: [u32; 4], rectangles: &[RECT]) {
        let clear: ClearIntegers = slot_of(self.list.0, slot::CLEAR_UNORDERED_INTEGERS);
        let (card, processor) = self.handles(slot);
        let count = u32::try_from(rectangles.len()).unwrap();
        let rectangles = rectangles.as_ptr();
        let values = &raw const values;
        unsafe {
            clear(
                self.list.0,
                card,
                processor,
                resource,
                values,
                count,
                rectangles,
            );
        }
    }

    /// Clears the view in `slot` of both heaps, of `resource`, to the
    /// four floats `values`, whole.
    fn floats(&self, slot: u32, resource: *mut c_void, values: [f32; 4]) {
        let clear: ClearFloats = slot_of(self.list.0, slot::CLEAR_UNORDERED_FLOATS);
        let (card, processor) = self.handles(slot);
        let values = &raw const values;
        unsafe {
            clear(
                self.list.0,
                card,
                processor,
                resource,
                values,
                0,
                std::ptr::null(),
            );
        }
    }

    /// The handles of `slot` in the shader-visible heap and the other.
    fn handles(&self, slot: u32) -> (usize, usize) {
        (handle(self.card, slot), handle(self.processor, slot))
    }
}

/// The slots of both layouts' tables: 53 and 54 are no slots the newer
/// layout moves, and both hold the clears, not the unwritten method; a
/// clear through either layout with no values, or naming handles that hold
/// no view record, returns as the title expects.
#[test]
fn both_layouts_write_the_clears() {
    ravana_sys::safe::install();
    let unwritten_at = [
        unwritten::<{ Kind::List as u8 }, 53> as *const (),
        unwritten::<{ Kind::List as u8 }, 54> as *const (),
    ];
    for newer in [false, true] {
        assert_eq!(in_layout(slot::CLEAR_UNORDERED_INTEGERS, newer), 53);
        assert_eq!(in_layout(slot::CLEAR_UNORDERED_FLOATS, newer), 54);
        let table = &list_table(newer).0;
        assert_eq!(table[53], clear_integers as *const ());
        assert_eq!(table[54], clear_floats as *const ());
        assert_ne!([table[53], table[54]], unwritten_at);
        let mut made = std::ptr::null_mut();
        let id = ID3D12GraphicsCommandList::IID;
        let listed = unsafe { make_list(0, newer, &raw const id, &raw mut made) };
        assert_eq!(listed, S_OK);
        let integers: ClearIntegers = slot_of(made, 53);
        let floats: ClearFloats = slot_of(made, 54);
        let (null, none) = (std::ptr::null_mut(), std::ptr::null());
        unsafe { integers(made, 0x10, 0x20, null, std::ptr::null(), 0, none) };
        let values = [1.0_f32; 4];
        unsafe { floats(made, 0x10, 0x20, null, &raw const values, 0, none) };
        assert_eq!(release(made), 0);
    }
}

/// A title view heap of `count` slots, shader visible when `visible`.
fn view_heap(count: u32, visible: bool) -> *mut c_void {
    let description = [u64::from(count) << 32, u64::from(visible), 0, 0];
    let mut out = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// The handle of slot `slot` of the title heap `heap`.
fn handle(heap: *mut c_void, slot: u32) -> usize {
    unsafe { Object::<DescriptorHeap>::state(heap) }
        .handle(slot)
        .unwrap()
}

/// The title object of `description` at `address`.
fn object_at(address: usize, description: &ResourceDescription) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address as u64,
            &raw const *description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// A title buffer over `memory` that shaders may write: the object.
fn title_buffer(memory: &mut [u8]) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 1,
        width: memory.len() as u64,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        flags: 4,
        ..ResourceDescription::default()
    };
    object_at(memory.as_mut_ptr().expose_provenance(), &description)
}

/// A title texture of [`SIZE`] in eight-bit RGBA that shaders may write,
/// in the console's 4 KiB standard swizzle, over zeroed memory of its own,
/// which it returns.
fn title_texture() -> (Vec<u8>, *mut c_void) {
    let description = ResourceDescription {
        dimension: 3,
        width: u64::from(SIZE.0),
        height: SIZE.1,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        flags: 4,
        ..ResourceDescription::default()
    };
    let size = usize::try_from(formats::layout(&description).unwrap().size).unwrap();
    let memory = vec![0_u8; size + (64 << 10)];
    let base = memory
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let made = object_at(base, &description);
    (memory, made)
}

/// The raw view of a whole buffer of [`BUFFER_BYTES`] in 32-bit words.
fn raw_words() -> [u32; 10] {
    let words = u32::try_from(BUFFER_BYTES / 4).unwrap();
    [39, 1, 0, 0, words, 0, 0, 0, 1, 0]
}

/// Writes unordered views of `buffers` in slots 0 and 1 and of `textures`
/// in slots 2 and 3 of each of `heaps`, alike.
fn write_views(heaps: [*mut c_void; 2], buffers: [*mut c_void; 2], textures: [*mut c_void; 2]) {
    let null = std::ptr::null_mut();
    let (raw, texture) = (raw_words(), TEXTURE_WORDS);
    for heap in heaps {
        let named = (0..).zip(buffers.map(|buffer| (buffer, &raw)));
        let named = named.chain((2..).zip(textures.map(|made| (made, &texture))));
        for (slot, (resource, words)) in named {
            unsafe { unordered(null, resource, null, words, handle(heap, slot)) };
        }
    }
}

/// Checks the rows of the texture copy cleared within the rectangle from
/// (8, 2) to (24, 6): those texels hold 7, 8, 9 and 10, the rest nothing.
fn check_corner(rows: &[u8]) {
    for row in 0..SIZE.1 as usize {
        for column in 0..SIZE.0 as usize {
            let at = row * PITCH + column * 4;
            let inside = (8..24).contains(&column) && (2..6).contains(&row);
            let wanted = if inside { [7, 8, 9, 10] } else { [0; 4] };
            assert_eq!(rows[at..at + 4], wanted, "texel {column}, {row}");
        }
    }
}

/// On WARP or the card, with flights off for this thread: a title list
/// that binds its shader-visible view heap and clears through views
/// written alike there and in a heap of its own fills a buffer with an
/// integer, every word of a raw view taking the first, and zeroes
/// another, both in their title memory once the list has run; fills one
/// texture's copy with four floats in its eight-bit format and another's
/// with four integers within a rectangle only, leaving the rest as it
/// was; clears naming handles with no view record, readable or not, are
/// left out.
#[test]
fn clears_through_the_title_list_land() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::flights::force(false);
    let mut filled = vec![0xA5_u8; BUFFER_BYTES];
    let mut zeroed = vec![0x5A_u8; BUFFER_BYTES];
    let buffers = [title_buffer(&mut filled), title_buffer(&mut zeroed)];
    let (whole_memory, whole) = title_texture();
    let (part_memory, part) = title_texture();
    let clears = Clears {
        list: open_list(),
        card: view_heap(8, true),
        processor: view_heap(8, false),
    };
    write_views([clears.card, clears.processor], buffers, [whole, part]);
    let heaps: SetHeaps = slot_of(clears.list.0, slot::SET_DESCRIPTOR_HEAPS);
    unsafe { heaps(clears.list.0, 1, &raw const clears.card) };
    clears.integers(0, buffers[0], [0x1234_5678, 1, 2, 3], &[]);
    clears.integers(1, buffers[1], [0; 4], &[]);
    clears.floats(2, whole, [1.0, 0.2, 0.6, 0.0]);
    let corner = RECT {
        left: 8,
        top: 2,
        right: 24,
        bottom: 6,
    };
    clears.integers(3, part, [7, 8, 9, 10], &[corner]);
    clears.integers(7, part, [1; 4], &[]);
    let floats: ClearFloats = slot_of(clears.list.0, slot::CLEAR_UNORDERED_FLOATS);
    let twos = [2.0_f32; 4];
    unsafe {
        floats(
            clears.list.0,
            0x10,
            0x20,
            part,
            &raw const twos,
            0,
            std::ptr::null(),
        );
    }
    close_and_run(host, clears.list);
    let filled_words = filled.as_chunks::<4>().0;
    assert!(
        filled_words
            .iter()
            .all(|word| u32::from_le_bytes(*word) == 0x1234_5678),
        "a buffer filled through its raw view"
    );
    assert!(zeroed.iter().all(|&byte| byte == 0), "a buffer zeroed");
    let copy_at = |resource: *mut c_void| {
        unsafe { copy_of(resource.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    };
    let (filled_copy, part_copy) = (copy_at(whole), copy_at(part));
    assert!(filled_copy.is_written() && part_copy.is_written());
    let rows = read_back(host, &filled_copy);
    let texels = rows.as_chunks::<4>().0;
    assert!(
        texels.iter().all(|texel| *texel == [255, 51, 153, 0]),
        "a texture filled with floats"
    );
    check_corner(&read_back(host, &part_copy));
    drop((filled_copy, part_copy));
    for object in [
        buffers[0],
        buffers[1],
        whole,
        part,
        clears.card,
        clears.processor,
    ] {
        assert_eq!(release(object), 0);
    }
    drop((filled, zeroed, whole_memory, part_memory));
}

/// A clear reads the title's records only where they are there, with reads
/// probed and no other fault handler asked for: the processor handle's
/// record, the card handle's where the processor handle cannot be read or
/// holds none, and nothing for handles that cannot be read or hold no
/// record, none of it faulting.
#[test]
fn records_are_read_only_where_they_are_there() {
    ravana_sys::probe::install();
    let mut memory = vec![0_u8; BUFFER_BYTES];
    let buffer = title_buffer(&mut memory);
    let (card, processor) = (view_heap(4, true), view_heap(4, false));
    let null = std::ptr::null_mut();
    let words = raw_words();
    for heap in [card, processor] {
        unsafe { unordered(null, buffer, null, &raw const words, handle(heap, 0)) };
    }
    let names_buffer = |view: Option<TitleView>| matches!(view, Some(TitleView::Unordered { resource, .. }) if resource == buffer.addr());
    assert!(names_buffer(named(handle(card, 0), handle(processor, 0))));
    assert!(names_buffer(named(handle(card, 0), 0x20)));
    assert!(names_buffer(named(handle(card, 0), handle(processor, 1))));
    assert_eq!(named(0x10, 0x20), None);
    assert_eq!(named(handle(card, 1), handle(processor, 1)), None);
    assert_eq!(named(0, 0), None);
    for object in [buffer, card, processor] {
        assert_eq!(release(object), 0);
    }
    drop(memory);
}
