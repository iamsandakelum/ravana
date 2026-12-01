//! GPU tests of submission: values written in queue order, queues waiting
//! for each other, gates holding later work, and console lists whose
//! value writes and waits signal and wait on console fences. They run on
//! the PC's device and skip without one; none opens a section on it.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ravana_core::memory::{Event, Section as Shown};
use ravana_sys::section::Section;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L0, D3D12_RANGE,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON,
    D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT, D3D12_WRITEBUFFERIMMEDIATE_PARAMETER,
    ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::core::Interface;

use crate::fence::{self, Fence};
use crate::gate::{Gate, compare};
use crate::host::Card;
use crate::pool::{self, Kind};
use crate::ring::Cursor;
use crate::submit::{self, HostQueue, Step, Target};
use crate::sync::Signalled;
use crate::timeline::Stamp;

/// The PC's device with the test's turn at the card, or `None` to skip.
fn device() -> Option<(Card, ID3D12Device)> {
    let card = crate::host::card()?;
    let device = card.device().clone();
    Some((card, device))
}

/// A buffer of `bytes` in the PC's memory that the GPU writes and the CPU
/// reads, and its CPU address.
fn readable(device: &ID3D12Device, bytes: u64) -> (ID3D12Resource, *mut u8) {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_CUSTOM,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
        MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
        ..Default::default()
    };
    let desc = crate::arena::buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE);
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut resource,
        )
    }
    .unwrap();
    let resource = resource.unwrap();
    let mut cpu: *mut c_void = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { resource.Map(0, Some(&raw const read), Some(&raw mut cpu)) }.unwrap();
    (resource, cpu.cast())
}

/// Where byte `offset` of `buffer` is for value writes.
fn target(buffer: &ID3D12Resource, offset: u64) -> Target {
    Target {
        buffer: buffer.clone(),
        offset,
        gpu: unsafe { buffer.GetGPUVirtualAddress() } + offset,
    }
}

/// A PC fence at zero.
fn pc_fence(device: &ID3D12Device) -> Arc<Signalled> {
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    Signalled::new(fence, 0)
}

