//! Shader-visible descriptor heaps of buffer views, which programs index
//! directly.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_UAV_DIMENSION_BUFFER,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu};

/// A shader-visible heap of resource views.
#[derive(Debug)]
pub struct DescriptorHeap {
    /// The heap.
    heap: ID3D12DescriptorHeap,
    /// Where its first descriptor is written.
    start: D3D12_CPU_DESCRIPTOR_HANDLE,
    /// Bytes between descriptors.
    stride: usize,
    /// How many descriptors it holds.
    count: u32,
}

impl DescriptorHeap {
    /// A heap of `count` views.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the heap.
    pub fn new(gpu: &Gpu, count: u32) -> D3dResult<Self> {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: count,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap = check("CreateDescriptorHeap", unsafe {
            gpu.device().CreateDescriptorHeap(&raw const desc)
        })?;
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let stride = unsafe {
            gpu.device()
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        Ok(Self {
            heap,
            start,
            stride: usize::try_from(stride).unwrap_or(0),
            count,
        })
    }

    /// Writes at `index` a raw view reading and writing `buffer`, or a view
    /// of nothing, which reads zero and drops writes.
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Range`] when `index` is outside the heap or the
    /// buffer is too large for one view.
    pub fn raw_view(&self, gpu: &Gpu, index: u32, buffer: Option<&Buffer>) -> D3dResult<()> {
        if index >= self.count {
            return Err(D3dError::Range("descriptor index"));
        }
        let elements = buffer.map_or(0, |buffer| buffer.size() / 4);
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: 0,
                    NumElements: u32::try_from(elements)
                        .map_err(|_| D3dError::Range("view size"))?,
                    StructureByteStride: 0,
                    CounterOffsetInBytes: 0,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                },
            },
        };
        let slot = usize::try_from(index).map_err(|_| D3dError::Range("descriptor index"))?;
        let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.start.ptr + slot * self.stride,
        };
        unsafe {
            gpu.device().CreateUnorderedAccessView(
                buffer.map(Buffer::resource),
                None,
                Some(&raw const desc),
                handle,
            );
        }
        Ok(())
    }

    /// The heap.
    pub(crate) fn heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }
}
