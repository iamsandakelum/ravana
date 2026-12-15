//! The PC's device under the console's: the card chosen as the probe
//! chooses it, the view limit, the float forms, the memory cap, the room a
//! small card keeps free, the action log and the timeout policy (spec 03
//! cases 8.25 and 8.27, spec 12 3.27, spec 05 3.11.1), and on WARP and the
//! card, the device made with its facts, memory made resident and its
//! mapping waited for, a fence's way back to its device (spec 08 case 8.8),
//! and a copy run at once on the device's queue.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::graphics::TextureDetail;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12Device5, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};
use windows::core::Interface;

use crate::adapter;
use crate::failure::{self, policy_warning, shown};
use crate::host::{Host, amd_workarounds, float_forms, own_driver_workarounds};
use crate::resource::room;
use crate::resource::tokens::Figures;
use crate::views::{CAPPED, TWINNED, ViewLimit, WHOLE, limit};
use crate::{residency, video};

/// One test at a time at the card: work from several threads at once, each
/// on a queue of its own, now and then never finishes.
pub(crate) static CARD: Mutex<()> = Mutex::new(());

/// The bytes Ravana's own allocations in the PC's memory hold that the
/// sites of `maker` made, as the ledger counts them: an allocation leaves
/// the count once its last reference goes.
pub(crate) fn pc_held_by(maker: &str) -> u64 {
    let sites = crate::memory::ledger::held();
    crate::memory::ledger::by_maker(&sites, false)
        .iter()
        .find(|&&(name, _)| name == maker)
        .map_or(0, |&(_, bytes)| bytes)
}

/// The workarounds for AMD's own driver apply on Windows, and under the
/// compatibility layer only with its switch at 0; a test thread that
/// takes the process to run under the layer gets none unless the switch
/// is 0.
#[test]
fn amd_workarounds_need_amds_own_driver() {
    assert!(own_driver_workarounds(false, true));
    assert!(own_driver_workarounds(false, false));
    assert!(!own_driver_workarounds(true, true));
    assert!(own_driver_workarounds(true, false));
    ravana_sys::layer::pretend(Some(true));
    let layered = amd_workarounds();
    ravana_sys::layer::pretend(Some(false));
    let windows = amd_workarounds();
    ravana_sys::layer::pretend(None);
    let switch = std::env::var("RAVANA_LAYER_NO_AMD_WORKAROUNDS");
    assert_eq!(layered, switch.as_deref() == Ok("0"));
    assert!(windows);
}

/// The card the device is made on is the one the launch screen, the
/// doctor and the game's settings menu read, the probe's: the same name
/// and the same id, or none for both.
#[test]
fn the_card_is_the_probes() {
    let chosen = adapter::chosen().map(|card| {
        let description = unsafe { card.adapter.GetDesc1() }.unwrap();
        let id = description.AdapterLuid;
        (
            card.name,
            (u64::from(id.HighPart.cast_unsigned()) << 32) | u64::from(id.LowPart),
        )
    });
    let probed = ravana_d3d::probe::preferred_card()
        .ok()
        .map(|card| (card.name, card.luid));
    assert_eq!(chosen, probed);
}

/// Spec 05 3.11.1: twins and 2^21 views where they are wanted and a heap
/// of 2^22 is made; 2^21 views where that many are made; else the capped
/// 1,000,000; the null slot is the last view and the twins start at 2^21.
#[test]
fn the_view_limit() {
    let roomy = limit(true, |count| count <= TWINNED);
    assert_eq!(
        roomy,
        ViewLimit {
            views: WHOLE,
            twins: true
        }
    );
    assert_eq!(
        (roomy.null_slot(), roomy.twin_base()),
        (2_097_151, 2_097_152)
    );
    let unwanted = limit(false, |count| count <= TWINNED);
    assert_eq!((unwanted.null_slot(), unwanted.twin_base()), (2_097_151, 0));
    let middling = limit(true, |count| count <= 3_000_000);
    assert_eq!(
        middling,
        ViewLimit {
            views: WHOLE,
            twins: false
        }
    );
    let capped = limit(true, |count| count <= CAPPED);
    assert_eq!(
        (capped.views, capped.null_slot(), capped.twins),
        (1_000_000, 999_999, false)
    );
}

/// An AMD card's view heap is held to the 1,000,000 views NVIDIA's take,
/// whatever heap the card makes, so translations bind there as on the
/// cards they are tested on; here WARP and this card stand in for one.
#[test]
fn an_amd_card_takes_the_capped_heap() {
    if std::env::var_os("RAVANA_AMD_CAPPED_VIEWS").is_some() {
        return;
    }
    for gpu in [ravana_d3d::Gpu::warp(), ravana_d3d::Gpu::new()]
        .into_iter()
        .flatten()
    {
        let held = crate::views::probe(gpu.device(), true);
        assert_eq!(
            held,
            ViewLimit {
                views: CAPPED,
                twins: false
            }
        );
    }
}

/// The float forms follow the card's vendor: an RDNA card's waves of 32
/// to 64 lanes take the RDNA forms, NVIDIA's take its own, and others,
/// AMD's other cards among them, none.
#[test]
fn float_forms_follow_the_vendor() {
    let nvidia = ravana_programs::emit::switches::host_float(None);
    let rdna = ravana_programs::emit::switches::rdna_float(None);
    if std::env::var_os("RAVANA_HOST_FLOAT").is_none() {
        assert_eq!(float_forms(0x10DE, (32, 32)), nvidia);
    }
    if std::env::var_os("RAVANA_RDNA_FLOAT").is_none() {
        assert_eq!(float_forms(0x1002, (32, 64)), rdna);
    }
    assert_eq!(float_forms(0x1002, (64, 64)), 0);
    assert_eq!(float_forms(0x8086, (8, 32)), 0);
}

/// The memory cap holds the budget to it, and is itself at least 2048
/// MiB.
#[test]
fn the_memory_cap() {
    let budget = 7_000_u64 << 20;
    assert_eq!(video::capped(budget, None), budget);
    assert_eq!(video::capped(budget, Some(5_120)), 5_120 << 20);
    assert_eq!(video::capped(budget, Some(9_000)), budget);
    assert_eq!(video::capped(budget, Some(300)), 2_048 << 20);
    assert_eq!(video::capped(budget, Some(-4)), 2_048 << 20);
}

