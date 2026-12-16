//! Fills of constants after a write of their bytes in their own submission
//! (`RAVANA_FILLS_AFTER_WRITES`), with values of their own: a dispatch
//! writes title memory through its copy, and a later dispatch of the same
//! submission reads those bytes as constants through a fill and stores what
//! it read, as the console's card would read what the first wrote.

use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CONSTANT_BUFFER_VIEW_DESC,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_FENCE_FLAG_NONE, D3D12_SHADER_BYTECODE, ID3D12DescriptorHeap, ID3D12Fence,
    ID3D12PipelineState, ID3D12RootSignature,
};

use crate::host::Host;
use crate::list::fills_after::behind;
use crate::list::handoff::{LATE_TESTED, Run, Side};
use crate::list::host::{HostList, Step};
use crate::list::{card_steps, fills_after, flights};
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};

/// Stores the first sixteen bytes of the root constant view at `b0` into
/// the root raw view at `u0`.
const STORE: &str = r#"
cbuffer Read : register(b0) { uint4 words; };
RWByteAddressBuffer written : register(u0);
[RootSignature("CBV(b0), UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { written.Store4(0, words); }
"#;

/// The same, the constants read through a table of one constant view.
const STORE_TABLED: &str = r#"
cbuffer Read : register(b0) { uint4 words; };
RWByteAddressBuffer written : register(u0);
[RootSignature("DescriptorTable(CBV(b0)), UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { written.Store4(0, words); }
"#;

/// The bytes title memory holds before anything writes it.
const TITLE: u8 = 0x5A;

/// The words the writing dispatch stores.
const WORDS: [u32; 4] = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];

/// Where in the title memory the constants read lie, off 256 bytes.
const READ_AT: u64 = 0x310;

/// Where in the title memory constants no one writes lie.
const UNWRITTEN_AT: u64 = 0x1310;

/// A program and the root signature it carries.
struct Program {
    /// The root signature.
    root: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
}

/// The program of `source` on `host`, with the root signature it carries.
fn program(host: &Host, source: &str) -> Program {
    let code = ravana_d3d::compile_hlsl(source, "main", "cs_5_1").unwrap();
    let root: ID3D12RootSignature = unsafe { host.device().CreateRootSignature(0, &code) }.unwrap();
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let pipeline = unsafe {
        host.device()
            .CreateComputePipelineState(&raw const description)
    }
    .unwrap();
    Program { root, pipeline }
}

/// What every case reads with: the two programs, the buffer of the words
/// written, the buffer the readers store into, and a table of one constant
/// view the card sees, with that view's processor and card handles.
struct Kit {
    /// The program reading a root constant view.
    store: Program,
    /// The program reading a table's constant view.
    tabled: Program,
    /// The words the writing dispatch stores, on 256 bytes.
    words: Buffer,
    /// Sixteen bytes for each read, that the processor reads back.
    seen: Buffer,
    /// The table's heap.
    heap: ID3D12DescriptorHeap,
    /// Its view's processor handle.
    slot: usize,
}

/// The kit on `host`.
fn kit(host: &Host) -> Kit {
    let words = factory::make(host, Kind::Upload, 256).unwrap();
    let bytes: Vec<u8> = WORDS.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(ravana_sys::safe::write(words.cpu, &bytes));
    let seen = factory::make(host, Kind::Shared, 256).unwrap();
    assert!(ravana_sys::safe::write(seen.cpu, &[0; 256]));
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
    let slot = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
    Kit {
        store: program(host, STORE),
        tabled: program(host, STORE_TABLED),
        words,
        seen,
        heap,
        slot,
    }
}

/// Records on `list` a dispatch of `program` storing the first sixteen
/// bytes of the root constant view at card address `constants` at card
/// address `into`.
fn store(list: &HostList, program: &Program, constants: u64, into: u64) {
    let commands = list.list();
    unsafe { commands.SetComputeRootSignature(&program.root) };
    unsafe { commands.SetPipelineState(&program.pipeline) };
    unsafe { commands.SetComputeRootConstantBufferView(0, constants) };
    unsafe { commands.SetComputeRootUnorderedAccessView(1, into) };
    unsafe { commands.Dispatch(1, 1, 1) };
}

/// Records on `list` a write of [`WORDS`] at title `address` of `copy` by a
/// dispatch, declared written first as the bind of a shader's view
/// declares it.
fn write_words(list: &mut HostList, kit: &Kit, copy: &Arc<Copy>, address: u64) {
    list.declare_written(copy, address, 16);
    let into = copy.gpu_at(address).unwrap();
    store(list, &kit.store, kit.words.gpu, into);
}

/// Records on `list` a read of the sixteen bytes at title `address`
/// through a fill of `length` bytes bound as a root constant view, stored
/// at place `place` of the kit's buffer.
fn read_filled(
    host: &Host,
    list: &mut HostList,
    kit: &Kit,
    (address, length): (u64, u64),
    place: u64,
) {
    let constants = list.fill(host, address, length).unwrap();
    store(list, &kit.store, constants, kit.seen.gpu + place * 16);
}

/// Records on `list` a read of the sixteen bytes at title `address` through
/// a fill bound as the constant view of the kit's table, stored at place
/// `place` of the kit's buffer.
fn read_tabled(host: &Host, list: &mut HostList, kit: &Kit, address: u64, place: u64) {
    let constants = list
        .fill_for_slot(host, (address, 256), (kit.slot, 256, 16))
        .unwrap();
    let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
        BufferLocation: constants,
        SizeInBytes: 256,
    };
    let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: kit.slot };
    unsafe {
        host.device()
            .CreateConstantBufferView(Some(&raw const description), handle);
    }
    let commands = list.list();
    unsafe { commands.SetDescriptorHeaps(&[Some(kit.heap.clone())]) };
    unsafe { commands.SetComputeRootSignature(&kit.tabled.root) };
    unsafe { commands.SetPipelineState(&kit.tabled.pipeline) };
    let table = unsafe { kit.heap.GetGPUDescriptorHandleForHeapStart() };
    unsafe { commands.SetComputeRootDescriptorTable(0, table) };
    unsafe { commands.SetComputeRootUnorderedAccessView(1, kit.seen.gpu + place * 16) };
    unsafe { commands.Dispatch(1, 1, 1) };
}

/// The sixteen bytes stored at each of the first `places` places of the
/// kit's buffer.
fn seen(kit: &Kit, places: usize) -> Vec<[u8; 16]> {
    (0..places)
        .map(|place| {
            let mut bytes = [0_u8; 16];
            assert!(ravana_sys::safe::read(
                kit.seen.cpu + place * 16,
                &mut bytes
            ));
            bytes
        })
        .collect()
}

/// [`WORDS`] as bytes.
fn words() -> [u8; 16] {
    let mut bytes = [0_u8; 16];
    for (place, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(WORDS) {
        *place = word.to_le_bytes();
    }
    bytes
}

/// Title memory of 64 KiB holding [`TITLE`], registered as a buffer object
/// numbered `object`, its address and its copy, which `list` brings up to
/// date.
fn title(host: &Host, list: &mut HostList, object: usize) -> (Vec<u8>, u64, Arc<Copy>) {
    let memory = vec![TITLE; 64 << 10];
    let base = memory.as_ptr().expose_provenance() as u64;
    crate::memory::table::register(base, 64 << 10, object);
    assert!(list.find(host, base, 64 << 10).is_some());
    let copy = crate::memory::table::existing(base, 64 << 10).unwrap();
    (memory, base, copy)
}

/// Runs `lists` as one submission, in order.
fn submit(host: &Host, lists: Vec<HostList>) {
    let order = (0..lists.len()).collect();
    let sides = lists
        .into_iter()
        .map(|mut list| {
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    Run { sides, order }.run(host);
}

/// One list reading the same constants through fills before and after a
/// dispatch of its own writes them, with the switch `on`: what each read
/// stored, a root view before the write, a root view and a table's view
/// after it and a root view of constants no one writes; and how many of
/// its steps are fills taken at submission.
fn own_list(host: &Host, on: bool, object: usize) -> (Vec<[u8; 16]>, usize) {
    fills_after::force(Some(on));
    let kit = kit(host);
    let mut list = HostList::fresh(host).unwrap();
    let (memory, base, copy) = title(host, &mut list, object);
    read_filled(host, &mut list, &kit, (base + READ_AT, 256), 0);
    write_words(&mut list, &kit, &copy, base + READ_AT);
    read_filled(host, &mut list, &kit, (base + READ_AT, 256), 1);
    read_tabled(host, &mut list, &kit, base + READ_AT, 2);
    read_filled(host, &mut list, &kit, (base + UNWRITTEN_AT, 256), 3);
    let fills = list
        .steps()
        .iter()
        .filter(|step| matches!(step, Step::Fill { .. }))
        .count();
    submit(host, vec![list]);
    fills_after::force(None);
    let read = seen(&kit, 4);
    crate::memory::table::unregister(base, object);
    drop((memory, copy));
    (read, fills)
}

/// On the card: a dispatch writes constants, and a later dispatch of its
/// own list reads them through a fill bound as a root constant view, then
/// through a table's constant view filled from the same bytes. With the
/// switch the fills after the write are copied by the card at their bind
/// and read the words written, the table's view finding the same piece,
/// while the fill before the write still reads the title's bytes, and
/// constants no one writes are filled at submission as before; on the old
/// path both fills after the write read the title's bytes, taken before
/// the dispatch wrote them.
#[test]
fn fills_after_their_own_lists_write_read_what_it_wrote() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (read, fills) = own_list(host, true, 0x5150_00F1);
    assert_eq!(read[0], [TITLE; 16]);
    assert_eq!(read[1], words());
    assert_eq!(read[2], words());
    assert_eq!(read[3], [TITLE; 16]);
    assert_eq!(fills, 2);
    let (old, old_fills) = own_list(host, false, 0x5150_00F2);
    assert_eq!(old, vec![[TITLE; 16]; 4]);
    assert_eq!(old_fills, 2);
}

/// Records on `reader` the reads of [`earlier_list`]: the words at title
/// `base + READ_AT` through a fill bound as a root constant view and as a
/// table's view, then constants no one writes, at places 0 to 2.
fn read_three(host: &Host, reader: &mut HostList, kit: &Kit, base: u64) {
    read_filled(host, reader, kit, (base + READ_AT, 256), 0);
    read_tabled(host, reader, kit, base + READ_AT, 1);
    read_filled(host, reader, kit, (base + UNWRITTEN_AT, 256), 2);
}

/// Two lists of one submission, the first writing constants by a dispatch,
/// the second reading them through fills, bound as a root constant view
/// and as a table's view, and reading constants no one writes, with
/// `RAVANA_FILLS_AFTER_WRITES` and `RAVANA_FILLS_BEHIND_WRITES` as
/// `switches` say: what each read stored, and title memory where the words
/// were written once the submission landed.
fn earlier_list(
    host: &Host,
    (after, in_front): (bool, bool),
    object: usize,
) -> (Vec<[u8; 16]>, [u8; 16]) {
    fills_after::force(Some(after));
    behind::force(Some(in_front));
    let kit = kit(host);
    let mut writer = HostList::fresh(host).unwrap();
    let (memory, base, copy) = title(host, &mut writer, object);
    write_words(&mut writer, &kit, &copy, base + READ_AT);
    let mut reader = HostList::fresh(host).unwrap();
    read_three(host, &mut reader, &kit, base);
    submit(host, vec![writer, reader]);
    behind::force(None);
    fills_after::force(None);
    let read = seen(&kit, 3);
    let mut landed = [0_u8; 16];
    let at = usize::try_from(READ_AT).unwrap();
    landed.copy_from_slice(&memory[at..at + 16]);
    crate::memory::table::unregister(base, object);
    drop((memory, copy));
    (read, landed)
}

/// On the card, each submission waited for: a dispatch of a submission's
/// first list writes constants that its second list reads through fills,
/// bound as a root constant view and as a table's view. With the cut the
/// submission goes to the card in two, the second list's fills taken once
/// the first has landed, so both read the words written, and constants no
/// one writes read the title's bytes; with the fills copied in front of
/// their list alone, the card copies them behind the first list, to the
/// same bytes; with both, the cut comes first. On the old path the fills
/// were taken as the submission was, before the first list ran, and read
/// the title's bytes. Title memory holds the words in every case once the
/// submission landed.
#[test]
fn fills_after_an_earlier_lists_write_read_what_it_wrote() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let wanted = vec![words(), words(), [TITLE; 16]];
    for (switches, object) in [
        ((true, false), 0x5150_00F3),
        ((false, true), 0x5150_00F6),
        ((true, true), 0x5150_00F7),
    ] {
        let (read, landed) = earlier_list(host, switches, object);
        assert_eq!(read, wanted, "{switches:?}");
        assert_eq!(landed, words(), "{switches:?}");
    }
    let (old, old_landed) = earlier_list(host, (false, false), 0x5150_00F4);
    assert_eq!(old, vec![[TITLE; 16]; 3]);
    assert_eq!(old_landed, words());
}

/// Two lists of one submission over 2 MiB of write-combined title memory
/// whose copy has a card side, so what shaders write there stays on the
/// card: the first writes constants by a dispatch, the second reads them
/// through fills as [`read_three`] does, with `RAVANA_FILLS_BEHIND_WRITES`
/// as `in_front` says; the cut, `RAVANA_FILLS_AFTER_WRITES`, on. What each
/// read stored; none where the copy has no card side here.
fn left_on_card(host: &Host, in_front: bool, object: usize) -> Option<Vec<[u8; 16]>> {
    let length = 2_usize << 20;
    let memory = vec![TITLE; length];
    let start = memory.as_ptr().expose_provenance();
    let base = start as u64;
    ravana_watch::notices::write_combined(start, length);
    crate::memory::table::register(base, length as u64, object);
    let copy = crate::memory::table::find(host, base, 64)
        .filter(|copy| copy.card().is_some() && copy.combined());
    let read = copy.as_ref().map(|copy| {
        fills_after::force(Some(true));
        behind::force(Some(in_front));
        let kit = kit(host);
        let mut writer = HostList::fresh(host).unwrap();
        assert!(writer.find(host, base, 64 << 10).is_some());
        write_words(&mut writer, &kit, copy, base + READ_AT);
        assert!(writer.declared().is_empty());
        let mut reader = HostList::fresh(host).unwrap();
        read_three(host, &mut reader, &kit, base);
        submit(host, vec![writer, reader]);
        behind::force(None);
        fills_after::force(None);
        seen(&kit, 3)
    });
    drop(copy);
    crate::memory::table::unregister(base, object);
    ravana_watch::notices::freed(start, length);
    drop(memory);
    read
}

/// On the card, each submission waited for: a dispatch of a submission's
/// first list writes constants into write-combined memory whose writes
/// stay on the card, which nothing declares and no landing brings back,
/// so no cut is made for them, and its second list reads them through
/// fills. With the fills copied in front of their list the card copies
/// them out of the copy's card side behind the first list, and both read
/// the words written while constants no one writes read the title's
/// bytes; on the old path both read the title's bytes, which title memory
/// keeps.
#[test]
fn fills_after_an_earlier_lists_write_left_on_the_card_read_what_it_wrote() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(read) = left_on_card(host, true, 0x5150_00F8) else {
        return;
    };
    assert_eq!(read, vec![words(), words(), [TITLE; 16]]);
    let old = left_on_card(host, false, 0x5150_00F9);
    assert_eq!(old, Some(vec![[TITLE; 16]; 3]));
}

/// The child test of the fed heap's fills, in a process of its own, as the
/// heap's card buffer is made once a process.
const FED_CHILD: &str = "tests::fills_after::fed_child";

/// On the card, in a process of its own: fills of the title's graphics heap
/// fed on the card, whose shaders' writes stay in its card buffer and
/// never reach title memory, read what the card wrote there with the fills
/// copied in front of their list, and the title's bytes on the old path,
/// [`fed_child`].
#[test]
fn fills_of_the_fed_heap_read_what_the_card_wrote() {
    crate::tests::in_own_process(FED_CHILD);
}

/// Records on a fresh list a dispatch writing [`WORDS`] at title `address`
/// of the fed heap's `copy`, declared written by nothing, and runs it as a
/// submission of its own on `host`.
fn write_alone(host: &Host, kit: &Kit, copy: &Arc<Copy>, address: u64) {
    let writer = HostList::fresh(host).unwrap();
    store(
        &writer,
        &kit.store,
        kit.words.gpu,
        copy.gpu_at(address).unwrap(),
    );
    submit(host, vec![writer]);
}

/// The body of [`fills_of_the_fed_heap_read_what_the_card_wrote`]. It makes
/// the fed heap over 256 KiB of title memory holding [`TITLE`]. With each
/// way, the fills copied in front of their list and the old path, at
/// title memory of their own: a submission's first list writes constants
/// in the heap by a dispatch and its second reads them through fills, as
/// [`read_three`] does; and with a range of the heap told as only the
/// card's, a submission writes constants there by a dispatch nothing
/// declares, and a later submission reads them through a fill bound as a
/// root constant view. The fills read the words written in both cases
/// with the fills copied in front of their list, constants no one writes
/// the title's bytes, and every fill the title's bytes on the old path.
#[test]
fn fed_child() {
    if !crate::tests::own_process(FED_CHILD) {
        return;
    }
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_4000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    let heap = u64::try_from(memory).unwrap();
    assert!(ravana_sys::safe::write(memory, &vec![TITLE; size]));
    ravana_watch::notices::reserved(memory, size, (crate::memory::feed::HEAP_FLAGS, 0x04));
    crate::memory::feed::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::memory::feed::hooked();
    let copy = crate::memory::table::find(host, heap + 0x1000, 0x100).unwrap();
    assert!(copy.is_fed());
    let kit = kit(host);
    for (in_front, at) in [(true, 0x1_0000), (false, 0x2_0000)] {
        behind::force(Some(in_front));
        let base = heap + at;
        let mut writer = HostList::fresh(host).unwrap();
        write_words(&mut writer, &kit, &copy, base + READ_AT);
        assert!(writer.declared().is_empty());
        let mut reader = HostList::fresh(host).unwrap();
        read_three(host, &mut reader, &kit, base);
        submit(host, vec![writer, reader]);
        let read = seen(&kit, 3);
        let wanted = if in_front {
            vec![words(), words(), [TITLE; 16]]
        } else {
            vec![[TITLE; 16]; 3]
        };
        assert_eq!(
            read, wanted,
            "an earlier list's write, in front: {in_front}"
        );
        let owned = base + 0x8000;
        let from = usize::try_from(owned).unwrap();
        crate::memory::feed::cards_own(&[(from, from + 0x100)]);
        write_alone(host, &kit, &copy, owned + 0x10);
        let mut later = HostList::fresh(host).unwrap();
        read_filled(host, &mut later, &kit, (owned + 0x10, 256), 3);
        submit(host, vec![later]);
        crate::memory::feed::cards_own(&[]);
        let read = seen(&kit, 4)[3];
        let wanted = if in_front { words() } else { [TITLE; 16] };
        assert_eq!(read, wanted, "the card's own range, in front: {in_front}");
    }
    behind::force(None);
}

/// Lets the card go on at drop: signals the fence a blocked queue waits
/// for, whatever the test did.
struct Unblock(ID3D12Fence);

impl Drop for Unblock {
    /// Signals the fence.
    fn drop(&mut self) {
        let _ = unsafe { self.0.Signal(1) };
    }
}

/// On the card, with flights at stage 2 for this thread, steps on the card
/// taken group by group and read waits left to the lists: the queue held
/// behind a fence half a second, a submission's first list writes
/// constants by a dispatch and its second reads them through fills, as a
/// table's view and as a root constant view of a fill of its own. The
/// submission goes in two, the first flying while the second is prepared:
/// the table's fill is copied on the card behind it, and the second list
/// waits for it to land before the root view's fill; both read the words
/// written.
#[test]
fn fills_after_an_earlier_lists_write_meet_it_as_a_flight() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let object = 0x5150_00F5;
    fills_after::force(Some(true));
    flights::force_stage(2);
    card_steps::force(Some(2));
    card_steps::force_each(Some(true));
    LATE_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let kit = kit(host);
    let mut writer = HostList::fresh(host).unwrap();
    let (memory, base, copy) = title(host, &mut writer, object);
    write_words(&mut writer, &kit, &copy, base + READ_AT);
    let mut reader = HostList::fresh(host).unwrap();
    read_tabled(host, &mut reader, &kit, base + READ_AT, 0);
    read_filled(host, &mut reader, &kit, (base + READ_AT, 512), 1);
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let unblock = Unblock(blocker.clone());
    let watchdog = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        let _ = unsafe { blocker.Signal(1) };
    });
    let started = Instant::now();
    submit(host, vec![writer, reader]);
    let took = started.elapsed();
    let made = card_steps::last();
    let _ = watchdog.join();
    drop(unblock);
    flights::drain();
    LATE_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
    card_steps::force_each(None);
    card_steps::force(None);
    flights::force(false);
    fills_after::force(None);
    let read = seen(&kit, 2);
    crate::memory::table::unregister(base, object);
    drop((memory, copy));
    assert!(
        took >= Duration::from_millis(300),
        "the second list did not wait for the first: {took:?}"
    );
    assert!(
        made.is_some(),
        "the table's fill was not copied on the card"
    );
    assert_eq!(read, vec![words(), words()]);
}

