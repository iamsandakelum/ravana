//! The registry's events in shadow, on the card with values of their own.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{TESTED, drain, event, hosted_at};
use crate::descriptor::view::TitleView;
use crate::resource::events::reads::take_counts;

/// Title memory of a test of its own at an address no test of this process
/// had before, so nothing an earlier test left keyed by its address, a
/// placed object, a copy or a registry entry, meets it, whatever ran
/// before it; let go once dropped.
struct Fresh {
    /// Its first byte.
    start: usize,
}

impl Fresh {
    /// `bytes` bytes of fresh title memory, every byte `fill`.
    fn new(bytes: usize, fill: u8) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0x1F_6000_0000);
        let room = bytes.next_multiple_of(64 << 10) + (64 << 10);
        let placement = ravana_sys::vm::Placement {
            lowest: NEXT.fetch_add(room, Ordering::Relaxed),
            highest: (1 << 37) - 1,
            alignment: 64 << 10,
            top_down: false,
        };
        let start = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement)
            .expect("the tests' memory could not be had");
        assert!(ravana_sys::safe::write(start, &vec![fill; bytes]));
        Self { start }
    }

    /// Its first byte, as the title addresses it.
    const fn address(&self) -> u64 {
        self.start as u64
    }
}

impl Drop for Fresh {
    /// Lets the memory go.
    fn drop(&mut self) {
        let _ = unsafe { ravana_sys::vm::free(self.start, 0, 0x8000) };
    }
}

/// A placed shader view of a 256 by 128 RGBA texture of nine levels at
/// `address` from level `first`.
fn placed(address: u64, first: u32) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[..12].copy_from_slice(&[3, 0, 0, 0, 256, 0, 128, 1 | 9 << 16, 28, 1, 0, 0x109]);
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, first, u32::MAX]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// Lets go of the object standing for the placed texture `resource` at
/// `address`, if one does, as a test's memory may land where an earlier
/// test placed the same texture and made a copy of it.
fn placed_gone(address: u64, resource: &[u32; 14]) {
    let Some(made) = crate::resource::placed::take(address, resource) else {
        return;
    };
    let object = std::ptr::with_exposed_provenance_mut::<std::ffi::c_void>(made);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { crate::tests::method(object, 0x10) };
    unsafe { release(object) };
}

/// On the card, in shadow: a placed view from its third level is a new
/// entry whose host texture holds 64 by 32 with seven levels, its bytes
/// read whole and let go at the next drain; the same view again fills the
/// same host texture again; a view from the second level is a new host
/// texture, the old one left by the registry; a view of address 0 makes no
/// entry.
#[test]
fn events_read_their_levels_in_shadow() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    if crate::host::host().is_none() {
        return;
    }
    TESTED.store(1, Ordering::Relaxed);
    let size = 512 << 10;
    let title = Fresh::new(size, 5);
    let address = title.address();
    let _ = take_counts();
    event(&placed(address, 2));
    let first = hosted_at(address).unwrap();
    assert_eq!(first.shape().held(), 2);
    let cut = first.shape().host();
    assert_eq!((cut.width, cut.height, cut.mips), (64, 32, 7));
    assert_eq!(first.queued(), 1);
    let host = crate::host::host().unwrap();
    assert!(drain(host).is_none());
    assert_eq!(first.queued(), 0);
    let counts = take_counts();
    assert_eq!(counts[4], 0);
    assert!(counts[0] + counts[2] > 0);
    event(&placed(address, 2));
    let again = hosted_at(address).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(again.queued(), 1);
    event(&placed(address, 1));
    let levels = hosted_at(address).unwrap();
    assert!(!Arc::ptr_eq(&first, &levels));
    assert!(first.has_left());
    assert_eq!(levels.shape().held(), 1);
    assert!(drain(host).is_none());
    event(&placed(0, 2));
    assert!(hosted_at(0).is_none());
    TESTED.store(0, Ordering::Relaxed);
    drop(title);
}

/// A view heap of four slots the shaders see.
fn view_heap() -> *mut std::ffi::c_void {
    let description = [4_u64 << 32, 1, 0, 0];
    let mut out = std::ptr::null_mut();
    let id = <windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap as windows::core::Interface>::IID;
    let made = unsafe {
        crate::descriptor::heap::create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, crate::object::S_OK);
    out
}

