//! Tests of the game's memory on the GPU: the page directory against the
//! console memory manager's books, and arenas on this PC's graphics card
//! read and written by translated programs and compute passes.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::time::Instant;

use ravana_core::memory::{Event, Section as Shown};
use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, RootParameter};
use ravana_shader::native::{Dispatch, Program, Stage, StageIo};
use ravana_shader::signature::Signatures;
use ravana_sys::section::Section;
use ravana_sys::vm::{self, Placement};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use crate::arena::{self, OVERLAP, WINDOW};
use crate::directory::{PAGE, entry, offset_of, view_of};
use crate::remap::PageRange;
use crate::title::{Title, title};
use crate::views::{self, DIRECTORY_VIEW, FIRST_WINDOW, WINDOWS};

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// A console reservation for physical pages: `MEM_RESERVE` with 64 KiB
/// pages.
const PHYSICAL_RESERVE: u32 = 0x2040_2000;

/// The XMem flags of graphics memory above 4 GiB.
const GRAPHICS_FLAGS: u64 = 0x23;

/// `PAGE_GRAPHICS_READWRITE | PAGE_READWRITE`.
const SHADER_WRITABLE: u32 = 0x2004;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// Bytes per page, as an address step.
pub(super) const STEP: usize = 1 << 16;

/// `XMemVirtualAlloc`.
type VirtualAlloc = unsafe extern "system" fn(*mut c_void, usize, u32, u64, u32) -> *mut c_void;

/// `XMemAllocatePhysicalPages`.
type AllocatePages = unsafe extern "system" fn(u64, *mut usize, *mut usize) -> i32;

/// `XMemMapPhysicalPages`.
type MapPages = unsafe extern "system" fn(*mut c_void, usize, *const usize) -> *mut c_void;

/// `XMemMapPhysicalPagesScatter`.
type MapScatter = unsafe extern "system" fn(*const *mut c_void, usize, *const usize) -> i32;

/// `XMemFreePhysicalPages`.
type FreePages = unsafe extern "system" fn(usize, *const usize) -> i32;

/// `VirtualFree`.
type VirtualFree = unsafe extern "system" fn(*mut c_void, usize, u32) -> i32;

/// The console's implementation of `name` from `dll`, as `T`.
fn export<T: Copy>(dll: &str, name: &str) -> T {
    let address = ravana_hle::find(dll, name).unwrap();
    unsafe { std::mem::transmute_copy::<usize, T>(&address) }
}

/// The directory page of address `va`.
fn page(va: usize) -> usize {
    va >> 16
}

/// The low dword of `value`.
fn low(value: u64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap()
}

/// The high dword of `value`.
fn high(value: u64) -> u32 {
    u32::try_from(value >> 32).unwrap()
}

/// `section` as an event names it, with id `id`.
pub(super) fn shown(section: &Section, id: u64) -> Shown {
    Shown {
        id,
        handle: section.raw_handle().0.addr(),
        bytes: section.size() as u64,
    }
}

/// A test value for byte `at` of a section.
fn pattern(at: usize) -> u32 {
    0x5A00_0000 ^ u32::try_from(at).unwrap()
}

