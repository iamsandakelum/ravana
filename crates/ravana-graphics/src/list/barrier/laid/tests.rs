//! The title's barriers passed whole.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::Counted;
use super::own::Own;
use super::{
    ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_UNORDERED, around, copies_seen, holds, record,
    record_textures, transitions, twin_crossing,
};
use crate::list::barrier::layouts::{
    COMMON, COPY_DEST, DEPTH_STENCIL_READ, DEPTH_STENCIL_WRITE, DIRECT_GENERIC_READ,
    DIRECT_UNORDERED_ACCESS, GENERIC_READ, RENDER_TARGET, SHADER_RESOURCE, UNDEFINED,
    UNORDERED_ACCESS, WHOLE,
};
use crate::list::barrier::scopes::{LAYOUTS, TESTED, TitleTexture};
use crate::list::barrier::{TRANSITION, TitleBarrier};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::factory::{Kind, make};
use crate::object::S_OK;
use crate::resource::copies::{Ask, PcTexture, copy_of};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// An entry takes a depth texture into unordered access from a layout with
/// texels, or out of it into one, a compute queue's unordered access as
/// the general one; none within or outside it, or from or to no layout.
#[test]
fn entries_cross_into_and_out_of_unordered_access() {
    assert_eq!(
        twin_crossing(DEPTH_STENCIL_WRITE, UNORDERED_ACCESS),
        Some(true)
    );
    assert_eq!(
        twin_crossing(UNORDERED_ACCESS, DEPTH_STENCIL_READ),
        Some(false)
    );
    assert_eq!(
        twin_crossing(DIRECT_UNORDERED_ACCESS, SHADER_RESOURCE),
        Some(false)
    );
    assert_eq!(twin_crossing(26, UNORDERED_ACCESS), None);
    assert_eq!(twin_crossing(UNDEFINED, UNORDERED_ACCESS), None);
    assert_eq!(twin_crossing(UNORDERED_ACCESS, UNDEFINED), None);
    assert_eq!(twin_crossing(COMMON, DEPTH_STENCIL_WRITE), None);
}

/// An entry with a stage or access outside the title's mappings takes
/// every stage and any access, no stage and no access on a side of no
/// layout; one within them stands as it is.
#[test]
fn unknown_scopes_take_every_stage() {
    let known = entry(
        0,
        [0x40, 0x10],
        [0x8, 0x80],
        [RENDER_TARGET, SHADER_RESOURCE],
    );
    let kept = super::known_or_any(&known);
    assert_eq!((kept.sync, kept.access), (known.sync, known.access));
    let odd = entry(0, [0x40, 0x4000], [0x8, 0x80], [UNDEFINED, SHADER_RESOURCE]);
    let taken = super::known_or_any(&odd);
    assert_eq!((taken.sync, taken.access), ([0, 0x1], [0x8000_0000, 0]));
    assert_eq!(taken.layout, odd.layout);
    let unknowns = super::UNKNOWNS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .clone();
    assert!(
        unknowns.len() == super::FIRST_NOTES
            || unknowns.contains(&[0x40, 0x4000, 0x8, 0x80, UNDEFINED, SHADER_RESOURCE])
    );
}

/// First notes are kept once each while there is room and told as they
/// come, what was told never again.
#[test]
fn first_notes_are_told_as_they_come() {
    let firsts: super::Firsts<u32> = std::sync::Mutex::new((Vec::new(), 0));
    super::note(&firsts, || 1);
    super::note(&firsts, || 1);
    super::note(&firsts, || 2);
    assert_eq!(super::untold(&firsts, u32::to_string), ["1", "2"]);
    assert_eq!(super::untold(&firsts, u32::to_string), Vec::<String>::new());
    for value in 3..40 {
        super::note(&firsts, || value);
    }
    assert_eq!(
        super::untold(&firsts, u32::to_string).len(),
        super::FIRST_NOTES - 2
    );
}

/// A legacy state for a laid copy in a direct queue's layout, or with its
/// subresources apart, is near and noted; one in a general layout is not.
#[test]
fn direct_queue_layouts_have_near_states() {
    super::near_state(Some(SHADER_RESOURCE));
    super::near_state(Some(21));
    super::near_state(None);
    let seen = super::NEAR_SEEN.load(Ordering::Relaxed);
    assert_ne!(seen & (1 << 21), 0);
    assert_ne!(seen & (1 << 31), 0);
    assert_eq!(seen & (1 << SHADER_RESOURCE), 0);
}

