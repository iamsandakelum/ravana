//! The presenter on the card: a swap chain made in a window at its client
//! size, resized when the window or the picture's format changes, a
//! picture of no format the flip model shows left unshown, and the title's
//! presents shown through their PC copies.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RTV_DIMENSION_TEXTURE2D,
    ID3D12DescriptorHeap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
    WINDOW_EX_STYLE, WS_POPUP,
};
use windows::core::{Interface, w};

use super::draw::Shown;
use super::places::Checked;
use super::present::{self, InterfacePlane, Picture};
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::queue::Present;
use crate::queue::present::Placement;
use crate::resource::copies::{Ask, RENDER_TARGET, copy_of};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// One presenter test at a time on the card.
static TURN: Mutex<()> = Mutex::new(());

/// A hidden borderless window of `size`, its client area the same size,
/// as an address.
fn window(size: (u32, u32)) -> usize {
    let made = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Ravana presenter test"),
            WS_POPUP,
            0,
            0,
            i32::try_from(size.0).unwrap(),
            i32::try_from(size.1).unwrap(),
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    made.0.expose_provenance()
}

/// Gives the window at `address` the size `size`.
fn resize(address: usize, size: (u32, u32)) {
    let handle = HWND(std::ptr::with_exposed_provenance_mut(address));
    unsafe {
        SetWindowPos(
            handle,
            None,
            0,
            0,
            i32::try_from(size.0).unwrap(),
            i32::try_from(size.1).unwrap(),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .unwrap();
}

/// A picture of `size` in `format` on `host`, readable by shaders.
fn picture(host: &Host, size: (u32, u32), format: u32) -> Picture {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(i32::try_from(format).unwrap()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    Picture {
        shown: Shown {
            resource: made.unwrap(),
            state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            size,
        },
        format,
        view: Some(format),
        overlay: None,
        frame: None,
        places: [Checked::default(); 2],
    }
}

/// Spec 04 3.11.2 and 3.11.3 on the card: the first present makes the
/// swap chain at the window's client size in the picture's family, and the
/// logo's look finds a black picture is not the start screen, presented
/// until its helpers have made what the look needs, however busy the
/// machine, two minutes at most so a broken look fails; a larger
/// window resizes it, and so does a picture of another family, and one
/// with an interface plane, shown in bytes; a picture of a format no back
/// buffer shows is not shown and changes nothing, nor is any picture while
/// the window has no client area, as when minimised, until it has one; and
/// the title's presents show through their PC copies.
#[test]
fn presents_into_the_window() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let shown = window((64, 48));
    present::use_window(shown);
    let bytes = picture(host, (64, 48), 28);
    assert!(present::show(&bytes));
    assert_eq!(present::chain(), Some((64, 48, 28)));
    let looking = Instant::now();
    while present::logo_found().is_none() && looking.elapsed() < Duration::from_secs(120) {
        assert!(present::show(&bytes));
    }
    assert_eq!(present::logo_found(), Some(false));
    shows_the_start_screen_through_the_hook(host);
    resize(shown, (80, 60));
    assert!(present::show(&bytes));
    assert_eq!(present::chain(), Some((80, 60, 28)));
    let ten_bits = picture(host, (64, 48), 24);
    assert!(present::show(&ten_bits));
    assert_eq!(present::chain(), Some((80, 60, 24)));
    let interface = picture(host, (64, 48), 87);
    let two_planes = Picture {
        overlay: Some(InterfacePlane {
            shown: interface.shown,
            view: interface.view,
        }),
        ..ten_bits
    };
    assert!(present::show(&two_planes));
    assert_eq!(present::chain(), Some((80, 60, 28)));
    let floats = picture(host, (64, 48), 2);
    assert!(!present::show(&floats));
    assert_eq!(present::chain(), Some((80, 60, 28)));
    resize(shown, (0, 0));
    assert!(!present::show(&bytes));
    assert_eq!(present::chain(), Some((80, 60, 28)));
    resize(shown, (80, 60));
    assert!(present::show(&bytes));
    assert_eq!(present::chain(), Some((80, 60, 28)));
    shows_presents_through_copies();
    sends_presents_without_a_wait_at_stage_three(host, &bytes);
    let handle = HWND(std::ptr::with_exposed_provenance_mut(shown));
    unsafe { DestroyWindow(handle) }.unwrap();
}

/// Spec 03 3.9 stage 3 on the card, once the logo is over: five presents
/// of `bytes` go to the card without a wait, from a ring of at most three
/// lists, each behind a value of the submit fence the card reaches; below
/// stage 3 the ring is left as it was.
fn sends_presents_without_a_wait_at_stage_three(host: &Host, bytes: &Picture) {
    let looking = Instant::now();
    while present::logo_found().is_some() && looking.elapsed() < Duration::from_secs(10) {
        assert!(present::show(bytes));
    }
    assert_eq!(present::logo_found(), None, "the logo is over");
    crate::list::flights::force_stage(3);
    for _ in 0..5 {
        assert!(present::show(bytes));
    }
    crate::list::flights::force(false);
    let sent = present::ahead_values();
    assert!(!sent.is_empty() && sent.len() <= 3, "{sent:?}");
    assert!(sent.iter().all(|&value| value > 0), "{sent:?}");
    assert!(present::show(bytes));
    assert_eq!(present::ahead_values(), sent);
    host.run_now(&[]).unwrap();
    assert!(sent.iter().all(|&value| value <= host.finished()));
}

/// A title texture of `size` in `format` with `flags`, made at title
/// address `address`, with no PC copy yet: the object, as an address.
fn title_texture(address: u64, size: (u64, u32), format: u32, flags: u32) -> usize {
    let description = ResourceDescription {
        dimension: 3,
        width: size.0,
        height: size.1,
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
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, 0);
    out.expose_provenance()
}

/// Releases the title object at `object` through its own table; the
/// count left.
fn release(object: usize) -> u32 {
    let this = std::ptr::with_exposed_provenance_mut::<c_void>(object);
    let table = unsafe { this.cast::<*const usize>().read() };
    let slot = unsafe { table.wrapping_add(2).read() };
    let release = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void) -> u32>(slot)
    };
    unsafe { release(this) }
}

