//! The card's charge in the process's commit, read before and after card
//! memory is made and let go.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, ID3D12Heap,
};

use crate::video::{card_charge, pc_in_use, video_memory};

/// The bytes of the heap the test makes.
const HEAP: u64 = 256 << 20;

/// How far the figures may stray from the heap's bytes: what other tests'
/// threads take and give back meanwhile.
const SLACK: u64 = 64 << 20;

/// The process's private commit, the card's charge and the PC memory in
/// use, after reading the card's memory anew.
fn read(adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter3) -> (u64, u64, u64) {
    let _ = video_memory(adapter);
    let private = ravana_sys::memory::process().private;
    let card = card_charge();
    (private, card, pc_in_use(private, card))
}

/// On the card: a heap of 256 MiB in the card's own memory adds its size
/// to the process's private commit and as much to the card's charge, so
/// the PC memory in use stays where it was, and letting it go takes both
/// back.
#[test]
fn card_memory_is_charged_apart() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(adapter) = host.adapter() else {
        return;
    };
    if host.software() {
        return;
    }
    let before = read(adapter);
    let description = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    unsafe {
        host.device()
            .CreateHeap(&raw const description, &raw mut heap)
    }
    .unwrap();
    let made = read(adapter);
    drop(heap);
    let after = read(adapter);
    let mib = |figures: (u64, u64, u64)| (figures.0 >> 20, figures.1 >> 20, figures.2 >> 20);
    let told = format!("{:?} {:?} {:?}", mib(before), mib(made), mib(after));
    assert!(made.0 + SLACK >= before.0 + HEAP, "{told}");
    assert!(made.1 + SLACK >= before.1 + HEAP, "{told}");
    assert!(made.2.abs_diff(before.2) <= SLACK, "{told}");
    assert!(after.0 + HEAP <= made.0 + SLACK, "{told}");
    assert!(after.1 + HEAP <= made.1 + SLACK, "{told}");
}

/// The PC memory in use is the private commit less the card's charge, and
/// never less than nothing where the card's use was read after a release.
#[test]
fn pc_memory_is_the_commit_less_the_cards() {
    assert_eq!(pc_in_use(20 << 30, 6 << 30), 14 << 30);
    assert_eq!(pc_in_use(1 << 30, 2 << 30), 0);
}