/// The write-combined heap's flags and protection, which takes are made in.
const COMBINED: (u64, u32) = (0x283, 0x2404);

/// The bytes of the take of [`over_take`].
const TAKE_BYTES: usize = 64 << 10;

/// Memory of the write-combined heap holding [`TITLE`], made a buffer the
/// card writes, by unordered access, with initial data, and so taken as
/// the card's: its address, or none where it cannot be had.
fn taken_title() -> Option<usize> {
    taken_title_of(TAKE_BYTES)
}

/// [`taken_title`] of `bytes` bytes of memory, of which the first
/// [`TAKE_BYTES`] are taken.
fn taken_title_of(bytes: usize) -> Option<usize> {
    use crate::memory::finals::Buffer as Made;
    use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_D000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, bytes, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![TITLE; bytes]));
    creating(Creating {
        bind: 0x80,
        flags: 0,
        allocates: true,
        initial_data: true,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    registering(u64::try_from(memory).ok()?, u64::try_from(TAKE_BYTES).ok()?);
    let held = created(Made {
        flags: 4,
        memory,
        length: TAKE_BYTES,
    });
    create_ended();
    held.then_some(memory)
}

/// The fills `list` leaves to its submission.
fn fill_steps(list: &HostList) -> usize {
    list.steps()
        .iter()
        .filter(|step| matches!(step, Step::Fill { .. }))
        .count()
}

/// A take whose initial data is [`TITLE`]: a first submission's first list
/// writes [`WORDS`] into its copy on the card by a dispatch, declared
/// written as the bind of a game shader's view declares it, and its
/// second list and a later submission read them through fills, a root
/// constant view and a table's view, with `RAVANA_FILLS_OVER_TAKES` and
/// `RAVANA_FILLS_BEHIND_WRITES` as `switches` say: what each read stored,
/// and how many fills went to the submissions.
fn over_take(host: &Host, (over, in_front): (bool, bool)) -> Option<(Vec<[u8; 16]>, usize)> {
    fills_after::force(Some(true));
    behind::force(Some(in_front));
    fills_after::takes::force(Some(over));
    crate::memory::taken::TESTED.set(true);
    let memory = taken_title()?;
    let base = u64::try_from(memory).ok()?;
    let kit = kit(host);
    let copy = crate::memory::taken::copy_for(host, base + READ_AT, 16)?;
    crate::memory::uploaded::send(host);
    let mut writer = HostList::fresh(host).ok()?;
    write_words(&mut writer, &kit, &copy, base + READ_AT);
    let mut reader = HostList::fresh(host).ok()?;
    read_filled(host, &mut reader, &kit, (base + READ_AT, 256), 0);
    read_tabled(host, &mut reader, &kit, base + READ_AT, 1);
    let mut fills = fill_steps(&reader);
    submit(host, vec![writer, reader]);
    let mut later = HostList::fresh(host).ok()?;
    read_filled(host, &mut later, &kit, (base + READ_AT, 256), 2);
    fills += fill_steps(&later);
    submit(host, vec![later]);
    fills_after::takes::force(None);
    behind::force(None);
    fills_after::force(None);
    let read = seen(&kit, 3);
    crate::memory::taken::released(memory);
    crate::memory::taken::TESTED.set(false);
    drop(copy);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    Some((read, fills))
}

/// On the card: a dispatch writes constants into a buffer taken as the
/// card's, whose title memory keeps its initial bytes, and a later list of
/// its submission and a later submission read them through fills. With
/// the switch each fill is copied by the card at its bind out of the take's
/// copy and reads the words written, no fill left to the submission, so
/// the fills copied in front of their list find none to copy again; with
/// those alone the later list reads the words and the later submission
/// the initial bytes, as no list of its own wrote them; on the old path
/// every read gave the initial bytes, which the card's write never
/// reaches. The table's view shares the root view's fill.
#[test]
fn fills_over_takes_read_what_the_card_wrote() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((read, fills)) = over_take(host, (true, true)) else {
        return;
    };
    assert_eq!(read, vec![words(); 3]);
    assert_eq!(fills, 0);
    let wanted = [
        ((true, false), vec![words(); 3], 0),
        ((false, true), vec![words(), words(), [TITLE; 16]], 2),
        ((false, false), vec![[TITLE; 16]; 3], 2),
    ];
    for (switches, read, fills) in wanted {
        assert_eq!(
            over_take(host, switches),
            Some((read, fills)),
            "{switches:?}"
        );
    }
}

