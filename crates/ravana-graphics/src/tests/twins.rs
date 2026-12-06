//! Spec 03 3.6 and spec 07 3.6 on the card, with values of their own: a
//! depth texture with a stencil plane that shaders also write keeps its
//! twins in step list by list. Only the list that wrote a twin gives it
//! back, a twin written in part keeps the depth side's texels around what
//! was written, and a side a list takes as it finds it is brought up to
//! date by the list's lead-in at submission.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::method;
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};
use crate::object::S_OK;
use crate::resource::copies::{Ask, DEPTH_STENCIL, PcTexture, UNORDERED, copy_of, transition};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// The width and height of every texture here.
pub(super) const SIZE: (usize, usize) = (64, 32);

/// The bytes between rows in the buffers filled and read here: what the
/// host asks of a depth-stencil plane's rows on some cards, and a multiple
/// of what it asks of the others.
pub(super) const PITCH: usize = 512;

/// The bytes of one plane's rows in those buffers.
pub(super) const PLANE: usize = PITCH * SIZE.1;

/// The first column and row the twin writes cover, and how many of each.
const WRITTEN: ((usize, usize), (usize, usize)) = ((16, 8), (32, 16));

/// What the twin writes leave in their texels.
const WRITTEN_DEPTH: f32 = 0.75;

/// The depth-write state.
const DEPTH_WRITE: u32 = 0x10;

/// The unordered-access state.
const UNORDERED_ACCESS: u32 = 0x8;

/// The state of a texture pixel programs read.
const PIXEL_SHADER_RESOURCE: u32 = 0x80;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// A title depth texture at `address`, of [`SIZE`] in `format`, asking
/// depth and unordered access, and its copy.
pub(super) fn depth_texture(address: u64, format: u32) -> (*mut c_void, Arc<PcTexture>) {
    let description = ResourceDescription {
        dimension: 3,
        width: SIZE.0 as u64,
        height: u32::try_from(SIZE.1).unwrap(),
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        flags: DEPTH_STENCIL | UNORDERED,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    let (copy, _) = unsafe { copy_of(out.expose_provenance(), Ask::Make) }.unwrap();
    (out, copy)
}

/// Lets the title texture at `texture` go once its copies are dropped.
pub(super) fn release(texture: *mut c_void) {
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
}

/// The depth the draw leaves at column `x` of row `y`: floats a 32-bit
/// plane holds as they are, none of them the twin writes' value.
fn drawn(x: usize, y: usize) -> f32 {
    f32::from(u16::try_from(y * SIZE.0 + x + 1).unwrap()) / 4096.0
}

/// The stencil left at column `x` of row `y`.
fn mask(x: usize, y: usize) -> u8 {
    u8::try_from((x * 7 + y * 13) % 256).unwrap()
}

/// What the depth plane holds at column `x` of row `y` once the twin
/// written in part is given back: the twin writes' value among their
/// texels, the draw's depth around them.
fn given_back(x: usize, y: usize) -> f32 {
    let ((left, top), (width, height)) = WRITTEN;
    if (left..left + width).contains(&x) && (top..top + height).contains(&y) {
        WRITTEN_DEPTH
    } else {
        drawn(x, y)
    }
}

/// Rows [`PITCH`] bytes apart of `N`-byte texels, `texel(x, y)` for each
/// texel of a `width` by `height` rectangle.
pub(super) fn rows<const N: usize>(
    (width, height): (usize, usize),
    texel: impl Fn(usize, usize) -> [u8; N],
) -> Vec<u8> {
    let mut bytes = vec![0_u8; PITCH * height];
    for y in 0..height {
        for x in 0..width {
            let at = y * PITCH + x * N;
            bytes[at..at + N].copy_from_slice(&texel(x, y));
        }
    }
    bytes
}

/// An upload buffer holding `bytes`.
pub(super) fn staged(host: &Host, bytes: &[u8]) -> Buffer {
    let buffer = make(host, Kind::Upload, bytes.len() as u64).unwrap();
    let at = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len()) };
    buffer
}

/// The footprint of a `width` by `height` rectangle of texels in
/// `format` at byte `offset` of a buffer, rows [`PITCH`] bytes apart.
pub(super) fn footprint(
    format: u32,
    (width, height): (usize, usize),
    offset: usize,
) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: offset as u64,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT(format.cast_signed()),
            Width: u32::try_from(width).unwrap(),
            Height: u32::try_from(height).unwrap(),
            Depth: 1,
            RowPitch: u32::try_from(PITCH).unwrap(),
        },
    }
}

