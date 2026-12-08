//! Spec 06 3.19 at its plainest: bake draws known by their shaders or
//! shape, the slots their words name, the records their constants pick,
//! the textures they may read and the targets they need on the card,
//! their sources brought up from title memory and the texture passes run
//! ahead of draws, with values of their own.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::copy_slots::{
    pattern, read_back, release, title_image, title_texture, title_texture_at,
};
use super::rounds::heap;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::SHADER_READ;
use crate::descriptor::write::{render_target, shader_resource, view_at};
use crate::draw::bake::{
    MOST_SOURCES, Shape, again_due, bake_pass, bake_pass_runs, bound_targets, bring_up, early_pass,
    is_bake, may_source, record_bytes, record_range, sources, texture_in,
};
use crate::draw::heap_pass::{forget_heap, slot_made};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::list::state::DrawState;
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, DENY_SHADER, DEPTH_STENCIL, RENDER_TARGET, copy_of};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// A shape of four colour targets, the first `first`, without depth.
fn four(first: Option<(u64, u32)>) -> Shape {
    Shape {
        depth: false,
        targets: vec![first, Some((256, 256)), Some((256, 256)), Some((256, 256))],
    }
}

/// A bake shader in any stage makes a bake; by shape, no depth, four
/// colour targets and a square first one of 512 texels or more do, and a
/// depth target, three targets, a first one not square, too small or
/// unknown do not.
#[test]
fn bakes_by_shader_and_shape() {
    let plain = Shape::default();
    assert!(is_bake(["0000000000000000", "fa455c8a3c32577b"], &plain));
    assert!(is_bake(["089d6271be6650ef"], &plain));
    assert!(!is_bake(["0000000000000000"], &plain));
    assert!(is_bake([], &four(Some((2048, 2048)))));
    assert!(is_bake([], &four(Some((512, 512)))));
    assert!(!is_bake([], &four(Some((256, 256)))));
    assert!(!is_bake([], &four(Some((2048, 1024)))));
    assert!(!is_bake([], &four(None)));
    let deep = Shape {
        depth: true,
        ..four(Some((2048, 2048)))
    };
    assert!(!is_bake([], &deep));
    let three = Shape {
        depth: false,
        targets: vec![Some((2048, 2048)); 3],
    };
    assert!(!is_bake([], &three));
}

/// A bake's sources are the words naming a slot that holds a texture
/// view, each once, in the order first met, zero never, at most 1,024.
#[test]
fn sources_from_words() {
    let holds = |word: u32| word % 2 == 1;
    assert_eq!(sources([0, 3, 4, 3, 7, 0, 5], holds), vec![3, 7, 5]);
    let many: Vec<u32> = (1..=5_000).collect();
    let found = sources(many, |_| true);
    assert_eq!(found.len(), MOST_SOURCES);
    assert_eq!(found[MOST_SOURCES - 1], 1_024);
}

/// The records a bake reads: from the first to the end record a constant
/// buffer names at bytes 0x78 and 0x7c, by at most 256 records inside the
/// view; else the view from its start; 64 KiB at most either way.
#[test]
fn records_by_constants() {
    let mut words = vec![0_u32; 32];
    (words[30], words[31]) = (2, 5);
    assert_eq!(record_range(&words), Some((2, 5)));
    assert_eq!(
        record_bytes(record_range(&words), 304, 10_000),
        (608, 1_520)
    );
    assert_eq!(record_bytes(record_range(&words), 304, 1_000), (0, 1_000));
    (words[30], words[31]) = (0, 256);
    assert_eq!(
        record_bytes(record_range(&words), 304, 1 << 20),
        (0, 65_536)
    );
    (words[30], words[31]) = (5, 5);
    assert_eq!(record_range(&words), None);
    assert_eq!(record_bytes(None, 304, 200_000), (0, 65_536));
    (words[30], words[31]) = (0, 300);
    assert_eq!(record_range(&words), None);
    assert_eq!(record_range(&words[..20]), None);
    assert_eq!(record_bytes(Some((0, 4)), 0, 4_096), (0, 4_096));
}

