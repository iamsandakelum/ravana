//! What a bind binds where the title gave nothing, so no program reads an
//! unset heap or root view: for each device, shader-visible heaps of one
//! slot, the null raw view and a point sampler, set where the title bound
//! no heap of their kind, as every root signature lets programs index the
//! heaps directly and the heaps must be set before it; and 64 KiB of zeros
//! a root constant or shader-resource view reads where the title's root
//! argument names no memory.

use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_COMPARISON_FUNC_NEVER,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
    D3D12_FILTER_MIN_MAG_MIP_POINT, D3D12_SAMPLER_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_TEXTURE_ADDRESS_MODE_CLAMP, ID3D12DescriptorHeap, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The bytes of zeros a root view reads where it names nothing: what a
/// constant view can index.
const ZERO_BYTES: usize = 64 << 10;

/// Each device's heaps, view heap first, by the device's identity.
static HEAPS: Mutex<Vec<(usize, [ID3D12DescriptorHeap; 2])>> = Mutex::new(Vec::new());

/// Each device's zeros, by the device's identity.
static ZEROS: Mutex<Vec<(usize, Buffer)>> = Mutex::new(Vec::new());

/// The identity of `host`'s device.
fn device_of(host: &Host) -> usize {
    host.device().as_raw().addr()
}

/// A shader-visible heap of one slot of `kind` on `device`.
fn one_slot(
    device: &ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
) -> Option<ID3D12DescriptorHeap> {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) }.ok()
}

/// The stand-in view and sampler heaps of `host`'s device, made at first
/// ask: the null raw view and a point sampler, clamped, in one slot each;
/// none when the device refuses them.
pub fn heaps(host: &Host) -> Option<[ID3D12DescriptorHeap; 2]> {
    let key = device_of(host);
    let mut made = HEAPS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, heaps)) = made.iter().find(|(device, _)| *device == key) {
        return Some(heaps.clone());
    }
    let device = host.device();
    let views = one_slot(device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?;
    let samplers = one_slot(device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)?;
    let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: 0,
                NumElements: 1,
                StructureByteStride: 0,
                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
            },
        },
    };
    let at = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateShaderResourceView(None, Some(&raw const null), at) };
    let sampler = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        BorderColor: [0.0; 4],
        MinLOD: 0.0,
        MaxLOD: 0.0,
    };
    let at = unsafe { samplers.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateSampler(&raw const sampler, at) };
    let pair = [views, samplers];
    made.push((key, pair.clone()));
    Some(pair)
}

/// The card address of 64 KiB of zeros on `host`'s device, made at first
/// ask; none when the device refuses the buffer.
pub fn zeros(host: &Host) -> Option<u64> {
    let key = device_of(host);
    let mut made = ZEROS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, buffer)) = made.iter().find(|(device, _)| *device == key) {
        return Some(buffer.gpu);
    }
    let buffer = factory::make(host, Kind::Upload, u64::try_from(ZERO_BYTES).ok()?)?;
    if buffer.cpu != 0 {
        let at = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
        unsafe { at.write_bytes(0, ZERO_BYTES) };
    }
    let gpu = buffer.gpu;
    made.push((key, buffer));
    Some(gpu)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
    };
    use windows::core::Interface;

    use super::{heaps, zeros};
    use crate::host::Host;

    /// On WARP: the stand-in heaps are one view heap and one sampler heap,
    /// the same ones when asked again; the zeros are one buffer whose
    /// address is asked back alike.
    #[test]
    fn stands_in() {
        let factory: IDXGIFactory4 =
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
        let adapter: IDXGIAdapter1 = unsafe { factory.EnumWarpAdapter() }.unwrap();
        let host = Host::on(Some(&adapter)).unwrap();
        let [views, samplers] = heaps(&host).unwrap();
        let kinds = [unsafe { views.GetDesc() }, unsafe { samplers.GetDesc() }]
            .map(|description| (description.Type.0, description.NumDescriptors));
        assert_eq!(kinds, [(0, 1), (1, 1)]);
        let [again, _] = heaps(&host).unwrap();
        assert_eq!(again.as_raw(), views.as_raw());
        let first = zeros(&host).unwrap();
        assert_ne!(first, 0);
        assert_eq!(zeros(&host), Some(first));
    }
}