/// Physical pages mapped, aliased, remapped and unmapped, and graphics
/// commits, give the entries the books say, through the console memory
/// manager's own exports; the window switches at 256 MiB; freed sections
/// leave the directory.
#[test]
fn directory_follows_books() {
    ravana_hle::on_graphics_memory(crate::memory_event);
    let memory = title();
    let alloc: VirtualAlloc = export("xmem", "XMemVirtualAlloc");
    let allocate: AllocatePages = export("xmem", "XMemAllocatePhysicalPages");
    let map: MapPages = export("xmem", "XMemMapPhysicalPages");
    let scatter: MapScatter = export("xmem", "XMemMapPhysicalPagesScatter");
    let free_pages: FreePages = export("xmem", "XMemFreePhysicalPages");
    let free: VirtualFree = export("kernel32", "VirtualFree");
    let base = unsafe {
        alloc(
            std::ptr::null_mut(),
            16 * STEP,
            PHYSICAL_RESERVE,
            GRAPHICS_FLAGS,
            SHADER_WRITABLE,
        )
    }
    .addr();
    assert_ne!(base, 0);
    let wanted = usize::try_from((WINDOW + 2 * PAGE) / PAGE).unwrap();
    let mut count = wanted;
    let mut numbers = vec![0_usize; wanted];
    assert_eq!(
        unsafe { allocate(0, &raw mut count, numbers.as_mut_ptr()) },
        1
    );
    let window_end = usize::try_from(WINDOW / PAGE).unwrap();
    let shown = [numbers[window_end - 1], numbers[window_end], numbers[0]];
    let at = std::ptr::with_exposed_provenance_mut::<c_void>(base);
    assert_eq!(unsafe { map(at, 3, shown.as_ptr()) }, at);
    let first = page(base);
    let directory = memory.directory();
    let window = view_of(directory.entry(first + 2));
    assert_eq!(directory.entry(first + 2), entry(window, 0));
    let last_page = u32::try_from(WINDOW - PAGE).unwrap();
    assert_eq!(directory.entry(first), entry(window, last_page));
    assert_eq!(directory.entry(first + 1), entry(window + 1, 0));
    let alias = [std::ptr::with_exposed_provenance_mut::<c_void>(
        base + 10 * STEP,
    )];
    assert_eq!(
        unsafe { scatter(alias.as_ptr(), 1, &raw const shown[2]) },
        1
    );
    assert_eq!(directory.entry(first + 10), entry(window, 0));
    assert_eq!(unsafe { map(at, 1, &raw const shown[1]) }, at);
    assert_eq!(directory.entry(first), entry(window + 1, 0));
    assert_eq!(unsafe { map(alias[0], 1, std::ptr::null()) }, alias[0]);
    assert_eq!(directory.entry(first + 10), 0);
    let graphics = unsafe {
        alloc(
            std::ptr::null_mut(),
            3 * STEP,
            COMMIT_RESERVE,
            0x3,
            SHADER_WRITABLE,
        )
    };
    let commit = page(graphics.addr());
    let start = directory.entry(commit);
    assert_ne!(start, 0);
    for step in 1..3_u32 {
        let next = entry(view_of(start), offset_of(start) + step * 0x1_0000);
        assert_eq!(
            directory.entry(commit + usize::try_from(step).unwrap()),
            next
        );
    }
    assert_eq!(unsafe { free(graphics, 0, MEM_RELEASE) }, 1);
    assert_eq!(directory.entry(commit), 0);
    assert!(memory.locate(first + 2).is_some());
    assert_eq!(unsafe { map(at, 3, std::ptr::null()) }, at);
    assert_eq!(unsafe { free_pages(wanted, numbers.as_ptr()) }, 1);
    assert!(memory.locate(first + 2).is_none());
    assert_eq!(unsafe { free(at, 0, MEM_RELEASE) }, 1);
}

/// A title memory of its own on this PC's graphics card, with a section of
/// `bytes` shown at `va`; `None` without a card.
pub(super) fn arena_at(bytes: usize, va: u64) -> Option<(Gpu, Title, Section)> {
    let gpu = Gpu::new().ok()?;
    let memory = Title::new();
    let section = Section::new(bytes).unwrap();
    memory.follow(&Event::Mapped {
        va,
        bytes: bytes as u64,
        section: shown(&section, 1),
        offset: 0,
        class: None,
    });
    memory.attach(gpu.device()).unwrap();
    memory.open_pending();
    Some((gpu, memory, section))
}

/// A section released before its arena is opened is never opened, and its
/// windows stay views of nothing for the next section to take.
#[test]
fn released_sections_are_not_opened() {
    let Ok(gpu) = Gpu::new() else {
        return;
    };
    let memory = Title::new();
    let section = Section::new(STEP).unwrap();
    memory.follow(&Event::Mapped {
        va: 1 << 36,
        bytes: STEP as u64,
        section: shown(&section, 9),
        offset: 0,
        class: None,
    });
    let (arena, _) = memory.locate(page(1 << 36)).unwrap();
    memory.follow(&Event::Released { section: 9 });
    memory.attach(gpu.device()).unwrap();
    memory.open_pending();
    assert!(arena.retired());
    assert!(arena.placed().is_none());
}