/// On the card: a bake's sources are made on the card through the view
/// heap, a texture's slot showing it, and made readable by the list: the
/// texture brought up from title memory by the list's lead-in before the
/// list runs and left in the shader-read states; a slot holding no view
/// shows nothing.
#[test]
fn sources_come_up_from_title_memory() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let rows = pattern(17);
    let (memory, texture) = title_texture(&rows);
    let (made, views) = heap(0, 64, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let slot = title.handle(9).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), slot) };
    let mut list = HostList::fresh(host).unwrap();
    let brought = bring_up(host, &mut list, views.expose_provenance(), &[9, 12]);
    assert_eq!(brought, 2);
    assert!(card.shows(9) && !card.shows(12));
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(copy.state(), SHADER_READ);
    assert_eq!(read_back(host, &copy), rows);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// Brings up slot 9 of the view heap at `views` for a bake on `host`, its
/// list run to the end once `between` has been called after it closed:
/// what `between` gave.
fn bake_from_slot<T>(
    host: &crate::host::Host,
    views: *mut c_void,
    between: impl FnOnce() -> T,
) -> T {
    let mut list = HostList::fresh(host).unwrap();
    assert_eq!(
        bring_up(host, &mut list, views.expose_provenance(), &[9]),
        1
    );
    assert!(list.close().is_ok());
    let given = between();
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    given
}