/// With the texture detail `larp mode` a card of 8 GB or less, counted as
/// cards are sold, keeps 512 MiB more of the budget Windows gives it free,
/// and with any other texture detail none: the budget of 7,123 MiB the 8 GB
/// laptop GPU is given is planned as 6,611, so its target falls from 6,677
/// to 6,197 MiB and the copies' line and the kept textures' target from
/// 6,410 to 5,949. A 4 or 6 GB card keeps the room too, a card of over
/// 8 GiB or of unknown memory keeps none, and a lower cap applies after the
/// room.
#[test]
fn by_card_keeps_more_room_on_small_cards() {
    let budget = 7_123_u64 << 20;
    let eight = 8_031_u64 << 20;
    for own in [eight, 8 << 30, 5_980 << 20, 4 << 30] {
        let kept = video::kept_free(own, TextureDetail::ByCard);
        assert_eq!(kept, 512 << 20, "{} MiB", own >> 20);
    }
    for own in [0, (8 << 30) + (1 << 20), 10_053 << 20, 12_282 << 20] {
        let kept = video::kept_free(own, TextureDetail::ByCard);
        assert_eq!(kept, 0, "{} MiB", own >> 20);
    }
    for detail in [
        TextureDetail::Auto,
        TextureDetail::All,
        TextureDetail::OnDemand,
    ] {
        assert_eq!(video::kept_free(eight, detail), 0, "{detail}");
        assert_eq!(video::planned(budget, eight, detail, None), budget);
    }
    let planned = video::planned(budget, eight, TextureDetail::ByCard, None);
    assert_eq!(planned, 6_611 << 20);
    let lines = |budget: u64| {
        let line = room::line(budget, None);
        let kept = Figures {
            budget,
            line,
            ..Figures::default()
        };
        (
            room::target_of(budget) >> 20,
            line >> 20,
            kept.target() >> 20,
        )
    };
    assert_eq!(lines(budget), (6_677, 6_410, 6_410));
    assert_eq!(lines(planned), (6_197, 5_949, 5_949));
    let capped = |mib: i64| video::planned(budget, eight, TextureDetail::ByCard, Some(mib));
    assert_eq!((capped(6_144), capped(6_800)), (6_144 << 20, 6_611 << 20));
}

/// Spec 03 case 8.25, the action log's part: it keeps the newest 96
/// entries, oldest first, each with how long before and which thread.
#[test]
fn the_action_log_keeps_the_newest() {
    if std::env::var_os("RAVANA_TRAIL").is_some_and(|text| text == "0") {
        return;
    }
    for index in 1..=130 {
        failure::note(format!("step {index}"));
    }
    let lines = failure::actions(Instant::now());
    assert_eq!(lines.len(), 96);
    assert!(lines[0].ends_with(": step 35"), "{}", lines[0]);
    assert!(lines[95].ends_with(": step 130"), "{}", lines[95]);
    assert!(lines.iter().all(|line| !line.ends_with(": step 34")));
    assert!(lines[95].contains(" ms before, thread "));
}

/// Spec 03 case 8.27: level 0 warns of a frozen machine, level 1 of an
/// error screen; unset, 2 and 3 do not warn, whatever the delays; unset
/// values read as "default", set ones as their number.
#[test]
fn the_timeout_policy() {
    assert!(policy_warning(Some(0)).is_some_and(|text| text.contains("freezes")));
    assert!(policy_warning(Some(1)).is_some_and(|text| text.contains("error screen")));
    for level in [None, Some(2), Some(3)] {
        assert_eq!(policy_warning(level), None);
    }
    assert_eq!(
        (shown(None), shown(Some(45))),
        (String::from("default"), String::from("45"))
    );
}

/// Windows' software adapter.
fn warp() -> IDXGIAdapter1 {
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    unsafe { factory.EnumWarpAdapter() }.unwrap()
}

/// A buffer of 64 KiB in the card's own memory, made not resident while
/// the rule holds.
fn new_buffer(host: &Host) -> ID3D12Resource {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 1 << 16,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            residency::heap_flags(D3D12_HEAP_FLAG_NONE),
            &raw const description,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// What every host device must show: facts that agree with its view
/// limit, no removal, new memory made resident and its mapping waited for
/// twice, a fence that finds its device as `ID3D12Device5`, and its
/// memory, with a budget on a card.
fn check_host(host: &Host) {
    let views = host.views();
    assert!(matches!(
        (views.views, views.twins),
        (WHOLE, _) | (CAPPED, false)
    ));
    let facts = host.facts();
    assert_eq!(
        (facts.null_slot, facts.raw_twins),
        (views.null_slot(), views.twin_base())
    );
    assert!(facts.widest_wave >= 4, "{facts:?}");
    assert_eq!(host.removed(), None);
    let buffer = new_buffer(host);
    let pageable: ID3D12Pageable = buffer.cast().unwrap();
    residency::make_resident(host.device(), &pageable, residency::Maker::Named).unwrap();
    host.mapped().wait(host.device()).unwrap();
    host.mapped().wait(host.device()).unwrap();
    let fence: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let mut device: Option<ID3D12Device5> = None;
    unsafe { fence.GetDevice(&raw mut device) }.unwrap();
    assert!(device.is_some());
    let adapter = host.adapter().unwrap();
    let memory = video::video_memory(adapter).unwrap();
    assert!(host.software() || memory.budget > 0, "{memory:?}");
    a_copy_runs_at_once(host);
}

/// Sixteen bytes copied from upload memory to read-back memory by a list
/// run at once on the host's queue land, and the submission is finished.
fn a_copy_runs_at_once(host: &Host) {
    let device = host.device();
    let read = D3D12_RESOURCE_STATE_GENERIC_READ;
    let source = residency::buffer(device, D3D12_HEAP_TYPE_UPLOAD, 256, read).unwrap();
    let written = D3D12_RESOURCE_STATE_COPY_DEST;
    let target = residency::buffer(device, D3D12_HEAP_TYPE_READBACK, 256, written).unwrap();
    let bytes: [u8; 16] = std::array::from_fn(|index| u8::try_from(index * 13 + 5).unwrap());
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { source.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast::<u8>(), bytes.len()) };
    unsafe { source.Unmap(0, None) };
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    unsafe { list.CopyBufferRegion(&target, 0, &source, 0, 16) };
    unsafe { list.Close() }.unwrap();
    let before = host.finished();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
    assert!(host.finished() > before);
    let mut landed: *mut c_void = std::ptr::null_mut();
    unsafe { target.Map(0, None, Some(&raw mut landed)) }.unwrap();
    let copied = unsafe { std::slice::from_raw_parts(landed.cast::<u8>(), bytes.len()) }.to_vec();
    unsafe { target.Unmap(0, None) };
    assert_eq!(copied, bytes);
}

/// Spec 08 case 8.8 and spec 03 3.1 on WARP: the device is made, as
/// software, with what every host device shows.
#[test]
fn the_host_device_on_warp() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let host = Host::on(Some(&warp())).unwrap();
    assert!(host.software());
    check_host(&host);
}

/// Spec 08 case 8.8 and spec 03 3.1 on the chosen card, when there is
/// one: the device is made on it, not as software, with what every host
/// device shows.
#[test]
fn the_host_device_on_the_card() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(card) = adapter::chosen() else {
        return;
    };
    let host = Host::on(Some(&card.adapter)).unwrap();
    assert!(!host.software(), "{}", card.name);
    check_host(&host);
}

