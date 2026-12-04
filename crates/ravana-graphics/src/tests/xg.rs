//! Spec 14 3.33, the texture layout library, with values of its own: the
//! suggested modes, computers made and refused, the layout record, an
//! element's byte, copies through tiled memory and back, and tiling.

use std::ffi::c_void;

use super::method;
use crate::object::{E_INVALIDARG, S_OK};
use crate::resource::formats::ResourceDescription;
use crate::xg::{
    LayoutRecord, PackedMips, SubresourceTiling, create_texture_computer, record_of,
    suggest_swizzle_mode, suggested,
};

/// A count kept by slots 0 and 1.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// The layout method.
type Layout = unsafe extern "system" fn(*mut c_void, *mut LayoutRecord) -> i32;

/// The element offset method.
type Element =
    unsafe extern "system" fn(*mut c_void, u32, u32, u64, u32, u32, u32, *mut u32) -> u64;

/// The copy into tiled memory.
type Into = unsafe extern "system" fn(*mut c_void, *mut u8, u32, u32, *const u8, u32, u32) -> i32;

/// The copy out of tiled memory.
type OutOf =
    unsafe extern "system" fn(*mut c_void, *mut u8, u32, u32, u32, *const u8, u32, u32) -> i32;

/// The tiling method.
type Tiling = unsafe extern "system" fn(
    *mut c_void,
    *mut u32,
    *mut PackedMips,
    *mut [u32; 3],
    *mut u32,
    u32,
    *mut SubresourceTiling,
) -> i32;

/// A description of a texture of `dimension`, `width` by `height`,
/// `mips` levels of `format`, with `layout` and `flags`.
fn texture(
    dimension: u32,
    width: u64,
    height: u32,
    mips: u16,
    format: u32,
    layout: u32,
    flags: u32,
) -> ResourceDescription {
    ResourceDescription {
        dimension,
        width,
        height,
        depth_or_array: 1,
        mips,
        format,
        samples: 1,
        layout,
        flags,
        ..ResourceDescription::default()
    }
}

/// A computer of `description`, or the refusal.
fn computer(description: &ResourceDescription) -> Result<*mut c_void, i32> {
    let mut out = std::ptr::null_mut();
    match unsafe { create_texture_computer(description, &raw mut out) } {
        S_OK => Ok(out),
        refused => Err(refused),
    }
}

/// Drops a reference of the computer at `this`: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Count = unsafe { method(this, 0x08) };
    unsafe { call(this) }
}

/// The suggested modes: plain 2D textures and volumes 4 KiB standard,
/// render targets 64 KiB render, depth 64 KiB depth, 1D linear; no
/// description, out pointer or texture dimension is invalid.
#[test]
fn suggested_modes() {
    let ask = |description: &ResourceDescription| {
        let mut out = 0_u32;
        let result = unsafe { suggest_swizzle_mode(description, 0, &raw mut out) };
        (result, out)
    };
    assert_eq!(ask(&texture(3, 300, 200, 1, 28, 0, 0)), (S_OK, 0x105));
    assert_eq!(ask(&texture(3, 1600, 900, 1, 28, 0, 1)), (S_OK, 0x11b));
    assert_eq!(ask(&texture(3, 1600, 900, 1, 40, 0, 2)), (S_OK, 0x118));
    assert_eq!(ask(&texture(2, 64, 1, 1, 28, 0, 0)), (S_OK, 0x100));
    assert_eq!(ask(&texture(4, 32, 32, 1, 28, 0, 0)), (S_OK, 0x105));
    assert_eq!(ask(&texture(1, 4096, 1, 1, 0, 0, 0)).0, E_INVALIDARG);
    let mut out = 0_u32;
    assert_eq!(
        unsafe { suggest_swizzle_mode(std::ptr::null(), 0, &raw mut out) },
        E_INVALIDARG
    );
    let given = texture(3, 8, 8, 1, 28, 0, 0);
    assert_eq!(
        unsafe { suggest_swizzle_mode(&raw const given, 0, std::ptr::null_mut()) },
        E_INVALIDARG
    );
    assert_eq!(suggested(3, 3), Some(24));
}

