//! Views flipped between the guard and a texture while the card reads
//! them: dispatches load from a slot the processor rewrites from the guard
//! to a texture as large as the guard covers and back, and every texel
//! they read is zero or the texture's own, with the device kept.

use std::mem::ManuallyDrop;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_DESCRIPTOR_RANGE, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_ROOT_CONSTANTS,
    D3D12_ROOT_DESCRIPTOR, D3D12_ROOT_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER,
    D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER_TYPE_UAV,
    D3D12_ROOT_SIGNATURE_DESC, D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_VISIBILITY_ALL, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    D3D12SerializeRootSignature, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::group::{self, Key, Shape};
use crate::views::Views;

/// The texture's width.
const WIDTH: u32 = 4096;

/// Its height: as many rows as keep it 1 MiB and more under the guard's
/// heap.
const HEIGHT: u32 = 3968;

/// What each of its texels holds.
const FILL: u32 = 0x1234_5678;

/// Dispatches recorded in each list.
const PER_LIST: u32 = 500;

/// Lists run at least.
const LISTS: u32 = 20;

/// Flips the processor makes at least.
const FLIPS: u64 = 100_000;

/// The program: each lane loads 64 texels spread over the whole texture
/// and counts those that are neither zero nor the fill.
const PROGRAM: &str = r"
Texture2DArray<uint> shown : register(t0);
RWByteAddressBuffer odd : register(u0);
cbuffer Values : register(b0) { uint seed; uint width; uint height; uint fill; };
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint x = (id.x * 2654435761u + seed) % width;
    uint y = ((id.x ^ seed) * 40503u) % height;
    uint wrong = 0;
    for (uint i = 0; i < 64; i++) {
        uint texel = shown.Load(int4((x + i * 977u) % width, (y + i * 613u) % height, 0, 0));
        wrong += (texel != 0 && texel != fill) ? 1u : 0u;
    }
    if (wrong != 0) {
        odd.InterlockedAdd(0, wrong);
    }
}
";

/// The properties of a heap of `kind`.
fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    }
}

/// A buffer of `bytes` with `flags`.
fn buffer(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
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
    }
}

/// A committed resource of `desc` in a heap of `kind`, starting in `state`.
fn committed(
    device: &ID3D12Device,
    kind: D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let properties = heap(kind);
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// The root signature: the view's table at `t0`, the count at `u0`, and
/// four constants at `b0`.
fn root(device: &ID3D12Device) -> ID3D12RootSignature {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &raw const range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 4,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: 3,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: std::ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    let mut blob: Option<ID3DBlob> = None;
    unsafe {
        D3D12SerializeRootSignature(
            &raw const desc,
            D3D_ROOT_SIGNATURE_VERSION_1,
            &raw mut blob,
            None,
        )
    }
    .unwrap();
    let blob = blob.unwrap();
    let start = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    let length = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(start, length) };
    unsafe { device.CreateRootSignature(0, bytes) }.unwrap()
}

/// The pipeline running [`PROGRAM`] under `root`.
fn pipeline(device: &ID3D12Device, root: &ID3D12RootSignature) -> ID3D12PipelineState {
    let program = ravana_d3d::compile_hlsl(PROGRAM, "main", "cs_5_1").unwrap();
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: program.as_ptr().cast(),
            BytecodeLength: program.len(),
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const desc) };
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    made.unwrap()
}