/// Tests take turns on WARP: a host made there on another test's thread
/// while one holds WARP waits until that thread has ended, and the thread
/// holding the turn makes another at once.
#[test]
fn warp_hosts_take_turns() {
    let (held, told) = std::sync::mpsc::channel();
    let first = std::thread::spawn(move || {
        let host = Host::on(Some(&warp())).unwrap();
        held.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        drop(host);
        Instant::now()
    });
    told.recv().unwrap();
    let second = std::thread::spawn(|| {
        let host = Host::on(Some(&warp())).unwrap();
        let got = Instant::now();
        let again = Host::on(Some(&warp())).unwrap();
        drop((again, host));
        got
    });
    let left = first.join().unwrap();
    let got = second.join().unwrap();
    assert!(got >= left);
}

/// On the card, a PC list the title resets again without closing it
/// between is closed first, so both resets succeed, and a list closed and
/// reset once more is as before; neither is fatal to the run.
#[test]
fn the_host_device_resets_a_list_still_open() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut list = crate::list::host::HostList::make(host).unwrap();
    list.reset().unwrap();
    list.reset().unwrap();
    list.close().unwrap();
    list.reset().unwrap();
    list.close().unwrap();
}

/// A title list's method at older slot `old`, in the newer layout.
fn list_method<F: Copy>(list: *mut c_void, old: usize) -> F {
    unsafe { super::method(list, crate::list::methods::in_layout(old, true) * 8) }
}

/// Spec 08 3.5 at stage 0 and spec 06 3.15 on the card: a title list
/// writes a value, waits for another, and writes a third; submitted on a
/// queue, its part before the wait runs at once and its writes land, the
/// part behind the wait stays held until the processor writes the value
/// waited for and a fence's signal lets the queues release what they
/// hold, and then its write lands. Reset, the list records into the PC
/// list its submission left open, and its next write lands when it is
/// submitted again.
#[test]
fn the_host_device_runs_title_lists_in_parts() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let mut words = [0_u64; 3];
    let at = words.as_mut_ptr();
    let base = at.expose_provenance() as u64;
    let null = std::ptr::null_mut::<c_void>();
    let mut queue = null;
    let description = crate::queue::Description::default();
    let queue_id = windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue::IID;
    let made =
        unsafe { crate::queue::make(description, true, &raw const queue_id, &raw mut queue) };
    assert_eq!(made, 0);
    let mut list = null;
    let list_id = ID3D12GraphicsCommandList::IID;
    let made =
        unsafe { crate::list::object::make_list(0, true, &raw const list_id, &raw mut list) };
    assert_eq!(made, 0);
    let write: unsafe extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32 =
        list_method(list, crate::list::methods::slot::WRITE_64);
    let wait: unsafe extern "system" fn(*mut c_void, u64, u32, u64) -> i32 =
        list_method(list, crate::list::methods::slot::WAIT_64);
    let close: unsafe extern "system" fn(*mut c_void) -> i32 =
        list_method(list, crate::list::methods::slot::CLOSE);
    assert_eq!(unsafe { write(list, base, 11, 0, 0) }, 0);
    assert_eq!(unsafe { wait(list, base + 8, 7, 5) }, 0);
    assert_eq!(unsafe { write(list, base + 16, 13, 0, 0) }, 0);
    assert_eq!(unsafe { close(list) }, 0);
    let execute: unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void) =
        unsafe { super::method(queue, 0x50) };
    unsafe { execute(queue, 1, &raw const list) };
    let read = |index: usize| unsafe { at.wrapping_add(index).read_volatile() };
    assert_eq!((read(0), read(2)), (11, 0));
    unsafe { at.wrapping_add(1).write_volatile(5) };
    let mut fence = null;
    let fence_id = ID3D12Fence::IID;
    let made = unsafe { crate::fence::create(null, 0, 0, &raw const fence_id, &raw mut fence) };
    assert_eq!(made, 0);
    let signal: unsafe extern "system" fn(*mut c_void, u64) -> i32 =
        unsafe { super::method(fence, 0x50) };
    unsafe { signal(fence, 1) };
    assert_eq!(read(2), 13);
    let mut allocator = null;
    let allocator_id = ID3D12CommandAllocator::IID;
    let made = unsafe {
        crate::list::object::create_allocator(null, 0, &raw const allocator_id, &raw mut allocator)
    };
    assert_eq!(made, 0);
    let reset: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32 =
        list_method(list, crate::list::methods::slot::RESET);
    assert_eq!(unsafe { reset(list, allocator, null) }, 0);
    assert_eq!(unsafe { write(list, base, 17, 0, 0) }, 0);
    assert_eq!(unsafe { close(list) }, 0);
    unsafe { execute(queue, 1, &raw const list) };
    assert_eq!(read(0), 17);
    let release = |object: *mut c_void| {
        let call: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { super::method(object, 0x10) };
        unsafe { call(object) }
    };
    assert_eq!(release(list), 0);
    assert_eq!(release(allocator), 0);
    assert_eq!(release(queue), 0);
    assert_eq!(release(fence), 0);
}

/// `ResolveQueryData(heap, kind, first, count, buffer, offset)`.
type Resolve = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut c_void, u64);

/// A buffer resource of `width` bytes over the title memory at `base`.
fn buffer_at(base: u64, width: u64) -> *mut c_void {
    let description = crate::resource::formats::ResourceDescription {
        dimension: 1,
        width,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        ..crate::resource::formats::ResourceDescription::default()
    };
    let id = ID3D12Resource::IID;
    let mut buffer = std::ptr::null_mut();
    let made = unsafe {
        crate::resource::objects::create_at(
            std::ptr::null_mut(),
            base,
            &raw const description,
            0,
            std::ptr::null(),
            &raw const id,
            &raw mut buffer,
        )
    };
    assert_eq!(made, 0);
    buffer
}

/// Sets topology, a viewport, a scissor, the default blend factor, a
/// stencil reference and depth bounds on the newer-layout list at
/// `list`, then waits for every unordered access three ways, one
/// barrier naming the buffer at `buffer`.
fn set_state_and_wait(list: *mut c_void, buffer: *mut c_void) {
    let slot = |old| crate::list::methods::in_layout(old, true) * 8;
    let topology: unsafe extern "system" fn(*mut c_void, u32) =
        unsafe { super::method(list, slot(crate::list::methods::slot::TOPOLOGY)) };
    let viewports: unsafe extern "system" fn(*mut c_void, u32, *const [f32; 6]) =
        unsafe { super::method(list, slot(crate::list::methods::slot::VIEWPORTS)) };
    let scissors: unsafe extern "system" fn(*mut c_void, u32, *const [i32; 4]) =
        unsafe { super::method(list, slot(crate::list::methods::slot::SCISSORS)) };
    let blend: unsafe extern "system" fn(*mut c_void, *const [f32; 4]) =
        unsafe { super::method(list, slot(crate::list::methods::slot::BLEND_FACTOR)) };
    let stencil: unsafe extern "system" fn(*mut c_void, u32) =
        unsafe { super::method(list, slot(crate::list::methods::slot::STENCIL_REFERENCE)) };
    let bounds: unsafe extern "system" fn(*mut c_void, f32, f32) =
        unsafe { super::method(list, slot(crate::list::methods::slot::DEPTH_BOUNDS)) };
    let barrier: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const crate::list::barrier::TitleBarrier,
    ) -> u32 = unsafe { super::method(list, slot(crate::list::methods::slot::RESOURCE_BARRIER)) };
    let sync: unsafe extern "system" fn(*mut c_void, u32, u32, u64, u64) -> u32 =
        unsafe { super::method(list, slot(crate::list::methods::slot::SYNC_BOTTOM)) };
    let groups: unsafe extern "system" fn(*mut c_void, u32, *const c_void) =
        unsafe { super::method(list, crate::list::methods::newer_only::BARRIER * 8) };
    let viewport = [0.0_f32, 0.0, 640.0, 360.0, 0.0, 1.0];
    let scissor = [0_i32, 0, 640, 360];
    let barriers = [
        crate::list::barrier::TitleBarrier {
            kind: crate::list::barrier::UNORDERED,
            ..Default::default()
        },
        crate::list::barrier::TitleBarrier {
            kind: crate::list::barrier::TRANSITION,
            resource: buffer.addr(),
            ..Default::default()
        },
    ];
    unsafe { topology(list, crate::list::record::RECTANGLE_LIST) };
    unsafe { viewports(list, 1, &raw const viewport) };
    unsafe { scissors(list, 1, &raw const scissor) };
    unsafe { blend(list, std::ptr::null()) };
    unsafe { stencil(list, 3) };
    unsafe { bounds(list, 0.25, 0.75) };
    assert_eq!(unsafe { barrier(list, 2, barriers.as_ptr()) }, 0);
    assert_eq!(unsafe { sync(list, 0, 0, 0, 0) }, 0);
    unsafe { groups(list, 1, std::ptr::null()) };
}

