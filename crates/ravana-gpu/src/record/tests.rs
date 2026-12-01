//! A frame drawn through the game's own calls: a console list sets the
//! root signature, the pipeline, a vertex buffer in title memory, a render
//! target from its record, the viewport and barriers, clears and draws
//! rectangle lists, and a console queue runs it. The PC texture behind the
//! console target then holds what the rectangle tests draw directly. Runs
//! on the PC's device and skips without one.

use std::ffi::c_void;

use windows::Win32::Foundation::RECT;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_VIEWPORT, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12CommandSignature, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12QueryHeap,
    ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32G32B32A32_FLOAT};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use super::VertexView;
use crate::calls;
use crate::pipeline::rect_tests::{
    CLEAR, RECTANGLES, SIZE, STRIDE, TARGET_FORMAT, expected, readback, vertices,
};

/// How long a test waits for the GPU, in milliseconds.
const WAIT_MS: u32 = 10_000;

/// `ExecuteCommandLists` of a queue.
type Execute = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);

/// `Write64BitValueBottomOfPipeX` of a list.
type Write = unsafe extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32;

/// `Signal` of a queue.
type Signal = unsafe extern "system" fn(*mut c_void, *mut c_void, u64) -> i32;

/// `SetEventOnCompletion` of a fence.
type Completion = unsafe extern "system" fn(*mut c_void, u64, *mut c_void) -> i32;

/// The function in slot `slot` of the method table of the object at
/// `this`.
fn method(this: *mut c_void, slot: usize) -> *const () {
    let table = unsafe { this.cast::<*const *const ()>().read() };
    let entry = table.wrapping_add(slot);
    unsafe { entry.read() }
}

/// A console root signature with no parameters.
fn empty_root() -> *mut c_void {
    root_of(&[crate::signature::MAGIC, 2, 0, 0, 0])
}

/// A console object made by `create` with interface `iid`.
fn made(
    iid: windows::core::GUID,
    create: impl FnOnce(*const windows::core::GUID, *mut *mut c_void) -> i32,
) -> *mut c_void {
    let mut out: *mut c_void = std::ptr::null_mut();
    assert_eq!(create(&raw const iid, &raw mut out), 0);
    out
}

/// A texture barrier on console resource `resource`, as the game passes
/// one: syncs, accesses and layouts before and after, every subresource.
fn texture_barrier(
    resource: *mut c_void,
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
) -> [u32; 16] {
    let address = resource.expose_provenance() as u64;
    let low = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    let high = u32::try_from(address >> 32).unwrap();
    [
        sync[0],
        sync[1],
        access[0],
        access[1],
        layout[0],
        layout[1],
        low,
        high,
        u32::MAX,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ]
}

/// Records one texture barrier group of `barrier` into console list
/// `list`.
fn barrier(list: *mut c_void, barrier: &[u32; 16]) {
    let address = std::ptr::from_ref(barrier).expose_provenance() as u64;
    let group: [u32; 4] = [
        1,
        1,
        u32::try_from(address & 0xFFFF_FFFF).unwrap(),
        u32::try_from(address >> 32).unwrap(),
    ];
    unsafe { calls::barrier(list, 1, std::ptr::from_ref(&group).cast()) };
}

/// Copies the PC texture `texture` back on `device` and gives its texels,
/// four floats each, row by row.
fn read_back(device: &ID3D12Device, texture: &ID3D12Resource) -> Vec<f32> {
    read_back_bytes(device, texture, DXGI_FORMAT_R32G32B32A32_FLOAT, 16)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect()
}