/// Unordered writes of Ravana's own are held in the unordered layouts and
/// the direct queue's common one; its other uses as the layouts say.
#[test]
fn own_uses_are_held() {
    assert!(holds(UNORDERED_ACCESS, ACCESS_UNORDERED));
    assert!(holds(18, ACCESS_UNORDERED) && holds(DIRECT_UNORDERED_ACCESS, ACCESS_UNORDERED));
    assert!(!holds(COMMON, ACCESS_UNORDERED));
    assert!(holds(COMMON, ACCESS_COPY_DEST) && !holds(SHADER_RESOURCE, ACCESS_COPY_SOURCE));
}

/// A title texture of 64 by 32 texels of `format` with `flags`, made at
/// `address` in the barrier layout `layout`.
fn title_texture(address: u64, format: u32, flags: u32, layout: u32) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        flags,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            layout,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// Releases the title object at `object`, its last reference.
fn release_last(object: *mut c_void) {
    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { crate::tests::method(object, 0x10) };
    assert_eq!(unsafe { release(object) }, 0);
}

/// The place of the first level of a 64 by 32 texture of four-byte texels
/// of `format` in `buffer`, at a 256-byte pitch.
fn rows_of(buffer: &ID3D12Resource, format: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(format.cast_signed()),
                    Width: 64,
                    Height: 32,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
        },
    }
}

/// The first subresource of `texture`.
fn first_of(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Records on `list` the copy of `from` into `to`, the two let go after.
fn copy_between(
    list: &HostList,
    to: D3D12_TEXTURE_COPY_LOCATION,
    from: D3D12_TEXTURE_COPY_LOCATION,
) {
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const to, 0, 0, 0, &raw const from, None);
    }
    drop(ManuallyDrop::into_inner(to.pResource));
    drop(ManuallyDrop::into_inner(from.pResource));
}