/// The game's memory reads through Ravana's own views of its sections, a
/// page at a time and across sections, with no card and nothing the CPU may
/// read at the game's addresses; a page showing nothing refuses the read.
#[test]
fn reads_through_section_views() {
    let memory = Title::new();
    let first = Section::new(STEP).unwrap();
    let second = Section::new(2 * STEP).unwrap();
    assert!(first.map().unwrap().write(STEP - 4, &[1, 2, 3, 4]));
    assert!(second.map().unwrap().write(STEP, &[5, 6, 7, 8]));
    let va = 1_u64 << 36;
    let step = STEP as u64;
    memory.follow(&Event::Mapped {
        va,
        bytes: step,
        section: shown(&first, 21),
        offset: 0,
        class: None,
    });
    memory.follow(&Event::Mapped {
        va: va + step,
        bytes: step,
        section: shown(&second, 22),
        offset: step,
        class: None,
    });
    let mut bytes = [0_u8; 8];
    assert!(memory.read(va + step - 4, &mut bytes));
    assert_eq!(bytes, [1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(!memory.read(va + 2 * step - 4, &mut bytes));
}

/// A program that reads or writes one dword a thread of the game's memory:
/// through the directory at a game address (mode 0 reads, mode 1 writes),
/// or at a view and byte offset (mode 2 reads). Each 16-byte record holds
/// the address's low and high dwords, or the view and offset; the value to
/// write; and the value read.
const POKE: &str = r#"
#define RS "DescriptorTable(UAV(u0, numDescriptors = unbounded, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), UAV(u0, space = 1), RootConstants(num32BitConstants = 2, b0)"
RWByteAddressBuffer views[] : register(u0, space0);
RWByteAddressBuffer io : register(u0, space1);
cbuffer Pokes : register(b0) { uint count; uint mode; };
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint index : SV_DispatchThreadID)
{
    if (index >= count) { return; }
    uint4 poke = io.Load4(index * 16);
    uint view = poke.x;
    uint at = poke.y;
    if (mode < 2)
    {
        uint page = (poke.x >> 16) | (poke.y << 16);
        uint2 found = views[1].Load2(page * 8);
        view = found.x;
        at = found.y + (poke.x & 0xFFFF);
    }
    if (mode == 1) { views[NonUniformResourceIndex(view)].Store(at, poke.z); }
    else { io.Store(index * 16 + 12, views[NonUniformResourceIndex(view)].Load(at)); }
}
"#;

/// The record of game address `va` with `value` to write.
fn at_address(va: u64, value: u32) -> [u32; 4] {
    [low(va), high(va), value, 0]
}

/// A records buffer holding `records`.
pub(super) fn records_buffer(gpu: &Gpu, records: &[[u32; 4]]) -> Buffer {
    let bytes: Vec<u8> = records
        .iter()
        .flatten()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let buffer = Buffer::committed(gpu, MemoryKind::System, bytes.len() as u64, true).unwrap();
    assert!(buffer.write(0, &bytes));
    buffer
}

/// The values read into `buffer`'s records.
fn values_read(buffer: &Buffer, count: usize) -> Vec<u32> {
    let mut bytes = vec![0_u8; count * 16];
    assert!(buffer.read(0, &mut bytes));
    bytes
        .as_chunks::<16>()
        .0
        .iter()
        .map(|record| u32::from_le_bytes([record[12], record[13], record[14], record[15]]))
        .collect()
}

/// Runs the poke program over `records` in `mode` through `memory`'s
/// views; the values read.
fn pokes(gpu: &mut Gpu, memory: &Title, mode: u32, records: &[[u32; 4]]) -> Vec<u32> {
    let program = ComputeProgram::compile(gpu, POKE).unwrap();
    let io = records_buffer(gpu, records);
    let views = memory.views().unwrap();
    let table = views.gpu_handle(0).unwrap();
    let count = u32::try_from(records.len()).unwrap();
    gpu.run(|commands| {
        let heaps = [Some(views.heap().clone())];
        unsafe { commands.list().SetDescriptorHeaps(&heaps) };
        commands.use_program(&program);
        unsafe { commands.list().SetComputeRootDescriptorTable(0, table) };
        commands.root_uav(1, &io);
        commands.root_constants(2, &[count, mode]);
        commands.dispatch(count.div_ceil(64), 1, 1);
    })
    .unwrap();
    values_read(&io, records.len())
}

/// The CPU's writes through the game's view of an arena reach shaders
/// through the directory, and shaders' writes through the directory reach
/// the CPU at the game's address, page after page.
#[test]
fn arena_coherence() {
    let Ok(mut gpu) = Gpu::new() else {
        return;
    };
    let bytes = 4 * STEP;
    let memory = Title::new();
    let section = Section::new(bytes).unwrap();
    let placement = Placement {
        lowest: 1 << 32,
        highest: (1 << 37) - 1,
        alignment: 0,
        top_down: false,
    };
    let va = vm::reserve_placeholder(bytes, placement).unwrap();
    vm::map_view(section.raw_handle(), va, 0, bytes).unwrap();
    memory.follow(&Event::Mapped {
        va: va as u64,
        bytes: bytes as u64,
        section: shown(&section, 1),
        offset: 0,
        class: None,
    });
    memory.attach(gpu.device()).unwrap();
    memory.open_pending();
    let word = |address: usize| std::ptr::with_exposed_provenance_mut::<u32>(address);
    for index in 0..4_u32 {
        let address = va + usize::try_from(index).unwrap() * STEP + 0x40;
        unsafe { word(address).write_volatile(0xC0DE_0000 + index) };
    }
    let reads: Vec<[u32; 4]> = (0..4_u64)
        .map(|index| at_address(va as u64 + index * PAGE + 0x40, 0))
        .collect();
    assert_eq!(
        pokes(&mut gpu, &memory, 0, &reads),
        [0xC0DE_0000, 0xC0DE_0001, 0xC0DE_0002, 0xC0DE_0003]
    );
    let writes: Vec<[u32; 4]> = (0..4_u32)
        .map(|index| {
            at_address(
                va as u64 + u64::from(index) * PAGE + 0x80,
                0xBEEF_0000 + index,
            )
        })
        .collect();
    pokes(&mut gpu, &memory, 1, &writes);
    for index in 0..4_u32 {
        let address = va + usize::try_from(index).unwrap() * STEP + 0x80;
        assert_eq!(
            unsafe { word(address).read_volatile() },
            0xBEEF_0000 + index
        );
    }
    unsafe { vm::unmap_view(va) }.unwrap();
    unsafe { vm::free(va, 0, MEM_RELEASE) }.unwrap();
}

/// A program-control instruction `op` with `immediate`.
const fn sopp(op: u32, immediate: u32) -> u32 {
    0x17F << 23 | op << 16 | immediate
}

/// `v_mov_b32` of source field `source` to vector register `destination`.
const fn v_mov(destination: u32, source: u32) -> u32 {
    0x3F << 25 | destination << 17 | 1 << 9 | source
}

/// A program that loads 16 dwords with `s_load_dwordx16` at the address in
/// `s[2:3]` and 4 with `buffer_load_dwordx4` through the descriptor in
/// `s[4:7]`, and stores all 20 at the address in `s[0:1]`.
fn overlap_program() -> Vec<u32> {
    let mut words = vec![
        0x3D << 26 | 4 << 18 | 8 << 6 | 1,
        125 << 25,
        sopp(12, 0),
        v_mov(1, 128),
        0x38 << 26 | 14 << 18 | 1 << 12,
        128 << 24 | 1 << 16 | 4 << 8 | 1,
        sopp(12, 0),
        v_mov(2, 128),
    ];
    words.extend((0..16).map(|index| v_mov(8 + index, 8 + index)));
    for store in 0..5 {
        let data = if store < 4 { 8 + 4 * store } else { 4 };
        words.push(0x37 << 26 | 30 << 18 | 2 << 14 | (16 * store));
        words.push(data << 8 | 2);
    }
    words.push(sopp(12, 0));
    words.push(sopp(1, 0));
    words
}

/// In a 600 MiB arena, `s_load_dwordx16` and `buffer_load_dwordx4`
/// starting just before 256 MiB, where the first window ends, read the
/// CPU's bytes on both sides of it: the window's overlap holds them.
#[test]
fn window_overlap_reads_across_pages() {
    let bytes = 600 << 20;
    let base = 1_u64 << 32;
    let Some((mut gpu, memory, section)) = arena_at(bytes, base) else {
        return;
    };
    let view = section.map().unwrap();
    let boundary = usize::try_from(WINDOW).unwrap();
    for at in (boundary - 256..boundary + 256).step_by(4) {
        assert!(view.write(at, &pattern(at).to_le_bytes()));
    }
    let words = overlap_program();
    let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let names: Vec<&str> = ravana_shader::isa::decode(&code)
        .unwrap()
        .iter()
        .map(ravana_shader::isa::Instruction::name)
        .collect();
    assert_eq!(
        &names[..6],
        [
            "s_load_dwordx16",
            "s_waitcnt",
            "v_mov_b32",
            "buffer_load_dwordx4",
            "s_waitcnt",
            "v_mov_b32"
        ]
    );
    assert_eq!(names[22], "global_store_dwordx4");
    assert_eq!(names.last(), Some(&"s_endpgm"));
    let program = Program {
        stage: Stage::Cs,
        wave64: false,
        vgprs: 32,
        sgprs: 32,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Compute(Dispatch {
            rsrc2: 24 << 1,
            threads: [32, 1, 1],
        }),
        code,
    };
    let translation =
        ravana_shader::translate::translate(&program, &Signatures::default()).unwrap();
    let pipeline =
        ComputeProgram::from_dxil(&gpu, &translation.container, &[RootParameter::Cbv(0)], true)
            .unwrap();
    let results = base + 0x1000;
    let scalar = base + WINDOW - 16;
    let vector = base + WINDOW - 8;
    let mut context = [0_u32; 64];
    context[..8].copy_from_slice(&[
        low(results),
        high(results),
        low(scalar),
        high(scalar),
        low(vector),
        high(vector),
        u32::MAX,
        3 << 28 | 20 << 12,
    ]);
    context[32] = DIRECTORY_VIEW;
    let context_bytes: Vec<u8> = context.iter().flat_map(|word| word.to_le_bytes()).collect();
    let context_buffer = Buffer::committed(&gpu, MemoryKind::System, 256, false).unwrap();
    assert!(context_buffer.write(0, &context_bytes));
    let views = memory.views().unwrap();
    gpu.run(|commands| {
        let heaps = [Some(views.heap().clone())];
        unsafe { commands.list().SetDescriptorHeaps(&heaps) };
        commands.use_program(&pipeline);
        commands.root_cbv(0, &context_buffer);
        commands.dispatch(1, 1, 1);
    })
    .unwrap();
    let mut stored = [0_u8; 80];
    assert!(view.read(0x1000, &mut stored));
    let stored: Vec<u32> = stored
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    let scalar_expected: Vec<u32> = (0..16)
        .map(|index| pattern(boundary - 16 + 4 * index))
        .collect();
    let vector_expected: Vec<u32> = (0..4)
        .map(|index| pattern(boundary - 8 + 4 * index))
        .collect();
    assert_eq!(&stored[..16], &scalar_expected[..]);
    assert_eq!(&stored[16..], &vector_expected[..]);
}

/// Windows stay under the 2^27-element limit of buffer views; a raw view of
/// 2^27 + 1 elements is made all the same and reads the element inside
/// the limit; what it reads past it is printed.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "what the driver does past the limit is the measurement"
)]
fn raw_view_element_limit() {
    let limit = 1_u64 << 27;
    assert!((WINDOW + OVERLAP) / 4 < limit);
    let bytes = usize::try_from(limit * 4 + PAGE).unwrap();
    let base = 1_u64 << 33;
    let Some((mut gpu, memory, section)) = arena_at(bytes, base) else {
        return;
    };
    let view = section.map().unwrap();
    let inside = usize::try_from(limit * 4 - 4).unwrap();
    assert!(view.write(inside, &0x1111_1111_u32.to_le_bytes()));
    assert!(view.write(inside + 4, &0x2222_2222_u32.to_le_bytes()));
    let (arena, _) = memory.locate(page(usize::try_from(base).unwrap())).unwrap();
    let buffer = arena.placed().unwrap().buffer();
    let index = FIRST_WINDOW + WINDOWS - 1;
    let views = memory.views().unwrap();
    assert!(views.raw(index, Some(buffer), 0, u32::try_from(limit + 1).unwrap()));
    let records = [
        [index, low(limit * 4 - 4), 0, 0],
        [index, low(limit * 4), 0, 0],
    ];
    let read = pokes(&mut gpu, &memory, 2, &records);
    assert_eq!(read[0], 0x1111_1111);
    println!(
        "raw view of 2^27 + 1 elements: element 2^27 reads {:#x} (data {:#x})",
        read[1], 0x2222_2222_u32
    );
}