/// Copies the first level of PC texture `texture` back on `device`, read in
/// `format` of `texel` bytes, and gives its rows packed tight.
fn read_back_bytes(
    device: &ID3D12Device,
    texture: &ID3D12Resource,
    format: DXGI_FORMAT,
    texel: u32,
) -> Vec<u8> {
    let row = SIZE * texel;
    let pitch = row.next_multiple_of(256);
    let read = readback(device, u64::from(pitch * SIZE));
    let desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&raw const desc) }.unwrap();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    let destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&read) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: SIZE,
                    Height: SIZE,
                    Depth: 1,
                    RowPitch: pitch,
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    unsafe { list.Close() }.unwrap();
    let base: ID3D12CommandList = list.cast().unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(base)]) };
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.unwrap();
    unsafe { fence.SetEventOnCompletion(1, event) }.unwrap();
    let waited = unsafe { WaitForSingleObject(event, WAIT_MS) };
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    assert_eq!(
        waited, WAIT_OBJECT_0,
        "the GPU did not finish the copy back"
    );
    let (row, pitch) = (
        usize::try_from(row).unwrap(),
        usize::try_from(pitch).unwrap(),
    );
    let rows = usize::try_from(SIZE).unwrap();
    let mut mapped: *mut c_void = std::ptr::null_mut();
    let whole = D3D12_RANGE {
        Begin: 0,
        End: pitch * rows,
    };
    unsafe { read.Map(0, Some(&raw const whole), Some(&raw mut mapped)) }.unwrap();
    let mut bytes = Vec::with_capacity(row * rows);
    for line in 0..rows {
        let start = mapped.cast::<u8>().wrapping_add(line * pitch);
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row) });
    }
    unsafe { read.Unmap(0, None) };
    bytes
}

/// Sets on console list `list` root signature and pipeline `objects`,
/// rectangle lists, vertex buffer `view`, the render target whose record
/// is at `record`, and a viewport and scissor covering the target.
fn set_state(list: *mut c_void, objects: [*mut c_void; 2], view: &VertexView, record: u64) {
    let size = f32::from(u16::try_from(SIZE).unwrap());
    let viewport = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: size,
        Height: size,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let edge = i32::try_from(SIZE).unwrap();
    let scissor = RECT {
        left: 0,
        top: 0,
        right: edge,
        bottom: edge,
    };
    unsafe { calls::set_graphics_root(list, objects[0]) };
    unsafe { calls::set_pipeline(list, objects[1]) };
    unsafe { calls::set_topology(list, 17) };
    unsafe { calls::set_vertex_buffers(list, 0, 1, std::ptr::from_ref(view)) };
    unsafe { calls::set_targets(list, 1, &raw const record, 0, std::ptr::null()) };
    unsafe { calls::set_viewports(list, 1, &raw const viewport) };
    unsafe { calls::set_scissors(list, 1, &raw const scissor) };
}

/// A console list of type `kind`, open.
fn console_list(kind: u32) -> *mut c_void {
    made(ID3D12GraphicsCommandList::IID, |iid, out| unsafe {
        crate::list::create_list(
            std::ptr::null_mut(),
            0,
            kind,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            iid,
            out,
        )
    })
}

/// Closes console list `list` and runs it on a new console queue of type
/// `kind`, waiting until the GPU is done with it.
fn run(list: *mut c_void, kind: u32) {
    let close: unsafe extern "system" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(method(list, 9)) };
    assert_eq!(unsafe { close(list) }, 0);
    let desc = crate::queue::QueueDesc::of(kind);
    let queue = made(ID3D12CommandQueue::IID, |iid, out| unsafe {
        crate::queue::create(std::ptr::null_mut(), &raw const desc, iid, out)
    });
    let fence = made(ID3D12Fence::IID, |iid, out| unsafe {
        crate::fence::create(std::ptr::null_mut(), 0, 0, iid, out)
    });
    let execute: Execute = unsafe { std::mem::transmute(method(queue, 10)) };
    let signal: Signal = unsafe { std::mem::transmute(method(queue, 16)) };
    let complete: Completion = unsafe { std::mem::transmute(method(fence, 9)) };
    unsafe { execute(queue, 1, &raw const list) };
    assert_eq!(unsafe { signal(queue, fence, 1) }, 0);
    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.unwrap();
    assert_eq!(unsafe { complete(fence, 1, event.0) }, 0);
    let waited = unsafe { WaitForSingleObject(event, WAIT_MS) };
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    assert_eq!(waited, WAIT_OBJECT_0, "the GPU did not finish the list");
}

/// A console root signature made of `words`.
fn root_of(words: &[u32]) -> *mut c_void {
    let blob: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    made(ID3D12RootSignature::IID, |iid, out| unsafe {
        crate::pipeline::create_root_signature(
            std::ptr::null_mut(),
            0,
            blob.as_ptr(),
            blob.len(),
            iid,
            out,
        )
    })
}