/// Runs `list`, closed, on `queue` and waits for it through `fence`, whose
/// next value is `value`.
fn run_and_wait(
    queue: &ID3D12CommandQueue,
    list: &ID3D12GraphicsCommandList,
    fence: &ID3D12Fence,
    value: u64,
) {
    unsafe { list.Close() }.unwrap();
    let base: ID3D12CommandList = list.cast().unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(base)]) };
    unsafe { queue.Signal(fence, value) }.unwrap();
    while unsafe { fence.GetCompletedValue() } < value {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The texture filled with [`FILL`] on `queue`, in the shader-resource
/// state.
fn filled_texture(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    allocator: &ID3D12CommandAllocator,
    fence: &ID3D12Fence,
) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(WIDTH),
        Height: HEIGHT,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R32_UINT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let bytes = unsafe { device.GetResourceAllocationInfo(0, &[desc]) }.SizeInBytes;
    assert!(super::residence::guard_covers(bytes), "{bytes}");
    let texture = committed(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        &desc,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let pitch = WIDTH * 4;
    let staged = u64::from(pitch) * u64::from(HEIGHT);
    let upload = committed(
        device,
        D3D12_HEAP_TYPE_UPLOAD,
        &buffer(staged, D3D12_RESOURCE_FLAG_NONE),
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    let mut mapped = std::ptr::null_mut();
    unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let count = usize::try_from(staged / 4).unwrap();
    unsafe { std::slice::from_raw_parts_mut(mapped.cast::<u32>(), count) }.fill(FILL);
    unsafe { upload.Unmap(0, None) };
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, allocator, None) }
            .unwrap();
    let destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R32_UINT,
                    Width: WIDTH,
                    Height: HEIGHT,
                    Depth: 1,
                    RowPitch: pitch,
                },
            },
        },
    };
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    drop(ManuallyDrop::into_inner(destination.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    let barrier = crate::present::transition(
        &texture,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    );
    unsafe { list.ResourceBarrier(&[barrier]) };
    run_and_wait(queue, &list, fence, 1);
    texture
}

/// The group of 2D views of the texture the dispatches read.
const KEY: Key = Key {
    shape: Shape {
        dimension: 4,
        mip: 0,
        levels: u32::MAX,
        first: 0,
        slices: 1,
        plane: 0,
        min_lod: 0,
    },
    format: 42,
    mapping: 0x1688,
    writable: false,
};

/// Writes the views of `texture` over `slots`.
fn show_texture(views: &Views, slots: &Range<u32>, texture: &ID3D12Resource) {
    let real = group::shader_resource_views(&KEY.shape, KEY.format, KEY.mapping);
    for (index, words) in slots.clone().zip(real) {
        views.shader_resource(index, Some(texture), &group::shader_resource_desc(words));
    }
}

/// A thread flipping `slots` between the guard and `texture` until `done`,
/// counting its flips in `flips`.
fn flipper(
    slots: Range<u32>,
    texture: ID3D12Resource,
    done: Arc<AtomicBool>,
    flips: Arc<AtomicU64>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let views = crate::title::title().views().unwrap();
        let mut guard = true;
        while !done.load(Ordering::Acquire) {
            if guard {
                assert!(super::guard::show(views, &KEY, &slots));
            } else {
                show_texture(views, &slots, &texture);
            }
            crate::directory::publish();
            guard = !guard;
            flips.fetch_add(1, Ordering::Relaxed);
        }
    })
}

/// What the dispatches of one list read with.
struct Reading<'a> {
    /// The device.
    device: &'a ID3D12Device,
    /// The views' heap.
    views: &'a Views,
    /// The slot read.
    slot: u32,
    /// The root signature.
    root: &'a ID3D12RootSignature,
    /// The pipeline.
    pipeline: &'a ID3D12PipelineState,
    /// The count of texels read wrong.
    odd: &'a ID3D12Resource,
}

