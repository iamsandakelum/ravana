//! The memory keeper on the card, in a process of its own with
//! `RAVANA_MEMORY_KEEPER=1`, as the switch is read once a run: named
//! buffers of every memory come from named heaps holding zeros, with no
//! residency call of their own, and come again from the same pieces holding
//! zeros once their buffers wrote into them and were destroyed; a table of
//! buffers for lists under its reserve gets a heap ahead; a texture pool of
//! the card's memory short of a block gets one ahead.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_STATE_COPY_DEST, ID3D12CommandAllocator, ID3D12GraphicsCommandList,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::super::factory::{self, Buffer, Kind};
use super::super::heaps::{self, Place, RESERVE, STEP, piece_len};
use crate::host::Host;
use crate::residency::{self, Maker};

/// The whole path of [`ahead_child`], which [`the_keeper_works_ahead`]
/// runs in a process of its own.
const AHEAD_CHILD: &str = "memory::keeper::tests::ahead_child";

/// The bytes each named buffer of the tests takes: not a whole step, so
/// the last of its piece lies past its end.
const BYTES: u64 = 3 * STEP + 100;

/// The memories of the tests' named buffers, each with the kind of buffer
/// made in it.
const KINDS: [(Kind, Place); 4] = [
    (Kind::Upload, Place::Upload),
    (Kind::ReadBack, Place::ReadBack),
    (Kind::Shared, Place::WriteBack),
    (Kind::Unordered, Place::Card),
];

/// Runs a list on `host`'s queue that copies `len` bytes from `from` to
/// `to`, and waits for it.
fn copy_now(host: &Host, from: &Buffer, to: &Buffer, len: u64) {
    let device = host.device();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    unsafe { list.CopyBufferRegion(&to.resource, 0, &from.resource, 0, len) };
    unsafe { list.Close() }.unwrap();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
}

/// The first `len` bytes of `buffer`, mapped, read.
fn read(buffer: &Buffer, len: u64) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    unsafe { std::slice::from_raw_parts(at, usize::try_from(len).unwrap()) }.to_vec()
}

/// Writes `bytes` at the start of `buffer`, mapped.
fn write(buffer: &Buffer, bytes: &[u8]) {
    let at = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len()) };
}

/// A pattern of `len` bytes, none zero.
fn pattern(len: u64) -> Vec<u8> {
    (0..len)
        .map(|at| u8::try_from(at % 250).unwrap() + 1)
        .collect()
}

/// The [`BYTES`] bytes of `buffer`: read where the processor reaches it,
/// else copied on `host` into `back`, a read-back buffer at least as long.
fn bytes_of(host: &Host, buffer: &Buffer, back: &Buffer) -> Vec<u8> {
    if buffer.cpu != 0 {
        return read(buffer, BYTES);
    }
    copy_now(host, buffer, back, BYTES);
    read(back, BYTES)
}

/// Fills `buffer` with a pattern: written where the processor reaches it
/// and its kind takes writes, else copied on `host` from `source`, an
/// upload buffer holding it.
fn fill(host: &Host, kind: Kind, buffer: &Buffer, source: &Buffer) {
    if matches!(kind, Kind::Upload | Kind::Shared) {
        write(buffer, &pattern(BYTES));
    } else {
        copy_now(host, source, buffer, BYTES);
    }
}

/// Named buffers of every memory: a named table no taker found room in
/// gets a heap on the keeper's pass; none committed while their tables hold
/// cleared room, every byte zero when first cut, and, once each held a
/// pattern and was destroyed and the card has run everything sent before,
/// cut again from the same piece, its address the same, its bytes zero
/// again once the keeper has passed.
fn named_buffers_come_cleared(host: &Host) {
    let mut clearer = None;
    for (_, place) in KINDS {
        assert!(heaps::take_named(host, place, BYTES, heaps::Group::Named).is_none());
    }
    let made = super::pass(host, &mut clearer);
    assert!(made.heaps >= 4, "{made:?}");
    for (_, place) in KINDS {
        assert_eq!(heaps::named_figures(place).heaps, 1, "{place:?}");
    }
    let piece = piece_len(BYTES).unwrap();
    let back = factory::committed(host, Kind::ReadBack, piece, (false, false)).unwrap();
    let source = factory::committed(host, Kind::Upload, BYTES, (false, false)).unwrap();
    write(&source, &pattern(BYTES));
    let committed_before = residency::made_by(Maker::Named);
    let first: Vec<Buffer> = KINDS
        .iter()
        .map(|&(kind, _)| factory::make(host, kind, BYTES).unwrap())
        .collect();
    assert_eq!(residency::made_by(Maker::Named), committed_before);
    let addresses: Vec<u64> = first.iter().map(|buffer| buffer.gpu).collect();
    for (&(kind, place), buffer) in KINDS.iter().zip(&first) {
        assert!(heaps::named_figures(place).held >= piece, "{place:?}");
        let bytes = bytes_of(host, buffer, &back);
        assert!(
            bytes.iter().all(|&byte| byte == 0),
            "{kind:?} not zero when first cut"
        );
        fill(host, kind, buffer, &source);
        assert_eq!(bytes_of(host, buffer, &back), pattern(BYTES), "{kind:?}");
    }
    drop(first);
    host.run_now(&[]).unwrap();
    let passed = super::pass(host, &mut clearer);
    assert_eq!(passed.cleared, 4, "{passed:?}");
    let again: Vec<Buffer> = KINDS
        .iter()
        .map(|&(kind, _)| factory::make(host, kind, BYTES).unwrap())
        .collect();
    assert_eq!(residency::made_by(Maker::Named), committed_before);
    for ((&(kind, _), buffer), address) in KINDS.iter().zip(&again).zip(&addresses) {
        assert_eq!(
            buffer.gpu, *address,
            "{kind:?} not cut from its piece again"
        );
        let bytes = bytes_of(host, buffer, &back);
        assert!(bytes.iter().all(|&byte| byte == 0), "{kind:?} not cleared");
    }
}