/// A dispatch through a console list binds a context holding the root
/// constants where the program's recipe puts them and the directory's
/// view after the user data, and the GPU runs the list.
#[test]
fn dispatches_bind_their_contexts() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let pso = crate::pipeline::object_for_tests(crate::pipeline::compute_pipeline_for_tests());
    let root = root_of(&crate::pipeline::root_words_for_tests());
    let list = console_list(2);
    let constants = [7_u32, 9];
    unsafe { calls::set_compute_root(list, root) };
    unsafe { calls::set_compute_constants(list, 3, 2, constants.as_ptr(), 0) };
    unsafe { calls::set_pipeline(list, pso) };
    unsafe { calls::dispatch(list, 1, 1, 1) };
    let context =
        unsafe { crate::list::recording(list, |recorder| recorder.compute_context()) }.unwrap();
    assert_eq!(&context[..2], &constants);
    assert_eq!(context[32], crate::views::DIRECTORY_VIEW);
    run(list, 2);
}

/// With calls timed, a console list's dispatches are read as the program
/// they ran once the GPU has passed the list and the game let it go.
#[test]
fn times_dispatches_by_program() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    super::timing::time_for_tests();
    let label = super::timing::Label {
        call: "dispatch",
        programs: [u128::from_be_bytes([0x5B; 16]), 0],
    };
    let before = super::timing::taken_for_tests(&label).map_or(0, |taken| taken.calls);
    let pso = crate::pipeline::object_for_tests(crate::pipeline::compute_pipeline_for_tests());
    let root = root_of(&crate::pipeline::root_words_for_tests());
    let list = console_list(2);
    let constants = [7_u32, 9];
    unsafe { calls::set_compute_root(list, root) };
    unsafe { calls::set_compute_constants(list, 3, 2, constants.as_ptr(), 0) };
    unsafe { calls::set_pipeline(list, pso) };
    for _ in 0..3 {
        unsafe { calls::dispatch(list, 1, 1, 1) };
    }
    run(list, 2);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { std::mem::transmute(method(list, 2)) };
    assert_eq!(unsafe { release(list) }, 0);
    super::timing::collect();
    let taken = super::timing::taken_for_tests(&label).unwrap();
    assert!(
        taken.calls >= before + 3,
        "{} dispatches timed",
        taken.calls
    );
    assert!(taken.nanos > 0 && taken.longest <= taken.nanos);
}

/// A dispatch of a program that reads its root parameters from a spill
/// table, as the console's driver hands them past the user-data registers,
/// reads the root arguments the list set: the program writes the 16 root
/// constants where the root view points.
#[test]
fn dispatches_read_spilled_parameters() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let pso = crate::pipeline::object_for_tests(crate::pipeline::spilling_pipeline_for_tests());
    let root = root_of(&[
        crate::signature::MAGIC,
        2,
        0,
        2,
        0,
        4,
        0,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        16,
    ]);
    let memory = crate::own::copy(&[0; 64], 256).unwrap();
    assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
    let list = console_list(2);
    let constants: [u32; 16] = std::array::from_fn(|index| 0x100 + u32::try_from(index).unwrap());
    unsafe { calls::set_compute_root(list, root) };
    unsafe { calls::set_compute_argument(list, 0, memory) };
    unsafe { calls::set_compute_constants(list, 1, 16, constants.as_ptr(), 0) };
    unsafe { calls::set_pipeline(list, pso) };
    unsafe { calls::dispatch(list, 1, 1, 1) };
    let context =
        unsafe { crate::list::recording(list, |recorder| recorder.compute_context()) }.unwrap();
    assert_ne!(context[0], 0, "the context names the spill table");
    run(list, 2);
    let at = std::ptr::with_exposed_provenance::<[u32; 16]>(usize::try_from(memory).unwrap());
    assert_eq!(unsafe { at.read_volatile() }, constants);
}

