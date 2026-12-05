//! Spec 07 cases 8.1.1 to 8.1.4 and 8.1.7 to 8.1.10: heaps, committed,
//! placed and at-address resources, the sizes the device tells, and
//! formats, with values of their own. Title memory comes from the tests'
//! own allocator.

use std::alloc::Layout;
use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{ID3D12Heap, ID3D12Resource};
use windows::core::Interface;

use super::method;
use crate::object::{E_INVALIDARG, S_OK};
use crate::resource::HeapProperties;
use crate::resource::formats::{ResourceDescription, family, footprint, swizzle};
use crate::resource::objects::{
    Allocator, Allocators, HeapDescription, create_at, create_committed, create_heap,
    create_placed, set_allocators,
};
use crate::resource::sizes::{
    AllocationInfo, ItemInfo, NEWER_DESCRIPTION, Placed, copyable_footprints, together,
};

/// The alignment the tests' allocator gives at the least.
const LEAST: usize = 16;

/// The tests' title allocator: aligned blocks from Ravana's heap, the
/// alignment from bits 24 to 28 of the attributes.
unsafe extern "system" fn allocate(size: usize, attributes: u64) -> *mut c_void {
    let alignment = 1_usize << ((attributes >> 24) & 0x1F);
    Layout::from_size_align(size.max(1), alignment.max(LEAST))
        .map_or(std::ptr::null_mut(), |layout| {
            unsafe { std::alloc::alloc(layout) }.cast()
        })
}

/// The tests' free: their blocks are left, as the size is not handed back.
unsafe extern "system" fn free(_block: *mut c_void, _attributes: u64) {}

/// Hands the tests' allocators over, once for the process.
fn allocators() {
    let tests = Allocator {
        allocate,
        free,
        zeroed: false,
    };
    let _ = set_allocators(Allocators {
        game: tests,
        own: tests,
    });
}

/// `Release`.
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

/// `GetGPUVirtualAddress`.
type Address = unsafe extern "system" fn(*mut c_void) -> u64;

/// Releases the object at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Release = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// The address of the resource at `this`.
fn address(this: *mut c_void) -> u64 {
    let call: Address = unsafe { method(this, 0x58) };
    unsafe { call(this) }
}

/// A buffer of `width` bytes.
fn buffer(width: u64) -> ResourceDescription {
    ResourceDescription {
        dimension: 1,
        width,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        ..ResourceDescription::default()
    }
}

/// A 2D texture of `format`, `width` by `height`, `mips` levels.
fn texture(format: u32, width: u64, height: u32, mips: u16) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width,
        height,
        depth_or_array: 1,
        mips,
        format,
        samples: 1,
        ..ResourceDescription::default()
    }
}

/// The card's own memory as a default heap gives it.
static DEFAULT: HeapProperties = HeapProperties {
    kind: 1,
    cpu_page: 0,
    pool: 0,
    creation_nodes: 1,
    visible_nodes: 1,
};

/// A heap of `size` at `alignment`: the result and the heap.
fn heap(size: u64, alignment: u64) -> (i32, *mut c_void) {
    let description = HeapDescription {
        size,
        properties: DEFAULT,
        alignment,
        flags: 0,
    };
    let id = ID3D12Heap::IID;
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_heap(
            std::ptr::null_mut(),
            &raw const description,
            &raw const id,
            &raw mut out,
        )
    };
    (made, out)
}

/// `description` placed in `heap` at `offset`: the result and the
/// resource.
fn placed(heap: *mut c_void, offset: u64, description: &ResourceDescription) -> (i32, *mut c_void) {
    let id = ID3D12Resource::IID;
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_placed(
            std::ptr::null_mut(),
            heap,
            offset,
            description,
            0,
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    (made, out)
}

/// Cases 8.1.1 and 8.1.3: a heap's memory is aligned to 64 KiB and zero,
/// and its description comes back; an alignment that is no power of two
/// or a size of 0 is invalid; a buffer placed in it lies at the heap's
/// memory plus its offset; one past the end or misaligned is invalid; the
/// buffer keeps the heap.
#[test]
fn heaps_and_placed_resources() {
    allocators();
    assert_eq!(heap(2 << 20, 6).0, E_INVALIDARG);
    assert_eq!(heap(0, 0).0, E_INVALIDARG);
    let (made, held) = heap(512 << 10, 0);
    assert_eq!(made, S_OK);
    let get_desc: unsafe extern "system" fn(
        *mut HeapDescription,
        *mut c_void,
    ) -> *mut HeapDescription = unsafe { method(held, 0x40) };
    let mut given = HeapDescription::default();
    unsafe { get_desc(&raw mut given, held) };
    assert_eq!(given.size, 512 << 10);
    let (made, inside) = placed(held, 128 << 10, &buffer(64 << 10));
    assert_eq!(made, S_OK);
    let start = address(inside) - (128 << 10);
    assert!(start.is_multiple_of(1 << 16));
    let bytes = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(usize::try_from(start).unwrap()),
            512 << 10,
        )
    };
    assert!(bytes.iter().all(|&byte| byte == 0));
    assert_eq!(placed(held, 512 << 10, &buffer(1)).0, E_INVALIDARG);
    assert_eq!(placed(held, 300, &buffer(64 << 10)).0, E_INVALIDARG);
    assert_eq!(release(held), 1);
    assert_eq!(release(inside), 0);
}