/// Spec 06 3.5, 3.13 and 3.16 on the card: a list sets its state, waits
/// for every unordered access, resolves queries into a buffer, is cut at
/// a wait, its next PC list given the state again, and resolves one more;
/// it closes with nothing refused. Submitted, the part before the wait
/// leaves an occlusion query's samples and a timestamp in the buffer; the
/// binary query behind the wait lands once the value waited for is
/// written and a fence signalled.
#[test]
fn the_host_device_records_state_barriers_and_queries() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let mut memory = [0x5A5A_5A5A_5A5A_5A5A_u64; 24];
    let at = memory.as_mut_ptr();
    let buffer = buffer_at(at.expose_provenance() as u64, 192);
    let mut gate = [0_u64; 1];
    let gate_at = gate.as_mut_ptr();
    let null = std::ptr::null_mut::<c_void>();
    let mut queue = null;
    let queue_id = windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue::IID;
    let description = crate::queue::Description::default();
    let made =
        unsafe { crate::queue::make(description, true, &raw const queue_id, &raw mut queue) };
    assert_eq!(made, 0);
    let mut list = null;
    let list_id = ID3D12GraphicsCommandList::IID;
    let made =
        unsafe { crate::list::object::make_list(0, true, &raw const list_id, &raw mut list) };
    assert_eq!(made, 0);
    let slot = |old| crate::list::methods::in_layout(old, true) * 8;

    let resolve: Resolve =
        unsafe { super::method(list, slot(crate::list::methods::slot::RESOLVE_QUERY_DATA)) };
    let wait: unsafe extern "system" fn(*mut c_void, u64, u32, u64) -> i32 =
        unsafe { super::method(list, slot(crate::list::methods::slot::WAIT_64)) };
    let close: unsafe extern "system" fn(*mut c_void) -> i32 =
        unsafe { super::method(list, slot(crate::list::methods::slot::CLOSE)) };
    set_state_and_wait(list, buffer);
    unsafe { resolve(list, null, crate::list::query::OCCLUSION, 9, 2, buffer, 16) };
    unsafe { resolve(list, null, crate::list::query::TIMESTAMP, 0, 1, buffer, 64) };
    let gate_address = gate_at.expose_provenance() as u64;
    assert_eq!(unsafe { wait(list, gate_address, 7, 1) }, 0);
    let binary = crate::list::query::BINARY_OCCLUSION;
    unsafe { resolve(list, null, binary, 0, 1, buffer, 128) };
    assert_eq!(unsafe { close(list) }, 0);
    let execute: unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void) =
        unsafe { super::method(queue, 0x50) };
    unsafe { execute(queue, 1, &raw const list) };
    let read = |index: usize| unsafe { at.wrapping_add(index).read_volatile() };
    let samples = crate::list::query::SAMPLES;
    assert_eq!((read(2), read(3)), (samples, samples));
    assert_ne!(read(8), 0x5A5A_5A5A_5A5A_5A5A);
    assert_eq!(read(16), 0x5A5A_5A5A_5A5A_5A5A);
    unsafe { gate_at.write_volatile(1) };
    let mut fence = null;
    let fence_id = ID3D12Fence::IID;
    let made = unsafe { crate::fence::create(null, 0, 0, &raw const fence_id, &raw mut fence) };
    assert_eq!(made, 0);
    let signal: unsafe extern "system" fn(*mut c_void, u64) -> i32 =
        unsafe { super::method(fence, 0x50) };
    unsafe { signal(fence, 1) };
    assert_eq!(read(16), 1);
    let release = |object: *mut c_void| {
        let call: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { super::method(object, 0x10) };
        unsafe { call(object) }
    };
    assert_eq!(release(list), 0);
    assert_eq!(release(queue), 0);
    assert_eq!(release(fence), 0);
    assert_eq!(release(buffer), 0);
}

/// Spec 01 3.2 to 3.4 and 3.9 on the card: a buffer object's copy is made
/// when first asked for, in write-back PC memory the card reads; a
/// refresh of memory nothing watches takes it whole, and again after the
/// title writes; memory outside buffer objects is copied in a 4 MiB
/// window, refreshed where asked.
#[test]
fn the_host_device_makes_and_refreshes_copies() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 3 * (64 << 10) + 100;
    let mut title: Vec<u8> = (0..length)
        .map(|index| u8::try_from(index * 7 % 251).unwrap_or(0))
        .collect();
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0001_usize;
    crate::memory::table::register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start + 16, 32) else {
        panic!("no copy of a buffer object");
    };
    assert_eq!(copy.range(), (start, length as u64));
    assert!(!copy.is_window());
    let held = |copy: &crate::memory::copy::Copy, offset: usize, bytes: usize| {
        let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + offset);
        unsafe { std::slice::from_raw_parts(at, bytes) }.to_vec()
    };
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    assert_eq!(held(&copy, 0, length), title);
    title[70_000] = 0xEE;
    assert_eq!(copy.refresh(start + 69_000, 2_000), 2_000);
    assert_eq!(held(&copy, 70_000, 1), [0xEE]);
    let same = crate::memory::table::find(host, start, 1);
    assert_eq!(same.map(|copy| copy.serial()), Some(copy.serial()));
    crate::memory::table::unregister(start, object);
    let outside: Vec<u8> = (0..=255_u8).map(|index| index ^ 0x5A).collect();
    let address = outside.as_ptr().expose_provenance() as u64;
    let Some(window) = crate::memory::table::find(host, address, 64) else {
        panic!("no window");
    };
    let (window_start, window_length) = window.range();
    assert!(window.is_window());
    assert_eq!(
        (window_start % (4 << 20), window_length % (4 << 20)),
        (0, 0)
    );
    assert_eq!(window.refresh(address, 64), 64);
    let offset = usize::try_from(address - window_start).unwrap_or(0);
    assert_eq!(held(&window, offset, 64), outside[..64]);
}