/// Timestamps ended in a console list and resolved into a console buffer
/// land in the title memory the buffer covers, in order.
#[test]
fn queries_resolve_into_title_memory() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let desc: [u32; 3] = [1, 2, 0];
    let heap = made(ID3D12QueryHeap::IID, |iid, out| unsafe {
        crate::pipeline::create_query_heap(std::ptr::null_mut(), &raw const desc, iid, out)
    });
    let memory = crate::own::copy(&[0xFF; 16], 256).unwrap();
    let buffer = crate::resource::buffer_for_tests(memory, 16);
    assert!(!buffer.is_null());
    assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
    let list = console_list(0);
    unsafe { calls::end_query(list, heap, 2, 0) };
    unsafe { calls::end_query(list, heap, 2, 1) };
    unsafe { calls::resolve_queries(list, heap, 2, 0, 2, buffer, 0) };
    run(list, 0);
    let at = std::ptr::with_exposed_provenance::<[u64; 2]>(usize::try_from(memory).unwrap());
    let [first, second] = unsafe { at.read_volatile() };
    assert!(
        first != 0 && first != u64::MAX,
        "first timestamp {first:#x}"
    );
    assert!(
        second >= first && second != u64::MAX,
        "{first:#x} then {second:#x}"
    );
}

/// Value writes that ask for the GPU's timestamp write it, not the value
/// given, in order.
#[test]
fn timestamp_writes_take_the_gpu_clock() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let memory = crate::own::copy(&[0; 16], 256).unwrap();
    assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
    let list = console_list(0);
    let write: Write = unsafe { std::mem::transmute(method(list, 72)) };
    assert_eq!(unsafe { write(list, memory, 5, 0, 1) }, 0);
    assert_eq!(unsafe { write(list, memory + 8, 5, 0, 1) }, 0);
    run(list, 0);
    let at = std::ptr::with_exposed_provenance::<[u64; 2]>(usize::try_from(memory).unwrap());
    let [first, second] = unsafe { at.read_volatile() };
    assert!(first != 5 && first != 0, "first timestamp {first:#x}");
    assert!(second >= first, "{first:#x} then {second:#x}");
}

/// Copies between title memory recorded in console lists land, on every
/// kind of queue.
#[test]
fn copies_between_title_memory() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let bytes: Vec<u8> = (0..=255).collect();
    let source = crate::own::copy(&bytes, 256).unwrap();
    for kind in [0, 2, 3] {
        let destination = crate::own::copy(&[0; 256], 256).unwrap();
        assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
        let list = console_list(kind);
        unsafe { calls::copy_memory(list, destination, source, 256, 0) };
        run(list, kind);
        let at =
            std::ptr::with_exposed_provenance::<[u8; 256]>(usize::try_from(destination).unwrap());
        assert_eq!(unsafe { at.read_volatile() }.to_vec(), bytes);
    }
}

/// A depth texture shaders write gets a colour twin: a clear of a written
/// view of it lands in the twin, and moving the texture out of unordered
/// access copies the twin into it.
#[test]
fn depth_writes_go_through_a_twin() {
    let Some(host) = crate::host::card() else {
        return;
    };
    let device = host.device().clone();
    crate::title::attach_for_tests(&device);
    let depth = crate::resource::depth_for_tests(SIZE, SIZE, 55);
    assert!(!depth.is_null());
    let slot = Box::new([0_u32; 8]);
    let at = std::ptr::from_ref(slot.as_ref()).expose_provenance() as u64;
    let desc: [u32; 10] = [56, 5, 0, 0, 1, 0, 0, 0, 0, 0];
    unsafe {
        crate::descriptor::create_unordered_access_view(
            std::ptr::null_mut(),
            depth,
            std::ptr::null_mut(),
            &raw const desc,
            at,
        );
    }
    let texture = unsafe { crate::resource::written_texture(depth) }.unwrap();
    assert!(texture.made_twin().is_some());
    let list = console_list(0);
    barrier(
        list,
        &texture_barrier(depth, [1, 0x1000], [0, 0x10], [0, 3]),
    );
    let values = [0.5_f32; 4];
    unsafe {
        calls::clear_unordered_float(list, at, at, depth, &raw const values, 0, std::ptr::null());
    };
    barrier(
        list,
        &texture_barrier(depth, [0x1000, 0x200], [0x10, 0x800], [3, 7]),
    );
    run(list, 0);
    let bytes = read_back_bytes(&device, texture.resource(), DXGI_FORMAT(53), 2);
    assert!(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .all(|texel| (32_767..=32_768).contains(&u16::from_le_bytes(*texel)))
    );
}