/// A table of buffers for lists of read-back memory cut under its reserve
/// gets one heap ahead on the keeper's pass, counted, and none more while
/// it has the reserve.
fn heaps_come_ahead(host: &Host) {
    let mut clearer = None;
    let mut held = Vec::new();
    while heaps::figures(Place::ReadBack).free >= RESERVE || held.is_empty() {
        held.push(factory::cut(host, Kind::ReadBack, heaps::MOST).unwrap());
    }
    let before = heaps::figures(Place::ReadBack);
    let ahead = heaps::ahead_counts()[0];
    super::pass(host, &mut clearer);
    let after = heaps::figures(Place::ReadBack);
    assert_eq!(after.heaps, before.heaps + 1, "{before:?} {after:?}");
    assert!(after.free >= RESERVE, "{after:?}");
    assert!(heaps::ahead_counts()[0] > ahead);
    super::pass(host, &mut clearer);
    assert_eq!(heaps::figures(Place::ReadBack).heaps, after.heaps);
    drop(held);
}

/// A texture of half a block's bytes, of 4096 by 2048 texels of four
/// bytes.
fn half_block() -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 4096,
        Height: 2048,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    }
}

/// The card's texture pool, filled by two textures of half a block each,
/// gets one block ahead on the keeper's pass, and none more while it has a
/// block's bytes free.
fn blocks_come_ahead(host: &Host) {
    let mut clearer = None;
    let shape = half_block();
    let textures: Vec<_> = (0..2)
        .map(|_| {
            crate::resource::pool::texture(host, &shape, D3D12_RESOURCE_STATE_COPY_DEST).unwrap()
        })
        .collect();
    let (blocks, _, _, _) = crate::resource::pool::card_figures();
    let made = super::pass(host, &mut clearer);
    assert_eq!(made.blocks, 1, "{made:?} with {blocks} blocks");
    assert_eq!(super::pass(host, &mut clearer).blocks, 0);
    drop(textures);
}

/// The keeper's work ahead, in [`ahead_child`] in a process of its own with
/// the switch on, as the switch is read once a run: it passes.
#[test]
fn the_keeper_works_ahead() {
    if crate::host::host().is_some() {
        crate::tests::in_own_process_with(AHEAD_CHILD, &[("RAVANA_MEMORY_KEEPER", "1")]);
    }
}