/// Closes `list` and runs it alone on `host`, its laid copies taking the
/// layouts its title barriers leave them in.
fn run_alone(host: &crate::host::Host, mut list: HostList) {
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// The bytes of the 64 by 32 texels at a 256-byte pitch `buffer` holds.
fn landed(buffer: &crate::memory::factory::Buffer) -> Vec<u8> {
    let read = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    unsafe { std::slice::from_raw_parts(read, 256 * 32) }.to_vec()
}

/// A title entry of the whole texture `resource` from `layout[0]` to
/// `layout[1]`, with the title's syncs and accesses.
const fn entry(
    resource: usize,
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
) -> TitleTexture {
    TitleTexture {
        sync,
        access,
        layout,
        resource,
        range: WHOLE,
        flags: 0,
        pad: 0,
    }
}

/// The layout every subresource of the laid copy `copy` is in.
fn kept_layout(copy: &PcTexture) -> Option<u32> {
    copy.laid()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .layout_of(WHOLE)
}

/// On the card with the title's barriers passed with their layouts: a
/// render target's copy is made in the render-target layout it was made
/// in; bytes uploaded into it between barriers taking it to copy-dest and
/// back; the title's entry from render target to shader resource, generic
/// read on the PC holding copies' reads, lets it be copied out with no
/// barrier of Ravana's; after the submission the copy is in generic read.
/// A legacy transition of the title's then takes it back to render target,
/// a second upload and entry run the same way, and the bytes come out each
/// time as they went in, the debug layer, when it is on, saying nothing.
#[test]
fn targets_take_the_title_s_layouts() {
    let _turn = crate::tests::host::CARD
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
    let target = title_texture(0x7721_0000_0000, 28, 0x1, RENDER_TARGET);
    let (copy, _) = unsafe { copy_of(target.expose_provenance(), Ask::Make) }.unwrap();
    assert_eq!(kept_layout(&copy), Some(RENDER_TARGET));
    let read = entry(
        target.expose_provenance(),
        [0x40, 0x10],
        [0x8, 0x80],
        [RENDER_TARGET, SHADER_RESOURCE],
    );
    for (round, fill) in [(0_u8, 0x35_u8), (1, 0xC6)] {
        let bytes: Vec<u8> = (0..256 * 32_u32)
            .map(|at| u8::try_from(at % 251).unwrap() ^ fill)
            .collect();
        let upload = make(host, Kind::Upload, 256 * 32).unwrap();
        assert!(ravana_sys::safe::write(upload.cpu, &bytes));
        let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
        let mut list = HostList::fresh(host).unwrap();
        if round == 1 {
            let again = TitleBarrier {
                kind: TRANSITION,
                flags: 0,
                resource: target.expose_provenance(),
                after: 0xFFFF_FFFF | 0xC0_usize << 32,
                rest: 0x4,
            };
            unsafe { transitions(&mut list, &[again]) };
        }
        let [there, back_again] = around(&copy, WHOLE, RENDER_TARGET, ACCESS_COPY_DEST).unwrap();
        record_textures(list.list(), &[there]);
        copy_between(
            &list,
            first_of(copy.texture()),
            rows_of(&upload.resource, 28),
        );
        record_textures(list.list(), &[back_again]);
        unsafe { record(&mut list, &[], &[read]) };
        copy_between(&list, rows_of(&back.resource, 28), first_of(copy.texture()));
        run_alone(host, list);
        assert_eq!(landed(&back), bytes);
        assert_eq!(kept_layout(&copy), Some(GENERIC_READ));
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    release_last(target);
}

/// On the card with the title's barriers passed with their layouts: a
/// depth texture shaders also write gets a colour twin, its copy made in
/// the depth-write layout; texels uploaded into it, the title's entry
/// taking it into unordered access gives the twin those texels, the twin
/// is written anew as the shaders would, and the entry taking it out to
/// depth read gives the depth copy the twin's texels, which come out
/// through a copy-source bracket; the copy ends in depth read, the twin
/// back in unordered access, and the debug layer, when it is on, says
/// nothing.
#[test]
fn depth_twins_follow_unordered_access() {
    let _turn = crate::tests::host::CARD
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
    let depth = title_texture(0x7721_0010_0000, 40, 0x2 | 0x4, DEPTH_STENCIL_WRITE);
    let (copy, _) = unsafe { copy_of(depth.expose_provenance(), Ask::Make) }.unwrap();
    let Some(twin) = copy.twin().cloned() else {
        TESTED.store(0, Ordering::Relaxed);
        drop(copy);
        release_last(depth);
        return;
    };
    assert_eq!(kept_layout(&copy), Some(DEPTH_STENCIL_WRITE));
    let first: Vec<u8> = (0..64 * 32_u32)
        .flat_map(|at| (f32::from(u16::try_from(at % 997).unwrap()) / 997.0).to_le_bytes())
        .collect();
    let written: Vec<u8> = (0..64 * 32_u32)
        .flat_map(|at| (f32::from(u16::try_from(at % 509).unwrap()) / 509.0).to_le_bytes())
        .collect();
    let uploads = [first, written.clone()].map(|bytes| {
        let upload = make(host, Kind::Upload, 256 * 32).unwrap();
        assert!(ravana_sys::safe::write(upload.cpu, &bytes));
        upload
    });
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    let [there, again] = around(&copy, WHOLE, DEPTH_STENCIL_WRITE, ACCESS_COPY_DEST).unwrap();
    record_textures(list.list(), &[there]);
    copy_between(
        &list,
        first_of(copy.texture()),
        rows_of(&uploads[0].resource, 41),
    );
    record_textures(list.list(), &[again]);
    let resource = depth.expose_provenance();
    let into = entry(
        resource,
        [0x20, 0x80],
        [0x20, 0x10],
        [DEPTH_STENCIL_WRITE, UNORDERED_ACCESS],
    );
    unsafe { record(&mut list, &[], &[into]) };
    list.want(&twin, 0x400);
    copy_between(
        &list,
        first_of(twin.texture()),
        rows_of(&uploads[1].resource, 41),
    );
    list.want(&twin, 0x8);
    let out = entry(
        resource,
        [0x80, 0x20],
        [0x10, 0x40],
        [UNORDERED_ACCESS, DEPTH_STENCIL_READ],
    );
    unsafe { record(&mut list, &[], &[out]) };
    let [there, again] = around(&copy, WHOLE, DEPTH_STENCIL_READ, ACCESS_COPY_SOURCE).unwrap();
    record_textures(list.list(), &[there]);
    copy_between(&list, rows_of(&back.resource, 41), first_of(copy.texture()));
    record_textures(list.list(), &[again]);
    run_alone(host, list);
    assert_eq!(landed(&back), written);
    assert_eq!(kept_layout(&copy), Some(DEPTH_STENCIL_READ));
    assert_eq!(twin.state(), 0x8);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop((copy, twin));
    release_last(depth);
}

/// On the card with the title's barriers passed with their layouts: a
/// texture the title only fills gets a copy in the common layout, which
/// no barrier moves; bytes copied into it are seen by a copy out after
/// the lead-in's global barrier, the title's entries for it given as
/// global barriers between, and the debug layer, when it is on, says
/// nothing.
#[test]
fn filled_textures_stay_common() {
    let _turn = crate::tests::host::CARD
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
    let filled = title_texture(0x7721_0020_0000, 28, 0, COPY_DEST);
    let (copy, _) = unsafe { copy_of(filled.expose_provenance(), Ask::Make) }.unwrap();
    assert!(copy.by_title() && copy.laid().is_none());
    let bytes: Vec<u8> = (0..256 * 32_u32)
        .map(|at| u8::try_from(at % 241).unwrap())
        .collect();
    let upload = make(host, Kind::Upload, 256 * 32).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, &bytes));
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    copy_between(
        &list,
        first_of(copy.texture()),
        rows_of(&upload.resource, 28),
    );
    copies_seen(list.list());
    let read = entry(
        filled.expose_provenance(),
        [0x200, 0x10],
        [0x400, 0x80],
        [COPY_DEST, SHADER_RESOURCE],
    );
    unsafe { record(&mut list, &[], &[read]) };
    list.want(&copy, 0x800);
    copy_between(&list, rows_of(&back.resource, 28), first_of(copy.texture()));
    run_alone(host, list);
    assert_eq!(landed(&back), bytes);
    assert_eq!(copy.state(), 0);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    release_last(filled);
}