/// Subresource `index` of PC texture `texture` copied back as the card lays
/// it out for copies: its rows without their padding, and its texel size.
fn read_back_subresource(
    device: &ID3D12Device,
    texture: &ID3D12Resource,
    index: u32,
) -> (Vec<u8>, usize) {
    let desc = unsafe { texture.GetDesc() };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut rows = 0_u32;
    let mut row = 0_u64;
    let mut bytes = 0_u64;
    unsafe {
        device.GetCopyableFootprints(
            &raw const desc,
            index,
            1,
            0,
            Some(&raw mut footprint),
            Some(&raw mut rows),
            Some(&raw mut row),
            Some(&raw mut bytes),
        );
    }
    let read = readback(device, bytes);
    let queue_desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&raw const queue_desc) }.unwrap();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    let destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&read) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    unsafe { list.Close() }.unwrap();
    let base: ID3D12CommandList = list.cast().unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(base)]) };
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.unwrap();
    unsafe { fence.SetEventOnCompletion(1, event) }.unwrap();
    let waited = unsafe { WaitForSingleObject(event, WAIT_MS) };
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    assert_eq!(
        waited, WAIT_OBJECT_0,
        "the GPU did not finish the copy back"
    );
    let pitch = usize::try_from(footprint.Footprint.RowPitch).unwrap();
    let row = usize::try_from(row).unwrap();
    let rows = usize::try_from(rows).unwrap();
    let mut mapped: *mut c_void = std::ptr::null_mut();
    let whole = D3D12_RANGE {
        Begin: 0,
        End: usize::try_from(bytes).unwrap(),
    };
    unsafe { read.Map(0, Some(&raw const whole), Some(&raw mut mapped)) }.unwrap();
    let mut back = Vec::with_capacity(row * rows);
    for line in 0..rows {
        let start = mapped.cast::<u8>().wrapping_add(line * pitch);
        back.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row) });
    }
    unsafe { read.Unmap(0, None) };
    let texel = row / usize::try_from(footprint.Footprint.Width).unwrap();
    (back, texel)
}

/// A console 16-bit depth texture with stencil, held on the PC as 24-bit
/// depth, gets a twin of each plane: written views of each plane land in
/// their twin, and moving the texture out of unordered access copies the
/// stencil twin into the stencil plane and draws the depth twin's steps
/// into the depth plane as the 24 bits the game's draws give them.
#[test]
fn depth_and_stencil_writes_go_through_plane_twins() {
    let Some(host) = crate::host::card() else {
        return;
    };
    let device = host.device().clone();
    crate::title::attach_for_tests(&device);
    let depth = crate::resource::depth_for_tests(SIZE, SIZE, 118);
    assert!(!depth.is_null());
    let views: [[u32; 10]; 2] = [
        [56, 5, 0, 0, 1, 0, 0, 0, 0, 0],
        [62, 5, 0, 0, 1, 1, 0, 0, 0, 0],
    ];
    let slots = Box::new([[0_u32; 8]; 2]);
    let at = |index: usize| std::ptr::from_ref(&slots[index]).expose_provenance() as u64;
    for (index, view) in views.iter().enumerate() {
        unsafe {
            crate::descriptor::create_unordered_access_view(
                std::ptr::null_mut(),
                depth,
                std::ptr::null_mut(),
                std::ptr::from_ref(view),
                at(index),
            );
        }
    }
    let texture = unsafe { crate::resource::written_texture(depth) }.unwrap();
    assert!(
        texture
            .made_twin()
            .is_some_and(|twins| twins.stencil.is_some() && twins.steps())
    );
    let list = console_list(0);
    barrier(
        list,
        &texture_barrier(depth, [1, 0x1000], [0, 0x10], [u32::MAX, 3]),
    );
    let steps = [3.0_f32 / 65_535.0; 4];
    let masks = [5_u32; 4];
    unsafe {
        calls::clear_unordered_float(
            list,
            at(0),
            at(0),
            depth,
            &raw const steps,
            0,
            std::ptr::null(),
        );
    };
    unsafe {
        calls::clear_unordered_uint(
            list,
            at(1),
            at(1),
            depth,
            &raw const masks,
            0,
            std::ptr::null(),
        );
    };
    barrier(
        list,
        &texture_barrier(depth, [0x1000, 0x200], [0x10, 0x800], [3, 7]),
    );
    run(list, 0);
    let (stencil, texel) = read_back_subresource(&device, texture.resource(), 1);
    assert_eq!(texel, 1);
    assert!(stencil.iter().all(|&mask| mask == 5));
    let (depths, texel) = read_back_subresource(&device, texture.resource(), 0);
    assert_eq!(texel, 4);
    assert!(
        depths
            .as_chunks::<4>()
            .0
            .iter()
            .all(|texel| u32::from_le_bytes(*texel) & 0x00FF_FFFF == 768)
    );
}