/// Waits up to two seconds for `fence` to reach `value`; whether it did.
fn reaches(fence: &Signalled, value: u64) -> bool {
    let started = Instant::now();
    while unsafe { fence.fence().GetCompletedValue() } < value {
        if started.elapsed() > Duration::from_secs(2) {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

/// Reads the 8 bytes at `cpu`.
fn read(cpu: *mut u8) -> u64 {
    unsafe { cpu.cast::<u64>().read_unaligned() }
}

/// The step that writes `value` at `target` and signals `fence`.
fn value(fence: &Arc<Signalled>, target: &Target, value: u64, previous: u64) -> Step {
    Step::Value {
        fence: None,
        host: Arc::clone(fence),
        target: Some(target.clone()),
        value,
        previous,
    }
}

/// A value lands before its PC fence is signalled, as one 4-byte write
/// while the high half stays and whole when it changes, on every kind of
/// queue.
#[test]
fn values_land_in_order() {
    let Some((_card, device)) = device() else {
        return;
    };
    for kind in [0, 2, 3] {
        let queue = HostQueue::new(kind, 0).unwrap();
        let (buffer, cpu) = readable(&device, 1 << 16);
        let fence = pc_fence(&device);
        let at = target(&buffer, 16);
        queue.submit([value(&fence, &at, 5, 0)]);
        assert!(reaches(&fence, 5));
        assert_eq!(read(cpu.wrapping_add(16)), 5);
        queue.submit([value(&fence, &at, 0x1_0000_0007, 5)]);
        assert!(reaches(&fence, 0x1_0000_0007));
        assert_eq!(read(cpu.wrapping_add(16)), 0x1_0000_0007);
        queue.submit([value(&fence, &at, 0x1_0000_0009, 0x1_0000_0007)]);
        assert!(reaches(&fence, 0x1_0000_0009));
        assert_eq!(read(cpu.wrapping_add(16)), 0x1_0000_0009);
    }
}

/// A queue waiting on the GPU for another's signal writes nothing until
/// the signal comes.
#[test]
fn queues_wait_for_each_other() {
    let Some((_card, device)) = device() else {
        return;
    };
    let compute = HostQueue::new(2, 0).unwrap();
    let direct = HostQueue::new(0, 100).unwrap();
    let (buffer, cpu) = readable(&device, 1 << 16);
    let ready = pc_fence(&device);
    let done = pc_fence(&device);
    direct.submit([
        Step::Wait(ready.clone(), 1),
        value(&done, &target(&buffer, 0), 9, 0),
    ]);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(unsafe { done.fence().GetCompletedValue() }, 0);
    assert_eq!(read(cpu), 0);
    compute.submit([Step::Signal(ready, 1)]);
    assert!(reaches(&done, 9));
    assert_eq!(read(cpu), 9);
}

/// A queue's wait for a signal not yet submitted waits in its line on the
/// CPU, not on the GPU: opening an arena meanwhile, which pins its memory
/// and waits for the GPU to move on, finishes, and the signal submitted
/// after it lets the waiting work go.
#[test]
fn waits_for_later_signals_never_hold_the_gpu() {
    let Some((_card, device)) = device() else {
        return;
    };
    let compute = HostQueue::new(2, 0).unwrap();
    let direct = HostQueue::new(0, 0).unwrap();
    let (buffer, cpu) = readable(&device, 1 << 16);
    let ready = pc_fence(&device);
    let done = pc_fence(&device);
    direct.submit([
        Step::Wait(Arc::clone(&ready), 1),
        value(&done, &target(&buffer, 0), 7, 0),
    ]);
    let opened = Arc::new(AtomicBool::new(false));
    let opening = Arc::clone(&opened);
    let pc = device.clone();
    std::thread::spawn(move || {
        let bytes: u64 = 512 << 20;
        let section = Section::new(usize::try_from(bytes).unwrap()).unwrap();
        let memory = crate::title::Title::new();
        memory.follow(&Event::Mapped {
            va: 0x7_0000_0000,
            bytes,
            section: Shown {
                id: 1,
                handle: section.raw_handle().0.addr(),
                bytes,
            },
            offset: 0,
            class: None,
        });
        memory.attach(&pc).unwrap();
        memory.open_pending();
        opening.store(true, Ordering::Release);
        drop(section);
    });
    let started = Instant::now();
    while !opened.load(Ordering::Acquire) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "opening an arena waited on the GPU behind a wait for a later signal"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(read(cpu), 0);
    compute.submit([Step::Signal(ready, 1)]);
    assert!(reaches(&done, 7));
    assert_eq!(read(cpu), 7);
}

/// A gate holds the queue's later work on the CPU until memory satisfies
/// it, and the gate thread lets it go.
#[test]
fn gates_hold_later_work() {
    let Some((_card, device)) = device() else {
        return;
    };
    let queue = HostQueue::new(3, 0).unwrap();
    let (buffer, cpu) = readable(&device, 1 << 16);
    let done = pc_fence(&device);
    let memory = Box::new(AtomicU64::new(0));
    let gate = Gate {
        va: std::ptr::from_ref(memory.as_ref()).expose_provenance() as u64,
        compare: compare::EQUAL,
        reference: 3,
        wide: true,
    };
    queue.submit([Step::Gate(gate), value(&done, &target(&buffer, 8), 4, 0)]);
    assert!(submit::held());
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(unsafe { done.fence().GetCompletedValue() }, 0);
    memory.store(3, Ordering::Release);
    assert!(reaches(&done, 4));
    assert_eq!(read(cpu.wrapping_add(8)), 4);
}

/// Waits on an address go as memory gets there, each its own: with a wait
/// for 2 pending, memory at 1 lets the wait for 1 go. A write lower than
/// the last starts the address over, so a later wait for 1 holds until
/// memory is 1 again.
#[test]
fn address_waits_follow_memory() {
    let Some((_card, device)) = device() else {
        return;
    };
    let first = HostQueue::new(0, 0).unwrap();
    let second = HostQueue::new(2, 0).unwrap();
    let (buffer, cpu) = readable(&device, 1 << 16);
    let memory = Box::new(AtomicU64::new(0));
    let va = std::ptr::from_ref(memory.as_ref()).expose_provenance() as u64;
    let fence = crate::gate::address_fence_for(va, true).unwrap();
    let (one, two) = (pc_fence(&device), pc_fence(&device));
    first.submit([fence.wait_step(2), value(&two, &target(&buffer, 0), 2, 0)]);
    second.submit([fence.wait_step(1), value(&one, &target(&buffer, 8), 1, 0)]);
    memory.store(1, Ordering::Release);
    assert!(reaches(&one, 1));
    assert_eq!(unsafe { two.fence().GetCompletedValue() }, 0);
    memory.store(2, Ordering::Release);
    assert!(reaches(&two, 2));
    assert_eq!((read(cpu), read(cpu.wrapping_add(8))), (2, 1));
    memory.store(0, Ordering::Release);
    assert!(fence.signal_step(0).is_none());
    let again = pc_fence(&device);
    second.submit([
        fence.wait_step(1),
        value(&again, &target(&buffer, 16), 5, 0),
    ]);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(unsafe { again.fence().GetCompletedValue() }, 0);
    memory.store(1, Ordering::Release);
    assert!(reaches(&again, 5));
}

/// A console queue of type `kind`.
fn console_queue(kind: u32) -> *mut c_void {
    let desc = crate::queue::QueueDesc::of(kind);
    let iid = ID3D12CommandQueue::IID;
    let mut queue: *mut c_void = std::ptr::null_mut();
    let made = unsafe {
        crate::queue::create(
            std::ptr::null_mut(),
            &raw const desc,
            &raw const iid,
            &raw mut queue,
        )
    };
    assert_eq!(made, 0);
    queue
}

/// A console list of type `kind`, open.
fn console_list(kind: u32) -> *mut c_void {
    let iid = ID3D12GraphicsCommandList::IID;
    let mut list: *mut c_void = std::ptr::null_mut();
    let made = unsafe {
        crate::list::create_list(
            std::ptr::null_mut(),
            0,
            kind,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw const iid,
            &raw mut list,
        )
    };
    assert_eq!(made, 0);
    list
}

/// A console fence at zero and its value's address.
fn console_fence() -> (*mut c_void, u64) {
    let iid = ID3D12Fence::IID;
    let mut made: *mut c_void = std::ptr::null_mut();
    let result =
        unsafe { fence::create(std::ptr::null_mut(), 0, 0, &raw const iid, &raw mut made) };
    assert_eq!(result, 0);
    let address = unsafe { Fence::of(made) }.unwrap().value_address();
    (made, address)
}

/// `Wait64BitValueX` of a list.
type Wait = unsafe extern "system" fn(*mut c_void, u64, u32, u64) -> i32;

/// `Write64BitValueBottomOfPipeX` of a list.
type Write = unsafe extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32;

/// `Close` of a list.
type Close = unsafe extern "system" fn(*mut c_void) -> i32;

/// `ExecuteCommandLists` of a queue.
type Execute = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);

/// The function in slot `slot` of the method table of the object at
/// `this`.
fn method(this: *mut c_void, slot: usize) -> *const () {
    let table = unsafe { this.cast::<*const *const ()>().read() };
    let entry = table.wrapping_add(slot);
    unsafe { entry.read() }
}

/// Console lists signal console fences with value writes and wait for
/// them with value waits, across queues, through the queues' PC fences;
/// the fences' values follow on the CPU.
#[test]
fn lists_signal_and_wait_on_console_fences() {
    let Some((_card, device)) = device() else {
        return;
    };
    crate::title::attach_for_tests(&device);
    let (first, first_value) = console_fence();
    let (second, second_value) = console_fence();
    let graphics = console_queue(0);
    let compute = console_queue(2);
    let waiting = console_list(2);
    let signalling = console_list(0);
    let wait: Wait = unsafe { std::mem::transmute(method(waiting, 74)) };
    let write: Write = unsafe { std::mem::transmute(method(waiting, 72)) };
    let close: Close = unsafe { std::mem::transmute(method(waiting, 9)) };
    let execute: Execute = unsafe { std::mem::transmute(method(compute, 10)) };
    unsafe { wait(waiting, first_value, compare::GREATER_EQUAL, 1) };
    unsafe { write(waiting, second_value, 2, 0, 0) };
    unsafe { close(waiting) };
    unsafe { write(signalling, first_value, 1, 0, 0) };
    unsafe { close(signalling) };
    unsafe { execute(compute, 1, &raw const waiting) };
    let second_pc = unsafe { Fence::of(second) }.unwrap().host().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(unsafe { second_pc.fence().GetCompletedValue() }, 0);
    assert_eq!(unsafe { Fence::of(second) }.unwrap().value(), 0);
    unsafe { execute(graphics, 1, &raw const signalling) };
    assert!(reaches(&second_pc, 2));
    let started = Instant::now();
    for (fence, wanted) in [(second, 2), (first, 1)] {
        while unsafe { Fence::of(fence) }.unwrap().value() < wanted {
            assert!(started.elapsed() < Duration::from_secs(2));
            std::thread::yield_now();
        }
    }
}

/// Ravana's barriers around a copy and a 4-byte write run on every kind of
/// queue, and both writes land before the signal after them.
#[test]
fn writes_between_barriers_run_on_every_queue() {
    let Some((_card, device)) = device() else {
        return;
    };
    for kind in [0, 2, 3] {
        let queue = HostQueue::new(kind, 0).unwrap();
        let (buffer, cpu) = readable(&device, 1 << 16);
        let done = pc_fence(&device);
        let mut ring = Cursor::default();
        let slice = ring.take(8, 8).unwrap();
        unsafe { slice.cpu.cast::<u64>().write_unaligned(0x5_0000_0003) };
        let lists = Kind::recorded(kind);
        let allocator = pool::allocator(lists).unwrap();
        let list = pool::list(lists).unwrap();
        unsafe { list.Reset(&allocator, None) }.unwrap();
        crate::barrier::before_write(&list, lists);
        unsafe { list.CopyBufferRegion(&buffer, 0, slice.buffer, slice.offset, 8) };
        crate::barrier::after_write(&list);
        let parameter = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
            Dest: unsafe { buffer.GetGPUVirtualAddress() } + 8,
            Value: 11,
        };
        let mode = D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT;
        crate::barrier::before_write(&list, lists);
        unsafe { list.WriteBufferImmediate(1, &raw const parameter, Some(&raw const mode)) };
        crate::barrier::after_write(&list);
        unsafe { list.Close() }.unwrap();
        let base: &ID3D12CommandList = &list;
        queue.submit([
            Step::Execute(vec![Some(base.clone())]),
            Step::Signal(done.clone(), 1),
        ]);
        assert!(reaches(&done, 1));
        assert_eq!(read(cpu), 0x5_0000_0003);
        assert_eq!(read(cpu.wrapping_add(8)), 11);
        ring.give_back(&Stamp::default());
        pool::give_allocator(lists, allocator, &Stamp::default());
        pool::give_list(lists, list, &Stamp::default());
    }
}
