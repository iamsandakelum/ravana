//! What a PC list was given of the bind state: arguments the same go
//! unsent, constants changed in part go from the first changed word to the
//! last, a new root signature or new heaps leave no argument standing, and
//! a moved count of the list's other recordings forgets everything.

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_INDEX_BUFFER_VIEW, D3D12_ROOT_SIGNATURE_DESC1,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC, D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0,
    D3D12_VERTEX_BUFFER_VIEW, D3D12SerializeVersionedRootSignature, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT};

use super::Sent;
use crate::pipeline::root::ViewKind;

/// A root signature with no parameters, made on `device`.
fn empty_root(device: &ID3D12Device) -> Option<ID3D12RootSignature> {
    let description = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1::default(),
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    unsafe { D3D12SerializeVersionedRootSignature(&raw const description, &raw mut blob, None) }
        .ok()?;
    let blob = blob?;
    let start = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    let length = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(start, length) };
    unsafe { device.CreateRootSignature::<ID3D12RootSignature>(0, bytes) }.ok()
}

/// Root views and tables the same as held go unsent, another at the same
/// parameter or the same at the other bind point is sent, and every set is
/// counted, sent or unsent.
#[test]
fn arguments_held_go_unsent() {
    let mut sent = Sent::default();
    assert!(sent.view(false, 2, ViewKind::Srv, 0x1000));
    assert!(!sent.view(false, 2, ViewKind::Srv, 0x1000));
    assert!(sent.view(false, 2, ViewKind::Uav, 0x1000));
    assert!(sent.view(true, 2, ViewKind::Uav, 0x1000));
    assert!(sent.table(false, 5, 0x2000));
    assert!(!sent.table(false, 5, 0x2000));
    assert!(sent.table(false, 5, 0x2040));
    assert_eq!(sent.counted, [5, 2]);
}

/// Constants held go unsent; changed in part they go from the first
/// changed word to the last, at that word's place; of another length all
/// of them go.
#[test]
fn constants_go_from_the_first_changed_word_to_the_last() {
    let mut sent = Sent::default();
    let words = [1, 2, 3, 4, 5, 6];
    assert_eq!(sent.words(false, 0, &words), Some((0, &words[..])));
    assert_eq!(sent.words(false, 0, &words), None);
    let changed = [1, 2, 9, 4, 8, 6];
    assert_eq!(sent.words(false, 0, &changed), Some((2, &changed[2..5])));
    assert_eq!(sent.words(false, 0, &changed), None);
    let shorter = [1, 2];
    assert_eq!(sent.words(false, 0, &shorter), Some((0, &shorter[..])));
    assert_eq!(sent.words(true, 0, &shorter), Some((0, &shorter[..])));
}

/// Vertex and index buffers held go unsent, and another goes.
#[test]
fn buffers_held_go_unsent() {
    let mut sent = Sent::default();
    let views = [D3D12_VERTEX_BUFFER_VIEW {
        BufferLocation: 0x4000,
        SizeInBytes: 256,
        StrideInBytes: 16,
    }];
    assert!(sent.vertex(&views));
    assert!(!sent.vertex(&views));
    let moved = [D3D12_VERTEX_BUFFER_VIEW {
        BufferLocation: 0x4100,
        ..views[0]
    }];
    assert!(sent.vertex(&moved));
    let index = D3D12_INDEX_BUFFER_VIEW {
        BufferLocation: 0x8000,
        SizeInBytes: 64,
        Format: DXGI_FORMAT_R16_UINT,
    };
    assert!(sent.index(&index));
    assert!(!sent.index(&index));
    assert!(sent.index(&D3D12_INDEX_BUFFER_VIEW {
        Format: DXGI_FORMAT_R32_UINT,
        ..index
    }));
}

/// A moved count of the list's other recordings forgets everything; the
/// same count keeps it.
#[test]
fn a_moved_count_forgets_what_was_given() {
    let mut sent = Sent::default();
    sent.meet(3);
    assert!(sent.table(false, 1, 0x40));
    sent.meet(3);
    assert!(!sent.table(false, 1, 0x40));
    sent.meet(4);
    assert!(sent.table(false, 1, 0x40));
}

/// On the card: heaps held go unsent and new ones leave no argument of
/// either bind point standing; a new root signature at a bind point
/// leaves none of its own standing and the other's as they were; the
/// pipeline held goes unsent.
#[test]
fn heaps_and_root_signatures_reset_the_arguments() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let heap = |kind, count| -> Option<ID3D12DescriptorHeap> {
        unsafe {
            host.device()
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: count,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
        }
        .ok()
    };
    let (Some(views), Some(samplers), Some(other)) = (
        heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4),
        heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 4),
        heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4),
    ) else {
        return;
    };
    let mut sent = Sent::default();
    assert!(sent.heaps([&views, &samplers]));
    assert!(!sent.heaps([&views, &samplers]));
    assert!(sent.table(false, 0, 0x40));
    assert!(sent.table(true, 0, 0x40));
    assert!(sent.heaps([&other, &samplers]));
    assert!(sent.table(false, 0, 0x40));
    assert!(sent.table(true, 0, 0x40));
    let Some(root) = empty_root(host.device()) else {
        return;
    };
    assert!(sent.root(false, &root));
    assert!(sent.table(false, 0, 0x40));
    assert!(!sent.root(false, &root));
    assert!(!sent.table(false, 0, 0x40));
    sent.roots[0] = None;
    assert!(sent.root(false, &root));
    assert!(sent.table(false, 0, 0x40));
    assert!(!sent.table(true, 0, 0x40));
}
