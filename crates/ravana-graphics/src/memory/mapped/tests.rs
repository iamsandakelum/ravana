//! Windows in the card's mapped memory: when one goes there, and on the
//! card, a window made there with no card side that holds the title's bytes
//! after a refresh, read by a list out of the card's memory, and let go.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_GPU_UPLOAD,
    ID3D12CommandAllocator, ID3D12GraphicsCommandList,
};
use windows::core::Interface;

use super::{cap_for, goes};
use crate::memory::factory::{self, Kind};

/// A window goes in the card's mapped memory only with the switch on, on a
/// card with GPU upload heaps whose account has room, and while it fits
/// under the cap with the windows there already.
#[test]
fn when_a_window_goes_in_the_cards_memory() {
    let mib = 1_u64 << 20;
    assert!(goes(true, true, true, (0, 4 * mib, 1024 * mib)));
    assert!(goes(true, true, true, (1020 * mib, 4 * mib, 1024 * mib)));
    assert!(!goes(true, true, true, (1021 * mib, 4 * mib, 1024 * mib)));
    assert!(!goes(false, true, true, (0, 4 * mib, 1024 * mib)));
    assert!(!goes(true, false, true, (0, 4 * mib, 1024 * mib)));
    assert!(!goes(true, true, false, (0, 4 * mib, 1024 * mib)));
    assert!(!goes(
        true,
        true,
        true,
        (u64::MAX - 1, 4 * mib, u64::MAX - 1)
    ));
}

/// On the card, with windows forced into the card's mapped memory: a window
/// made there lies in a GPU upload heap with no card side and is counted
/// there; after a refresh its buffer holds the title's bytes, which a list
/// copying out of it into a read-back buffer reads; and the sweep letting
/// it go takes it off the windows there.
#[test]
fn a_window_lies_in_the_cards_mapped_memory() {
    use crate::memory::table::{find, has_window, sweep_mapped, sweep_windows, window_of};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !host.card_mapped() {
        return;
    }
    let size = 8 << 20;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_4000_0000,
        highest: (1 << 37) - 1,
        alignment: 4 << 20,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let sent: Vec<u8> = (0..4096_u32)
        .map(|at| u8::try_from((at * 13 + 7) % 256).unwrap())
        .collect();
    let offset = 0x2000_usize;
    assert!(ravana_sys::safe::write(memory + offset, &sent));
    let address = u64::try_from(memory + offset).unwrap();
    let key = window_of(address, address + 4096);
    super::force(Some(true));
    let window = find(host, address, 4096);
    super::force(None);
    let window = window.unwrap();
    assert!(window.card().is_none());
    assert!(super::holds(key));
    assert!(super::held() >= key.1);
    let mut properties = D3D12_HEAP_PROPERTIES::default();
    unsafe {
        window
            .buffer()
            .resource
            .GetHeapProperties(Some(&raw mut properties), None)
    }
    .unwrap();
    assert_eq!(properties.Type, D3D12_HEAP_TYPE_GPU_UPLOAD);
    window.refresh(address, 4096);
    let back = factory::make(host, Kind::ReadBack, 4096).unwrap();
    let device = host.device();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    let from = address - window.range().0;
    unsafe { list.CopyBufferRegion(&back.resource, 0, &window.buffer().resource, from, 4096) };
    unsafe { list.Close() }.unwrap();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
    let at = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed = unsafe { std::slice::from_raw_parts(at, sent.len()) };
    assert_eq!(landed, sent.as_slice());
    let beside = address + (4 << 20);
    super::force(Some(false));
    let plain = find(host, beside, 64);
    super::force(None);
    let plain = plain.unwrap();
    assert!(!super::holds(window_of(beside, beside + 64)));
    drop((window, plain));
    let later = crate::resource::room::now_ms() + 1_000_000;
    let (gone, _) = sweep_mapped(later, 1_000, 1_000);
    assert!(gone >= 1);
    assert!(!super::holds(key));
    assert!(!has_window(address));
    assert!(has_window(beside));
    sweep_windows(later, 1_000, 1_000);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// The cap on windows in the card's mapped memory is a sixteenth of the
/// card's budget, at most 1 GiB, and 1 GiB when the budget is not known.
#[test]
fn the_cap_follows_the_budget() {
    let mib = 1_u64 << 20;
    assert_eq!(cap_for(7123 * mib), 7123 * mib / 16);
    assert_eq!(cap_for(16 << 30), 1 << 30);
    assert_eq!(cap_for(32 << 30), 1 << 30);
    assert_eq!(cap_for(0), 1 << 30);
}