/// PLAN decision 6.1.28 on the card: on a card whose budget is known, a
/// copy of a buffer object of 64 KiB gets a card side.
#[test]
fn small_copies_get_card_sides() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let budget = host
        .adapter()
        .and_then(video::video_memory)
        .map(|memory| memory.budget)
        .filter(|&budget| budget > 0);
    if budget.is_none() || host.software() {
        return;
    }
    let title = vec![0x5A_u8; 64 << 10];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0012_usize;
    crate::memory::table::register(start, 64 << 10, object);
    let copy = crate::memory::table::find(host, start, 64);
    let sided = copy.as_ref().is_some_and(|copy| copy.card().is_some());
    drop(copy);
    crate::memory::table::unregister(start, object);
    assert_eq!(crate::memory::card::limits(budget).least, 64 << 10);
    assert!(sided);
}

/// Spec 01 3.16 on the card: a copy of 16 MiB gets a card side, which
/// shaders then bind; a refresh marks what it took changed, the send
/// before the next submission carries it across, and the card side read
/// back holds the title's bytes.
#[test]
fn the_host_device_sends_copies_to_their_card_sides() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 16_usize << 20;
    let title: Vec<u8> = (0..length)
        .map(|index| u8::try_from(index % 241).unwrap_or(0))
        .collect();
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0002_usize;
    crate::memory::table::register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    let Some(card) = copy.card() else {
        crate::memory::table::unregister(start, object);
        return;
    };
    assert_eq!(copy.shader_buffer().gpu, card.card.gpu);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    crate::memory::card::send(host);
    assert!(!copy.first_send());
    let probe = 4096_u64;
    let offset = 9 << 20;
    let Some(back) =
        crate::memory::factory::make(host, crate::memory::factory::Kind::ReadBack, probe)
    else {
        panic!("no read-back buffer");
    };
    let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
        panic!("no PC list");
    };
    let commands = list.list();
    unsafe { commands.CopyBufferRegion(&back.resource, 0, &card.card.resource, offset, probe) };
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let bytes = unsafe { std::slice::from_raw_parts(read, 4096) };
    let at = usize::try_from(offset).unwrap_or(0);
    assert_eq!(bytes, &title[at..at + 4096]);
    crate::memory::table::unregister(start, object);
}

/// Runs `record` on a fresh PC list on the card and waits for it.
fn run_on_card(host: &Host, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
    let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
        panic!("no PC list");
    };
    record(list.list());
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
}

/// The words of the read-back buffer `back`, `count` of them.
fn read_words(back: &crate::memory::factory::Buffer, count: usize) -> Vec<u32> {
    let at = std::ptr::with_exposed_provenance::<u32>(back.cpu);
    unsafe { std::slice::from_raw_parts(at, count) }.to_vec()
}

/// Spec 03 3.8 on the card: the compare program hashes every piece of a
/// copy that starts inside its first piece exactly as the watch's
/// processor hash does; after one byte of a piece changes, its compare
/// flags that piece alone and every result carries the folded hash.
#[test]
fn the_host_device_hashes_pieces_as_the_processor_does() {
    use crate::memory::factory::{Kind, make};
    use crate::memory::pieces::{count, hashed};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(kit) = crate::memory::compare::kit(host) else {
        panic!("no compare program");
    };
    let start = 0x3_0000_1230_u64;
    let length = 5 * (64_u64 << 10) + 4096;
    let size = length.div_ceil(16) * 16;
    let pieces = count(start, length);
    let Some(copy) = make(host, Kind::Shared, size) else {
        panic!("no copy buffer");
    };
    let bytes = |copy: &crate::memory::factory::Buffer| {
        let at = std::ptr::with_exposed_provenance_mut::<u8>(copy.cpu);
        unsafe { std::slice::from_raw_parts_mut(at, usize::try_from(size).unwrap_or(0)) }
    };
    let mut seed = 0x2468_ACE1_u32;
    for byte in bytes(&copy).iter_mut() {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        *byte = (seed >> 16).to_le_bytes()[0];
    }
    let hash_bytes = (pieces + 2) * 16;
    let (Some(hashes), Some(results), Some(back)) = (
        make(host, Kind::Unordered, hash_bytes),
        make(host, Kind::Unordered, pieces * 4),
        make(host, Kind::ReadBack, hash_bytes),
    ) else {
        panic!("no compare buffers");
    };
    let pass = |mode: u32| crate::memory::compare::Pass {
        mode,
        first: 0,
        count: u32::try_from(pieces).unwrap_or(0),
        skew: u32::try_from(start % (64 << 10)).unwrap_or(0),
        size: u32::try_from(size).unwrap_or(0),
        result: 0,
    };
    let addresses = (copy.gpu, hashes.gpu, results.gpu);
    run_on_card(host, |list| unsafe {
        crate::memory::compare::record(kit, list, pass(0), addresses);
    });
    run_on_card(host, |list| unsafe {
        list.CopyBufferRegion(&back.resource, 0, &hashes.resource, 0, hash_bytes);
    });
    let stored = read_words(&back, usize::try_from(pieces * 4).unwrap_or(0));
    for piece in 0..pieces {
        let (low, high) = hashed(start, length, piece, size);
        let (low, high) = (
            usize::try_from(low).unwrap_or(0),
            usize::try_from(high).unwrap_or(0),
        );
        let expected = ravana_watch::hash::piece(&bytes(&copy)[low..high]);
        let at = usize::try_from(piece * 4).unwrap_or(0);
        assert_eq!(stored[at..at + 4], expected, "piece {piece}");
    }
    bytes(&copy)[2 * (64 << 10) + 100] ^= 0xFF;
    run_on_card(host, |list| unsafe {
        crate::memory::compare::record(kit, list, pass(1), addresses);
    });
    run_on_card(host, |list| unsafe {
        list.CopyBufferRegion(&back.resource, 0, &results.resource, 0, pieces * 4);
    });
    let words = read_words(&back, usize::try_from(pieces).unwrap_or(0));
    for piece in 0..pieces {
        let (low, high) = hashed(start, length, piece, size);
        let (low, high) = (
            usize::try_from(low).unwrap_or(0),
            usize::try_from(high).unwrap_or(0),
        );
        let folded = ravana_watch::hash::fold(ravana_watch::hash::piece(&bytes(&copy)[low..high]));
        let word = words[usize::try_from(piece).unwrap_or(0)];
        assert_eq!(
            (word & 1, word >> 1),
            (u32::from(piece == 2), folded),
            "piece {piece}"
        );
    }
}

