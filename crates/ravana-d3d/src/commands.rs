//! Safe recording of compute, copy and query commands.

use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_UAV_BARRIER,
    D3D12_TEXTURE_COPY_LOCATION, ID3D12GraphicsCommandList,
};

use crate::{Buffer, ComputeProgram, DescriptorHeap, SamplerHeap, Timestamps};

/// A command list being recorded by [`crate::Gpu::run`].
#[derive(Debug)]
pub struct Commands<'list> {
    /// The list.
    list: &'list ID3D12GraphicsCommandList,
}

impl<'list> Commands<'list> {
    /// Wraps a list that is open for recording.
    pub(crate) fn new(list: &'list ID3D12GraphicsCommandList) -> Self {
        Self { list }
    }

    /// The list itself, for commands these wrappers do not cover.
    pub fn list(&self) -> &ID3D12GraphicsCommandList {
        self.list
    }

    /// Binds a compute program and its root signature.
    pub fn use_program(&mut self, program: &ComputeProgram) {
        unsafe { self.list.SetComputeRootSignature(program.root_signature()) };
        unsafe { self.list.SetPipelineState(program.pipeline()) };
    }

    /// Sets 32-bit root constants at root parameter `index`.
    pub fn root_constants(&mut self, index: u32, values: &[u32]) {
        let count = u32::try_from(values.len()).unwrap_or(0);
        unsafe {
            self.list
                .SetComputeRoot32BitConstants(index, count, values.as_ptr().cast(), 0);
        }
    }

    /// Makes `heap` the heap programs take views from by index; set before
    /// the program whose root signature indexes it.
    pub fn use_heap(&mut self, heap: &DescriptorHeap) {
        unsafe { self.list.SetDescriptorHeaps(&[Some(heap.heap().clone())]) };
    }

    /// Makes `views` and `samplers` the heaps programs take views and
    /// samplers from by index; set before the program.
    pub fn use_heaps(&mut self, views: &DescriptorHeap, samplers: &SamplerHeap) {
        unsafe {
            self.list
                .SetDescriptorHeaps(&[Some(views.heap().clone()), Some(samplers.heap().clone())]);
        }
    }

    /// Copies a texture layer to or from a buffer, as `destination` and
    /// `source` locate them.
    pub(crate) fn copy_region(
        &mut self,
        destination: D3D12_TEXTURE_COPY_LOCATION,
        source: D3D12_TEXTURE_COPY_LOCATION,
    ) {
        unsafe {
            self.list
                .CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None);
        }
        drop(ManuallyDrop::into_inner(destination.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
    }

    /// Binds `buffer` as the root constant buffer view at `index`.
    pub fn root_cbv(&mut self, index: u32, buffer: &Buffer) {
        unsafe {
            self.list
                .SetComputeRootConstantBufferView(index, buffer.gpu_address());
        }
    }

    /// Binds `buffer` as the root shader resource view at `index`.
    pub fn root_srv(&mut self, index: u32, buffer: &Buffer) {
        unsafe {
            self.list
                .SetComputeRootShaderResourceView(index, buffer.gpu_address());
        }
    }

    /// Binds `buffer` as the root unordered access view at `index`.
    pub fn root_uav(&mut self, index: u32, buffer: &Buffer) {
        unsafe {
            self.list
                .SetComputeRootUnorderedAccessView(index, buffer.gpu_address());
        }
    }

    /// Dispatches thread groups.
    pub fn dispatch(&mut self, x: u32, y: u32, z: u32) {
        unsafe { self.list.Dispatch(x, y, z) };
    }

    /// Orders all unordered accesses before and after this point.
    pub fn uav_barrier(&mut self) {
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: ManuallyDrop::new(None),
                }),
            },
        };
        unsafe { self.list.ResourceBarrier(&[barrier]) };
    }

    /// Copies `size` bytes from the start of `source` to the start of `destination`.
    pub fn copy(&mut self, destination: &Buffer, source: &Buffer, size: u64) {
        unsafe {
            self.list
                .CopyBufferRegion(destination.resource(), 0, source.resource(), 0, size);
        }
    }

    /// Writes timestamp `index`.
    pub fn timestamp(&mut self, timestamps: &Timestamps, index: u32) {
        unsafe {
            self.list
                .EndQuery(timestamps.heap(), D3D12_QUERY_TYPE_TIMESTAMP, index);
        }
    }

    /// Resolves every timestamp into its readback buffer.
    pub fn resolve(&mut self, timestamps: &Timestamps) {
        unsafe {
            self.list.ResolveQueryData(
                timestamps.heap(),
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                timestamps.count(),
                timestamps.readback().resource(),
                0,
            );
        }
    }
}