/// The host's footprint of plane `index` of the depth copy `copy`, at
/// byte `offset` of a buffer, its rows [`PITCH`] bytes apart, a
/// multiple of the host's own pitch.
fn plane_rows(
    host: &Host,
    copy: &PcTexture,
    index: u32,
    offset: usize,
) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    let shape = unsafe { copy.texture().GetDesc() };
    let mut place = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const shape,
            index,
            1,
            0,
            Some(&raw mut place),
            None,
            None,
            None,
        );
    }
    assert_eq!(
        PITCH % usize::try_from(place.Footprint.RowPitch).unwrap(),
        0
    );
    place.Footprint.RowPitch = u32::try_from(PITCH).unwrap();
    place.Offset = offset as u64;
    place
}

/// Records on `list` a copy between subresource `index` of `texture`, at
/// column and row `at`, and `buffer` at `rows`: into the texture when
/// `into_texture`, else out of it.
pub(super) fn copy_rows(
    list: &HostList,
    (texture, index, at): (&ID3D12Resource, u32, (usize, usize)),
    (buffer, rows): (&ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT),
    into_texture: bool,
) {
    let level = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    let bytes = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: rows,
        },
    };
    let (x, y) = (u32::try_from(at.0).unwrap(), u32::try_from(at.1).unwrap());
    if into_texture {
        unsafe {
            list.list()
                .CopyTextureRegion(&raw const level, x, y, 0, &raw const bytes, None);
        }
    } else {
        unsafe {
            list.list()
                .CopyTextureRegion(&raw const bytes, 0, 0, 0, &raw const level, None);
        }
    }
    drop(ManuallyDrop::into_inner(level.pResource));
    drop(ManuallyDrop::into_inner(bytes.pResource));
}

/// Records on `list` a draw writing the floats of `staging`'s first plane
/// of rows into the depth plane of `depth` through a depth target, its
/// stencil plane untouched: the twins' own pass over a plain 32-bit
/// texture filled here, which is handed back to be kept until the list
/// has run.
fn draw_depth(
    host: &Host,
    list: &mut HostList,
    depth: &Arc<PcTexture>,
    staging: &Buffer,
) -> ID3D12Resource {
    let shape = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: SIZE.0 as u64,
        Height: u32::try_from(SIZE.1).unwrap(),
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(39),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const shape,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &raw mut made,
        )
    };
    assert!(created.is_ok());
    let source = made.unwrap();
    copy_rows(
        list,
        (&source, 0, (0, 0)),
        (&staging.resource, footprint(41, SIZE, 0)),
        true,
    );
    transition(list.list(), &source, COPY_DEST, PIXEL_SHADER_RESOURCE);
    list.want(depth, DEPTH_WRITE);
    assert!(crate::list::twins::draw_plane(
        host.device(),
        list.list(),
        depth.texture(),
        &source
    ));
    source
}

/// Records on `list` the writes into the depth plane's twin `plane`: the
/// twin taken for unordered access, as a title's view of it is, then
/// [`WRITTEN_DEPTH`] copied over the texels [`WRITTEN`] names from the
/// rows of `staging` at byte `offset`; noted written as a bound call's.
fn write_twin(list: &mut HostList, plane: &Arc<PcTexture>, staging: &Buffer, offset: usize) {
    let ((left, top), shape) = WRITTEN;
    list.want(plane, UNORDERED_ACCESS);
    list.want(plane, COPY_DEST);
    let rows = footprint(41, shape, offset);
    copy_rows(
        list,
        (plane.texture(), 0, (left, top)),
        (&staging.resource, rows),
        true,
    );
    list.twins_written();
}

/// The rows of floats of the twin writes.
fn written_rows() -> Vec<u8> {
    rows(WRITTEN.1, |_, _| WRITTEN_DEPTH.to_le_bytes())
}

/// Closes `list` and runs it on `host` behind its lead-in.
pub(super) fn run(host: &Host, mut list: HostList) {
    assert!(list.close().is_ok());
    run_closed(host, list);
}

/// Runs the closed `list` on `host` behind its lead-in.
pub(super) fn run_closed(host: &Host, list: HostList) {
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
}

/// The [`SIZE`] floats in rows of a read-back buffer `back` at byte
/// `offset`.
fn floats(back: &Buffer, offset: usize) -> Vec<f32> {
    let mut read = Vec::with_capacity(SIZE.0 * SIZE.1);
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let at =
                std::ptr::with_exposed_provenance::<[u8; 4]>(back.cpu + offset + y * PITCH + x * 4);
            read.push(f32::from_le_bytes(unsafe { at.read_unaligned() }));
        }
    }
    read
}