/// On the card, as a bake keeps what it makes for the run: a bake's source
/// in memory none of which is mapped yet holds the bake's lead-in, and
/// once it waits another thread maps a view of memory already holding the
/// rows there, and the list then reads those rows, never zeros; with that
/// memory gone again, a later bake keeps the filled copy as it is rather
/// than stage zeros over it. The wait's time is raised for the test, and
/// the waits of earlier tests forgotten, so nothing races the mapping.
#[test]
fn bake_sources_wait_for_their_memory() {
    use crate::resource::sources::{STARTED_WAITING, TEST_WAIT_MS, counts, forget_waits};
    use ravana_sys::section::Section;
    use ravana_sys::vm::{self, Placement};
    use std::sync::atomic::Ordering;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let rows = pattern(41);
    let (description, image) = title_image(&rows);
    let size = image.len();
    let section = Section::new(size).unwrap();
    let filled = section.map().unwrap();
    assert!(filled.write(0, &image));
    let anywhere = Placement {
        lowest: 0,
        highest: 0,
        alignment: 0,
        top_down: false,
    };
    let address = vm::reserve_placeholder(size, anywhere).unwrap();
    let texture = title_texture_at(address, &description);
    let (made, views) = heap(0, 64, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = title.handle(9).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), slot) };
    forget_waits();
    TEST_WAIT_MS.store(30_000, Ordering::Relaxed);
    let before = counts();
    let started = STARTED_WAITING.load(Ordering::Relaxed);
    let handle = section.raw_handle().0.expose_provenance();
    let writer = bake_from_slot(host, views, || {
        std::thread::spawn(move || {
            let since = std::time::Instant::now();
            while STARTED_WAITING.load(Ordering::Relaxed) <= started
                && since.elapsed() < std::time::Duration::from_secs(20)
            {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let section =
                windows::Win32::Foundation::HANDLE(std::ptr::with_exposed_provenance_mut(handle));
            assert!(vm::map_view(section, address, 0, size).is_ok());
        })
    });
    writer.join().unwrap();
    TEST_WAIT_MS.store(0, Ordering::Relaxed);
    let waited = counts();
    assert!(waited[1] > before[1]);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(copy.filled());
    assert_eq!(read_back(host, &copy), rows);
    unsafe { vm::unmap_view(address) }.unwrap();
    bake_from_slot(host, views, || ());
    assert!(counts()[3] > waited[3]);
    let (kept, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(std::sync::Arc::ptr_eq(&kept, &copy));
    assert_eq!(read_back(host, &kept), rows);
    drop((kept, copy));
    assert_eq!((release(views), release(texture)), (0, 0));
    unsafe { vm::free(address, 0, windows::Win32::System::Memory::MEM_RELEASE.0) }.unwrap();
    drop((filled, section));
}

/// A bake's pass runs only with time left: at the frame's first draw, when
/// not exact, or when the texture news changed since a pass last served
/// every due slot.
#[test]
fn bake_passes_run_on_news() {
    assert!(!bake_pass_runs(0, true, true, (1, 1)));
    assert!(bake_pass_runs(5, true, true, (1, 1)));
    assert!(!bake_pass_runs(5, false, true, (1, 1)));
    assert!(bake_pass_runs(5, false, true, (2, 1)));
    assert!(bake_pass_runs(5, false, false, (1, 1)));
}

/// The early pass runs again after a frame's first draw only with news in
/// the backlog and the least time passed since the last such pass, never
/// with the switch at 0 or below.
#[test]
fn early_passes_run_again_on_news() {
    assert!(again_due(2, true, (2_000, 0)));
    assert!(again_due(2, true, (7_000, 5_000)));
    assert!(!again_due(2, true, (6_999, 5_000)));
    assert!(!again_due(2, false, (9_000, 0)));
    assert!(!again_due(0, true, (9_000, 0)));
    assert!(!again_due(-1, true, (9_000, 0)));
    assert!(!again_due(2, true, (1_000, u64::MAX)));
}

/// On the card: a texture slot the title wrote into a view heap is queued
/// and shows nothing; the early pass makes it for a draw and asks its
/// texture's upload, which the list's lead-in brings up from title
/// memory; a bake's pass at the frame's first draw then runs and brings
/// the bake's source up.
#[test]
fn passes_bring_queued_textures_up() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let rows = pattern(23);
    let (memory, texture) = title_texture(&rows);
    let (made, views) = heap(0, 32, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let handle = title.handle(6).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let view = unsafe { view_at(handle) };
    slot_made(title, 6, view.as_ref(), false);
    assert!(!card.shows(6));
    let mut list = HostList::fresh(host).unwrap();
    let heap_address = views.expose_provenance();
    let early = unsafe { early_pass(host, &mut list, heap_address, 12) };
    assert!(early.ran && early.complete && early.bytes > 0);
    assert!(card.shows(6));
    let bake = unsafe { bake_pass(host, &mut list, heap_address, (1_500, true), &[6]) };
    assert!(bake.ran && bake.complete);
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(read_back(host, &copy), rows);
    drop(copy);
    forget_heap(title);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// On the card, as the reference makes a draw's copies whatever the room:
/// with no room on the card or in the PC's memory, the early pass holds a
/// queued texture slot back and makes no copy, while a draw asking for
/// the slot makes the texture's copy on the card and the slot holds it at
/// once rather than the null.
#[test]
fn draws_take_copies_the_pass_holds_back() {
    use crate::descriptor::pc::rebuild_slot;
    use crate::resource::room::{has_room, pc_has_room, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let rows = pattern(29);
    let (memory, texture) = title_texture(&rows);
    let (made, views) = heap(0, 32, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let handle = title.handle(7).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let view = unsafe { view_at(handle) };
    slot_made(title, 7, view.as_ref(), false);
    let full = (100_u64 << 30, 1_u64 << 30);
    read(full, full, false);
    assert!(!has_room() && !pc_has_room());
    let mut list = HostList::fresh(host).unwrap();
    let early = unsafe { early_pass(host, &mut list, views.expose_provenance(), 12) };
    assert!(early.ran && early.bytes == 0);
    assert!(!card.shows(7));
    assert!(unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.is_none());
    rebuild_slot(host, &card, title, 7, true);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(!copy.in_pc());
    assert!(card.shows(7));
    assert_eq!(
        card.holding(|held| std::sync::Arc::ptr_eq(held, &copy)),
        [7]
    );
    read((0, 0), (0, 0), false);
    drop((copy, list));
    forget_heap(title);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// A 64 by 32 texture object in 8-bit RGBA with `flags` at `address`.
fn texture_at(address: u64, flags: u32) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0,
        flags,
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
    out
}

/// A slot's shader view of a texture shows that texture and an empty slot
/// none; a bake may read a texture that is not one of its targets and that
/// the title lets shaders read, and no other.
#[test]
fn sources_leave_out_targets_and_denied_textures() {
    let (made, views) = heap(0, 8, 0, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let plain = texture_at(0x7741_0000_0000, 0);
    let denied = texture_at(0x7741_0010_0000, DENY_SHADER);
    unsafe {
        shader_resource(
            std::ptr::null_mut(),
            plain,
            std::ptr::null(),
            title.handle(2).unwrap(),
        );
    }
    assert_eq!(texture_in(title, 2), Some(plain.expose_provenance()));
    assert_eq!(texture_in(title, 3), None);
    let (plain, denied_address) = (plain.expose_provenance(), denied.expose_provenance());
    assert!(may_source(plain, &[]));
    assert!(!may_source(plain, &[denied_address, plain]));
    assert!(!may_source(denied_address, &[]));
    let objects = [views, denied, std::ptr::with_exposed_provenance_mut(plain)];
    assert_eq!(objects.map(release), [0; 3]);
}

/// On the card: a bake's targets are the textures its target slots show,
/// a slot holding no record left out; with every colour target's copy
/// made they are on the card, and with one whose copy the card refuses,
/// a texture asking to be both a render target and depth, they are not.
#[test]
fn bake_targets_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let (made, targets) = heap(2, 4, 0, (0, 0));
    assert_eq!(made, S_OK);
    let slots = unsafe { Object::<DescriptorHeap>::state(targets) };
    let drawn = texture_at(0x7742_0000_0000, RENDER_TARGET);
    let refused = texture_at(0x7742_0010_0000, RENDER_TARGET | DEPTH_STENCIL);
    let handles: Vec<usize> = (0..3).map(|slot| slots.handle(slot).unwrap()).collect();
    unsafe { render_target(std::ptr::null_mut(), drawn, std::ptr::null(), handles[0]) };
    unsafe { render_target(std::ptr::null_mut(), refused, std::ptr::null(), handles[1]) };
    assert!(unsafe { copy_of(drawn.expose_provenance(), Ask::Make) }.is_some());
    assert!(unsafe { copy_of(refused.expose_provenance(), Ask::Make) }.is_none());
    let state = |slots: &[usize]| DrawState {
        targets: slots.to_vec(),
        ..DrawState::default()
    };
    let drawn_address = drawn.expose_provenance();
    let ready = unsafe { bound_targets(&state(&[handles[0], handles[2]])) };
    assert_eq!(ready, (vec![drawn_address], true));
    let missing = unsafe { bound_targets(&state(&handles)) };
    assert_eq!(
        missing,
        (vec![drawn_address, refused.expose_provenance()], false)
    );
    assert_eq!([targets, drawn, refused].map(release), [0; 3]);
}

/// On the card, as a skin baked over a base that reads as nothing is grey
/// rather than black until it is right: a bake's base texture whose memory
/// is not there takes the neutral blank, and another source takes the
/// bake's blank, zeros.
#[test]
fn bake_bases_read_neutral_when_missing() {
    use crate::resource::sources::{TEST_WAIT_MS, forget_waits, note_base};
    use std::sync::atomic::Ordering;
    use windows::Win32::System::Memory::{
        MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    forget_waits();
    TEST_WAIT_MS.store(1, Ordering::Relaxed);
    let (description, image) = title_image(&pattern(81));
    let size = image.len();
    let mut shown = Vec::new();
    let reserved = [true, false].map(|base| {
        let memory = unsafe { VirtualAlloc(None, size, MEM_RESERVE, PAGE_NOACCESS) };
        assert!(!memory.is_null());
        (base, memory)
    });
    for (base, memory) in reserved {
        let address = memory.expose_provenance();
        if base {
            note_base(address as u64);
        }
        let texture = title_texture_at(address, &description);
        let (made, views) = heap(0, 64, 1, (0, 0));
        assert_eq!(made, S_OK);
        let title = unsafe { Object::<DescriptorHeap>::state(views) };
        let slot = title.handle(9).unwrap();
        unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), slot) };
        bake_from_slot(host, views, || ());
        let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
        shown.push(read_back(host, &copy));
        drop(copy);
        assert_eq!((release(views), release(texture)), (0, 0));
    }
    for (_, memory) in reserved {
        unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
    }
    TEST_WAIT_MS.store(0, Ordering::Relaxed);
    assert!(
        shown[0]
            .chunks(4)
            .all(|texel| texel == [0x80, 0x80, 0x80, 0x7F])
    );
    assert!(shown[1].iter().all(|&byte| byte == 0));
}

/// On the card, with `RAVANA_BAKE_SOURCES_ONLY` on: a texture the passes
/// before a bake ask to go at once, whose memory is not there, takes the
/// neutral blank with no wait, though a wait of 30 seconds is allowed,
/// and a bake's own source in such memory waits, and once its time runs
/// out takes the blank its material's word chooses; with it off, as
/// before, the pass's texture waits and takes that blank too.
#[test]
fn bake_sources_only_holds_the_bakes_own() {
    use crate::resource::copies::{SOURCES_ONLY_TESTED, ask_bake_source, ask_upload_now};
    use crate::resource::sources::{STARTED_WAITING, TEST_WAIT_MS, blank_for, forget_waits};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use windows::Win32::System::Memory::{
        MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    forget_waits();
    let (description, image) = title_image(&pattern(87));
    let reserved = [0, 1, 2].map(|_| {
        let memory = unsafe { VirtualAlloc(None, image.len(), MEM_RESERVE, PAGE_NOACCESS) };
        assert!(!memory.is_null());
        memory.expose_provenance()
    });
    let run = |ask: unsafe fn(&mut HostList, usize) -> bool, address: usize| {
        let texture = title_texture_at(address, &description);
        let mut list = HostList::fresh(host).unwrap();
        assert!(unsafe { ask(&mut list, texture.expose_provenance()) });
        assert!(list.close().is_ok());
        let since = Instant::now();
        Run {
            sides: vec![Side {
                host: list,
                uploads: Vec::new(),
            }],
            order: vec![0],
        }
        .run(host);
        let took = since.elapsed();
        let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
        assert!(!copy.filled());
        let shown = read_back(host, &copy);
        drop(copy);
        assert_eq!(release(texture), 0);
        (took, shown)
    };
    let chosen = |address: usize, shown: &[u8]| {
        let blank = blank_for(address as u64, description.format);
        shown
            .chunks(blank.len())
            .all(|piece| piece == &blank[..piece.len()])
    };
    SOURCES_ONLY_TESTED.store(true, Ordering::Relaxed);
    TEST_WAIT_MS.store(30_000, Ordering::Relaxed);
    let started = STARTED_WAITING.load(Ordering::Relaxed);
    let (took, passed) = run(ask_upload_now, reserved[0]);
    assert_eq!(STARTED_WAITING.load(Ordering::Relaxed), started);
    assert!(took < Duration::from_secs(10));
    assert!(
        passed
            .chunks(4)
            .all(|texel| texel == [0x80, 0x80, 0x80, 0x7F])
    );
    TEST_WAIT_MS.store(1, Ordering::Relaxed);
    let (_, source) = run(ask_bake_source, reserved[1]);
    assert!(STARTED_WAITING.load(Ordering::Relaxed) > started);
    assert!(chosen(reserved[1], &source));
    SOURCES_ONLY_TESTED.store(false, Ordering::Relaxed);
    forget_waits();
    let waited = STARTED_WAITING.load(Ordering::Relaxed);
    let (_, before) = run(ask_upload_now, reserved[2]);
    TEST_WAIT_MS.store(0, Ordering::Relaxed);
    assert!(STARTED_WAITING.load(Ordering::Relaxed) > waited);
    assert!(chosen(reserved[2], &before));
    for address in reserved {
        let memory = std::ptr::with_exposed_provenance_mut::<c_void>(address);
        unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
    }
}

/// A bake's source that reads as nothing takes the neutral blank when it is
/// a colour target's base, zeros in every format when it is the base of a
/// material or specular target, even one also named as a colour base, and,
/// with data maps asked for, the specular colour of skin when it is a BC7
/// unorm texture its material names: 30 of 255 in each colour, alpha 126;
/// other sources, and data maps without the switch, take the bake's blank.
#[test]
fn bake_blanks_follow_the_material_word() {
    use crate::resource::copies::{bake_blank_of, blank_of};
    use crate::resource::sources::{
        BC7_SKIN, DATA_GREY_TESTED, blank_for, note_base, note_material, note_matte,
    };
    use std::sync::atomic::Ordering;
    let (map, other, base, matte) = (
        0x7A10_0000_0000_u64,
        0x7A10_0001_0000_u64,
        0x7A10_0002_0000_u64,
        0x7A10_0003_0000_u64,
    );
    for address in [map, base, matte] {
        note_material(address);
    }
    note_base(base);
    note_base(matte);
    note_matte(matte);
    assert_eq!(blank_for(map, 98), bake_blank_of(98));
    DATA_GREY_TESTED.store(true, Ordering::Relaxed);
    assert_eq!(blank_for(map, 98), BC7_SKIN);
    assert_eq!(blank_for(map, 71), bake_blank_of(71));
    assert_eq!(blank_for(other, 98), bake_blank_of(98));
    assert_eq!(blank_for(base, 71), blank_of(71));
    for format in [71, 77, 83, 98, 28] {
        assert_eq!(blank_for(matte, format), [0_u8]);
    }
    DATA_GREY_TESTED.store(false, Ordering::Relaxed);
    let block = u128::from_le_bytes(BC7_SKIN);
    assert_eq!(block & 0x7F, 1 << 6);
    let field = |at: u32| u8::try_from(block >> at & 0x7F).unwrap();
    assert_eq!([7, 14, 21, 28, 35, 42].map(field), [15; 6]);
    assert_eq!([49, 56].map(field), [63; 2]);
    assert_eq!(block >> 63 & 3, 0);
    assert_eq!(block >> 65, 0);
}