/// Clears of unordered-access views of buffers write the value over the
/// title memory the view covers, raw or typed, on direct and compute
/// lists.
#[test]
fn clears_buffer_views() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let views: [([u32; 10], u32); 2] = [
        ([39, 1, 0, 0, 64, 0, 0, 0, 1, 0], 7),
        ([42, 1, 0, 0, 64, 0, 0, 0, 0, 0], 9),
    ];
    for kind in [0, 2] {
        for (desc, value) in views {
            let memory = crate::own::copy(&[0xFF; 256], 256).unwrap();
            let buffer = crate::resource::buffer_for_tests(memory, 256);
            assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
            let slot = Box::new([0_u32; 8]);
            let at = std::ptr::from_ref(slot.as_ref()).expose_provenance() as u64;
            unsafe {
                crate::descriptor::create_unordered_access_view(
                    std::ptr::null_mut(),
                    buffer,
                    std::ptr::null_mut(),
                    &raw const desc,
                    at,
                );
            }
            let list = console_list(kind);
            let values = [value, 0, 0, 0];
            unsafe {
                calls::clear_unordered_uint(
                    list,
                    at,
                    at,
                    buffer,
                    &raw const values,
                    0,
                    std::ptr::null(),
                );
            };
            run(list, kind);
            let cleared =
                std::ptr::with_exposed_provenance::<[u32; 64]>(usize::try_from(memory).unwrap());
            assert!(
                unsafe { cleared.read_volatile() }
                    .iter()
                    .all(|&word| word == value)
            );
        }
    }
}

/// A clear of an unordered-access view of a texture reaches the PC
/// texture through the view's group, every texel.
#[test]
fn clears_texture_views() {
    let Some(host) = crate::host::card() else {
        return;
    };
    let device = host.device().clone();
    crate::title::attach_for_tests(&device);
    let target = crate::resource::target_for_tests(SIZE, SIZE, TARGET_FORMAT);
    assert!(!target.is_null());
    let slot = Box::new([0_u32; 8]);
    let at = std::ptr::from_ref(slot.as_ref()).expose_provenance() as u64;
    unsafe {
        crate::descriptor::create_unordered_access_view(
            std::ptr::null_mut(),
            target,
            std::ptr::null_mut(),
            std::ptr::null(),
            at,
        );
    }
    let list = console_list(0);
    barrier(
        list,
        &texture_barrier(target, [0, 0x1000], [0x8000_0000, 0x10], [0, 3]),
    );
    let values = [0.25_f32; 4];
    unsafe {
        calls::clear_unordered_float(list, at, at, target, &raw const values, 0, std::ptr::null());
    };
    barrier(
        list,
        &texture_barrier(target, [0x1000, 0x200], [0x10, 0x800], [3, 7]),
    );
    run(list, 0);
    let texture = unsafe { crate::resource::written_texture(target) }.unwrap();
    let texels = read_back(&device, texture.resource());
    assert!(texels.iter().all(|&texel| (texel - 0.25).abs() < 1e-6));
}

/// Rectangle lists drawn through a console list land in the PC texture
/// behind the console render target exactly as drawn directly: every
/// state call, the vertex buffer in title memory, the target's record,
/// the barriers and the clear reach the PC list.
#[test]
fn draws_through_console_lists() {
    let Some(host) = crate::host::card() else {
        return;
    };
    let texels = draw_rectangles(host.device(), |list, vertices| unsafe {
        calls::draw_instanced(list, vertices, 1, 0, 0);
    });
    assert_rectangles(&texels);
}