/// Spec 01 3.11 and 3.12 for copies with card sides, on the card: a
/// declared range is hashed before the lists, on the same list as the
/// send ahead of them, one queue call for both; a "shader" write to the
/// card side and a title write beside it in the same piece meet after the
/// lists, the compare queued behind them flags the piece, which is fetched,
/// and title memory takes the card's bytes where the card changed them and
/// keeps its own elsewhere.
#[test]
fn the_host_device_writes_back_what_shaders_wrote() {
    use crate::memory::factory::{Kind, make};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 16_usize << 20;
    let mut title = vec![0x11_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0003_usize;
    crate::memory::table::register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    let Some(card) = copy.card() else {
        crate::memory::table::unregister(start, object);
        return;
    };
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let offset = 3_u64 << 20;
    let declared = crate::memory::back::declared(&copy, start + offset, 128 << 10);
    let mut plan = crate::memory::back::before(host, declared.into_iter().collect());
    assert!(copy.hash_buffer_made().is_some());
    assert_eq!(plan.lists(), 1);
    let Some(upload) = make(host, Kind::Upload, 16) else {
        panic!("no upload buffer");
    };
    let written = [0xC4_u8; 16];
    let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { at.copy_from_nonoverlapping(written.as_ptr(), 16) };
    run_on_card(host, |list| unsafe {
        list.CopyBufferRegion(&card.card.resource, offset + 1000, &upload.resource, 0, 16);
    });
    let near = usize::try_from(offset).unwrap_or(0) + 5000;
    title[near] = 0x77;
    let compare = crate::memory::back::compare_list(host, &mut plan);
    assert!(host.run_now(&[compare]).is_ok());
    crate::memory::back::after(host, plan);
    let place = usize::try_from(offset).unwrap_or(0) + 1000;
    assert_eq!(title[place..place + 16], written);
    assert_eq!(
        (title[place - 1], title[place + 16], title[near]),
        (0x11, 0x11, 0x77)
    );
    assert_eq!(copy.pending(), [] as [(u64, u64); 0]);
    crate::memory::table::unregister(start, object);
}

/// Spec 01 3.11 and 3.12 for a copy without a card side, on the card's
/// device: a declared range is snapshotted before the lists; a "shader"
/// write to the copy and a title write beside it meet after them, and
/// title memory takes the shader's bytes and keeps its own.
#[test]
fn the_host_device_writes_back_copies_without_card_sides() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 256_usize << 10;
    let mut title = vec![0x22_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let copy = one_sided(host, start, length as u64);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let declared = crate::memory::back::declared(&copy, start + 70_000, 4_000);
    let plan = crate::memory::back::before(host, declared.into_iter().collect());
    let shader = std::ptr::with_exposed_provenance_mut::<u8>(copy.buffer().cpu + 71_000);
    unsafe { shader.write_bytes(0xD5, 8) };
    title[72_000] = 0x99;
    crate::memory::back::after(host, plan);
    assert_eq!(title[71_000..71_008], [0xD5; 8]);
    assert_eq!(
        (title[70_999], title[71_008], title[72_000]),
        (0x22, 0x22, 0x99)
    );
    assert_eq!(copy.pending(), [] as [(u64, u64); 0]);
}

/// Spec 01 3.11 step 3 on the card: a list's declarations go with it. List
/// A declares a range of a copy without a card side twice, kept once, and
/// is held back while list B's submission runs, which takes nothing of
/// A's and leaves nothing pending, a range being pending only once its
/// submission declares it; A's own submission then snapshots it, and a
/// "shader" write to the copy reaches title memory after it.
#[test]
fn declarations_go_with_their_lists() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 64_usize << 10;
    let title = vec![0x33_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let copy = one_sided(host, start, length as u64);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let (Ok(mut first), Ok(second)) = (
        crate::list::host::HostList::fresh(host),
        crate::list::host::HostList::fresh(host),
    ) else {
        panic!("no PC lists");
    };
    first.declare_written(&copy, start + 4096, 256);
    first.declare_written(&copy, start + 4096, 256);
    assert_eq!(first.declared().len(), 1);
    let plan = crate::memory::back::before(host, second.declared().to_vec());
    crate::memory::back::after(host, plan);
    assert_eq!(copy.pending(), [] as [(u64, u64); 0]);
    let plan = crate::memory::back::before(host, first.declared().to_vec());
    assert_eq!(copy.pending(), [(4096, 4352)]);
    let shader = std::ptr::with_exposed_provenance_mut::<u8>(copy.buffer().cpu + 4200);
    unsafe { shader.write_bytes(0xAB, 4) };
    crate::memory::back::after(host, plan);
    let landed: Vec<u8> = (4198..4206)
        .map(|index| unsafe { title.as_ptr().wrapping_add(index).read_volatile() })
        .collect();
    assert_eq!(landed, [0x33, 0x33, 0xAB, 0xAB, 0xAB, 0xAB, 0x33, 0x33]);
    assert_eq!(copy.pending(), [] as [(u64, u64); 0]);
    first.recycle();
    second.recycle();
}

/// Spec 01 3.11 step 5 on the card: each byte is snapshotted once. One
/// list declares the same 1 MiB of a copy without a card side a thousand
/// times and a range overlapping it once; the submission takes one
/// snapshot of the joined range. A "shader" write of 8 bytes reaches title
/// memory with the title's own byte beside it kept, and only its 64 KiB
/// piece is counted as copied back; nothing written, nothing is.
#[test]
fn each_byte_is_snapshotted_once() {
    use crate::output::costs::{self, Cost};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 2_usize << 20;
    let title = vec![0x44_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let copy = one_sided(host, start, length as u64);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
        panic!("no PC list");
    };
    for _ in 0..1_000 {
        list.declare_written(&copy, start, 1 << 20);
    }
    list.declare_written(&copy, start + (1 << 19), 1 << 20);
    let back = Cost::CopyBack as usize;
    let _ = costs::take();
    let plan = crate::memory::back::before(host, list.declared().to_vec());
    assert_eq!(plan.snapshots(), 1);
    crate::memory::back::after(host, plan);
    assert_eq!(costs::take().bytes[back], 0);
    list.declare_written(&copy, start, 1 << 20);
    let plan = crate::memory::back::before(host, list.declared().to_vec());
    let shader = std::ptr::with_exposed_provenance_mut::<u8>(copy.buffer().cpu + 300_000);
    unsafe { shader.write_bytes(0x9D, 8) };
    crate::memory::back::after(host, plan);
    assert_eq!(costs::take().bytes[back], 64 << 10);
    let landed: Vec<u8> = (299_999..300_009)
        .map(|index| unsafe { title.as_ptr().wrapping_add(index).read_volatile() })
        .collect();
    assert_eq!(
        landed,
        [0x44, 0x9D, 0x9D, 0x9D, 0x9D, 0x9D, 0x9D, 0x9D, 0x9D, 0x44]
    );
    list.recycle();
}

/// A view's own range on the card: an unordered raw view of 256 bytes at
/// 1 MiB into a 4 MiB buffer object refreshes and declares those 256
/// bytes alone; a view with no description takes the whole buffer.
#[test]
fn views_take_their_own_range() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 4_u64 << 20;
    let title = vec![0_u8; 4 << 20];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0013_usize;
    crate::memory::table::register(start, length, object);
    let mut words = [0_u32; 10];
    words[0] = 39;
    words[1] = 1;
    words[2] = (1 << 20) / 4;
    words[4] = 64;
    words[8] = 1;
    let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
        panic!("no PC list");
    };
    crate::descriptor::pc::read_buffer(host, &mut list, (start, length), Some(words), Some(true));
    let refreshed: Vec<(u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match step {
            crate::list::host::Step::Refresh { from, to, .. } => Some((from - start, to - start)),
            _ => None,
        })
        .collect();
    let declared: Vec<(u64, u64)> = list
        .declared()
        .iter()
        .map(|(_, from, to)| (*from, *to))
        .collect();
    assert_eq!(refreshed, [(1 << 20, (1 << 20) + 256)]);
    assert_eq!(declared, [(1 << 20, (1 << 20) + 256)]);
    list.recycle();
    let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
        panic!("no PC list");
    };
    crate::descriptor::pc::read_buffer(host, &mut list, (start, length), None, Some(true));
    let declared: Vec<(u64, u64)> = list
        .declared()
        .iter()
        .map(|(_, from, to)| (*from, *to))
        .collect();
    assert_eq!(declared, [(0, length)]);
    list.recycle();
    crate::memory::table::unregister(start, object);
}

