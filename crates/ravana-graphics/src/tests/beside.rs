//! The host's second queue beside the main one, on WARP and the card: one
//! count of submissions across both queues, finished only as far as both
//! ran, and a queue put behind the other's submissions; on the card with
//! `RAVANA_ASYNC_COMPUTE`, the game's compute queues' runs going there, and
//! a run of the main queue reading a texture or game memory a second-queue
//! run writes going behind it.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_NONE, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Fence, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};
use windows::core::Interface;

use super::copy_slots::{pattern, title_texture};
use crate::host::{Host, HostQueue};
use crate::list::beside::{queue_for, routed};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};
use crate::resource::copies::{Ask, PcTexture, ask_upload, copy_of};

/// Hosts with a second queue on WARP and on the card when there is one.
fn hosts() -> Vec<Host> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<Host> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::with_queues(Some(&adapter), true).ok())
        .collect();
    assert!(hosts.iter().all(Host::has_second));
    hosts
}

/// A fence of `host`'s device at 0, to hold a queue with.
fn gate(host: &Host) -> ID3D12Fence {
    unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
}

/// A thread that opens a gate, signalling its fence to 1, after a while
/// unless told to stop first, so a run held behind the gate never holds
/// the tests for ever.
struct Opener {
    /// The thread.
    thread: JoinHandle<()>,
    /// Set to stop it.
    stop: Arc<AtomicBool>,
    /// Set when it opened the gate.
    opened: Arc<AtomicBool>,
}

impl Opener {
    /// An opener of `gate`, which outlives it, after `after`.
    fn of(gate: &ID3D12Fence, after: Duration) -> Self {
        let raw = gate.as_raw().addr();
        let (stop, opened) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (stopped, open) = (Arc::clone(&stop), Arc::clone(&opened));
        let thread = std::thread::spawn(move || {
            let until = Instant::now() + after;
            while Instant::now() < until {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            open.store(true, Ordering::SeqCst);
            let pointer = std::ptr::with_exposed_provenance_mut::<c_void>(raw);
            if let Some(fence) = unsafe { ID3D12Fence::from_raw_borrowed(&pointer) } {
                let _ = unsafe { fence.Signal(1) };
            }
        });
        Self {
            thread,
            stop,
            opened,
        }
    }

    /// Stops the thread and waits for it: whether it had opened the gate.
    fn finish(self) -> bool {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.join();
        self.opened.load(Ordering::SeqCst)
    }
}

/// Whether `done` comes within a second, looked at every millisecond.
fn within_a_second(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    done()
}

/// One count of submissions runs across both queues, and the host counts
/// as finished only what both ran: a submission held on the second queue
/// keeps itself and every later one unfinished, those the main queue ran
/// among them, until it runs; then all are.
#[test]
fn finished_is_what_both_queues_ran() {
    for host in hosts() {
        let gate = gate(&host);
        unsafe { host.queue_on(HostQueue::Second).Wait(&gate, 1) }.unwrap();
        let held = host.signal_next_on(HostQueue::Second).unwrap();
        let after = host.signal_next_on(HostQueue::Main).unwrap();
        assert_eq!(after, held + 1);
        assert_eq!(
            (
                host.last_on(HostQueue::Second),
                host.last_on(HostQueue::Main)
            ),
            (held, after)
        );
        assert!(within_a_second(
            || host.completed_on(HostQueue::Main) >= after
        ));
        assert!(host.finished() < held);
        unsafe { gate.Signal(1) }.unwrap();
        assert!(within_a_second(|| host.finished() >= after));
    }
}

/// A queue put behind the other's submission runs nothing sent after the
/// wait until that one ran; no second wait is put for as much, nor one
/// for what ran.
#[test]
fn a_queue_waits_for_the_other() {
    for host in hosts() {
        let gate = gate(&host);
        unsafe { host.queue_on(HostQueue::Second).Wait(&gate, 1) }.unwrap();
        let held = host.signal_next_on(HostQueue::Second).unwrap();
        assert!(host.order(HostQueue::Main, held));
        assert!(!host.order(HostQueue::Main, held));
        let behind = host.signal_next_on(HostQueue::Main).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(host.completed_on(HostQueue::Main) < behind);
        unsafe { gate.Signal(1) }.unwrap();
        assert!(within_a_second(
            || host.completed_on(HostQueue::Main) >= behind
        ));
        let ran = host.signal_next_on(HostQueue::Second).unwrap();
        assert!(within_a_second(|| host.finished() >= ran));
        assert!(!host.order(HostQueue::Main, ran));
    }
}

/// The bytes of a row of the tests' textures, 64 texels of four bytes.
const PITCH: u32 = 256;

/// The rows of the tests' textures.
const ROWS: u32 = 16;

/// The address of a game queue of the tests' own, never made.
const GAME_QUEUE: usize = 0x5EC0_0000;

/// The placed footprint of the first level of the tests' textures at the
/// start of `buffer`.
fn footprint(buffer: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: PITCH / 4,
                    Height: ROWS,
                    Depth: 1,
                    RowPitch: PITCH,
                },
            },
        },
    }
}