/// Spec 04 3.11.1 through the hook, in the presenter test's window: a
/// present whose base has no PC copy shows nothing; once the copy is made
/// the present shows it, the swap chain taking the copy's family, and an
/// interface plane larger than it with a copy of its own, as the title
/// presents its two planes, is drawn over it in bytes.
fn shows_presents_through_copies() {
    ravana_sys::probe::install();
    let base = title_texture(0x7730_0000_0000, (40, 30), 87, 0);
    let interface = title_texture(0x7730_0010_0000, (60, 45), 28, 0);
    let alone = Present {
        frame: 9,
        base: Some(base),
        overlay: None,
        parameters: 0,
        placements: [Placement::NONE; 2],
    };
    assert!(!present::show_present(&alone));
    assert!(unsafe { copy_of(base, Ask::Make) }.is_some());
    assert!(present::show_present(&alone));
    assert_eq!(present::chain(), Some((80, 60, 87)));
    assert!(unsafe { copy_of(interface, Ask::Make) }.is_some());
    let both = Present {
        frame: 10,
        overlay: Some(interface),
        ..alone
    };
    assert!(present::show_present(&both));
    assert_eq!(present::chain(), Some((80, 60, 28)));
    assert_eq!(release(base), 0);
    assert_eq!(release(interface), 0);
}

/// Spec 04 3.11.1: until the title's resources have PC copies a present
/// from the hook is shown nothing, with a base or without.
#[test]
fn shows_no_present_without_pc_copies() {
    let given = Present {
        frame: 1,
        base: None,
        overlay: None,
        parameters: 0,
        placements: [Placement::NONE; 2],
    };
    assert!(!present::show_present(&given));
    assert!(!present::show_present(&Present { frame: 2, ..given }));
}

/// The start screen's slate as a clear colour.
const SLATE: [f32; 4] = [32.0 / 255.0, 32.0 / 255.0, 44.0 / 255.0, 1.0];

/// The prompts' white as a clear colour.
const PROMPTS: [f32; 4] = [1.0; 4];

/// A render target of `size` made at title address `address`, its copy
/// made as binding the target makes it, and the start screen drawn into
/// it on the card: the slate everywhere, the prompts' white in the right
/// half of its bottom band.
fn start_screen_target(host: &Host, address: u64, size: (u32, u32)) -> usize {
    let target = title_texture(address, (u64::from(size.0), size.1), 28, RENDER_TARGET);
    let (copy, _) = unsafe { copy_of(target, Ask::Make) }.unwrap();
    let views = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const views) }.unwrap();
    let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let device = host.device();
    let described = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT(28),
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    unsafe { device.CreateRenderTargetView(copy.texture(), Some(&raw const described), view) };
    let mut list = HostList::fresh(host).unwrap();
    list.want(&copy, 0x4);
    let band = i32::try_from(size.1 * 93 / 100).unwrap();
    let left = i32::try_from(size.0 * 3 / 4).unwrap();
    let block = RECT {
        left,
        top: band + 1,
        right: left + 10,
        bottom: band + 3,
    };
    unsafe { list.list().ClearRenderTargetView(view, &SLATE, None) };
    let recording = list.list();
    unsafe { recording.ClearRenderTargetView(view, &PROMPTS, Some(&[block])) };
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    target
}

/// The first picture through the hook: the title's back buffer, a render
/// target whose copy its binding made and the card drew the start screen
/// into, is shown by its presents, and the logo's look over the swap
/// chain's buffer finds the start screen in it.
fn shows_the_start_screen_through_the_hook(host: &Host) {
    ravana_sys::probe::install();
    let screen = start_screen_target(host, 0x7730_0020_0000, (64, 48));
    let start = Present {
        frame: 1,
        base: Some(screen),
        overlay: None,
        parameters: 0,
        placements: [Placement::NONE; 2],
    };
    let looking = Instant::now();
    while present::logo_found() != Some(true) && looking.elapsed() < Duration::from_secs(10) {
        assert!(present::show_present(&start));
    }
    assert_eq!(present::logo_found(), Some(true));
    assert_eq!(present::chain(), Some((64, 48, 28)));
    assert_eq!(release(screen), 0);
}