/// On the card with the title's barriers passed with their layouts:
/// Ravana's own work in a title list takes a laid copy from the layout it
/// has there to one holding its use and back: bytes uploaded into a render
/// target's copy through copy-dest from the render-target layout the lists
/// before left it in, then, after the title's entry to shader resource,
/// copied out from the common layout taken from generic read, the layout
/// the list's own entry left; the bytes come out as they went in, the copy
/// ends in generic read and the debug layer, when it is on, says nothing.
#[test]
fn own_work_takes_laid_copies_and_gives_them_back() {
    let _turn = crate::tests::host::CARD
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
    let target = title_texture(0x7721_0030_0000, 28, 0x1, RENDER_TARGET);
    let (copy, _) = unsafe { copy_of(target.expose_provenance(), Ask::Make) }.unwrap();
    let bytes: Vec<u8> = (0..256 * 32_u32)
        .map(|at| u8::try_from(at % 239).unwrap() ^ 0x5A)
        .collect();
    let upload = make(host, Kind::Upload, 256 * 32).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, &bytes));
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.use_laid(&copy, ACCESS_COPY_DEST, Own::Upscale);
    copy_between(
        &list,
        first_of(copy.texture()),
        rows_of(&upload.resource, 28),
    );
    list.hand_back();
    let read = entry(
        target.expose_provenance(),
        [0x40, 0x10],
        [0x8, 0x80],
        [RENDER_TARGET, SHADER_RESOURCE],
    );
    unsafe { record(&mut list, &[], &[read]) };
    list.use_laid(&copy, super::ACCESS_ANY, Own::Upscale);
    copy_between(&list, rows_of(&back.resource, 28), first_of(copy.texture()));
    list.hand_back();
    run_alone(host, list);
    assert_eq!(landed(&back), bytes);
    assert_eq!(kept_layout(&copy), Some(GENERIC_READ));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    release_last(target);
}

/// The disagreements, moves led in, moves returned, barriers told and
/// moves led to where the title's barriers state counted since the meter
/// last spoke.
fn fixes() -> [u64; 5] {
    [
        Counted::Disagreed,
        Counted::LedIn,
        Counted::Returned,
        Counted::Told,
        Counted::Stated,
    ]
    .map(|what| super::COUNTS[what as usize].load(Ordering::Relaxed))
}

