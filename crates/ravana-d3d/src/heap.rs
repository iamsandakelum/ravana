//! Shader-visible descriptor heaps of buffer and texture views and of
//! samplers, which programs index directly.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_NONE, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_BUFFER_UAV,
    D3D12_BUFFER_UAV_FLAG_NONE, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_COMPARISON_FUNC_LESS_EQUAL,
    D3D12_COMPARISON_FUNC_NEVER, D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_FILTER, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_SAMPLER_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION, D3D12_SRV_DIMENSION_BUFFER, D3D12_SRV_DIMENSION_TEXTURE1D,
    D3D12_SRV_DIMENSION_TEXTURE1DARRAY, D3D12_SRV_DIMENSION_TEXTURE2D,
    D3D12_SRV_DIMENSION_TEXTURE2DARRAY, D3D12_SRV_DIMENSION_TEXTURE3D,
    D3D12_SRV_DIMENSION_TEXTURECUBE, D3D12_SRV_DIMENSION_TEXTURECUBEARRAY, D3D12_TEX1D_ARRAY_SRV,
    D3D12_TEX1D_ARRAY_UAV, D3D12_TEX1D_SRV, D3D12_TEX1D_UAV, D3D12_TEX2D_ARRAY_SRV,
    D3D12_TEX2D_ARRAY_UAV, D3D12_TEX2D_SRV, D3D12_TEX2D_UAV, D3D12_TEX3D_SRV, D3D12_TEX3D_UAV,
    D3D12_TEXCUBE_ARRAY_SRV, D3D12_TEXCUBE_SRV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    D3D12_TEXTURE_ADDRESS_MODE_WRAP, D3D12_UAV_DIMENSION_BUFFER, D3D12_UAV_DIMENSION_TEXTURE1D,
    D3D12_UAV_DIMENSION_TEXTURE1DARRAY, D3D12_UAV_DIMENSION_TEXTURE2D,
    D3D12_UAV_DIMENSION_TEXTURE2DARRAY, D3D12_UAV_DIMENSION_TEXTURE3D,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_UNKNOWN};

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu, TexelFormat, Texture};

/// The bytes a constant buffer view covers at most.
const CONSTANT_BYTES: u64 = 65_536;

/// The step a constant buffer view's size is counted in.
const CONSTANT_STEP: u64 = 256;

/// How a view of a buffer sees its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferView {
    /// Raw bytes, a dword at a time.
    Raw,
    /// Elements of a format.
    Typed(TexelFormat),
    /// The rows of a constant buffer.
    Constant,
    /// Elements of this many bytes, a structure each.
    Structured(u32),
}

/// The mapping that reads each channel as itself.
const IDENTITY_MAPPING: u32 = 0x1688;

/// How a texture view sees a texture's layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureView {
    /// As one two-dimensional texture: its first layer.
    Single,
    /// As an array of two-dimensional layers.
    Array,
    /// As an array of cubes, six layers each.
    Cubes,
    /// As one cube: its first six layers.
    Cube,
    /// As a volume of slices.
    Volume,
    /// As one row of texels: a one-dimensional texture's first layer.
    Row,
    /// As an array of rows of texels.
    Rows,
}

/// How a sampler filters and addresses texels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SamplerState {
    /// Blends neighbouring texels rather than taking the nearest.
    pub linear: bool,
    /// Wraps coordinates rather than clamping them to the edge.
    pub wrap: bool,
    /// Compares with a depth, passing at or below it.
    pub compare: bool,
}

/// A shader-visible heap of samplers.
#[derive(Debug)]
pub struct SamplerHeap {
    /// The heap.
    heap: ID3D12DescriptorHeap,
    /// Where its first sampler is written.
    start: D3D12_CPU_DESCRIPTOR_HANDLE,
    /// Bytes between samplers.
    stride: usize,
    /// How many samplers it holds.
    count: u32,
}

/// A shader-visible heap of `count` descriptors of `kind`: the heap, its
/// first descriptor's handle and the stride.
///
/// # Errors
///
/// Returns an error when the runtime refuses the heap.
fn shader_heap(
    gpu: &Gpu,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    count: u32,
) -> D3dResult<(ID3D12DescriptorHeap, D3D12_CPU_DESCRIPTOR_HANDLE, usize)> {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: count,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    let heap: ID3D12DescriptorHeap = check("CreateDescriptorHeap", unsafe {
        gpu.device().CreateDescriptorHeap(&raw const desc)
    })?;
    let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let stride = unsafe { gpu.device().GetDescriptorHandleIncrementSize(kind) };
    Ok((heap, start, usize::try_from(stride).unwrap_or(0)))
}

