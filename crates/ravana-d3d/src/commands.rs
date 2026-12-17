//! Safe recording of compute, draw, copy and query commands.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_TEXTURE_COPY_LOCATION, D3D12_VERTEX_BUFFER_VIEW,
    D3D12_VIEWPORT, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList6,
};
use windows::core::Interface;

use crate::{
    Buffer, ComputeProgram, DescriptorHeap, GraphicsProgram, RenderTarget, SamplerHeap, Timestamps,
    TopLevel,
};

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

    /// Binds a graphics program and its root signature.
    pub fn use_graphics(&mut self, program: &GraphicsProgram) {
        unsafe { self.list.SetGraphicsRootSignature(program.root_signature()) };
        unsafe { self.list.SetPipelineState(program.pipeline()) };
    }

    /// Points the graphics root table at `index` to the start of `heap`.
    pub fn graphics_root_heap(&mut self, index: u32, heap: &DescriptorHeap) {
        let start = heap.gpu_start();
        unsafe { self.list.SetGraphicsRootDescriptorTable(index, start) };
    }

    /// Sets 32-bit graphics root constants at root parameter `index`.
    pub fn graphics_root_constants(&mut self, index: u32, values: &[u32]) {
        let count = u32::try_from(values.len()).unwrap_or(0);
        unsafe {
            self.list
                .SetGraphicsRoot32BitConstants(index, count, values.as_ptr().cast(), 0);
        }
    }

    /// Binds `buffer` as the graphics root unordered access view at `index`.
    pub fn graphics_root_uav(&mut self, index: u32, buffer: &Buffer) {
        unsafe {
            self.list
                .SetGraphicsRootUnorderedAccessView(index, buffer.gpu_address());
        }
    }

    /// Draws the first `vertices` vertices of `buffer`, `stride` bytes each,
    /// input slot `n` reading each from byte `offsets[n]` of it, as a list
    /// of triangles over `width` by `height` pixels with no render target
    /// bound, so what the pixel programs write to views is all they leave.
    pub fn draw_triangles(&mut self, input: (&Buffer, u32, &[u32]), vertices: u32, area: [u32; 2]) {
        self.draw_instances(input, [vertices, 1], area);
    }

    /// Draws `vertices` vertices, reading no vertex buffer, as a list of
    /// triangles over `width` by `height` pixels into `target`.
    pub fn draw_triangles_into(&mut self, target: &RenderTarget, vertices: u32, area: [u32; 2]) {
        unsafe {
            self.list
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }
        self.set_area(area);
        let view = target.view();
        unsafe {
            self.list
                .OMSetRenderTargets(1, Some(&raw const view), false, None);
        }
        unsafe { self.list.DrawInstanced(vertices, 1, 0, 0) };
    }

    /// Draws `instances` instances of the first `vertices` vertices of
    /// `buffer`, as [`Commands::draw_triangles`] draws one, each instance's
    /// triangles after those of the one before.
    pub fn draw_instances(
        &mut self,
        (buffer, stride, offsets): (&Buffer, u32, &[u32]),
        [vertices, instances]: [u32; 2],
        [width, height]: [u32; 2],
    ) {
        let size = u32::try_from(buffer.size()).unwrap_or(u32::MAX);
        let views: Vec<D3D12_VERTEX_BUFFER_VIEW> = offsets
            .iter()
            .map(|&offset| D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: buffer.gpu_address() + u64::from(offset),
                SizeInBytes: size.saturating_sub(offset),
                StrideInBytes: stride,
            })
            .collect();
        unsafe {
            self.list
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }
        unsafe { self.list.IASetVertexBuffers(0, Some(&views)) };
        self.set_area([width, height]);
        unsafe { self.list.DrawInstanced(vertices, instances, 0, 0) };
    }

    /// Dispatches `groups` thread groups of the bound mesh program over
    /// `area`, a width and height in pixels, with no render target bound,
    /// so what its programs write to views is all they leave; nothing where
    /// the list cannot dispatch mesh programs.
    pub fn dispatch_mesh(&mut self, [x, y, z]: [u32; 3], area: [u32; 2]) {
        self.set_area(area);
        if let Ok(list) = self.list.cast::<ID3D12GraphicsCommandList6>() {
            unsafe { list.DispatchMesh(x, y, z) };
        }
    }

    /// Dispatches `groups` thread groups of the bound mesh program over
    /// `area`, a width and height in pixels, into `target`; nothing where
    /// the list cannot dispatch mesh programs.
    pub fn dispatch_mesh_into(&mut self, target: &RenderTarget, groups: [u32; 3], area: [u32; 2]) {
        self.set_area(area);
        let view = target.view();
        unsafe {
            self.list
                .OMSetRenderTargets(1, Some(&raw const view), false, None);
        }
        if let Ok(list) = self.list.cast::<ID3D12GraphicsCommandList6>() {
            let [x, y, z] = groups;
            unsafe { list.DispatchMesh(x, y, z) };
        }
    }

    /// Sets the viewport and scissor to `width` by `height` pixels and
    /// binds no render target.
    fn set_area(&mut self, [width, height]: [u32; 2]) {
        let float = |pixels: u32| f32::from(u16::try_from(pixels).unwrap_or(u16::MAX));
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: float(width),
            Height: float(height),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let edge = |pixels: u32| i32::try_from(pixels).unwrap_or(i32::MAX);
        let scissor = RECT {
            left: 0,
            top: 0,
            right: edge(width),
            bottom: edge(height),
        };
        unsafe { self.list.RSSetViewports(&[viewport]) };
        unsafe { self.list.RSSetScissorRects(&[scissor]) };
        unsafe { self.list.OMSetRenderTargets(0, None, false, None) };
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

    /// Binds the table of one view at slot `slot` of `heap` at root
    /// parameter `index`; nothing for a slot outside the heap.
    pub fn root_table(&mut self, index: u32, heap: &DescriptorHeap, slot: u32) {
        if let Some(start) = heap.gpu_slot(slot) {
            unsafe { self.list.SetComputeRootDescriptorTable(index, start) };
        }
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

    /// Binds the top level `top` as the root shader resource view at
    /// `index`, for ray queries.
    pub fn root_structure(&mut self, index: u32, top: &TopLevel) {
        unsafe {
            self.list
                .SetComputeRootShaderResourceView(index, top.gpu_address());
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