/// The [`SIZE`] bytes in rows of a read-back buffer `back` at byte
/// `offset`.
fn bytes(back: &Buffer, offset: usize) -> Vec<u8> {
    let mut read = Vec::with_capacity(SIZE.0 * SIZE.1);
    for y in 0..SIZE.1 {
        let at = std::ptr::with_exposed_provenance::<u8>(back.cpu + offset + y * PITCH);
        read.extend_from_slice(unsafe { std::slice::from_raw_parts(at, SIZE.0) });
    }
    read
}

/// What `texel(x, y)` gives for each texel of [`SIZE`], row by row.
pub(super) fn each<T>(texel: impl Fn(usize, usize) -> T) -> Vec<T> {
    (0..SIZE.1)
        .flat_map(|y| (0..SIZE.0).map(move |x| (x, y)))
        .map(|(x, y)| texel(x, y))
        .collect()
}

/// On the card, as the twins must behave: a 32-bit float depth plane
/// written by a draw, then its twin written in part, then given back,
/// holds the draw's depth around the written texels and what was written
/// in them, bit for bit. The list's first use of the twins after the draw
/// fills both from their planes; its next use of the depth side gives
/// them back at once, so a copy it records after reads the new depth, not
/// the depth before the writes, and the stencil plane keeps its masks
/// through both copies.
#[test]
fn partial_twin_writes_keep_the_drawn_depth() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (texture, copy) = depth_texture(0x7760_0000_0000, 20);
    let plane = copy.plane().cloned().unwrap();
    let staging = staged(
        host,
        &[
            rows(SIZE, |x, y| drawn(x, y).to_le_bytes()),
            rows(SIZE, |x, y| [mask(x, y)]),
            written_rows(),
        ]
        .concat(),
    );
    let back = make(host, Kind::ReadBack, 2 * PLANE as u64).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(&copy, COPY_DEST);
    let masks = plane_rows(host, &copy, 1, PLANE);
    copy_rows(
        &list,
        (copy.texture(), 1, (0, 0)),
        (&staging.resource, masks),
        true,
    );
    let source = draw_depth(host, &mut list, &copy, &staging);
    write_twin(&mut list, &plane, &staging, 2 * PLANE);
    list.want(&copy, COPY_SOURCE);
    let (depth_at, stencil_at) = (
        plane_rows(host, &copy, 0, 0),
        plane_rows(host, &copy, 1, PLANE),
    );
    copy_rows(
        &list,
        (copy.texture(), 0, (0, 0)),
        (&back.resource, depth_at),
        false,
    );
    copy_rows(
        &list,
        (copy.texture(), 1, (0, 0)),
        (&back.resource, stencil_at),
        false,
    );
    list.hold(staging);
    run(host, list);
    drop(source);
    let (read, expected) = (floats(&back, 0), each(given_back));
    for (at, (read, expected)) in read.iter().zip(&expected).enumerate() {
        assert_eq!(
            read.to_bits(),
            expected.to_bits(),
            "depth at {},{}",
            at % SIZE.0,
            at / SIZE.0
        );
    }
    assert_eq!(bytes(&back, PLANE), each(mask));
    assert_eq!(copy.behind(), 0);
    drop((copy, plane));
    release(texture);
}