/// Case 8.1.2: a committed buffer maps at its GPU address, zeroed, and its
/// last release lets it go.
#[test]
fn committed_buffers() {
    allocators();
    let description = buffer(512);
    let id = ID3D12Resource::IID;
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_committed(
            std::ptr::null_mut(),
            &raw const DEFAULT,
            0,
            &raw const description,
            0,
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    let map: unsafe extern "system" fn(*mut c_void, u32, *const c_void, *mut *mut c_void) -> i32 =
        unsafe { method(out, 0x40) };
    let mut mapped = std::ptr::null_mut();
    assert_eq!(
        unsafe { map(out, 0, std::ptr::null(), &raw mut mapped) },
        S_OK
    );
    assert_eq!(mapped.addr() as u64, address(out));
    let bytes = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), 512) };
    assert!(bytes.iter().all(|&byte| byte == 0));
    assert_eq!(release(out), 0);
}

/// Case 8.1.4: a resource at an address lies there, leaves the memory as
/// it was and lets go of nothing; address 0 is invalid. Its description
/// comes back whether the room or the object is passed first, and the
/// object is left whole either way.
#[test]
fn resources_at_an_address() {
    let mut memory = vec![0x2C_u8; 64 << 10];
    let at = memory.as_mut_ptr().expose_provenance() as u64;
    let description = ResourceDescription {
        layout: u32::MAX,
        ..buffer(64 << 10)
    };
    let id = ID3D12Resource::IID;
    let mut out = std::ptr::null_mut();
    let null = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            null,
            at,
            &raw const description,
            0,
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    assert_eq!(address(out), at);
    let table = unsafe { out.cast::<usize>().read() };
    let get_desc: unsafe extern "system" fn(
        *mut ResourceDescription,
        *mut c_void,
    ) -> *mut ResourceDescription = unsafe { method(out, 0x50) };
    let mut given = ResourceDescription::default();
    assert_eq!(unsafe { get_desc(&raw mut given, out) }, &raw mut given);
    assert_eq!((given.dimension, given.width), (1, 64 << 10));
    assert_eq!(unsafe { out.cast::<usize>().read() }, table);
    let object_first: unsafe extern "system" fn(
        *mut c_void,
        *mut ResourceDescription,
    ) -> *mut ResourceDescription = unsafe { method(out, 0x50) };
    let mut asked = ResourceDescription::default();
    assert_eq!(unsafe { object_first(out, &raw mut asked) }, &raw mut asked);
    assert_eq!((asked.dimension, asked.width), (1, 64 << 10));
    assert_eq!(unsafe { out.cast::<usize>().read() }, table);
    assert_eq!(address(out), at);
    assert_eq!(release(out), 0);
    assert!(memory.iter().all(|&byte| byte == 0x2C));
    let none = unsafe {
        create_at(
            null,
            0,
            &raw const description,
            0,
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(none, E_INVALIDARG);
}

/// A texture of `description` made at title `address`.
fn texture_at(address: u64, description: &ResourceDescription) -> *mut c_void {
    let id = ID3D12Resource::IID;
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            std::ptr::from_ref(description),
            0,
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// Spec 07 3.7's writers: a texture the card renders to is the writer at
/// its address from the moment the title makes it, before any copy of
/// it, and stays so while it lives; a second writer made at that address
/// takes its place, the first one freed leaves the second standing, and
/// freeing the second leaves none. A texture the title fills is no
/// writer.
#[test]
fn writers_live_as_long_as_their_textures() {
    use crate::resource::alias::has_writer;
    use crate::resource::copies::RENDER_TARGET;
    let target = ResourceDescription {
        flags: RENDER_TARGET,
        ..texture(28, 64, 64, 1)
    };
    let (at, filled_at) = (0x7770_0000_0000, 0x7771_0000_0000);
    let first = texture_at(at, &target);
    assert!(has_writer(at));
    let second = texture_at(at, &target);
    assert_eq!(release(first), 0);
    assert!(has_writer(at));
    assert_eq!(release(second), 0);
    assert!(!has_writer(at));
    let filled = texture_at(filled_at, &texture(28, 64, 64, 1));
    assert!(!has_writer(filled_at));
    assert_eq!(release(filled), 0);
}

/// Case 8.1.7: buffers take whole 64 KiB; a texture with a console layout
/// takes its layout's size at its alignment; a single-level BC1 texture of
/// 512 by 512 takes 128 KiB; a 1-bit format has no size; layout fields
/// name their swizzles; resources together are laid one after another,
/// and one with no size makes the answer unknown.
#[test]
fn sizes() {
    assert_eq!(footprint(&buffer(300)), Some((64 << 10, 64 << 10)));
    let chain = texture(28, 128, 128, 0);
    let (size, alignment) = footprint(&chain).unwrap();
    assert!(size.is_multiple_of(alignment) && size >= 128 * 128 * 4 * 4 / 3);
    assert_eq!(
        footprint(&texture(71, 512, 512, 1)).map(|(size, _)| size),
        Some(128 << 10)
    );
    assert_eq!(footprint(&texture(66, 64, 64, 1)), None);
    let linear = ResourceDescription { layout: 1, ..chain };
    assert_eq!(swizzle(&linear).map(|mode| mode.0), Some(0));
    let named = ResourceDescription {
        layout: 0x10a,
        ..chain
    };
    assert_eq!(swizzle(&named).map(|mode| mode.0), Some(10));
    let both = together(&[buffer(100), chain]);
    assert_eq!(
        both,
        AllocationInfo {
            size: (64 << 10) + size,
            alignment: alignment.max(64 << 10)
        }
    );
    let unknown = together(&[buffer(100), texture(999, 8, 8, 1)]);
    assert_eq!(
        unknown,
        AllocationInfo {
            size: u64::MAX,
            alignment: 0
        }
    );
}

/// The copyable footprints of `description` from subresource `first`,
/// `count` of them, from `base`: the footprints, rows, row sizes and total.
fn footprints(
    description: &ResourceDescription,
    first: u32,
    count: u32,
    base: u64,
) -> (Vec<Placed>, Vec<u32>, Vec<u64>, u64) {
    let length = usize::try_from(count).unwrap();
    let mut layouts = vec![Placed::default(); length];
    let mut rows = vec![0_u32; length];
    let mut row_sizes = vec![0_u64; length];
    let mut total = 0_u64;
    unsafe {
        copyable_footprints(
            std::ptr::null_mut(),
            description,
            first,
            count,
            base,
            layouts.as_mut_ptr(),
            rows.as_mut_ptr(),
            row_sizes.as_mut_ptr(),
            &raw mut total,
        );
    }
    (layouts, rows, row_sizes, total)
}

/// Case 8.1.8: a 70 by 30 RGBA8 texture of two levels: rows pitched to
/// 256, each level placed at 512; a 64 by 64 BC1 texture has 16 rows of
/// 128 bytes; a subresource the texture does not have makes the total
/// unknown.
#[test]
fn copyable_footprints_of_plain_textures() {
    let (layouts, rows, row_sizes, total) = footprints(&texture(28, 70, 30, 2), 0, 2, 0);
    assert_eq!((layouts[0].pitch, rows[0], row_sizes[0]), (512, 30, 280));
    let second = (512 * 29 + 280_u64).next_multiple_of(512);
    assert_eq!(
        (layouts[1].offset, layouts[1].width, layouts[1].height),
        (second, 35, 15)
    );
    assert_eq!((layouts[1].pitch, rows[1], row_sizes[1]), (256, 15, 140));
    assert_eq!(total, second + 256 * 14 + 140);
    let (_, rows, row_sizes, _) = footprints(&texture(71, 64, 64, 1), 0, 1, 0);
    assert_eq!((rows[0], row_sizes[0]), (16, 128));
    assert_eq!(footprints(&texture(28, 8, 8, 1), 1, 1, 0).3, u64::MAX);
}

/// Footprints asked with no description are all unknown, and so is their
/// total.
#[test]
fn copyable_footprints_of_no_description() {
    let mut layouts = [Placed::default(); 2];
    let mut rows = [0_u32; 2];
    let mut row_sizes = [0_u64; 2];
    let mut total = 0_u64;
    unsafe {
        copyable_footprints(
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            2,
            0,
            layouts.as_mut_ptr(),
            rows.as_mut_ptr(),
            row_sizes.as_mut_ptr(),
            &raw mut total,
        );
    }
    assert!(layouts.iter().all(|placed| placed.offset == u64::MAX));
    assert_eq!(rows, [u32::MAX; 2]);
    assert_eq!(row_sizes, [u64::MAX; 2]);
    assert_eq!(total, u64::MAX);
}

/// Case 8.1.9: a depth-stencil texture of two levels and two slices
/// gives its depth plane's footprints then its stencil plane's, pitched to
/// 512, from the base asked; a ninth subresource does not exist.
#[test]
fn copyable_footprints_of_depth_planes() {
    let description = ResourceDescription {
        depth_or_array: 2,
        flags: 2,
        ..texture(45, 16, 8, 2)
    };
    let (layouts, rows, row_sizes, total) = footprints(&description, 0, 8, 1024);
    let offsets: Vec<u64> = layouts.iter().map(|placed| placed.offset).collect();
    assert_eq!(
        offsets,
        [1024, 5120, 7168, 11264, 13312, 17408, 19456, 23552]
    );
    assert!(
        layouts
            .iter()
            .all(|placed| placed.pitch == 512 && placed.depth == 1)
    );
    assert_eq!(rows, [8, 4, 8, 4, 8, 4, 8, 4]);
    assert_eq!(row_sizes, [64, 32, 64, 32, 16, 8, 16, 8]);
    assert_eq!(total, 23552 + 512 * 3 + 8 - 1024);
    assert_eq!(footprints(&description, 8, 1, 0).3, u64::MAX);
}

/// Case 8.1.10: typeless families.
#[test]
fn families() {
    assert_eq!(
        [family(60), family(63), family(65), family(57), family(66)],
        [60, 60, 65, 53, 66]
    );
}

/// Puts `description` as the newer description at `index` of `newer`.
fn place(newer: &mut [u8], index: usize, description: &ResourceDescription) {
    let size = size_of::<ResourceDescription>();
    let bytes =
        unsafe { std::slice::from_raw_parts(std::ptr::from_ref(description).cast::<u8>(), size) };
    let start = index * NEWER_DESCRIPTION;
    newer[start..start + size].copy_from_slice(bytes);
}

/// Device slot 0x360 over newer descriptions 64 bytes apart: the answer
/// is the plain one's, each item's place is where it lies among the
/// others, and an item with no size makes it and the rest unknown.
#[test]
fn allocation_info_of_newer_descriptions() {
    let descriptions = [buffer(100), texture(28, 256, 256, 1), buffer(70_000)];
    let mut newer = vec![0_u8; NEWER_DESCRIPTION * descriptions.len()];
    for (index, description) in descriptions.iter().enumerate() {
        place(&mut newer, index, description);
    }
    let call: unsafe extern "system" fn(
        *mut AllocationInfo,
        *mut c_void,
        u32,
        u32,
        *const u8,
        *mut ItemInfo,
    ) -> *mut AllocationInfo = unsafe { method(crate::device::address(), 0x360) };
    let mut total = AllocationInfo::default();
    let mut items = [ItemInfo::default(); 3];
    let device = crate::device::address();
    let returned = unsafe {
        call(
            &raw mut total,
            device,
            0,
            3,
            newer.as_ptr(),
            items.as_mut_ptr(),
        )
    };
    assert_eq!(returned, &raw mut total);
    assert_eq!(total, together(&descriptions));
    assert_eq!(items[0].offset, 0);
    for pair in items.windows(2) {
        assert!(pair[1].offset >= pair[0].offset + pair[0].size);
        assert_eq!(pair[1].offset % pair[1].alignment, 0);
    }
    assert_eq!(total.size, items[2].offset + items[2].size);
    let unknown = texture(999, 8, 8, 1);
    place(&mut newer, 1, &unknown);
    unsafe {
        call(
            &raw mut total,
            device,
            0,
            3,
            newer.as_ptr(),
            items.as_mut_ptr(),
        )
    };
    assert_eq!((total.size, total.alignment), (u64::MAX, 0));
    assert_eq!(
        items[1],
        ItemInfo {
            offset: u64::MAX,
            alignment: 0,
            size: u64::MAX
        }
    );
    assert_eq!(items[2], items[1]);
}