impl Reading<'_> {
    /// A list of [`PER_LIST`] dispatches reading the slot, the `nth`,
    /// closed later by its runner, with its allocator.
    fn list(&self, nth: u32) -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
        let allocator: ID3D12CommandAllocator = unsafe {
            self.device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        }
        .unwrap();
        let list: ID3D12GraphicsCommandList = unsafe {
            self.device.CreateCommandList(
                0,
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                &allocator,
                self.pipeline,
            )
        }
        .unwrap();
        let table = self.views.gpu_handle(self.slot).unwrap();
        let odd = unsafe { self.odd.GetGPUVirtualAddress() };
        unsafe { list.SetDescriptorHeaps(&[Some(self.views.heap().clone())]) };
        unsafe { list.SetComputeRootSignature(self.root) };
        unsafe { list.SetComputeRootDescriptorTable(0, table) };
        unsafe { list.SetComputeRootUnorderedAccessView(1, odd) };
        for dispatch in 0..PER_LIST {
            let constants = [dispatch * 7919 + nth * 104_729, WIDTH, HEIGHT, FILL];
            unsafe { list.SetComputeRoot32BitConstants(2, 4, constants.as_ptr().cast(), 0) };
            unsafe { list.Dispatch(64, 1, 1) };
        }
        (allocator, list)
    }
}

/// The count of texels read wrong, copied back from `odd` on `queue`,
/// waited for through `fence` at `value`.
fn count_read_back(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    odd: &ID3D12Resource,
    fence: &ID3D12Fence,
    value: u64,
) -> u32 {
    let readback = committed(
        device,
        D3D12_HEAP_TYPE_READBACK,
        &buffer(256, D3D12_RESOURCE_FLAG_NONE),
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let tail: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &tail, None) }
            .unwrap();
    let barrier = crate::present::transition(
        odd,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    unsafe { list.ResourceBarrier(&[barrier]) };
    unsafe { list.CopyBufferRegion(&readback, 0, odd, 0, 4) };
    run_and_wait(queue, &list, fence, value);
    let mut mapped = std::ptr::null_mut();
    let range = D3D12_RANGE { Begin: 0, End: 4 };
    unsafe { readback.Map(0, Some(&raw const range), Some(&raw mut mapped)) }.unwrap();
    let wrong = unsafe { mapped.cast::<u32>().read() };
    unsafe { readback.Unmap(0, None) };
    wrong
}

/// Dispatches read a view the processor flips between the guard and a
/// texture as large as the guard covers, a hundred thousand times or more:
/// every texel read is zero or the texture's, and the device is kept.
#[test]
fn flips_under_readers_never_fault() {
    let Some(card) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(card.device());
    let Some(views) = crate::title::title().views() else {
        return;
    };
    let device = card.device();
    let desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&raw const desc) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let setup: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let texture = filled_texture(device, &queue, &setup, &fence);
    let odd = committed(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        &buffer(256, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS),
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    );
    let root = root(device);
    let pipeline = pipeline(device, &root);
    let count = group::shader_resource_views(&KEY.shape, KEY.format, KEY.mapping).len();
    let slots = crate::views::reserve(u32::try_from(count).unwrap()).unwrap();
    show_texture(views, &slots, &texture);
    let done = Arc::new(AtomicBool::new(false));
    let flips = Arc::new(AtomicU64::new(0));
    let thread = flipper(
        slots.clone(),
        texture.clone(),
        Arc::clone(&done),
        Arc::clone(&flips),
    );
    let reading = Reading {
        device,
        views,
        slot: slots.start,
        root: &root,
        pipeline: &pipeline,
        odd: &odd,
    };
    let started = Instant::now();
    let mut value = 1;
    let mut lists = 0;
    while (lists < LISTS || flips.load(Ordering::Relaxed) < FLIPS)
        && started.elapsed() < Duration::from_secs(20)
    {
        let (_allocator, list) = reading.list(lists);
        value += 1;
        run_and_wait(&queue, &list, &fence, value);
        lists += 1;
    }
    done.store(true, Ordering::Release);
    thread.join().unwrap();
    let wrong = count_read_back(device, &queue, &odd, &fence, value + 1);
    assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok());
    let flipped = flips.load(Ordering::Relaxed);
    assert!(flipped >= FLIPS, "{flipped} flips");
    assert_eq!(wrong, 0);
    crate::views::release(slots);
}