/// On the card, lists recorded on their own and run in another order: a
/// list recorded after the one that writes the twin but run before it
/// gives nothing back and reads the depth the draw left; the writing
/// list, which took the twin as it found it, has both twins filled from
/// their planes by its lead-in, writes part of the depth plane's twin and
/// gives both back at its close; and a list run after reads the draw's
/// depth around the written texels, what was written in them, and the
/// masks.
#[test]
fn twins_go_back_from_their_writer_alone() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (texture, copy) = depth_texture(0x7761_0000_0000, 20);
    let plane = copy.plane().cloned().unwrap();
    let drawing = staged(
        host,
        &[
            rows(SIZE, |x, y| drawn(x, y).to_le_bytes()),
            rows(SIZE, |x, y| [mask(x, y)]),
        ]
        .concat(),
    );
    let mut first = HostList::fresh(host).unwrap();
    first.want(&copy, COPY_DEST);
    let masks = plane_rows(host, &copy, 1, PLANE);
    copy_rows(
        &first,
        (copy.texture(), 1, (0, 0)),
        (&drawing.resource, masks),
        true,
    );
    let source = draw_depth(host, &mut first, &copy, &drawing);
    first.hold(drawing);
    run(host, first);
    drop(source);
    let parts = staged(host, &written_rows());
    let mut writer = HostList::fresh(host).unwrap();
    write_twin(&mut writer, &plane, &parts, 0);
    writer.hold(parts);
    assert!(writer.close().is_ok());
    let early = make(host, Kind::ReadBack, PLANE as u64).unwrap();
    let mut reader = HostList::fresh(host).unwrap();
    reader.want(&copy, COPY_SOURCE);
    let depth_at = plane_rows(host, &copy, 0, 0);
    copy_rows(
        &reader,
        (copy.texture(), 0, (0, 0)),
        (&early.resource, depth_at),
        false,
    );
    run(host, reader);
    run_closed(host, writer);
    let late = make(host, Kind::ReadBack, 2 * PLANE as u64).unwrap();
    let mut after = HostList::fresh(host).unwrap();
    after.want(&copy, COPY_SOURCE);
    let stencil_at = plane_rows(host, &copy, 1, PLANE);
    copy_rows(
        &after,
        (copy.texture(), 0, (0, 0)),
        (&late.resource, depth_at),
        false,
    );
    copy_rows(
        &after,
        (copy.texture(), 1, (0, 0)),
        (&late.resource, stencil_at),
        false,
    );
    run(host, after);
    let bits = |read: Vec<f32>| read.into_iter().map(f32::to_bits).collect::<Vec<_>>();
    assert_eq!(bits(floats(&early, 0)), bits(each(drawn)));
    assert_eq!(bits(floats(&late, 0)), bits(each(given_back)));
    assert_eq!(bytes(&late, PLANE), each(mask));
    assert_eq!(copy.behind(), 0);
    drop((copy, plane));
    release(texture);
}

/// On the card, for a 24-bit depth plane, which no copy reaches: what a
/// list writes into the depth plane's twin is drawn into the plane by the
/// pass at the list's close, each float a whole 24-bit step, and what it
/// writes into the stencil plane's twin is copied into that plane through
/// the buffer: both read back as written.
#[test]
fn a_24_bit_depth_plane_is_drawn_from_its_twin() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (texture, copy) = depth_texture(0x7762_0000_0000, 45);
    let stencil = copy.twin().cloned().unwrap();
    let plane = copy.plane().cloned().unwrap();
    assert_eq!((stencil.format(), plane.format()), (60, 39));
    let step = |x: usize, y: usize| u32::try_from(y * SIZE.0 + x + 1).unwrap();
    let depth = |x: usize, y: usize| f32::from(u16::try_from(step(x, y)).unwrap()) / 16_777_215.0;
    let staging = staged(
        host,
        &[
            rows(SIZE, |x, y| depth(x, y).to_le_bytes()),
            rows(SIZE, |x, y| [mask(x, y)]),
        ]
        .concat(),
    );
    let mut list = HostList::fresh(host).unwrap();
    list.want(&plane, COPY_DEST);
    copy_rows(
        &list,
        (plane.texture(), 0, (0, 0)),
        (&staging.resource, footprint(41, SIZE, 0)),
        true,
    );
    list.want(&stencil, COPY_DEST);
    let masks = footprint(62, SIZE, PLANE);
    copy_rows(
        &list,
        (stencil.texture(), 0, (0, 0)),
        (&staging.resource, masks),
        true,
    );
    list.twins_written();
    list.hold(staging);
    run(host, list);
    let back = make(host, Kind::ReadBack, 2 * PLANE as u64).unwrap();
    let mut reader = HostList::fresh(host).unwrap();
    reader.want(&copy, COPY_SOURCE);
    let (depth_at, stencil_at) = (
        plane_rows(host, &copy, 0, 0),
        plane_rows(host, &copy, 1, PLANE),
    );
    copy_rows(
        &reader,
        (copy.texture(), 0, (0, 0)),
        (&back.resource, depth_at),
        false,
    );
    copy_rows(
        &reader,
        (copy.texture(), 1, (0, 0)),
        (&back.resource, stencil_at),
        false,
    );
    run(host, reader);
    let steps: Vec<u32> = floats(&back, 0)
        .into_iter()
        .map(|read| read.to_bits() & 0x00FF_FFFF)
        .collect();
    assert_eq!(steps, each(step));
    assert_eq!(bytes(&back, PLANE), each(mask));
    drop((copy, stencil, plane));
    release(texture);
}

