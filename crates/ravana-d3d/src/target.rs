//! Render targets: a texture pixel programs draw into, with its view in a
//! heap of its own, read back as any texture is.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, ID3D12DescriptorHeap,
};

use crate::error::check;
use crate::{D3dResult, Gpu, TexelFormat, Texture};

/// A texture of one layer and one level drawn into.
#[derive(Debug)]
pub struct RenderTarget {
    /// The texture.
    texture: Texture,
    /// The heap holding its one view.
    heap: ID3D12DescriptorHeap,
}

impl RenderTarget {
    /// A target of `format` of `width` by `height` texels, filled with
    /// zeros.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the texture, the heap or
    /// the view's format.
    pub fn new(gpu: &Gpu, format: TexelFormat, [width, height]: [u32; 2]) -> D3dResult<Self> {
        let texture = Texture::target(gpu, format, [width, height])?;
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap = check("CreateDescriptorHeap", unsafe {
            gpu.device().CreateDescriptorHeap(&raw const desc)
        })?;
        let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        unsafe {
            gpu.device()
                .CreateRenderTargetView(texture.resource(), None, view);
        }
        Ok(Self { texture, heap })
    }

    /// The texture, to read back.
    pub fn texture(&self) -> &Texture {
        &self.texture
    }

    /// Its view, for binding.
    pub(crate) fn view(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() }
    }
}