/// On the card, serving: a placed view written into a slot is an event
/// whose upload the next drain copies into its host texture, ahead of the
/// lists, in a list of its own; once that list's submission and those
/// before it have run, the drain after makes the slot again showing that
/// texture, and a list reading the slot asks no upload of it.
#[test]
fn drains_fill_the_textures_slots_show() {
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::write::placed_resource;
    use crate::object::Object;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let views = view_heap();
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    TESTED.store(2, Ordering::Relaxed);
    let title = Fresh::new(512 << 10, 9);
    let address = title.address();
    let TitleView::Placed { resource, view, .. } = placed(address, 2) else {
        unreachable!("a placed view");
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(0).unwrap();
    let null = std::ptr::null_mut();
    unsafe { placed_resource(null, &raw const resource, &raw const view, handle) };
    let hosted = hosted_at(address).unwrap();
    assert!(!hosted.ready());
    let drained = drain(host).unwrap();
    assert!(hosted.ready() && hosted.made().is_some());
    assert!(host.run_now(&[drained.command_list()]).is_ok());
    drained.recycle();
    assert!(drain(host).is_none());
    assert_eq!(
        card.holding_registry(|shown| Arc::ptr_eq(shown, &hosted)),
        [0]
    );
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    crate::descriptor::pc::readable(host, &mut list, heap, 0, false);
    assert!(list.uploads().is_empty());
    list.recycle();
    TESTED.store(0, Ordering::Relaxed);
    drop((hosted, card));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { crate::tests::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
}

/// On the card: a registry texture counts among those alive, with its
/// bytes, from its making until its last holder lets it go, as the room
/// counts them among the copies the game fills.
#[test]
fn registry_textures_count_while_alive() {
    use crate::resource::events::hosted::{Hosted, alive};
    use crate::resource::events::shape::Shape;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let TitleView::Placed { resource, .. } = placed(0x10_0000, 2) else {
        unreachable!("a placed view");
    };
    let description = crate::resource::placed::description_of(&resource);
    let shape = Arc::new(Shape::of(&description, 2, false).unwrap());
    let hosted = Hosted::describe(&shape);
    let (count, bytes) = alive();
    assert!(hosted.texture(host).is_some());
    let (made, more) = alive();
    assert_eq!(made, count + 1);
    assert!(more > bytes);
    drop(hosted);
    assert_eq!(alive(), (count, bytes));
}

/// On the card, in shadow: the game's release of a range takes out the
/// entries starting in it and drops their queued uploads, leaving the one
/// beside it.
#[test]
fn releases_take_entries_out() {
    use super::released;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TESTED.store(1, Ordering::Relaxed);
    let title = Fresh::new(1 << 20, 4);
    let first = title.address();
    let second = first + (512 << 10);
    event(&placed(first, 2));
    event(&placed(second, 2));
    let gone = hosted_at(first).unwrap();
    released(first, 512 << 10);
    assert!(hosted_at(first).is_none());
    assert!(gone.has_left());
    assert_eq!(gone.queued(), 0);
    assert!(hosted_at(second).is_some());
    assert!(drain(host).is_none());
    released(second, 1);
    assert!(hosted_at(second).is_none());
    TESTED.store(0, Ordering::Relaxed);
    drop(title);
}

/// On the card, serving: before its drain, a placed view the registry takes
/// is never copied from title memory, a list reading its slot asking no
/// upload and making no copy, and the slot made for a draw showing nothing,
/// as the registry's texture is the only one it may show; once the drain's
/// copy has run, the slot shows that texture.
#[test]
fn registry_views_are_never_polled() {
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::pc::rebuild_slot;
    use crate::descriptor::write::placed_resource;
    use crate::object::Object;
    use crate::resource::copies::{Ask, copy_of};
    use crate::resource::placed::placed_texture;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let views = view_heap();
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    TESTED.store(2, Ordering::Relaxed);
    let title = Fresh::new(512 << 10, 7);
    let address = title.address();
    let TitleView::Placed { resource, view, .. } = placed(address, 1) else {
        unreachable!("a placed view");
    };
    placed_gone(address, &resource);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(0).unwrap();
    let null = std::ptr::null_mut();
    unsafe { placed_resource(null, &raw const resource, &raw const view, handle) };
    let hosted = hosted_at(address).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    crate::descriptor::pc::readable(host, &mut list, heap, 0, false);
    assert!(list.uploads().is_empty());
    list.recycle();
    rebuild_slot(host, &card, heap, 0, true);
    assert!(!card.shows(0));
    let object = placed_texture(address, &resource).unwrap();
    assert!(unsafe { copy_of(object, Ask::Peek) }.is_none());
    let drained = drain(host).unwrap();
    assert!(host.run_now(&[drained.command_list()]).is_ok());
    drained.recycle();
    assert!(drain(host).is_none());
    assert_eq!(
        card.holding_registry(|shown| Arc::ptr_eq(shown, &hosted)),
        [0]
    );
    super::released(address, 1 << 20);
    TESTED.store(0, Ordering::Relaxed);
    drop((hosted, card));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { crate::tests::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
}

/// On the card, serving: a slot showing a registry texture rewritten with
/// the same texture placed elsewhere keeps showing the old one while the
/// new one's copy is not ahead of its readers, and shows the new one once
/// it is; rewritten with another texture, it shows nothing at once rather
/// than the old one.
#[test]
fn slots_keep_the_same_texture_while_its_copy_waits() {
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::pc::rebuild_slot;
    use crate::descriptor::write::placed_resource;
    use crate::object::Object;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let views = view_heap();
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    TESTED.store(2, Ordering::Relaxed);
    let title = Fresh::new(3 << 20, 5);
    let first = title.address();
    let second = first + (1 << 20);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(0).unwrap();
    let null = std::ptr::null_mut();
    let write = |view: &TitleView| {
        let TitleView::Placed { resource, view, .. } = view else {
            unreachable!("a placed view");
        };
        unsafe { placed_resource(null, &raw const *resource, &raw const *view, handle) };
    };
    let settle = || {
        let drained = drain(host).unwrap();
        assert!(host.run_now(&[drained.command_list()]).is_ok());
        drained.recycle();
        assert!(drain(host).is_none());
    };
    write(&placed(first, 1));
    let old = hosted_at(first).unwrap();
    settle();
    assert_eq!(card.holding_registry(|shown| Arc::ptr_eq(shown, &old)), [0]);
    write(&placed(second, 1));
    let new = hosted_at(second).unwrap();
    rebuild_slot(host, &card, heap, 0, true);
    assert_eq!(card.holding_registry(|shown| Arc::ptr_eq(shown, &old)), [0]);
    settle();
    assert_eq!(card.holding_registry(|shown| Arc::ptr_eq(shown, &new)), [0]);
    let TitleView::Placed {
        mut resource, view, ..
    } = placed(first + (2 << 20), 1)
    else {
        unreachable!("a placed view");
    };
    resource[6] = 64;
    write(&TitleView::Placed {
        unordered: false,
        resource,
        view,
    });
    rebuild_slot(host, &card, heap, 0, true);
    assert!(!card.shows(0));
    super::released(first, 3 << 20);
    TESTED.store(0, Ordering::Relaxed);
    drop((old, new, card));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { crate::tests::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
}

/// On the card, serving, in a bake: a placed view whose upload waits for the
/// next drain with its bytes read is the bake's at once, its host texture
/// made, as the drain's copy runs ahead of the bake's own list, and filled
/// by that drain; one whose memory is not there is not the bake's, nor any
/// list's outside a bake before its drain.
#[test]
fn bakes_take_textures_their_drain_fills() {
    use super::lookup;
    use crate::resource::copies::exact_levels;
    use windows::Win32::System::Memory::{
        MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TESTED.store(2, Ordering::Relaxed);
    let title = Fresh::new(512 << 10, 3);
    let address = title.address();
    let shown = placed(address, 1);
    assert!(event(&shown));
    let TitleView::Placed { resource, view, .. } = shown else {
        unreachable!("a placed view");
    };
    assert!(lookup(&resource, &view).is_none());
    let (hosted, _) = exact_levels(|| lookup(&resource, &view)).unwrap();
    assert!(hosted.made().is_some() && !hosted.ready());
    let drained = drain(host).unwrap();
    assert!(hosted.ready());
    assert!(host.run_now(&[drained.command_list()]).is_ok());
    drained.recycle();
    let reserved = unsafe { VirtualAlloc(None, 1 << 20, MEM_RESERVE, PAGE_NOACCESS) };
    assert!(!reserved.is_null());
    let away = placed(reserved.addr() as u64, 1);
    assert!(event(&away));
    let TitleView::Placed { resource, view, .. } = away else {
        unreachable!("a placed view");
    };
    assert!(exact_levels(|| lookup(&resource, &view)).is_none());
    if let Some(drained) = drain(host) {
        drained.recycle();
    }
    super::released(address, 1 << 20);
    super::released(reserved.addr() as u64, 1 << 20);
    TESTED.store(0, Ordering::Relaxed);
    drop(hosted);
    unsafe { VirtualFree(reserved, 0, MEM_RELEASE) }.unwrap();
    drop(title);
}

/// On the card, serving, with the card's memory full: a placed view whose
/// registry texture the card refuses is served from title memory as before,
/// its slot showing a copy, never nothing, so a full card leaves no black
/// world behind.
#[test]
fn full_cards_leave_slots_showing_copies() {
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::pc::rebuild_slot;
    use crate::descriptor::write::placed_resource;
    use crate::object::Object;
    use crate::resource::events::hosted::REFUSE_TESTED;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let views = view_heap();
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    TESTED.store(2, Ordering::Relaxed);
    REFUSE_TESTED.store(true, Ordering::Relaxed);
    let title = Fresh::new(512 << 10, 4);
    let address = title.address();
    let TitleView::Placed { resource, view, .. } = placed(address, 1) else {
        unreachable!("a placed view");
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(0).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    }
    let hosted = hosted_at(address).unwrap();
    if let Some(drained) = drain(host) {
        drained.recycle();
    }
    assert!(hosted.unmade());
    assert!(!super::takes(&resource, &view));
    rebuild_slot(host, &card, heap, 0, true);
    assert!(card.shows(0));
    assert_eq!(
        card.holding_registry(|shown| Arc::ptr_eq(shown, &hosted)),
        Vec::<u32>::new()
    );
    REFUSE_TESTED.store(false, Ordering::Relaxed);
    super::released(address, 1 << 20);
    placed_gone(address, &resource);
    TESTED.store(0, Ordering::Relaxed);
    drop((hosted, card));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { crate::tests::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
}

/// On the card, serving: a slot showing a registry texture whose memory the
/// title released keeps showing it while its linger lasts, through the
/// release's frame and the next, and is made null by the first drain once
/// two frames have gone by and the submissions sent before have finished.
#[test]
fn released_textures_linger_then_go() {
    use super::FRAME_TESTED;
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::write::placed_resource;
    use crate::object::Object;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let views = view_heap();
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        return;
    };
    TESTED.store(2, Ordering::Relaxed);
    FRAME_TESTED.store(100, Ordering::Relaxed);
    let title = Fresh::new(768 << 10, 6);
    let address = title.address();
    let TitleView::Placed { resource, view, .. } = placed(address, 1) else {
        unreachable!("a placed view");
    };
    placed_gone(address, &resource);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let handle = state.handle(0).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    }
    let hosted = hosted_at(address).unwrap();
    let drained = drain(host).unwrap();
    assert!(host.run_now(&[drained.command_list()]).is_ok());
    drained.recycle();
    assert!(drain(host).is_none());
    let showing = || card.holding_registry(|shown| Arc::ptr_eq(shown, &hosted));
    assert_eq!(showing(), [0]);
    super::released(address, 1 << 20);
    assert!(drain(host).is_none());
    assert_eq!(showing(), [0]);
    FRAME_TESTED.store(101, Ordering::Relaxed);
    assert!(drain(host).is_none());
    assert_eq!(showing(), [0]);
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    FRAME_TESTED.store(102, Ordering::Relaxed);
    assert!(drain(host).is_none());
    assert_eq!(showing(), Vec::<u32>::new());
    assert!(!card.shows(0));
    FRAME_TESTED.store(0, Ordering::Relaxed);
    TESTED.store(0, Ordering::Relaxed);
    placed_gone(address, &resource);
    drop((hosted, card));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { crate::tests::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
}