/// The last sixteen bytes of a take, whose title memory holds [`TITLE`]
/// as does the memory past it: a first submission's first list writes
/// [`WORDS`] there into the take's copy on the card by a dispatch, and its
/// second list and a later submission read them through a root constant
/// view's fill of 256 bytes, which runs past the take, with
/// `RAVANA_FILLS_OVER_TAKES` and `RAVANA_FILLS_BEHIND_WRITES` as
/// `switches` say: what each read stored, and how many fills went to the
/// submissions.
fn over_part_take(host: &Host, (over, in_front): (bool, bool)) -> Option<(Vec<[u8; 16]>, usize)> {
    fills_after::force(Some(true));
    behind::force(Some(in_front));
    fills_after::takes::force(Some(over));
    crate::memory::taken::TESTED.set(true);
    let memory = taken_title_of(2 * TAKE_BYTES)?;
    let at = u64::try_from(memory + TAKE_BYTES - 16).ok()?;
    let kit = kit(host);
    let copy = crate::memory::taken::copy_for(host, at, 16)?;
    crate::memory::uploaded::send(host);
    let mut writer = HostList::fresh(host).ok()?;
    write_words(&mut writer, &kit, &copy, at);
    let mut reader = HostList::fresh(host).ok()?;
    read_filled(host, &mut reader, &kit, (at, 256), 0);
    let mut fills = fill_steps(&reader);
    submit(host, vec![writer, reader]);
    let mut later = HostList::fresh(host).ok()?;
    read_filled(host, &mut later, &kit, (at, 256), 1);
    fills += fill_steps(&later);
    submit(host, vec![later]);
    fills_after::takes::force(None);
    behind::force(None);
    fills_after::force(None);
    let read = seen(&kit, 2);
    crate::memory::taken::released(memory);
    crate::memory::taken::TESTED.set(false);
    drop(copy);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    Some((read, fills))
}

/// On the card: a dispatch writes constants into the last bytes of a
/// buffer taken as the card's, and a later list of its submission and a
/// later submission read them through a fill that runs past the take, so
/// the bind cannot copy it out of the take and both fills go to their
/// submissions. With both switches each is copied in front of its list,
/// the take's part out of the take's copy, and reads the words written,
/// the later submission's too, though nothing of it writes them; with the
/// copies in front of the lists alone the later list reads the words, as
/// an earlier list wrote them, and the later submission the initial
/// bytes; without them every read gives the initial bytes.
#[test]
fn fills_running_past_a_take_read_what_the_card_wrote() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(both) = over_part_take(host, (true, true)) else {
        return;
    };
    assert_eq!(both, (vec![words(), words()], 2));
    let wanted = [
        ((false, true), vec![words(), [TITLE; 16]]),
        ((true, false), vec![[TITLE; 16]; 2]),
        ((false, false), vec![[TITLE; 16]; 2]),
    ];
    for (switches, read) in wanted {
        assert_eq!(
            over_part_take(host, switches),
            Some((read, 2)),
            "{switches:?}"
        );
    }
}
