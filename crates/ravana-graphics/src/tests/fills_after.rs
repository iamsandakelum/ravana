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

/// Two lists of one submission, the first writing constants by a dispatch,
/// the second reading them through fills, bound as a root constant view
/// and as a table's view, and reading constants no one writes, with the
/// switch `on`: what each read stored, and title memory where the words
/// were written once the submission landed.
fn earlier_list(host: &Host, on: bool, object: usize) -> (Vec<[u8; 16]>, [u8; 16]) {
    fills_after::force(Some(on));
    let kit = kit(host);
    let mut writer = HostList::fresh(host).unwrap();
    let (memory, base, copy) = title(host, &mut writer, object);
    write_words(&mut writer, &kit, &copy, base + READ_AT);
    let mut reader = HostList::fresh(host).unwrap();
    read_filled(host, &mut reader, &kit, (base + READ_AT, 256), 0);
    read_tabled(host, &mut reader, &kit, base + READ_AT, 1);
    read_filled(host, &mut reader, &kit, (base + UNWRITTEN_AT, 256), 2);
    submit(host, vec![writer, reader]);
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
/// bound as a root constant view and as a table's view. With the switch
/// the submission goes to the card in two, the second list's fills taken
/// once the first has landed, so both read the words written, and
/// constants no one writes read the title's bytes; on the old path the
/// fills were taken as the submission was, before the first list ran, and
/// read the title's bytes. Title memory holds the words either way once the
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
    let (read, landed) = earlier_list(host, true, 0x5150_00F3);
    assert_eq!(read, vec![words(), words(), [TITLE; 16]]);
    assert_eq!(landed, words());
    let (old, old_landed) = earlier_list(host, false, 0x5150_00F4);
    assert_eq!(old, vec![[TITLE; 16]; 3]);
    assert_eq!(old_landed, words());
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
    use crate::memory::finals::Buffer as Made;
    use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_D000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, TAKE_BYTES, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, TAKE_BYTES, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![TITLE; TAKE_BYTES]));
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

/// A take whose initial data is [`TITLE`]: a dispatch of a first submission
/// writes [`WORDS`] into its copy on the card, as the game's shaders write
/// takes; a second list of that submission and a later submission read
/// them through fills, a root constant view and a table's view, with
/// `RAVANA_FILLS_OVER_TAKES` `on`: what each read stored, and how many fills
/// went to the submission.
fn over_take(host: &Host, on: bool) -> Option<(Vec<[u8; 16]>, usize)> {
    fills_after::force(Some(true));
    fills_after::takes::force(Some(on));
    crate::memory::taken::TESTED.set(true);
    let memory = taken_title()?;
    let base = u64::try_from(memory).ok()?;
    let kit = kit(host);
    let copy = crate::memory::taken::copy_for(host, base + READ_AT, 16)?;
    crate::memory::uploaded::send(host);
    let writer = HostList::fresh(host).ok()?;
    store(
        &writer,
        &kit.store,
        kit.words.gpu,
        copy.gpu_at(base + READ_AT)?,
    );
    let mut reader = HostList::fresh(host).ok()?;
    read_filled(host, &mut reader, &kit, (base + READ_AT, 256), 0);
    read_tabled(host, &mut reader, &kit, base + READ_AT, 1);
    let mut fills = reader
        .steps()
        .iter()
        .filter(|step| matches!(step, Step::Fill { .. }))
        .count();
    submit(host, vec![writer, reader]);
    let mut later = HostList::fresh(host).ok()?;
    read_filled(host, &mut later, &kit, (base + READ_AT, 256), 2);
    fills += later
        .steps()
        .iter()
        .filter(|step| matches!(step, Step::Fill { .. }))
        .count();
    submit(host, vec![later]);
    fills_after::takes::force(None);
    fills_after::force(None);
    let read = seen(&kit, 3);
    crate::memory::taken::released(memory);
    crate::memory::taken::TESTED.set(false);
    drop(copy);
    Some((read, fills))
}

/// On the card: a dispatch writes constants into a buffer taken as the
/// card's, whose title memory keeps its initial bytes, and a later list of
/// its submission and a later submission read them through fills. With
/// the switch each fill is copied by the card at its bind out of the take's
/// copy and reads the words written, no fill left to the submission; on
/// the old path each list's fill was taken from title memory, the table's
/// view sharing the root view's, and every read gave the initial bytes,
/// which the card's write never reaches.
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
    let Some((read, fills)) = over_take(host, true) else {
        return;
    };
    assert_eq!(read, vec![words(); 3]);
    assert_eq!(fills, 0);
    let (old, old_fills) = over_take(host, false).unwrap();
    assert_eq!(old, vec![[TITLE; 16]; 3]);
    assert_eq!(old_fills, 2);
}