/// What `fixes` counted from `before` to now.
fn fixed_since(before: [u64; 5]) -> [u64; 5] {
    let now = fixes();
    std::array::from_fn(|at| now[at] - before[at])
}

/// Closes `lists` and runs them in one submission, in that order.
fn run_in_order(host: &crate::host::Host, lists: Vec<HostList>) {
    let sides: Vec<Side> = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    let order = (0..sides.len()).collect();
    Run { sides, order }.run(host);
}

/// A title entry of the whole texture `resource` from `layout[0]` to
/// `layout[1]`, every stage and any access on both sides.
const fn anywhere(resource: usize, layout: [u32; 2]) -> TitleTexture {
    entry(resource, [0x1, 0x1], [0, 0], layout)
}

/// Whether the laid copy `copy` is where the title last stated it.
fn where_stated(copy: &PcTexture) -> bool {
    copy.laid()
        .is_some_and(|kept| !kept.lock().unwrap_or_else(PoisonError::into_inner).astray())
}

/// Records list B: the upscaler's own work on `copy`, any access, writing
/// the bytes of `upload` into it, and, when `after` is given, the title's
/// barrier taking it on from `after[0]` to `after[1]`.
fn upscaler_list(
    host: &crate::host::Host,
    copy: &std::sync::Arc<PcTexture>,
    upload: &crate::memory::factory::Buffer,
    after: Option<(usize, [u32; 2])>,
) -> HostList {
    let mut list = HostList::fresh(host).unwrap();
    list.use_laid(copy, super::ACCESS_ANY, Own::Upscale);
    copy_between(
        &list,
        first_of(copy.texture()),
        rows_of(&upload.resource, 28),
    );
    list.hand_back();
    if let Some((resource, layout)) = after {
        unsafe { record(&mut list, &[], &[anywhere(resource, layout)]) };
    }
    list
}

/// The bytes of the first level of `copy`, copied out by work of Ravana's
/// own in a list of its own.
fn read_out(host: &crate::host::Host, copy: &std::sync::Arc<PcTexture>) -> Vec<u8> {
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.use_laid(copy, ACCESS_COPY_SOURCE, Own::Item);
    copy_between(&list, rows_of(&back.resource, 28), first_of(copy.texture()));
    list.hand_back();
    run_alone(host, list);
    landed(&back)
}