/// Records on `list` the copy of `staging`'s two planes of rows into the
/// depth plane's twin `plane` and the stencil plane's twin `stencil`, each
/// moved to copy-dest first, as shaders writing them would leave them.
fn write_twins(
    list: &mut HostList,
    (plane, stencil): (&Arc<PcTexture>, &Arc<PcTexture>),
    staging: &Buffer,
) {
    list.want(plane, COPY_DEST);
    copy_rows(
        list,
        (plane.texture(), 0, (0, 0)),
        (&staging.resource, footprint(41, SIZE, 0)),
        true,
    );
    list.want(stencil, COPY_DEST);
    copy_rows(
        list,
        (stencil.texture(), 0, (0, 0)),
        (&staging.resource, footprint(62, SIZE, PLANE)),
        true,
    );
}

/// On the card with the title's barriers passed with their layouts, for a
/// 24-bit depth plane with a stencil plane: the title's barrier taking the
/// texture into unordered access, what is then written into the depth
/// plane's twin and the stencil plane's twin, as shaders would, reaches the
/// planes at the title's barrier taking it out to depth read, the depth
/// plane drawn by the pass with the copy taken to depth write and back, the
/// stencil plane through the buffer; both read back as written through a
/// copy-source bracket, the copy left in depth read, and the debug layer,
/// when it is on, says nothing.
#[test]
fn laid_24_bit_planes_come_back_at_the_title_s_barrier() {
    use std::sync::atomic::Ordering;

    use crate::list::barrier::laid::{self, ACCESS_COPY_SOURCE};
    use crate::list::barrier::layouts::{
        COMMON, DEPTH_STENCIL_READ, UNORDERED_ACCESS as LAID_UNORDERED, WHOLE,
    };
    use crate::list::barrier::scopes::{LAYOUTS, TESTED, TitleTexture};

    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    TESTED.store(LAYOUTS, Ordering::Relaxed);
    let (texture, copy) = depth_texture(0x7762_0010_0000, 45);
    assert!(copy.laid().is_some());
    let stencil = copy.twin().cloned().unwrap();
    let plane = copy.plane().cloned().unwrap();
    let step = |x: usize, y: usize| u32::try_from(y * SIZE.0 + x + 1).unwrap();
    let depth = |x: usize, y: usize| f32::from(u16::try_from(step(x, y)).unwrap()) / 16_777_215.0;
    let staging = staged(
        host,
        &[
            rows(SIZE, |x, y| depth(x, y).to_le_bytes()),
            rows(SIZE, |x, y| [mask(x, y)]),
        ]
        .concat(),
    );
    let resource = texture.expose_provenance();
    let entry = |sync: [u32; 2], access: [u32; 2], layout: [u32; 2]| TitleTexture {
        sync,
        access,
        layout,
        resource,
        range: WHOLE,
        flags: 0,
        pad: 0,
    };
    let mut list = HostList::fresh(host).unwrap();
    let into = entry([0x1, 0x80], [0, 0x10], [COMMON, LAID_UNORDERED]);
    unsafe { laid::record(&mut list, &[], &[into]) };
    write_twins(&mut list, (&plane, &stencil), &staging);
    let out = entry(
        [0x80, 0x20],
        [0x10, 0x40],
        [LAID_UNORDERED, DEPTH_STENCIL_READ],
    );
    unsafe { laid::record(&mut list, &[], &[out]) };
    let back = make(host, Kind::ReadBack, 2 * PLANE as u64).unwrap();
    let [there, again] =
        laid::around(&copy, WHOLE, DEPTH_STENCIL_READ, ACCESS_COPY_SOURCE).unwrap();
    laid::record_textures(list.list(), &[there]);
    let (depth_at, stencil_at) = (
        plane_rows(host, &copy, 0, 0),
        plane_rows(host, &copy, 1, PLANE),
    );
    copy_rows(
        &list,
        (copy.texture(), 0, (0, 0)),
        (&back.resource, depth_at),
        false,
    );
    copy_rows(
        &list,
        (copy.texture(), 1, (0, 0)),
        (&back.resource, stencil_at),
        false,
    );
    laid::record_textures(list.list(), &[again]);
    list.hold(staging);
    run(host, list);
    let steps: Vec<u32> = floats(&back, 0)
        .into_iter()
        .map(|read| read.to_bits() & 0x00FF_FFFF)
        .collect();
    assert_eq!(steps, each(step));
    assert_eq!(bytes(&back, PLANE), each(mask));
    let kept = copy
        .laid()
        .unwrap()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .layout_of(WHOLE);
    assert_eq!(kept, Some(DEPTH_STENCIL_READ));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop((copy, stencil, plane));
    release(texture);
}