/// Run by [`the_keeper_works_ahead`] alone, on the card with the keeper on,
/// its passes driven here, no thread of its own: named buffers come cleared
/// from named heaps, heaps and blocks come ahead. It fails without a host,
/// as its parent starts it only where there is one. In any other run,
/// nothing runs.
#[test]
fn ahead_child() {
    if !crate::tests::own_process(AHEAD_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let host = crate::host::host().unwrap();
    assert!(super::on());
    named_buffers_come_cleared(host);
    heaps_come_ahead(host);
    blocks_come_ahead(host);
}

/// The whole path of [`thread_child`], which [`the_keepers_thread_works`]
/// runs in a process of its own.
const THREAD_CHILD: &str = "memory::keeper::tests::thread_child";

/// The longest a test waits for the keeper's thread to do its part.
const THREAD_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Waits until `done` holds, looking every 10 ms, at most [`THREAD_WAIT`]:
/// whether it held.
fn wait_for(done: impl Fn() -> bool) -> bool {
    let end = std::time::Instant::now() + THREAD_WAIT;
    while !done() {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

/// The keeper's own thread at the switch's default, in [`thread_child`] in
/// a process of its own, as the thread is started once a run: it passes.
#[test]
fn the_keepers_thread_works() {
    if crate::host::host().is_some() {
        crate::tests::in_own_process_with(THREAD_CHILD, &[]);
    }
}

/// Run by [`the_keepers_thread_works`] alone, on the card with the switch
/// unset and the keeper's thread let start: a named buffer finding no named
/// heap is committed and starts the thread, which makes the table a heap on
/// its own; the next is cut from that heap with no residency call of its
/// own, reads zero, and once it held a pattern and was destroyed and the
/// card ran everything sent before, the thread clears its piece, the next
/// named buffer cut there reading zero again. It fails without a host, as
/// its parent starts it only where there is one. In any other run, nothing
/// runs.
#[test]
fn thread_child() {
    if !crate::tests::own_process(THREAD_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    super::THREADED.store(true, std::sync::atomic::Ordering::Relaxed);
    let host = crate::host::host().unwrap();
    assert!(super::on());
    let piece = piece_len(BYTES).unwrap();
    let back = factory::committed(host, Kind::ReadBack, piece, (false, false)).unwrap();
    let source = factory::committed(host, Kind::Upload, BYTES, (false, false)).unwrap();
    write(&source, &pattern(BYTES));
    let first = factory::make(host, Kind::Unordered, BYTES).unwrap();
    assert!(wait_for(|| heaps::named_figures(Place::Card).heaps >= 1));
    let committed_before = residency::made_by(Maker::Named);
    let cut = factory::make(host, Kind::Unordered, BYTES).unwrap();
    assert_eq!(residency::made_by(Maker::Named), committed_before);
    assert!(heaps::named_figures(Place::Card).held >= piece);
    assert!(bytes_of(host, &cut, &back).iter().all(|&byte| byte == 0));
    fill(host, Kind::Unordered, &cut, &source);
    assert_eq!(bytes_of(host, &cut, &back), pattern(BYTES));
    let address = cut.gpu;
    let cleared = super::counts()[2];
    drop(cut);
    host.run_now(&[]).unwrap();
    super::wake();
    assert!(wait_for(|| super::counts()[2] > cleared));
    let again = factory::make(host, Kind::Unordered, BYTES).unwrap();
    assert_eq!(again.gpu, address);
    assert!(bytes_of(host, &again, &back).iter().all(|&byte| byte == 0));
    drop((first, again));
}

/// The whole path of [`placed_child`], which
/// [`placed_memory_takes_no_residency_calls`] runs in a process of its own.
const PLACED_CHILD: &str = "memory::keeper::tests::placed_child";

/// Memory placed in heaps Ravana keeps given residency calls, in
/// [`placed_child`] in a process of its own, as a device removed there
/// would end every test after it: it passes.
#[test]
fn placed_memory_takes_no_residency_calls() {
    if crate::host::host().is_some() {
        crate::tests::in_own_process_with(PLACED_CHILD, &[]);
    }
}

/// A small texture of 256 by 256 texels of four bytes.
fn small_texture() -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Width: 256,
        Height: 256,
        ..half_block()
    }
}

/// Run by [`placed_memory_takes_no_residency_calls`] alone, on the card
/// with the keeper's passes driven here: two named buffers cut from a named
/// heap of the card's memory and a texture cut from a block, given the low
/// or the high residency priority and a residency call each, are left out of
/// both, none counted, where the device takes such a call as invalid and is
/// removed; the device stays, and a list sent after them runs. It fails
/// without a host, as its parent starts it only where there is one. In any
/// other run, nothing runs.
#[test]
fn placed_child() {
    use crate::residency::Priority;
    use windows::Win32::Graphics::Direct3D12::ID3D12Pageable;
    if !crate::tests::own_process(PLACED_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let host = crate::host::host().unwrap();
    let mut clearer = None;
    assert!(heaps::take_named(host, Place::Card, BYTES, heaps::Group::Named).is_none());
    super::pass(host, &mut clearer);
    let low = factory::make(host, Kind::Unordered, STEP).unwrap();
    let high = factory::make(host, Kind::Unordered, STEP).unwrap();
    assert!(heaps::named_figures(Place::Card).held >= 2 * STEP);
    let texture =
        crate::resource::pool::texture(host, &small_texture(), D3D12_RESOURCE_STATE_COPY_DEST)
            .unwrap();
    assert!(crate::resource::pool::pooled(&texture));
    let prioritised = residency::prioritised();
    let resident = [Maker::Named, Maker::Texture].map(residency::made_by);
    let objects: [(ID3D12Pageable, Priority, Maker); 3] = [
        (low.resource.cast().unwrap(), Priority::Low, Maker::Named),
        (high.resource.cast().unwrap(), Priority::High, Maker::Named),
        (texture.cast().unwrap(), Priority::High, Maker::Texture),
    ];
    for (object, priority, maker) in &objects {
        residency::prioritise(host.device(), object, *priority);
        residency::make_resident(host.device(), object, *maker).unwrap();
    }
    assert_eq!(residency::prioritised(), prioritised);
    assert_eq!(
        [Maker::Named, Maker::Texture].map(residency::made_by),
        resident
    );
    assert_eq!(host.removed(), None);
    drop((objects, low, high, texture));
    host.run_now(&[]).unwrap();
    assert_eq!(host.removed(), None);
}