/// Spec 01 3.11's write-combined rule on the card: a copy with a card side
/// of 2 MiB that write-combined memory holds declares nothing written, its
/// bytes counted as left on the card.
#[test]
fn write_combined_writes_stay_on_the_card() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 2_usize << 20;
    let title = vec![0_u8; length];
    let start = title.as_ptr().expose_provenance();
    ravana_watch::notices::write_combined(start, length);
    let object = 0x5150_0014_usize;
    crate::memory::table::register(start as u64, length as u64, object);
    let copy = crate::memory::table::find(host, start as u64, 64);
    let sided = copy
        .as_ref()
        .filter(|copy| copy.card().is_some() && copy.combined());
    if let Some(copy) = sided {
        let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
            panic!("no PC list");
        };
        let before = crate::memory::back::left_total();
        list.declare_written(copy, start as u64, 1 << 20);
        assert!(list.declared().is_empty());
        assert_eq!(crate::memory::back::left_total() - before, 1 << 20);
        list.recycle();
    }
    drop(copy);
    crate::memory::table::unregister(start as u64, object);
    ravana_watch::notices::freed(start, length);
}

/// A copy of the `length` bytes of title memory at `start` with no card
/// side, on `host`, as the table makes one when the card has no room.
pub(super) fn one_sided(
    host: &Host,
    start: u64,
    length: u64,
) -> std::sync::Arc<crate::memory::copy::Copy> {
    let size = length.div_ceil(crate::memory::copy::PAGE) * crate::memory::copy::PAGE;
    let Some(buffer) =
        crate::memory::factory::make(host, crate::memory::factory::Kind::Shared, size)
    else {
        panic!("no buffer for a copy");
    };
    std::sync::Arc::new_cyclic(|myself| {
        crate::memory::copy::Copy::new(start, length, (buffer, None), false, myself.clone())
    })
}

/// On the card, waits for the card's mappings asked for on four threads
/// at once all return, and the last run of the kit covers every one of
/// them, a run serving the waits asked for before it began.
#[test]
fn mapping_waits_share_runs() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..8 {
                    host.mapped().wait(host.device()).unwrap();
                }
            });
        }
    });
    let (asked, covered) = host.mapped().counts();
    assert!(asked >= 32 || !residency::wanted());
    assert_eq!(covered, asked);
}

/// On the card, new committed memory made resident by hand is counted by
/// what it was made for: an upload buffer for lists under uploads, a
/// write-back one for lists under buffers for lists, one descriptors may
/// name under named, and a window's buffer under windows.
#[test]
fn residency_is_counted_by_maker() {
    use crate::memory::factory::{self, Kind};
    use crate::residency::{Maker, made_by};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if !residency::wanted() {
        return;
    }
    let makers = [Maker::Upload, Maker::ForLists, Maker::Named, Maker::Window];
    let before = makers.map(made_by);
    let made = [
        factory::committed(host, Kind::Upload, 64 << 10, (false, true)),
        factory::committed(host, Kind::WriteBack, 64 << 10, (false, true)),
        factory::committed(host, Kind::Shared, 64 << 10, (true, true)),
        factory::committed_as(host, Kind::Shared, 64 << 10, (true, true), Maker::Window),
    ];
    assert!(made.iter().all(Option::is_some));
    let after = makers.map(made_by);
    assert!(
        after.iter().zip(before).all(|(&now, then)| now > then),
        "{before:?} {after:?}"
    );
}

/// `RAVANA_WAIT_RESIDENT`'s rule: unset, 1 or anything else makes every
/// heap and resource resident by hand, 0 none, and heaps in any case heaps
/// and memory descriptors may name alone, buffers for lists alone being
/// made resident as they are made.
#[test]
fn the_residency_rule() {
    use crate::residency::Wait;
    assert_eq!(Wait::from_text(None), Wait::Every);
    assert_eq!(Wait::from_text(Some("1")), Wait::Every);
    assert_eq!(Wait::from_text(Some("2")), Wait::Every);
    assert_eq!(Wait::from_text(Some("0")), Wait::Never);
    assert_eq!(Wait::from_text(Some("heaps")), Wait::Heaps);
    assert_eq!(Wait::from_text(Some(" Heaps ")), Wait::Heaps);
}

/// On the card, an upload buffer for lists made resident as it is made,
/// with no residency call of its own, as `RAVANA_WAIT_RESIDENT=heaps` makes
/// it, carries its bytes into a read-back buffer through a list sent after
/// it.
#[test]
fn buffers_for_lists_made_resident_as_made() {
    use crate::memory::factory::{self, Kind};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let source = factory::committed(host, Kind::Upload, 4096, (false, false)).unwrap();
    let target = factory::make(host, Kind::ReadBack, 4096).unwrap();
    let sent: Vec<u8> = (0..4096_u32)
        .map(|at| u8::try_from((at * 7 + 3) % 256).unwrap())
        .collect();
    let at = std::ptr::with_exposed_provenance_mut::<u8>(source.cpu);
    unsafe { std::ptr::copy_nonoverlapping(sent.as_ptr(), at, sent.len()) };
    run_on_card(host, |list| unsafe {
        list.CopyBufferRegion(&target.resource, 0, &source.resource, 0, 4096);
    });
    let back = std::ptr::with_exposed_provenance::<u8>(target.cpu);
    let landed = unsafe { std::slice::from_raw_parts(back, sent.len()) };
    assert_eq!(landed, sent.as_slice());
}

