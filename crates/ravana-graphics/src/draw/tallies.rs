//! The buffers translated programs add their counts to and the processor
//! reads: each made zeroed the first time a view heap shows it, through a
//! raw view in a slot the heap keeps below its null slot.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// Makes at the PC view heap slot at processor handle `at` the raw view
/// of the buffer of `bytes` bytes that `tally` holds, made zeroed on
/// `host` the first time; whether there is one, none where it could not
/// be had.
pub fn view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    tally: &OnceLock<Option<Buffer>>,
    bytes: u32,
) -> bool {
    let made = tally.get_or_init(|| {
        let buffer = factory::make(host, Kind::Shared, u64::from(bytes))?;
        if buffer.cpu != 0 {
            let size = usize::try_from(buffer.size).unwrap_or(0);
            unsafe {
                std::ptr::write_bytes(
                    std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu),
                    0,
                    size,
                );
            }
        }
        Some(buffer)
    });
    let Some(buffer) = made else {
        return false;
    };
    let description = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: bytes / 4,
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
            },
        },
    };
    unsafe {
        host.device().CreateUnorderedAccessView(
            &buffer.resource,
            None,
            Some(&raw const description),
            at,
        );
    }
    true
}

/// The dwords now of the buffer of `bytes` bytes that `tally` holds; none
/// without it, or where the processor cannot read it.
pub fn now(tally: &OnceLock<Option<Buffer>>, bytes: u32) -> Option<Vec<u32>> {
    let buffer = tally.get()?.as_ref().filter(|buffer| buffer.cpu != 0)?;
    let dwords = usize::try_from(bytes / 4).ok()?;
    Some(
        (0..dwords)
            .map(|dword| {
                let at = std::ptr::with_exposed_provenance::<u32>(buffer.cpu + dword * 4);
                unsafe { at.read_volatile() }
            })
            .collect(),
    )
}