/// The first level of `copy`'s texture.
fn level(copy: &PcTexture) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(copy.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Records on `list` a copy from `from` to `to`, letting go of the
/// locations' references after.
fn copy_region(
    list: &HostList,
    to: D3D12_TEXTURE_COPY_LOCATION,
    from: D3D12_TEXTURE_COPY_LOCATION,
) {
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const to, 0, 0, 0, &raw const from, None);
    }
    drop(ManuallyDrop::into_inner(to.pResource));
    drop(ManuallyDrop::into_inner(from.pResource));
}

/// A buffer of `kind` on `host` of the bytes of `rows`, holding them for
/// an upload buffer.
fn buffer_of(host: &Host, kind: Kind, rows: &[u8]) -> Buffer {
    let buffer = make(host, kind, u64::try_from(rows.len()).unwrap()).unwrap();
    if kind == Kind::Upload {
        let to = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
        unsafe { to.copy_from_nonoverlapping(rows.as_ptr(), rows.len()) };
    }
    buffer
}

/// The bytes of the processor-visible `buffer`, `length` of them.
fn bytes_of(buffer: &Buffer, length: usize) -> Vec<u8> {
    let from = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    unsafe { std::slice::from_raw_parts(from, length) }.to_vec()
}

/// Lets go of the title object at `object`; the references left.
fn release(object: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { super::method(object, 0x10) };
    unsafe { call(object) }
}

/// Runs `list`, closed, alone as a run of the tests' game queue `title` on
/// the host queue `which`.
fn run_on(host: &Host, title: usize, which: HostQueue, mut list: HostList) {
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    routed(title, which, || run.run(host));
}

/// The game's queues of compute lists go to the second queue where the host
/// has one, the others, and queues not known, to the main queue.
#[test]
fn compute_queues_go_to_the_second_queue() {
    let Some(host) = crate::host::host() else {
        return;
    };
    let (compute, graphics) = (GAME_QUEUE + 0x100, GAME_QUEUE + 0x200);
    crate::queue::registry::note(compute, 2);
    crate::queue::registry::note(graphics, 0);
    let second = if host.has_second() {
        HostQueue::Second
    } else {
        HostQueue::Main
    };
    assert_eq!(queue_for(host, compute), second);
    assert_eq!(queue_for(host, graphics), HostQueue::Main);
    assert_eq!(queue_for(host, GAME_QUEUE + 0x300), HostQueue::Main);
    crate::queue::registry::forget(compute);
    crate::queue::registry::forget(graphics);
}

/// On the card with its second queue and flights on: a run on the second
/// queue, held there by a fence of the test's, writes a texture, and a run
/// on the main queue then reads it. The main queue's run waits for the
/// second queue's as long as that is held, and reads what it wrote.
#[test]
fn a_texture_written_on_the_second_queue_is_read_behind_it() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host().filter(|host| host.has_second()) else {
        return;
    };
    crate::list::send::wait_sent();
    crate::list::flights::force(true);
    let (old, new) = (pattern(11), pattern(77));
    let (memory, texture) = title_texture(&old);
    let mut writer = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut writer, texture.expose_provenance()) });
    let copy = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }
        .map(|(copy, _)| copy)
        .unwrap();
    let upload = buffer_of(host, Kind::Upload, &new);
    writer.want(&copy, 0x400);
    copy_region(&writer, level(&copy), footprint(&upload.resource));
    writer.note_work();
    let back = buffer_of(host, Kind::ReadBack, &new);
    let mut reader = HostList::fresh(host).unwrap();
    reader.want(&copy, 0x800);
    copy_region(&reader, footprint(&back.resource), level(&copy));
    reader.note_work();
    let gate = gate(host);
    unsafe { host.queue_on(HostQueue::Second).Wait(&gate, 1) }.unwrap();
    let opener = Opener::of(&gate, Duration::from_secs(5));
    let second = host.last_on(HostQueue::Second);
    run_on(host, GAME_QUEUE + 1, HostQueue::Second, writer);
    crate::list::send::wait_sent();
    let wrote = host.last_on(HostQueue::Second);
    run_on(host, GAME_QUEUE + 2, HostQueue::Main, reader);
    crate::list::send::wait_sent();
    let read = host.last_on(HostQueue::Main);
    std::thread::sleep(Duration::from_millis(100));
    let held = host.completed_on(HostQueue::Main) < read;
    let early = opener.finish();
    unsafe { gate.Signal(1) }.unwrap();
    let done = within_a_second(|| host.finished() >= read.max(wrote));
    crate::list::flights::drain();
    crate::list::flights::force(false);
    assert!(wrote > second, "the writer went to the second queue");
    assert!(
        !early,
        "the reader waited on the processor for the held writer"
    );
    assert!(held, "the reader waited for the writer");
    assert!(done);
    assert_eq!(bytes_of(&back, new.len()), new);
    drop(copy);
    assert_eq!(release(texture), 0);
    drop(memory);
}