/// Computers: one of a plain texture holds one reference and lays out
/// what the record tells; a layout field naming no mode, a buffer, more
/// than 15 levels or no out pointer is refused.
#[test]
fn computers_and_their_records() {
    let Ok(made) = computer(&texture(3, 256, 128, 4, 28, 0, 0)) else {
        panic!("a plain texture was refused");
    };
    let mut record = LayoutRecord::default();
    let layout: Layout = unsafe { method(made, 0x10) };
    assert_eq!(unsafe { layout(made, &raw mut record) }, S_OK);
    assert_eq!(record, unsafe { record_of(made) });
    assert_eq!((record.mips, record.planes, record.dimension), (4, 1, 3));
    let plane = record.plane[0];
    assert_eq!((plane.usage, plane.element_bytes), (1, 4));
    assert!(record.size >= 256 * 128 * 4);
    assert_eq!(plane.mips[0].texels, [256, 128]);
    assert_eq!(plane.mips[3].texels, [32, 16]);
    assert_eq!(unsafe { layout(made, std::ptr::null_mut()) }, E_INVALIDARG);
    let add_ref: Count = unsafe { method(made, 0) };
    assert_eq!(unsafe { add_ref(made) }, 2);
    assert_eq!((release(made), release(made)), (1, 0));
    assert_eq!(
        computer(&texture(3, 64, 64, 1, 28, 0x7, 0)),
        Err(E_INVALIDARG)
    );
    assert_eq!(
        computer(&texture(1, 4096, 1, 1, 0, 1, 0)),
        Err(E_INVALIDARG)
    );
    assert_eq!(
        computer(&texture(3, 1 << 16, 1 << 16, 16, 28, 0x105, 0)),
        Err(E_INVALIDARG)
    );
    let given = texture(3, 64, 64, 1, 28, 0, 0);
    assert_eq!(
        unsafe { create_texture_computer(&raw const given, std::ptr::null_mut()) },
        E_INVALIDARG
    );
}

/// Copies: rows copied into a tiled texture come back out the same, an
/// element's byte holds the element written, and a plane the texture has
/// not is invalid.
#[test]
fn copies_through_tiled_memory() {
    let Ok(made) = computer(&texture(3, 64, 32, 1, 28, 0x105, 0)) else {
        panic!("a 4 KiB standard texture was refused");
    };
    let record = unsafe { record_of(made) };
    let mut tiled = vec![0_u8; usize::try_from(record.size).unwrap_or(0)];
    let rows: Vec<u8> = (0..64 * 32 * 4)
        .map(|index| u8::try_from(index % 253).unwrap_or(0))
        .collect();
    let into: Into = unsafe { method(made, 0x40) };
    let out_of: OutOf = unsafe { method(made, 0x48) };
    let written = unsafe { into(made, tiled.as_mut_ptr(), 0, 0, rows.as_ptr(), 256, 256 * 32) };
    assert_eq!(written, S_OK);
    let mut back = vec![0_u8; rows.len()];
    let read = unsafe {
        out_of(
            made,
            back.as_mut_ptr(),
            0,
            0,
            0,
            tiled.as_ptr(),
            256,
            256 * 32,
        )
    };
    assert_eq!(read, S_OK);
    assert_eq!(back, rows);
    let element: Element = unsafe { method(made, 0x30) };
    let mut bit = 9_u32;
    let at = unsafe { element(made, 0, 0, 13, 7, 0, 0, &raw mut bit) };
    let offset = usize::try_from(at).unwrap_or(usize::MAX);
    assert_eq!(
        &tiled[offset..offset + 4],
        &rows[(7 * 64 + 13) * 4..(7 * 64 + 13) * 4 + 4]
    );
    assert_eq!(bit, 0);
    assert_eq!(
        unsafe { element(made, 3, 0, 0, 0, 0, 0, std::ptr::null_mut()) },
        0
    );
    let refused = unsafe { into(made, tiled.as_mut_ptr(), 2, 0, rows.as_ptr(), 256, 0) };
    assert_eq!(refused, E_INVALIDARG);
    assert_eq!(release(made), 0);
}

/// Tiling: a 64 KiB render target counts its tiles and lists its levels'
/// tilings from the first asked; a 4 KiB layout has no tiling.
#[test]
fn tiling_of_64k_layouts() {
    let Ok(made) = computer(&texture(3, 512, 512, 1, 28, 0, 1)) else {
        panic!("a render target was refused");
    };
    let call: Tiling = unsafe { method(made, 0x50) };
    let (mut tiles, mut packed, mut shape, mut count) =
        (0_u32, PackedMips::default(), [0_u32; 3], 4_u32);
    let mut tilings = [SubresourceTiling::default(); 4];
    let result = unsafe {
        call(
            made,
            &raw mut tiles,
            &raw mut packed,
            &raw mut shape,
            &raw mut count,
            0,
            tilings.as_mut_ptr(),
        )
    };
    assert_eq!(result, S_OK);
    assert_eq!(
        u64::from(tiles),
        unsafe { record_of(made) }.size / (64 << 10)
    );
    assert_eq!((packed.standard, packed.packed), (1, 0));
    assert_eq!(shape, [128, 128, 1]);
    assert_eq!(count, 1);
    assert_eq!(
        (tilings[0].width, tilings[0].height, tilings[0].start),
        (4, 4, 0)
    );
    assert_eq!(release(made), 0);
    let Ok(small) = computer(&texture(3, 64, 64, 1, 28, 0x105, 0)) else {
        panic!("a 4 KiB texture was refused");
    };
    let call: Tiling = unsafe { method(small, 0x50) };
    let null = std::ptr::null_mut();
    let result = unsafe { call(small, null, null.cast(), null.cast(), null, 0, null.cast()) };
    assert_eq!(result, 0x8000_4005_u32.cast_signed());
    assert_eq!(release(small), 0);
}
