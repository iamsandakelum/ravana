//! Buffers in each kind of memory Ravana places data in.

use std::ffi::c_void;
use std::ptr::NonNull;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_CUSTOM, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_GPU_UPLOAD,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_MEMORY_POOL_L0, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATES, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device13, ID3D12Heap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::error::check;
use crate::{D3dError, D3dResult, Gpu};

/// Where a buffer's memory lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    /// Video memory the CPU cannot see.
    Video,
    /// Video memory the CPU writes through Resizable BAR.
    VideoMapped,
    /// Write-combined system memory for uploads.
    Upload,
    /// Cached system memory the GPU reads and writes over `PCIe`.
    System,
    /// System memory the GPU writes for the CPU to read.
    Readback,
}

impl MemoryKind {
    /// Heap properties and initial state for this kind.
    fn heap(self) -> (D3D12_HEAP_PROPERTIES, D3D12_RESOURCE_STATES) {
        let typed = |kind: D3D12_HEAP_TYPE| D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        };
        match self {
            Self::Video => (typed(D3D12_HEAP_TYPE_DEFAULT), D3D12_RESOURCE_STATE_COMMON),
            Self::VideoMapped => (
                typed(D3D12_HEAP_TYPE_GPU_UPLOAD),
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::Upload => (
                typed(D3D12_HEAP_TYPE_UPLOAD),
                D3D12_RESOURCE_STATE_GENERIC_READ,
            ),
            Self::Readback => (
                typed(D3D12_HEAP_TYPE_READBACK),
                D3D12_RESOURCE_STATE_COPY_DEST,
            ),
            Self::System => (
                D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_CUSTOM,
                    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                    MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
            ),
        }
    }

    /// Whether the CPU can map this kind.
    fn is_mappable(self) -> bool {
        self != Self::Video
    }
}

/// A buffer resource, mapped for the CPU when its memory allows.
#[derive(Debug)]
pub struct Buffer {
    /// The resource.
    resource: ID3D12Resource,
    /// Size in bytes.
    size: u64,
    /// CPU address of the mapping, if mapped.
    mapped: Option<NonNull<u8>>,
    /// Heap the buffer is placed in, kept alive with it.
    heap: Option<ID3D12Heap>,
}

impl Buffer {
    /// Creates a committed buffer of `size` bytes in `kind` memory.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime refuses the buffer or its mapping.
    pub fn committed(gpu: &Gpu, kind: MemoryKind, size: u64, unordered: bool) -> D3dResult<Self> {
        let (properties, state) = kind.heap();
        let desc = buffer_desc(size, flags(unordered, false));
        let mut resource: Option<ID3D12Resource> = None;
        check("CreateCommittedResource", unsafe {
            gpu.device().CreateCommittedResource(
                &raw const properties,
                D3D12_HEAP_FLAG_NONE,
                &raw const desc,
                state,
                None,
                &raw mut resource,
            )
        })?;
        let resource = resource.ok_or(D3dError::Range("committed resource"))?;
        let mapped = if kind.is_mappable() {
            Some(map(&resource)?)
        } else {
            None
        };
        Ok(Self {
            resource,
            size,
            mapped,
            heap: None,
        })
    }

    /// Places a buffer over `size` bytes of this process's memory at
    /// `memory`, opened as a heap, so the GPU reads and writes it in place.
    ///
    /// # Errors
    ///
    /// Returns an error when the device cannot open the memory or place the buffer.
    ///
    /// # Safety
    ///
    /// `memory` is the start of `size` committed bytes, a multiple of 64 KiB,
    /// that stay mapped while the buffer lives.
    pub unsafe fn over_memory(gpu: &Gpu, memory: *const c_void, size: u64) -> D3dResult<Self> {
        let device: ID3D12Device13 = check("cast", gpu.device().cast())?;
        let bytes = usize::try_from(size).map_err(|_| D3dError::Range("memory size"))?;
        let heap: ID3D12Heap = check("OpenExistingHeapFromAddress1", unsafe {
            device.OpenExistingHeapFromAddress1(memory, bytes)
        })?;
        let desc = buffer_desc(size, flags(true, true));
        let mut resource: Option<ID3D12Resource> = None;
        check("CreatePlacedResource", unsafe {
            gpu.device().CreatePlacedResource(
                &heap,
                0,
                &raw const desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut resource,
            )
        })?;
        let resource = resource.ok_or(D3dError::Range("placed resource"))?;
        Ok(Self {
            resource,
            size,
            mapped: None,
            heap: Some(heap),
        })
    }

    /// GPU virtual address of the first byte.
    pub fn gpu_address(&self) -> u64 {
        unsafe { self.resource.GetGPUVirtualAddress() }
    }

    /// Size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Whether the buffer lives in a heap opened over other memory.
    pub fn is_placed(&self) -> bool {
        self.heap.is_some()
    }

    /// Copies `bytes` into a mapped buffer at `offset`. Returns false when the
    /// buffer is not mapped or the range does not fit.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> bool {
        match self.range(offset, bytes.len()) {
            Some(base) => {
                let destination = base.as_ptr().wrapping_add(offset);
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination, bytes.len()) };
                true
            }
            None => false,
        }
    }

    /// Copies from a mapped buffer at `offset` into `out`. Returns false when
    /// the buffer is not mapped or the range does not fit.
    pub fn read(&self, offset: usize, out: &mut [u8]) -> bool {
        match self.range(offset, out.len()) {
            Some(base) => {
                let source = base.as_ptr().wrapping_add(offset);
                unsafe { std::ptr::copy_nonoverlapping(source, out.as_mut_ptr(), out.len()) };
                true
            }
            None => false,
        }
    }

    /// The resource.
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// The mapping, if `len` bytes at `offset` lie inside the buffer.
    fn range(&self, offset: usize, len: usize) -> Option<NonNull<u8>> {
        let size = usize::try_from(self.size).ok()?;
        let end = offset.checked_add(len)?;
        (end <= size).then_some(self.mapped?)
    }
}

/// Resource flags for a buffer.
fn flags(unordered: bool, cross_adapter: bool) -> D3D12_RESOURCE_FLAGS {
    let mut flags = D3D12_RESOURCE_FLAG_NONE;
    if unordered {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    }
    if cross_adapter {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER;
    }
    flags
}

/// The description of a buffer of `size` bytes.
fn buffer_desc(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
    }
}

/// Maps the whole resource and returns its CPU address.
///
/// # Errors
///
/// Returns an error when the runtime refuses the mapping.
fn map(resource: &ID3D12Resource) -> D3dResult<NonNull<u8>> {
    let mut pointer: *mut c_void = std::ptr::null_mut();
    check("Map", unsafe {
        resource.Map(0, None, Some(&raw mut pointer))
    })?;
    NonNull::new(pointer.cast::<u8>()).ok_or(D3dError::Range("mapping"))
}