/// The handle of slot `index` of a heap of `count` slots from `start`,
/// `stride` bytes apart.
///
/// # Errors
///
/// Returns [`D3dError::Range`] when `index` is outside the heap.
fn slot(
    start: D3D12_CPU_DESCRIPTOR_HANDLE,
    stride: usize,
    count: u32,
    index: u32,
) -> D3dResult<D3D12_CPU_DESCRIPTOR_HANDLE> {
    if index >= count {
        return Err(D3dError::Range("descriptor index"));
    }
    let at = usize::try_from(index).map_err(|_| D3dError::Range("descriptor index"))?;
    Ok(D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: start.ptr + at * stride,
    })
}

impl SamplerHeap {
    /// A heap of `count` samplers.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the heap.
    pub fn new(gpu: &Gpu, count: u32) -> D3dResult<Self> {
        let (heap, start, stride) = shader_heap(gpu, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, count)?;
        Ok(Self {
            heap,
            start,
            stride,
            count,
        })
    }

    /// Writes a sampler of `state` at `index`.
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Range`] when `index` is outside the heap.
    pub fn sampler(&self, gpu: &Gpu, index: u32, state: SamplerState) -> D3dResult<()> {
        let handle = slot(self.start, self.stride, self.count, index)?;
        let filter = i32::from(state.linear) * 0x15 + i32::from(state.compare) * 0x80;
        let address = if state.wrap {
            D3D12_TEXTURE_ADDRESS_MODE_WRAP
        } else {
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP
        };
        let desc = D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER(filter),
            AddressU: address,
            AddressV: address,
            AddressW: address,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: if state.compare {
                D3D12_COMPARISON_FUNC_LESS_EQUAL
            } else {
                D3D12_COMPARISON_FUNC_NEVER
            },
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: f32::MAX,
        };
        unsafe { gpu.device().CreateSampler(&raw const desc, handle) };
        Ok(())
    }

    /// The heap.
    pub(crate) fn heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }
}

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
    /// Where the card finds the heap's first view.
    pub(crate) fn gpu_start(&self) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() }
    }

    /// Where the card finds the view at `index`; none outside the heap.
    pub(crate) fn gpu_slot(&self, index: u32) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        if index >= self.count {
            return None;
        }
        let step = u64::try_from(self.stride)
            .ok()?
            .checked_mul(u64::from(index))?;
        Some(D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: self.gpu_start().ptr.checked_add(step)?,
        })
    }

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

    /// Writes at `index` a view of `buffer` as `view` sees it, for reading
    /// and writing when `writable`; a constant buffer's view, of its first
    /// 64 KiB at most, is for reading.
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Range`] when `index` is outside the heap or the
    /// buffer is too large for one view.
    pub fn buffer_view(
        &self,
        gpu: &Gpu,
        index: u32,
        buffer: &Buffer,
        view: BufferView,
        writable: bool,
    ) -> D3dResult<()> {
        let handle = slot(self.start, self.stride, self.count, index)?;
        let (format, element, raw) = match view {
            BufferView::Constant => {
                let size = buffer.size().min(CONSTANT_BYTES) / CONSTANT_STEP * CONSTANT_STEP;
                let desc = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                    BufferLocation: buffer.gpu_address(),
                    SizeInBytes: u32::try_from(size).map_err(|_| D3dError::Range("view size"))?,
                };
                unsafe {
                    gpu.device()
                        .CreateConstantBufferView(Some(&raw const desc), handle);
                }
                return Ok(());
            }
            BufferView::Raw if writable => return self.raw_view(gpu, index, Some(buffer)),
            BufferView::Raw => (DXGI_FORMAT_R32_TYPELESS, 4, true),
            BufferView::Typed(format) => (format.dxgi(), u64::from(format.bytes()), false),
            BufferView::Structured(stride) => {
                (DXGI_FORMAT_UNKNOWN, u64::from(stride.max(1)), false)
            }
        };
        let structure = match view {
            BufferView::Structured(stride) => stride,
            _ => 0,
        };
        let elements =
            u32::try_from(buffer.size() / element).map_err(|_| D3dError::Range("view size"))?;
        if writable {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: elements,
                        StructureByteStride: structure,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_NONE,
                    },
                },
            };
            unsafe {
                gpu.device().CreateUnorderedAccessView(
                    Some(buffer.resource()),
                    None,
                    Some(&raw const desc),
                    handle,
                );
            }
            return Ok(());
        }
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: IDENTITY_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: 0,
                    NumElements: elements,
                    StructureByteStride: structure,
                    Flags: if raw {
                        D3D12_BUFFER_SRV_FLAG_RAW
                    } else {
                        D3D12_BUFFER_SRV_FLAG_NONE
                    },
                },
            },
        };
        unsafe {
            gpu.device()
                .CreateShaderResourceView(buffer.resource(), Some(&raw const desc), handle);
        }
        Ok(())
    }

    /// Writes at `index` a view of `texture` as `view` sees it, for reading
    /// and writing when `writable` (writable views see a single texture, a
    /// volume, a row, rows or an array, a cube's faces as an array's
    /// layers).
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Range`] when `index` is outside the heap.
    pub fn texture_view(
        &self,
        gpu: &Gpu,
        index: u32,
        texture: &Texture,
        view: TextureView,
        writable: bool,
    ) -> D3dResult<()> {
        let handle = slot(self.start, self.stride, self.count, index)?;
        let format = texture.format().dxgi();
        let layers = texture.layers();
        if writable {
            let desc = match view {
                TextureView::Single => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_UAV {
                            MipSlice: 0,
                            PlaneSlice: 0,
                        },
                    },
                },
                TextureView::Volume => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture3D: D3D12_TEX3D_UAV {
                            MipSlice: 0,
                            FirstWSlice: 0,
                            WSize: layers,
                        },
                    },
                },
                TextureView::Row => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE1D,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture1D: D3D12_TEX1D_UAV { MipSlice: 0 },
                    },
                },
                TextureView::Rows => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE1DARRAY,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture1DArray: D3D12_TEX1D_ARRAY_UAV {
                            MipSlice: 0,
                            FirstArraySlice: 0,
                            ArraySize: layers,
                        },
                    },
                },
                _ => D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                            MipSlice: 0,
                            FirstArraySlice: 0,
                            ArraySize: layers,
                            PlaneSlice: 0,
                        },
                    },
                },
            };
            unsafe {
                gpu.device().CreateUnorderedAccessView(
                    Some(texture.resource()),
                    None,
                    Some(&raw const desc),
                    handle,
                );
            }
            return Ok(());
        }
        let (dimension, contents) = shader_view(view, texture.levels(), layers);
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: dimension,
            Shader4ComponentMapping: IDENTITY_MAPPING,
            Anonymous: contents,
        };
        unsafe {
            gpu.device().CreateShaderResourceView(
                texture.resource(),
                Some(&raw const desc),
                handle,
            );
        }
        Ok(())
    }

    /// Writes at `index` a view for reading of no 2D texture, which reads
    /// zero and has no size.
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Range`] when `index` is outside the heap.
    pub fn null_texture_view(&self, gpu: &Gpu, index: u32) -> D3dResult<()> {
        let handle = slot(self.start, self.stride, self.count, index)?;
        let (dimension, contents) = shader_view(TextureView::Single, 1, 1);
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: TexelFormat::Rgba32Float.dxgi(),
            ViewDimension: dimension,
            Shader4ComponentMapping: IDENTITY_MAPPING,
            Anonymous: contents,
        };
        unsafe {
            gpu.device().CreateShaderResourceView(
                None::<&ID3D12Resource>,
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

/// The dimension and description of a view for reading of a texture of
/// `levels` levels and `layers` layers, as `view` sees it.
fn shader_view(
    view: TextureView,
    levels: u32,
    layers: u32,
) -> (D3D12_SRV_DIMENSION, D3D12_SHADER_RESOURCE_VIEW_DESC_0) {
    match view {
        TextureView::Volume => (
            D3D12_SRV_DIMENSION_TEXTURE3D,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
        TextureView::Row => (
            D3D12_SRV_DIMENSION_TEXTURE1D,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture1D: D3D12_TEX1D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
        TextureView::Rows => (
            D3D12_SRV_DIMENSION_TEXTURE1DARRAY,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture1DArray: D3D12_TEX1D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    FirstArraySlice: 0,
                    ArraySize: layers,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
        TextureView::Single => (
            D3D12_SRV_DIMENSION_TEXTURE2D,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
        TextureView::Array => (
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    FirstArraySlice: 0,
                    ArraySize: layers,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
        TextureView::Cube => (
            D3D12_SRV_DIMENSION_TEXTURECUBE,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                TextureCube: D3D12_TEXCUBE_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
        TextureView::Cubes => (
            D3D12_SRV_DIMENSION_TEXTURECUBEARRAY,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                TextureCubeArray: D3D12_TEXCUBE_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    First2DArrayFace: 0,
                    NumCubes: layers / 6,
                    ResourceMinLODClamp: 0.0,
                },
            },
        ),
    }
}