/// Indirect draws read their arguments and count in place in title
/// memory: with a count of two the second command draws the rectangles,
/// with a count of one only the first, which draws nothing, runs.
#[test]
fn execute_indirect_from_title_memory() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let argument = [0_u32; 4];
    let desc = Signature {
        stride: 16,
        count: 1,
        arguments: std::ptr::from_ref(&argument).expose_provenance() as u64,
        node_mask: 0,
    };
    let signature = made(ID3D12CommandSignature::IID, |iid, out| unsafe {
        crate::pipeline::create_command_signature(
            std::ptr::null_mut(),
            std::ptr::from_ref(&desc).cast(),
            std::ptr::null_mut(),
            iid,
            out,
        )
    });
    for (count, drawn) in [(2_u32, true), (1, false)] {
        let texels = draw_rectangles(host.device(), |list, vertices| {
            let commands: Vec<u8> = [0, 1, 0, 0, vertices, 1, 0, 0]
                .iter()
                .flat_map(|word: &u32| word.to_le_bytes())
                .collect();
            let arguments = crate::own::copy(&commands, 256).unwrap();
            let counts = crate::own::copy(&count.to_le_bytes(), 256).unwrap();
            let arguments = crate::resource::buffer_for_tests(arguments, 32);
            let counts = crate::resource::buffer_for_tests(counts, 4);
            assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
            unsafe { calls::execute_indirect(list, signature, 2, arguments, 0, counts, 0) };
        });
        if drawn {
            assert_rectangles(&texels);
        } else {
            assert!(texels.iter().all(|&texel| (texel - CLEAR).abs() < 1e-5));
        }
    }
}

/// A console command signature description: the bytes between commands,
/// the arguments of each, their 16-byte descriptions, and the node mask.
#[repr(C)]
struct Signature {
    /// Bytes between commands.
    stride: u32,
    /// Arguments per command.
    count: u32,
    /// The arguments' descriptions, as an address.
    arguments: u64,
    /// The node mask.
    node_mask: u32,
}

/// Draws rectangle lists into a fresh console render target through a
/// console list in which `draw`, given the list and the vertices of the
/// rectangles, records the draw; the target's texels once the GPU ran it.
fn draw_rectangles(device: &ID3D12Device, draw: impl FnOnce(*mut c_void, u32)) -> Vec<f32> {
    crate::title::attach_for_tests(device);
    let pipeline = crate::pipeline::rectangle_pipeline_for_tests(device).unwrap();
    let pso = crate::pipeline::object_for_tests(pipeline);
    let root = empty_root();
    let target = crate::resource::target_for_tests(SIZE, SIZE, TARGET_FORMAT);
    assert!(!target.is_null());
    let record = Box::new([0_u8; 128]);
    let record_address = std::ptr::from_ref(record.as_ref()).expose_provenance() as u64;
    unsafe {
        crate::target::create_render_target_view(
            std::ptr::null_mut(),
            target,
            std::ptr::null(),
            record_address,
        );
    }
    let data = vertices();
    let va = crate::own::copy(&data, 256).unwrap();
    assert!(crate::title::title().wait_open(std::time::Duration::from_secs(10)));
    let list = console_list(0);
    let view = VertexView {
        va,
        bytes: u32::try_from(data.len()).unwrap(),
        stride: STRIDE,
    };
    let to_target = texture_barrier(target, [0, 0x40], [0x8000_0000, 0x8], [0, 2]);
    let to_copy = texture_barrier(target, [0x40, 0x200], [0x8, 0x800], [2, 7]);
    set_state(list, [root, pso], &view, record_address);
    barrier(list, &to_target);
    let colour = [CLEAR; 4];
    unsafe { calls::clear_target(list, record_address, &raw const colour, 0, std::ptr::null()) };
    let vertex_count = u32::try_from(RECTANGLES.len() * 3).unwrap();
    draw(list, vertex_count);
    barrier(list, &to_copy);
    run(list, 0);
    let texture = unsafe { crate::resource::written_texture(target) }.unwrap();
    read_back(device, texture.resource())
}

/// Checks that `texels` hold the rectangles the rectangle tests draw.
fn assert_rectangles(texels: &[f32]) {
    for y in 0..SIZE {
        for x in 0..SIZE {
            let at = usize::try_from((y * SIZE + x) * 4).unwrap();
            let got = &texels[at..at + 4];
            let wanted = expected(x, y);
            let near = got
                .iter()
                .zip(wanted)
                .all(|(got, wanted)| (got - wanted).abs() < 1e-5);
            assert!(near, "pixel ({x}, {y}): {got:?}, not {wanted:?}");
        }
    }
}