/// An upload buffer of `bytes` on `device`, mapped.
fn upload_buffer(device: &ID3D12Device, bytes: u64) -> (ID3D12Resource, *mut u8) {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = arena::buffer_desc(bytes.max(256), D3D12_RESOURCE_FLAG_NONE);
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &raw mut resource,
        )
    }
    .unwrap();
    let resource = resource.unwrap();
    let mut mapping: *mut c_void = std::ptr::null_mut();
    unsafe { resource.Map(0, None, Some(&raw mut mapping)) }.unwrap();
    (resource, mapping.cast())
}

/// A transition of all of `resource` from `before` to `after`.
pub(super) fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// Read X, remap X, read X in one list: the first read sees the old page,
/// the second the new, because the remap's directory writes run in the
/// list's order while the twin took them at the call.
#[test]
fn remap_in_queue_order() {
    let Ok(mut gpu) = Gpu::new() else {
        return;
    };
    let memory = Title::new();
    let old = Section::new(STEP).unwrap();
    let new = Section::new(STEP).unwrap();
    assert!(old.map().unwrap().write(0, &0x01D_u32.to_le_bytes()));
    assert!(new.map().unwrap().write(0, &0x0E3_u32.to_le_bytes()));
    let target = 1_u64 << 34;
    let pool = 1_u64 << 35;
    for (va, section, id) in [(target, &old, 1), (pool, &new, 2)] {
        memory.follow(&Event::Mapped {
            va,
            bytes: PAGE,
            section: shown(section, id),
            offset: 0,
            class: None,
        });
    }
    memory.attach(gpu.device()).unwrap();
    memory.open_pending();
    let range = [PageRange {
        kind: 0,
        start: 0,
        count: 1,
    }];
    let plan = memory.remap(&[(target, &range)], pool, 1);
    crate::title::publish();
    assert_eq!(plan.pages(), 1);
    let target_page = page(usize::try_from(target).unwrap());
    assert_eq!(
        memory.directory().entry(target_page),
        memory
            .directory()
            .entry(page(usize::try_from(pool).unwrap()))
    );
    let (upload, mapping) = upload_buffer(gpu.device(), plan.upload_bytes());
    let program = ComputeProgram::compile(&gpu, POKE).unwrap();
    let first = records_buffer(&gpu, &[at_address(target, 0)]);
    let second = records_buffer(&gpu, &[at_address(target, 0)]);
    let views = memory.views().unwrap();
    let copy = memory.directory_copy().unwrap();
    let table = views.gpu_handle(0).unwrap();
    gpu.run(|commands| {
        let heaps = [Some(views.heap().clone())];
        unsafe { commands.list().SetDescriptorHeaps(&heaps) };
        commands.use_program(&program);
        unsafe { commands.list().SetComputeRootDescriptorTable(0, table) };
        commands.root_uav(1, &first);
        commands.root_constants(2, &[1, 0]);
        commands.dispatch(1, 1, 1);
        let to_copy = [transition(
            copy,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )];
        unsafe { commands.list().ResourceBarrier(&to_copy) };
        unsafe { plan.record(commands.list(), copy, &upload, 0, mapping) };
        let to_read = [transition(
            copy,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )];
        unsafe { commands.list().ResourceBarrier(&to_read) };
        commands.root_uav(1, &second);
        commands.dispatch(1, 1, 1);
    })
    .unwrap();
    assert_eq!(values_read(&first, 1), [0x01D]);
    assert_eq!(values_read(&second, 1), [0x0E3]);
}