/// Spec 01 3.12 with flights' order, on the card: two submissions' compares
/// queued one after the other before either's results are read each fill
/// results of their own. The first declares 64 KiB and its "shader" writes
/// in its first piece; the second declares 256 KiB and writes 200 KiB in,
/// its first piece left as it was; both writes reach title memory, where
/// shared results would have had the first read the second's.
#[test]
fn each_compare_keeps_its_results() {
    use crate::memory::factory::{Kind, make};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 4_usize << 20;
    let first_title = vec![0x21_u8; length];
    let second_title = vec![0x42_u8; length];
    let starts = [
        first_title.as_ptr().expose_provenance() as u64,
        second_title.as_ptr().expose_provenance() as u64,
    ];
    let objects = [0x5150_0071_usize, 0x5150_0072_usize];
    let mut copies = Vec::new();
    for (&start, &object) in starts.iter().zip(&objects) {
        crate::memory::table::register(start, length as u64, object);
        let Some(copy) = crate::memory::table::find(host, start, 64) else {
            panic!("no copy of a buffer object");
        };
        if copy.card().is_none() {
            for (&start, &object) in starts.iter().zip(&objects) {
                crate::memory::table::unregister(start, object);
            }
            return;
        }
        assert_eq!(copy.refresh(start, length as u64), length as u64);
        copies.push(copy);
    }
    let offsets = [1_u64 << 20, 3_u64 << 20];
    let spans = [64_u64 << 10, 256 << 10];
    let places = [16_u64, 200 << 10];
    let mut plans = Vec::new();
    for (((copy, &start), &offset), &span) in copies.iter().zip(&starts).zip(&offsets).zip(&spans) {
        let declared = crate::memory::back::declared(copy, start + offset, span);
        plans.push(crate::memory::back::before(
            host,
            declared.into_iter().collect(),
        ));
    }
    let Some(upload) = make(host, Kind::Upload, 16) else {
        panic!("no upload buffer");
    };
    let written = [0x9D_u8; 16];
    let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { at.copy_from_nonoverlapping(written.as_ptr(), 16) };
    for ((copy, &offset), &place) in copies.iter().zip(&offsets).zip(&places) {
        let card = copy.card().unwrap();
        run_on_card(host, |list| unsafe {
            list.CopyBufferRegion(&card.card.resource, offset + place, &upload.resource, 0, 16);
        });
    }
    let compares: Vec<_> = plans
        .iter_mut()
        .map(|plan| crate::memory::back::compare_list(host, plan))
        .collect();
    assert!(host.run_now(&compares).is_ok());
    for plan in plans {
        crate::memory::back::after(host, plan);
    }
    for ((title, &offset), &place) in [&first_title, &second_title]
        .into_iter()
        .zip(&offsets)
        .zip(&places)
    {
        let at = usize::try_from(offset + place).unwrap_or(0);
        assert_eq!(title[at..at + 16], written);
    }
    for (&start, &object) in starts.iter().zip(&objects) {
        crate::memory::table::unregister(start, object);
    }
    drop(copies);
}

/// Spec 03 3.10 on the card, with flights on for this thread: the pieces a
/// compare flags are fetched on the copy queue of the landing's own, and a
/// "shader" write to the card side reaches title memory as on the queue
/// that draws, the title's bytes beside it kept.
#[test]
fn fetches_go_on_a_copy_queue_while_flying() {
    use crate::memory::factory::{Kind, make};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 2_usize << 20;
    let title = vec![0x5A_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0073_usize;
    crate::memory::table::register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    let Some(card) = copy.card() else {
        crate::memory::table::unregister(start, object);
        return;
    };
    crate::list::flights::force(true);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let offset = 1_u64 << 20;
    let declared = crate::memory::back::declared(&copy, start + offset, 64 << 10);
    let mut plan = crate::memory::back::before(host, declared.into_iter().collect());
    let Some(upload) = make(host, Kind::Upload, 16) else {
        panic!("no upload buffer");
    };
    let written = [0x3C_u8; 16];
    let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { at.copy_from_nonoverlapping(written.as_ptr(), 16) };
    run_on_card(host, |list| unsafe {
        list.CopyBufferRegion(&card.card.resource, offset + 300, &upload.resource, 0, 16);
    });
    let compare = crate::memory::back::compare_list(host, &mut plan);
    assert!(host.run_now(&[compare]).is_ok());
    crate::memory::back::after(host, plan);
    crate::list::flights::force(false);
    let place = usize::try_from(offset).unwrap_or(0) + 300;
    assert_eq!(title[place..place + 16], written);
    assert_eq!((title[place - 1], title[place + 16]), (0x5A, 0x5A));
    crate::memory::table::unregister(start, object);
}

/// On the card, committed memory given a residency priority takes it: a
/// block of texture copies given the low one and a target given the high
/// one are each counted, and the device's own value for each is the
/// system's low and high, the normal priority left to memory given none.
/// Only committed memory and heaps take a priority, never a buffer placed
/// in a heap, so the buffers here are committed whatever named heaps hold.
#[test]
fn memory_takes_its_residency_priority() {
    use crate::memory::factory::{Kind, committed};
    use crate::residency::{Priority, prioritise, prioritised};
    use windows::Win32::Graphics::Direct3D12::ID3D12Pageable;
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let low = committed(host, Kind::Unordered, 1 << 16, (true, true)).unwrap();
    let high = committed(host, Kind::Unordered, 1 << 16, (true, true)).unwrap();
    let before = prioritised();
    for (buffer, priority) in [(&low, Priority::Low), (&high, Priority::High)] {
        let pageable: ID3D12Pageable = buffer.resource.cast().unwrap();
        prioritise(host.device(), &pageable, priority);
    }
    let after = prioritised();
    assert_eq!((after.0 - before.0, after.1 - before.1), (1, 1));
}

/// On the card, the event Windows sets when the card's memory budget
/// changes is registered with the card's adapter, and asking whether it was
/// set never waits; each change it tells is counted.
#[test]
fn budget_changes_are_asked_without_waiting() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(adapter) = host.adapter() else {
        return;
    };
    let before = video::budget_changes();
    let started = Instant::now();
    let told = (0..64).filter(|_| video::budget_changed(adapter)).count();
    assert!(started.elapsed().as_millis() < 500);
    assert_eq!(
        video::budget_changes() - before,
        u64::try_from(told).unwrap()
    );
}

/// On the card: a bounded wait of the host's for a fence value nothing
/// signals ends as a hang once its time is past, rather than holding its
/// thread for good, as a wait with no bound did; once the value is
/// signalled the same wait ends done, and a device that is not lost is
/// never taken as lost between the steps.
#[test]
fn card_waits_end_as_hangs_past_their_bound() {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    use windows::Win32::System::Threading::CreateEventW;
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let fence: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let event = unsafe { CreateEventW(None, false, false, None) }.unwrap();
    unsafe { fence.SetEventOnCompletion(1, event) }.unwrap();
    let started = Instant::now();
    let waited = host.bounded_wait(event, "a value nothing signals", Duration::from_secs(2));
    assert_eq!(waited, crate::host::Waited::Hung);
    assert!(started.elapsed() >= Duration::from_secs(2));
    unsafe { fence.Signal(1) }.unwrap();
    let waited = host.bounded_wait(event, "a value signalled", Duration::from_secs(2));
    assert_eq!(waited, crate::host::Waited::Done);
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
}