/// On the card with the title's barriers passed with their layouts, the
/// shapes the first run of level 2 found on the targets the game's
/// upscaler writes, render targets written through unordered views: list
/// B, holding the upscaler's own work and the title's barrier from
/// unordered access after it, was recorded before list A ahead of it,
/// which takes the copy into unordered access, so its work took the copy
/// to be where the title left it a frame before, generic read or render
/// target. Its bracket stated that layout with the copy in unordered
/// access, and the title's barrier stated unordered access with the copy
/// back in the old layout: stated 1 was 3 and stated 3 was 1, stated 2
/// was 3 and stated 3 was 2. Now B's lead-in takes the copy to the layout
/// B took it in and the title's barrier is told where it is: nothing
/// disagrees, one move is led in and one barrier told, the bytes the work
/// wrote come out as written and the copy ends where the title's barrier
/// put it. Recorded in the order they run, B takes the copy where A's
/// barrier leaves it and needs neither. The debug layer, when it is on,
/// says nothing.
#[test]
fn upscaler_outputs_are_led_in_and_told() {
    let _turn = crate::tests::host::CARD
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
    let rounds = [
        (GENERIC_READ, false, [0, 1, 0, 1, 0]),
        (RENDER_TARGET, false, [0, 1, 0, 1, 0]),
        (GENERIC_READ, true, [0, 0, 0, 0, 0]),
    ];
    for (round, (stale, in_order, wanted)) in (0_u64..).zip(rounds) {
        let target = title_texture(
            0x7721_0040_0000 + round * 0x10_0000,
            28,
            0x1 | 0x4,
            RENDER_TARGET,
        );
        let resource = target.expose_provenance();
        let (copy, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
        if stale != RENDER_TARGET {
            let mut first = HostList::fresh(host).unwrap();
            unsafe {
                record(
                    &mut first,
                    &[],
                    &[anywhere(resource, [RENDER_TARGET, stale])],
                );
            };
            run_alone(host, first);
        }
        let bytes: Vec<u8> = (0..256 * 32_u32)
            .map(|at| u8::try_from(at % 233).unwrap() ^ u8::try_from(round).unwrap())
            .collect();
        let upload = make(host, Kind::Upload, 256 * 32).unwrap();
        assert!(ravana_sys::safe::write(upload.cpu, &bytes));
        let before = fixes();
        let into = |list: &mut HostList| unsafe {
            record(list, &[], &[anywhere(resource, [stale, UNORDERED_ACCESS])]);
        };
        let back = Some((resource, [UNORDERED_ACCESS, stale]));
        let lists = if in_order {
            let mut ahead = HostList::fresh(host).unwrap();
            into(&mut ahead);
            let work = upscaler_list(host, &copy, &upload, back);
            vec![ahead, work]
        } else {
            let work = upscaler_list(host, &copy, &upload, back);
            let mut ahead = HostList::fresh(host).unwrap();
            into(&mut ahead);
            vec![ahead, work]
        };
        run_in_order(host, lists);
        assert_eq!(fixed_since(before), wanted, "round {round}");
        assert_eq!(kept_layout(&copy), Some(stale));
        assert!(where_stated(&copy));
        assert_eq!(read_out(host, &copy), bytes);
        drop(copy);
        release_last(target);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
}

/// As [`upscaler_outputs_are_led_in_and_told`], with the title's barrier
/// from unordered access in a list C after B rather than in B: B leaves
/// the copy in the layout it took it in, elsewhere than A's barrier left
/// it, and C's lead-in takes it back there, so C's barrier finds it where
/// it states: one move led in, one returned, nothing told or disagreeing.
#[test]
fn upscaler_outputs_left_elsewhere_are_returned() {
    let _turn = crate::tests::host::CARD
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
    let target = title_texture(0x7721_0080_0000, 28, 0x1 | 0x4, RENDER_TARGET);
    let resource = target.expose_provenance();
    let (copy, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    let mut first = HostList::fresh(host).unwrap();
    unsafe {
        record(
            &mut first,
            &[],
            &[anywhere(resource, [RENDER_TARGET, GENERIC_READ])],
        );
    };
    run_alone(host, first);
    let bytes: Vec<u8> = (0..256 * 32_u32)
        .map(|at| u8::try_from(at % 229).unwrap() ^ 0x3C)
        .collect();
    let upload = make(host, Kind::Upload, 256 * 32).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, &bytes));
    let before = fixes();
    let work = upscaler_list(host, &copy, &upload, None);
    let mut ahead = HostList::fresh(host).unwrap();
    unsafe {
        record(
            &mut ahead,
            &[],
            &[anywhere(resource, [GENERIC_READ, UNORDERED_ACCESS])],
        );
    };
    let mut later = HostList::fresh(host).unwrap();
    unsafe {
        record(
            &mut later,
            &[],
            &[anywhere(resource, [UNORDERED_ACCESS, GENERIC_READ])],
        );
    };
    run_in_order(host, vec![ahead, work]);
    assert!(!where_stated(&copy));
    run_alone(host, later);
    assert_eq!(fixed_since(before), [0, 1, 1, 0, 0]);
    assert_eq!(kept_layout(&copy), Some(GENERIC_READ));
    assert!(where_stated(&copy));
    assert_eq!(read_out(host, &copy), bytes);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    release_last(target);
}

/// On the card with the title's barriers passed with their layouts, the
/// shapes the first run of level 2 found on the scene's depth, a depth
/// texture with a stencil plane the upscaler reads: list B, holding the
/// upscaler's own work and the title's barrier after it, recorded before
/// list A ahead of it, took the depth where the title left it earlier,
/// generic read where A takes it from there to the direct queue's generic
/// read, or depth write where A takes it to generic read. Its bracket
/// stated 1 was 19 and the title's barrier 19 was 1; or 4 was 1, then 1
/// was 4. Now B's lead-in takes the depth to the layout B took it in and
/// the title's barrier is told where it is: nothing disagrees, one move is
/// led in and one barrier told, and the depth ends in depth write, where
/// the title's barrier put it. The debug layer, when it is on, says
/// nothing.
#[test]
fn upscaler_depths_are_led_in_and_told() {
    let _turn = crate::tests::host::CARD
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
    let rounds = [
        (GENERIC_READ, DIRECT_GENERIC_READ),
        (DEPTH_STENCIL_WRITE, GENERIC_READ),
    ];
    for (round, (stale, now)) in (0_u64..).zip(rounds) {
        let depth = title_texture(
            0x7721_00C0_0000 + round * 0x10_0000,
            19,
            0x2,
            DEPTH_STENCIL_WRITE,
        );
        let resource = depth.expose_provenance();
        let (copy, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
        assert_eq!(kept_layout(&copy), Some(DEPTH_STENCIL_WRITE));
        if stale != DEPTH_STENCIL_WRITE {
            let mut first = HostList::fresh(host).unwrap();
            unsafe {
                record(
                    &mut first,
                    &[],
                    &[anywhere(resource, [DEPTH_STENCIL_WRITE, stale])],
                );
            };
            run_alone(host, first);
        }
        let before = fixes();
        let mut work = HostList::fresh(host).unwrap();
        work.use_laid(&copy, super::ACCESS_ANY, Own::Upscale);
        work.hand_back();
        unsafe {
            record(
                &mut work,
                &[],
                &[anywhere(resource, [now, DEPTH_STENCIL_WRITE])],
            );
        };
        let mut ahead = HostList::fresh(host).unwrap();
        unsafe { record(&mut ahead, &[], &[anywhere(resource, [stale, now])]) };
        run_in_order(host, vec![ahead, work]);
        assert_eq!(fixed_since(before), [0, 1, 0, 1, 0], "round {round}");
        assert_eq!(kept_layout(&copy), Some(DEPTH_STENCIL_WRITE));
        assert!(where_stated(&copy));
        drop(copy);
        release_last(depth);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
}

/// On the card with the title's barriers passed with their layouts, the
/// shape a session found on the scene's depth, a depth texture with a
/// stencil plane: the title's barriers take it from depth write to generic
/// read, then on to the direct queue's generic read, and a later barrier
/// of the title's states it in generic read again, stated 1 was 19, left
/// by the title. That list's lead-in takes the depth to generic read
/// first, so the barrier finds it where it states: one move led to the
/// stated layout, nothing disagreeing, and the depth ends in depth write,
/// where that barrier put it and the title stated it. A barrier stating
/// where the title left it leads nothing. The debug layer, when it is on,
/// says nothing.
#[test]
fn title_barriers_stating_elsewhere_are_led_there() {
    let _turn = crate::tests::host::CARD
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
    let depth = title_texture(0x7721_0100_0000, 19, 0x2, DEPTH_STENCIL_WRITE);
    let resource = depth.expose_provenance();
    let (copy, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    for layout in [
        [DEPTH_STENCIL_WRITE, GENERIC_READ],
        [GENERIC_READ, DIRECT_GENERIC_READ],
    ] {
        let mut list = HostList::fresh(host).unwrap();
        unsafe { record(&mut list, &[], &[anywhere(resource, layout)]) };
        run_alone(host, list);
    }
    assert_eq!(kept_layout(&copy), Some(DIRECT_GENERIC_READ));
    let before = fixes();
    let mut stating = HostList::fresh(host).unwrap();
    unsafe {
        record(
            &mut stating,
            &[],
            &[anywhere(resource, [GENERIC_READ, DEPTH_STENCIL_WRITE])],
        );
    };
    run_alone(host, stating);
    assert_eq!(fixed_since(before), [0, 0, 0, 0, 1]);
    assert!(
        super::STATED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .iter()
            .any(|note| note.0 == 19 && note.5 == [DIRECT_GENERIC_READ, GENERIC_READ])
    );
    assert_eq!(kept_layout(&copy), Some(DEPTH_STENCIL_WRITE));
    assert!(where_stated(&copy));
    let before = fixes();
    let mut agreeing = HostList::fresh(host).unwrap();
    unsafe {
        record(
            &mut agreeing,
            &[],
            &[anywhere(resource, [DEPTH_STENCIL_WRITE, GENERIC_READ])],
        );
    };
    run_alone(host, agreeing);
    assert_eq!(fixed_since(before), [0, 0, 0, 0, 0]);
    assert_eq!(kept_layout(&copy), Some(GENERIC_READ));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    release_last(depth);
}