/// A program that reads one dword of the raw shader-resource view at a heap
/// index, through a table of such views over the whole heap.
const READ_RESOURCE: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors = unbounded, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)), UAV(u0, space = 1), RootConstants(num32BitConstants = 2, b0)"
ByteAddressBuffer buffers[] : register(t0);
RWByteAddressBuffer io : register(u0, space1);
cbuffer Read : register(b0) { uint index; uint at; };
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { io.Store(12, buffers[NonUniformResourceIndex(index)].Load(at)); }
"#;

/// A slot reserved past the windows holds a shader-resource view written
/// through the heap's owner, which programs then read.
#[test]
fn views_hold_reserved_views() {
    let Some((mut gpu, memory, section)) = arena_at(4 * STEP, 1 << 36) else {
        return;
    };
    assert!(
        section
            .map()
            .unwrap()
            .write(0x2_0008, &0x7E57_u32.to_le_bytes())
    );
    let index = views::reserve(1).unwrap().start;
    assert!(index >= FIRST_WINDOW + WINDOWS);
    let (arena, _) = memory.locate(page(1 << 36)).unwrap();
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: 0x1688,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: 0,
                NumElements: u32::try_from(4 * STEP / 4).unwrap(),
                StructureByteStride: 0,
                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
            },
        },
    };
    let views = memory.views().unwrap();
    assert!(views.shader_resource(index, Some(arena.placed().unwrap().buffer()), &desc));
    let program = ComputeProgram::compile(&gpu, READ_RESOURCE).unwrap();
    let io = records_buffer(&gpu, &[[0; 4]]);
    let table = views.gpu_handle(0).unwrap();
    gpu.run(|commands| {
        let heaps = [Some(views.heap().clone())];
        unsafe { commands.list().SetDescriptorHeaps(&heaps) };
        commands.use_program(&program);
        unsafe { commands.list().SetComputeRootDescriptorTable(0, table) };
        commands.root_uav(1, &io);
        commands.root_constants(2, &[index, 0x2_0008]);
        commands.dispatch(1, 1, 1);
    })
    .unwrap();
    assert_eq!(values_read(&io, 1), [0x7E57]);
}

/// A section of the largest size Ravana makes opens as one arena with one
/// buffer; prints how long that took and what it did to the working set.
/// Ignored: it pins 3 GiB of memory.
#[test]
#[ignore = "pins 3 GiB of memory; run by hand to measure"]
#[expect(clippy::print_stdout, reason = "the timings are the measurement")]
fn largest_arena_opens() {
    let bytes: usize = 3 << 30;
    let Some(gpu) = Gpu::new().ok() else {
        return;
    };
    let memory = Title::new();
    let section = Section::new(bytes).unwrap();
    memory.follow(&Event::Mapped {
        va: 0xE_4320_0000,
        bytes: bytes as u64,
        section: shown(&section, 1),
        offset: 0,
        class: None,
    });
    let started = Instant::now();
    memory.attach(gpu.device()).unwrap();
    memory.open_pending();
    let (arena, _) = memory.locate(page(0xE_4320_0000)).unwrap();
    println!(
        "{} MiB arena: {} windows, opened in {} us, attach and open {} ms",
        bytes >> 20,
        arena.windows().len(),
        arena.open_micros(),
        started.elapsed().as_millis()
    );
    assert!(arena.placed().is_some());
}