/// Game memory at an address the game might use, `size` bytes of `byte`
/// with the writes to its pages watched, registered as the buffer object
/// at `object`: its address, none when it could not be had.
fn title_buffer(size: usize, byte: u8, object: usize) -> Option<usize> {
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement).ok()?;
    assert!(ravana_sys::safe::write(memory, &vec![byte; size]));
    let (base, length) = (u64::try_from(memory).ok()?, u64::try_from(size).ok()?);
    crate::memory::table::register(base, length, object);
    Some(memory)
}

/// On the card with its second queue and flights on: a buffer object of
/// game memory with a copy on the card is written there by a run on the
/// second queue that binds the range, its write declared, the run held by
/// a fence of the test's, and read there by a run on the main queue that
/// binds it too. The reader goes to the card while the writer is held,
/// waits there behind it, and reads what it wrote; once the writer has
/// landed, its bytes are in game memory.
#[test]
fn game_memory_written_on_one_queue_is_read_on_the_other() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host().filter(|host| host.has_second()) else {
        return;
    };
    let (size, object) = (256 << 10, 0x5150_00B1_usize);
    let Some(memory) = title_buffer(size, 0x11, object) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let copy = crate::memory::table::find(host, base, u64::try_from(size).unwrap()).unwrap();
    if let Some(card) = copy.card() {
        crate::list::send::wait_sent();
        crate::list::flights::force(true);
        let new: Vec<u8> = (0..256_u32)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        let (address, length) = (base + (64 << 10) + 0x300, u64::try_from(new.len()).unwrap());
        let place = copy.gpu_at(address).unwrap() - card.card.gpu;
        let upload = buffer_of(host, Kind::Upload, &new);
        let mut writer = HostList::fresh(host).unwrap();
        assert!(writer.find(host, address, length).is_some());
        unsafe {
            writer
                .list()
                .CopyBufferRegion(&card.card.resource, place, &upload.resource, 0, length);
        }
        writer.declare_written(&copy, address, length);
        writer.note_work();
        let back = buffer_of(host, Kind::ReadBack, &new);
        let mut reader = HostList::fresh(host).unwrap();
        assert!(reader.find(host, address, length).is_some());
        unsafe {
            reader
                .list()
                .CopyBufferRegion(&back.resource, 0, &card.card.resource, place, length);
        }
        reader.note_work();
        let gate = gate(host);
        unsafe { host.queue_on(HostQueue::Second).Wait(&gate, 1) }.unwrap();
        let opener = Opener::of(&gate, Duration::from_secs(5));
        let second = host.last_on(HostQueue::Second);
        run_on(host, GAME_QUEUE + 3, HostQueue::Second, writer);
        crate::list::send::wait_sent();
        let wrote = host.last_on(HostQueue::Second);
        run_on(host, GAME_QUEUE + 4, HostQueue::Main, reader);
        crate::list::send::wait_sent();
        let read = host.last_on(HostQueue::Main);
        std::thread::sleep(Duration::from_millis(100));
        let held = host.completed_on(HostQueue::Main) < read;
        let early = opener.finish();
        unsafe { gate.Signal(1) }.unwrap();
        let done = within_a_second(|| host.finished() >= read.max(wrote));
        crate::list::flights::drain();
        crate::list::flights::force(false);
        let mut landed = vec![0_u8; new.len()];
        assert!(ravana_sys::safe::read(
            usize::try_from(address).unwrap(),
            &mut landed
        ));
        assert!(wrote > second, "the writer went to the second queue");
        assert!(
            !early,
            "the reader waited on the processor for the held writer"
        );
        assert!(held, "the reader waited for the writer");
        assert!(done);
        assert_eq!(
            bytes_of(&back, new.len()),
            new,
            "the reader read the writer's bytes"
        );
        assert_eq!(landed, new, "the writer's bytes landed in game memory");
        drop(upload);
    }
    drop(copy);
    crate::memory::table::unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}
