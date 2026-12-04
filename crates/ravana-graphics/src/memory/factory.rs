//! The PC buffers the memory model is made of, each a committed buffer of
//! at least one byte, row-major, one sample: upload buffers the
//! processor fills; write-back ones whose processor writes hit the cache;
//! shared ones, write-back too, that shaders also write; buffers in the
//! card's own memory that shaders write; read-back buffers. Buffers the
//! processor reaches are mapped once, for good. New memory is made not
//! resident, then resident and mapped before anything names it, where
//! the residency rule asks. A buffer that cannot be made is warned of
//! with its size, and there is none.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_CUSTOM, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_MEMORY_POOL_L0, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use crate::host::Host;
use crate::residency;

/// What a buffer is for, and so where it lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The upload heap, read by the card, filled by the processor.
    Upload,
    /// Write-back memory the processor fills through its cache.
    WriteBack,
    /// Write-back memory shaders also write.
    Shared,
    /// The card's own memory, which shaders write.
    Unordered,
    /// Memory the card writes and the processor reads.
    ReadBack,
}

/// A PC buffer.
#[derive(Debug, Clone)]
pub struct Buffer {
    /// The buffer.
    pub resource: ID3D12Resource,
    /// Its address on the card.
    pub gpu: u64,
    /// Where the processor reaches it; 0 when it cannot.
    pub cpu: usize,
    /// Its bytes.
    pub size: u64,
}

impl Kind {
    /// The heap, resource flags and first state of a buffer of this kind.
    fn shape(
        self,
    ) -> (
        D3D12_HEAP_PROPERTIES,
        D3D12_RESOURCE_FLAGS,
        D3D12_RESOURCE_STATES,
    ) {
        let plain = |kind: D3D12_HEAP_TYPE| D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        };
        let write_back = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        match self {
            Self::Upload => (
                plain(D3D12_HEAP_TYPE_UPLOAD),
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            ),
            Self::WriteBack => (
                write_back,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::Shared => (
                write_back,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::Unordered => (
                plain(D3D12_HEAP_TYPE_DEFAULT),
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::ReadBack => (
                plain(D3D12_HEAP_TYPE_READBACK),
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            ),
        }
    }

    /// Whether the processor reaches buffers of this kind.
    const fn mapped(self) -> bool {
        !matches!(self, Self::Unordered)
    }
}

/// A buffer of `kind` of `size` bytes on `host`'s device, at least one
/// byte; none, with a warning, when the device refuses it.
pub fn make(host: &Host, kind: Kind, size: u64) -> Option<Buffer> {
    let size = size.max(1);
    let (properties, flags, state) = kind.shape();
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let device = host.device();
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            residency::heap_flags(D3D12_HEAP_FLAG_NONE),
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    };
    let Some(resource) = created.ok().and(made) else {
        tracing::warn!(target: "d3d12", ?kind, size, "a PC buffer could not be made");
        return None;
    };
    let resident = resource
        .cast::<ID3D12Pageable>()
        .is_ok_and(|pageable| residency::make_resident(device, &pageable).is_ok());
    if !resident || host.mapped().wait(device).is_err() {
        tracing::warn!(target: "d3d12", ?kind, size, "a PC buffer could not be made resident");
        return None;
    }
    let cpu = if kind.mapped() {
        let mut pointer: *mut c_void = std::ptr::null_mut();
        if unsafe { resource.Map(0, None, Some(&raw mut pointer)) }.is_err() || pointer.is_null() {
            tracing::warn!(target: "d3d12", ?kind, size, "a PC buffer could not be mapped");
            return None;
        }
        pointer.expose_provenance()
    } else {
        0
    };
    let gpu = unsafe { resource.GetGPUVirtualAddress() };
    Some(Buffer {
        resource,
        gpu,
        cpu,
        size,
    })
}
