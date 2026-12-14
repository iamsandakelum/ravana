//! Spec 06 cases 28, 30, 31, 33 and 34 on WARP and the card: records
//! clamped by kind with a count and a garbage tail, a saturated budget,
//! the lane order a group charges in, a budget that starts empty at every
//! recording, and a scratch kept, grown and moved back to common; mesh
//! records clamped as X by one by one; an execution that reads the
//! scratch alone, the count the clamp wrote there bounded by the most
//! records; the trail a clamp tells what it let run in; on a card that
//! runs wide dispatches, an indirect dispatch of 100,000 groups run whole,
//! as asked and through the clamp; records a dispatch wrote run where they
//! lie, as made, after one barrier; on the run's host, quiet passes of
//! clamps reading what a dispatch wrote; which kinds the switch runs as
//! made; and the run's host's lists giving their clamps' buffers back once
//! they have run, for the next list that clamps, where another device's
//! keep theirs.

use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_INDIRECT_ARGUMENT_DESC,
    D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, D3D12_SHADER_BYTECODE, ID3D12CommandSignature,
    ID3D12GraphicsCommandList7, ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::core::Interface;

use super::{
    Clamp, ListIndirect, QUIET_TESTED, Records, count_place, made_by, record, spare, widest,
};
use crate::draw::batch::PLACE_BYTES;
use crate::draw::indirect::{DISPATCH, DRAW, INDEXED, MESH};
use crate::draw::scratch::Scratch;
use crate::host::Host;
use crate::list::barrier::scopes::{self, Scope};
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The budget a list's clamps may spend.
const BUDGET: u32 = 1 << 27;

/// Hosts on WARP and on the card when there is one, each with its clamp.
fn hosts() -> Vec<(Host, Clamp)> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<(Host, Clamp)> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::on(Some(&adapter)).ok())
        .map(|host| {
            let clamp = Clamp::new(host.device(), widest(&host)).unwrap();
            (host, clamp)
        })
        .collect();
    assert!(!hosts.is_empty());
    hosts
}

/// A buffer of `kind` of `bytes` on `host` holding `words` from byte `at`.
fn buffer(host: &Host, kind: Kind, bytes: u64, at: usize, words: &[u32]) -> Buffer {
    let made = factory::make(host, kind, bytes).unwrap();
    let start = std::ptr::with_exposed_provenance_mut::<u32>(made.cpu);
    for (index, &word) in words.iter().enumerate() {
        unsafe { start.wrapping_add(at / 4 + index).write_volatile(word) };
    }
    made
}

/// The first `count` words of the processor-visible `buffer`.
fn words(buffer: &Buffer, count: usize) -> Vec<u32> {
    let start = std::ptr::with_exposed_provenance::<u32>(buffer.cpu);
    (0..count)
        .map(|index| unsafe { start.wrapping_add(index).read_volatile() })
        .collect()
}

/// Closes `list` and runs it on `host`, waiting for it.
fn ran(host: &Host, list: &mut HostList) {
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
}

/// Spec 06 case 28: dispatch records of stride 24 at offset 64 with a
/// count of 3, then of 2: the valid groups run, x cut to 65,535, the budget
/// charged exactly those groups times 64, every word of an active record
/// copied, the records past the count left as the scratch held them, as
/// the execution reads the count and no record past it, and the count
/// written after the last record there may be. Each
/// clamp tells its trail at its mark's place, the mark cut to the trail's
/// 65,536 places, the mark, the title's count, the count kept, the most
/// records and the first record as asked and as kept, and nothing else.
#[test]
fn clamps_dispatches_by_their_count() {
    let records: Vec<[u32; 6]> = vec![
        [3, 2, 1, 7, 8, 9],
        [5, 1, 1, 10, 11, 12],
        [(1 << 20) + 1, 1, 1, 13, 14, 15],
        [u32::MAX, u32::MAX, u32::MAX, 16, 17, 18],
    ];
    let flat: Vec<u32> = records.concat();
    for (host, clamp) in hosts() {
        let source = buffer(&host, Kind::Upload, 64 + 4096 * 24, 64, &flat);
        let three = buffer(&host, Kind::Upload, 16, 0, &[3]);
        let two = buffer(&host, Kind::Upload, 16, 0, &[2]);
        let stale = vec![u32::MAX; 4096 * 6];
        let first = buffer(&host, Kind::Shared, 4096 * 24 + 16, 0, &stale);
        let second = buffer(&host, Kind::Shared, 4096 * 24 + 16, 0, &stale);
        let budget = buffer(&host, Kind::Shared, 256, 0, &[0; 5]);
        let trail = buffer(&host, Kind::Shared, 4 * 64, 0, &[u32::MAX; 64]);
        let mut list = HostList::make(&host).unwrap();
        for (mark, (count, scratch)) in [(&three, &first), (&two, &second)].into_iter().enumerate()
        {
            let asked = Records {
                kind: DISPATCH,
                stride: 24,
                most: 4096,
                source: source.gpu,
                offset: 64,
                count: Some((count.gpu, 0)),
                ahead: false,
                trail: Some((trail.gpu, 65_537 + u32::try_from(mark).unwrap())),
                fold: false,
            };
            assert!(record(list.list(), &clamp, &asked, scratch.gpu, budget.gpu));
        }
        ran(&host, &mut list);
        let told = words(&trail, 48);
        assert_eq!(told[16..26], [65_537, 3, 3, 4096, 3, 2, 1, 3, 2, 1]);
        assert_eq!(told[32..42], [65_538, 2, 2, 4096, 3, 2, 1, 3, 2, 1]);
        assert!(told[..16].iter().all(|&word| word == u32::MAX));
        let made = words(&first, 24);
        assert_eq!(made[..6], [3, 2, 1, 7, 8, 9]);
        assert_eq!(made[6..12], [5, 1, 1, 10, 11, 12]);
        assert_eq!(made[12..18], [65_535, 1, 1, 13, 14, 15]);
        assert_eq!(made[18..24], [u32::MAX; 6]);
        assert_eq!(words(&second, 18)[12..], [u32::MAX; 6]);
        assert!(
            words(&first, 4096 * 6)[24..]
                .iter()
                .all(|&word| word == u32::MAX)
        );
        let place = usize::try_from(count_place(&Records {
            kind: DISPATCH,
            stride: 24,
            most: 4096,
            source: 0,
            offset: 0,
            count: None,
            ahead: false,
            trail: None,
            fold: false,
        }))
        .unwrap()
            / 4;
        assert_eq!(words(&first, place + 1)[place], 3);
        assert_eq!(words(&second, place + 1)[place], 2);
        assert_eq!(words(&budget, 1)[0], (6 + 5 + 65_535 + 6 + 5) * 64);
    }
}

/// A console mesh record names only its X: the clamp of one execution
/// writes it as X by one by one whatever its Y and Z, and 0 groups for an
/// X past 65,535, charging each group 128.
#[test]
fn clamps_mesh_records_as_x_by_one() {
    let flat = [7_u32, 0, 0, 70_000, 2, 2, 4, 5, 6];
    for (host, clamp) in hosts() {
        let source = buffer(&host, Kind::Upload, 64 + 3 * 12, 64, &flat);
        let stale = vec![u32::MAX; 9];
        let scratch = buffer(&host, Kind::Shared, 3 * 12 + 16, 0, &stale);
        let budget = buffer(&host, Kind::Shared, 256, 0, &[0; 5]);
        let mut list = HostList::make(&host).unwrap();
        let asked = Records {
            kind: MESH,
            stride: 12,
            most: 3,
            source: source.gpu,
            offset: 64,
            count: None,
            ahead: false,
            trail: None,
            fold: false,
        };
        assert!(record(list.list(), &clamp, &asked, scratch.gpu, budget.gpu));
        ran(&host, &mut list);
        assert_eq!(words(&scratch, 9), [7, 1, 1, 0, 1, 1, 4, 1, 1]);
        assert_eq!(words(&budget, 1)[0], (7 + 4) * 128);
    }
}

/// Spec 06 case 30: 128 indexed records of 2^22 indices, the last 2^23,
/// each of every instance: instances become 16 at a cost of 2^26, two
/// fit, whichever group charges first, the rest run empty with their other
/// words kept, the last is refused outright, and exactly 2^27 is spent.
#[test]
fn saturates_the_budget() {
    let mut flat = Vec::new();
    for index in 0..128_u32 {
        let count = if index == 127 { 1 << 23 } else { 1 << 22 };
        flat.extend([count, u32::MAX, index, 1000 + index, 2000 + index]);
    }
    for (host, clamp) in hosts() {
        let source = buffer(&host, Kind::Upload, 128 * 20, 0, &flat);
        let scratch = buffer(&host, Kind::Shared, 128 * 20 + 16, 0, &[]);
        let budget = buffer(&host, Kind::Shared, 256, 0, &[0; 5]);
        let mut list = HostList::make(&host).unwrap();
        let asked = Records {
            kind: INDEXED,
            stride: 20,
            most: 128,
            source: source.gpu,
            offset: 0,
            count: None,
            ahead: false,
            trail: None,
            fold: false,
        };
        assert!(record(list.list(), &clamp, &asked, scratch.gpu, budget.gpu));
        ran(&host, &mut list);
        let made = words(&scratch, 128 * 5);
        let mut fitted = 0;
        for index in 0..128_usize {
            let place = index * 5;
            let counts = [made[place], made[place + 1]];
            if counts == [1 << 22, 16] && index < 127 {
                fitted += 1;
            } else {
                assert_eq!(counts, [0, 0], "record {index}");
            }
            assert_eq!(made[place + 2..place + 5], flat[place + 2..place + 5]);
        }
        assert_eq!(fitted, 2);
        let spent = words(&budget, 5);
        assert_eq!(spent[0], BUDGET);
        assert_eq!(spent[3], 125);
        assert_eq!(spent[4], 1 << 26);
        assert_eq!(words(&source, 2), [1 << 22, u32::MAX]);
    }
}

/// Spec 06 case 33: with 300 left, draws of 100, 250, 50 and 100 charge in
/// lane order: the first fits, the second runs empty, the last two fit,
/// and 50 is left.
#[test]
fn charges_in_lane_order() {
    let flat: Vec<u32> = [100, 250, 50, 100]
        .into_iter()
        .flat_map(|count| [count, 1, 0, 0])
        .collect();
    for (host, clamp) in hosts() {
        let source = buffer(&host, Kind::Upload, 64, 0, &flat);
        let scratch = buffer(&host, Kind::Shared, 64 + 16, 0, &[]);
        let budget = buffer(&host, Kind::Shared, 256, 0, &[BUDGET - 300, 0, 0, 0, 0]);
        let mut list = HostList::make(&host).unwrap();
        let asked = Records {
            kind: DRAW,
            stride: 16,
            most: 4,
            source: source.gpu,
            offset: 0,
            count: None,
            ahead: false,
            trail: None,
            fold: false,
        };
        assert!(record(list.list(), &clamp, &asked, scratch.gpu, budget.gpu));
        ran(&host, &mut list);
        let made = words(&scratch, 16);
        let counts: Vec<[u32; 2]> = made
            .chunks(4)
            .map(|record| [record[0], record[1]])
            .collect();
        assert_eq!(counts, [[100, 1], [0, 0], [50, 1], [100, 1]]);
        assert_eq!(words(&budget, 1)[0], BUDGET - 50);
    }
}

/// Spec 06 cases 31 and 34: a list's clamps keep its scratch readable as
/// arguments and reuse it within its room; a larger one replaces it, the
/// old kept until the list has run; the budget starts empty at every
/// recording, so a small record after clamps that spent it all runs empty,
/// and runs after a reset.
#[test]
fn keeps_budget_and_scratch_per_recording() {
    let big: Vec<u32> = [1 << 22, 1 << 22]
        .into_iter()
        .flat_map(|count| [count, 16, 0, 0])
        .collect();
    for (host, clamp) in hosts() {
        let source = buffer(&host, Kind::Upload, 128 << 10, 0, &big);
        let small = buffer(&host, Kind::Upload, 64, 0, &[3, 1, 0, 0]);
        let mut list = HostList::make(&host).unwrap();
        let mut indirect = ListIndirect::default();
        let draws = |source: &Buffer, most: u32| Records {
            kind: DRAW,
            stride: 16,
            most,
            source: source.gpu,
            offset: 0,
            count: None,
            ahead: false,
            trail: None,
            fold: false,
        };
        let first = indirect
            .clamp_with(&host, list.list(), &clamp, &draws(&source, 2))
            .unwrap();
        assert!(indirect.readable);
        let again = indirect
            .clamp_with(&host, list.list(), &clamp, &draws(&small, 1))
            .unwrap();
        assert_eq!(first, again);
        let _ = indirect
            .clamp_with(&host, list.list(), &clamp, &draws(&small, 1))
            .unwrap();
        let grown = indirect
            .clamp_with(&host, list.list(), &clamp, &draws(&source, 8192))
            .unwrap();
        assert_ne!(grown, first);
        assert_eq!(indirect.replaced.len(), 1);
        indirect.close(list.list());
        assert!(!indirect.readable);
        ran(&host, &mut list);
        let spent = indirect.submitting();
        assert_eq!(spent[0], BUDGET);
        assert_eq!(spent[3], 4);
        assert_eq!(indirect.submitting(), [0; super::BUDGET_LENGTH]);
        list.reset().unwrap();
        let kept = indirect
            .clamp_with(&host, list.list(), &clamp, &draws(&small, 1))
            .unwrap();
        assert_eq!(kept, grown);
        assert!(indirect.replaced.is_empty());
        indirect.close(list.list());
        ran(&host, &mut list);
        assert_eq!(indirect.submitting()[..4], [3, 0, 0, 0]);
    }
}

/// A program writing each group's number plus one at the group's place
/// in the buffer bound as `u0`.
const NUMBERS: &str = r#"
RWByteAddressBuffer seen : register(u0);
[RootSignature("UAV(u0)")]
[numthreads(1, 1, 1)]
void main(uint3 group : SV_GroupID) { seen.Store(group.x * 4, group.x + 1); }
"#;

/// The groups a wide dispatch asks along X, past D3D12's 65,535.
const WIDE_GROUPS: u32 = 100_000;

/// On a card that runs wide dispatches, an indirect dispatch of 100,000
/// groups along X, past D3D12's 65,535, runs every group, asked of the
/// card as the title wrote it and through the clamp: each group writes its
/// number at its place, and every place holds its number.
#[test]
fn runs_wide_dispatches_whole() {
    for (host, clamp) in hosts() {
        if widest(&host) < WIDE_GROUPS {
            continue;
        }
        let (root, pipeline) = program(&host, NUMBERS);
        let signature = dispatches(&host, 12);
        for clamped in [false, true] {
            let source = buffer(&host, Kind::Upload, 16, 0, &[WIDE_GROUPS, 1, 1]);
            let zeros = vec![0; usize::try_from(WIDE_GROUPS).unwrap()];
            let seen = buffer(&host, Kind::Shared, u64::from(WIDE_GROUPS) * 4, 0, &zeros);
            let mut list = HostList::make(&host).unwrap();
            let mut indirect = ListIndirect::default();
            let arguments = if clamped {
                let asked = Records {
                    kind: DISPATCH,
                    stride: 12,
                    most: 1,
                    source: source.gpu,
                    offset: 0,
                    count: None,
                    ahead: false,
                    trail: None,
                    fold: false,
                };
                indirect
                    .clamp_with(&host, list.list(), &clamp, &asked)
                    .unwrap();
                indirect.scratch().unwrap().clone()
            } else {
                source.resource.clone()
            };
            unsafe { list.list().SetComputeRootSignature(&root) };
            unsafe { list.list().SetPipelineState(&pipeline) };
            unsafe { list.list().SetComputeRootUnorderedAccessView(0, seen.gpu) };
            unsafe {
                list.list()
                    .ExecuteIndirect(&signature, 1, &arguments, 0, None, 0);
            }
            indirect.close(list.list());
            ran(&host, &mut list);
            let numbers = words(&seen, zeros.len());
            let reached = (1..=WIDE_GROUPS)
                .zip(&numbers)
                .filter(|(number, held)| number == *held)
                .count();
            assert_eq!(reached, zeros.len(), "clamped {clamped}");
        }
    }
}

/// A program counting its groups into the buffer bound as `u0`.
const COUNTER: &str = r#"
RWByteAddressBuffer counted : register(u0);
[RootSignature("UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { uint before; counted.InterlockedAdd(0, 1, before); }
"#;

/// The counting program on `host`, with its root signature.
fn counter(host: &Host) -> (ID3D12RootSignature, ID3D12PipelineState) {
    program(host, COUNTER)
}

/// The compute program of HLSL `source` on `host`, with its root
/// signature.
fn program(host: &Host, source: &str) -> (ID3D12RootSignature, ID3D12PipelineState) {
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
    (root, pipeline)
}

/// A signature of one dispatch of `stride` bytes on `host`.
fn dispatches(host: &Host, stride: u32) -> ID3D12CommandSignature {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
        ..Default::default()
    };
    let description = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &raw const argument,
        NodeMask: 0,
    };
    let mut made: Option<ID3D12CommandSignature> = None;
    unsafe {
        host.device().CreateCommandSignature(
            &raw const description,
            None::<&ID3D12RootSignature>,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// An execution reads the scratch alone, its count the clamp's: dispatches
/// of 1, 2 and 3 groups counted 3 among 8 run 6 groups, the huge records
/// past the count never run; counted 100 among 2 they run 3, the count
/// bounded by the most.
#[test]
fn executes_from_the_scratch_alone() {
    let flat: Vec<u32> = [[1, 1, 1], [2, 1, 1], [3, 1, 1]]
        .into_iter()
        .chain(std::iter::repeat_n([60_000, 60_000, 60_000], 5))
        .flatten()
        .collect();
    for (host, clamp) in hosts() {
        let (root, pipeline) = counter(&host);
        let signature = dispatches(&host, 12);
        for (most, count, groups) in [(8_u32, 3_u32, 6_u32), (2, 100, 3)] {
            let source = buffer(&host, Kind::Upload, 8 * 12, 0, &flat);
            let counted = buffer(&host, Kind::Upload, 16, 0, &[count]);
            let tally = buffer(&host, Kind::Shared, 256, 0, &[0]);
            let mut list = HostList::make(&host).unwrap();
            let mut indirect = ListIndirect::default();
            let asked = Records {
                kind: DISPATCH,
                stride: 12,
                most,
                source: source.gpu,
                offset: 0,
                count: Some((counted.gpu, 0)),
                ahead: false,
                trail: None,
                fold: false,
            };
            indirect
                .clamp_with(&host, list.list(), &clamp, &asked)
                .unwrap();
            let scratch = indirect.scratch().unwrap().clone();
            unsafe { list.list().SetComputeRootSignature(&root) };
            unsafe { list.list().SetPipelineState(&pipeline) };
            unsafe { list.list().SetComputeRootUnorderedAccessView(0, tally.gpu) };
            unsafe {
                list.list().ExecuteIndirect(
                    &signature,
                    most,
                    &scratch,
                    0,
                    &scratch,
                    count_place(&asked),
                );
            }
            indirect.close(list.list());
            list.close().unwrap();
            host.run_now(&[list.command_list()]).unwrap();
            assert_eq!(words(&tally, 1)[0], groups, "{most} {count}");
        }
    }
}

/// A pass of many executions stays open past a dispatch: an execution
/// after one joins it at the next place. A wait of the title's, a barrier
/// or a pipeline sync, closes it once a dispatch came, so the next
/// execution opens a pass of its own at the first place; an indirect draw
/// joins while no dispatch came since the pass opened, and closes it
/// otherwise. On the process's own host alone, as the pass's program is
/// the process's, made on the first device that asks for it.
#[test]
fn keeps_a_pass_open_past_dispatches_until_a_wait() {
    if let Some(host) = crate::host::host() {
        let source = buffer(host, Kind::Upload, 256, 0, &[1; 64]);
        let list = HostList::make(host).unwrap();
        let mut indirect = ListIndirect::default();
        let mut scratch = Scratch::default();
        let opened = std::cell::Cell::new(0);
        let mut place = |indirect: &mut ListIndirect, offset: u64, kind: u32| {
            indirect
                .batched(
                    host,
                    list.list(),
                    &mut scratch,
                    (source.gpu, offset, kind, 0),
                    &mut || opened.set(opened.get() + 1),
                )
                .map(|(_, place)| place)
        };
        assert_eq!(place(&mut indirect, 0, DISPATCH), Some(0));
        indirect.dispatched();
        assert_eq!(place(&mut indirect, 16, DISPATCH), Some(PLACE_BYTES.into()));
        indirect.waited();
        assert_eq!(place(&mut indirect, 32, DISPATCH), Some(0));
        indirect.waited();
        assert_eq!(place(&mut indirect, 48, DRAW), Some(PLACE_BYTES.into()));
        indirect.dispatched();
        assert_eq!(place(&mut indirect, 64, DRAW), Some(0));
        assert_eq!(place(&mut indirect, 80, DISPATCH), Some(PLACE_BYTES.into()));
        assert_eq!(opened.get(), 3);
        indirect.close(list.list());
    }
}

/// Writes a dispatch record of two groups at the start of its buffer.
const WRITER: &str = r#"
RWByteAddressBuffer records : register(u0);
[RootSignature("UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { records.Store3(0, uint3(2, 1, 1)); }
"#;

/// Records run as made, on each host that takes enhanced barriers, from a
/// buffer in the card's memory as the title's copies lie and from one the
/// processor reads too: a record a dispatch wrote is executed where it lies
/// after one barrier and runs its two groups; a second execution before
/// anything may write again takes no barrier of its own, and one after a
/// dispatch and a wait, and one after a write of the title's, take one
/// again; four executions run eight groups, and the record the processor
/// reads holds what the dispatch wrote.
#[test]
fn runs_records_as_made() {
    let mut ran_on = Vec::new();
    for (index, (host, _)) in hosts().into_iter().enumerate() {
        if !crate::list::barrier::takes_enhanced(host.device()) {
            continue;
        }
        let (writer_root, writer) = program(&host, WRITER);
        let (root, pipeline) = counter(&host);
        let signature = dispatches(&host, 12);
        for kind in [Kind::Unordered, Kind::Shared] {
            let zeros: &[u32] = if kind == Kind::Unordered {
                &[]
            } else {
                &[0, 0, 0]
            };
            let records = buffer(&host, kind, 256, 0, zeros);
            let tally = buffer(&host, Kind::Shared, 256, 0, &[0]);
            let mut list = HostList::make(&host).unwrap();
            let mut indirect = ListIndirect::default();
            let write = |list: &HostList| {
                unsafe { list.list().SetComputeRootSignature(&writer_root) };
                unsafe { list.list().SetPipelineState(&writer) };
                unsafe {
                    list.list()
                        .SetComputeRootUnorderedAccessView(0, records.gpu);
                }
                unsafe { list.list().Dispatch(1, 1, 1) };
            };
            let execute = |list: &HostList| {
                unsafe { list.list().SetComputeRootSignature(&root) };
                unsafe { list.list().SetPipelineState(&pipeline) };
                unsafe { list.list().SetComputeRootUnorderedAccessView(0, tally.gpu) };
                let none = None::<&ID3D12Resource>;
                unsafe {
                    list.list()
                        .ExecuteIndirect(&signature, 1, &records.resource, 0, none, 0);
                }
            };
            write(&list);
            indirect.dispatched();
            let mut barriers = vec![indirect.made(&host, list.list(), (DISPATCH, 0, true))];
            execute(&list);
            barriers.push(indirect.made(&host, list.list(), (DISPATCH, 0, true)));
            execute(&list);
            write(&list);
            indirect.dispatched();
            indirect.waited();
            barriers.push(indirect.made(&host, list.list(), (DISPATCH, 0, true)));
            execute(&list);
            barriers.push(indirect.made(&host, list.list(), (DISPATCH, 1, true)));
            execute(&list);
            ran(&host, &mut list);
            let record = if records.cpu == 0 {
                vec![2, 1, 1]
            } else {
                words(&records, 3)
            };
            ran_on.push((index, kind, barriers, record, words(&tally, 1)));
        }
    }
    for (index, kind, barriers, record, tally) in &ran_on {
        assert_eq!(
            (barriers.as_slice(), record.as_slice(), tally.as_slice()),
            (
                [Some(true), Some(false), Some(true), Some(true)].as_slice(),
                [2, 1, 1].as_slice(),
                [8].as_slice()
            ),
            "host {index}, {kind:?}: {ran_on:?}"
        );
    }
}

/// Records run as made under a barrier of the title's own, on each host
/// that takes enhanced barriers, with the debug layer when asked: a record
/// a dispatch wrote, ordered before the argument fetch by the title's
/// global barrier from compute's unordered writes to the fetch, runs its
/// two groups with no barrier of Ravana's recorded for it; after another
/// dispatch, a barrier of the title's that orders only shaders' reads does
/// not stand, and Ravana's own is recorded; two executions run four
/// groups.
#[test]
fn the_title_s_barrier_stands_for_records_as_made() {
    let mut ran_on = Vec::new();
    for (index, (host, _)) in hosts().into_iter().enumerate() {
        if !crate::list::barrier::takes_enhanced(host.device()) {
            continue;
        }
        let (writer_root, writer) = program(&host, WRITER);
        let (root, pipeline) = counter(&host);
        let signature = dispatches(&host, 12);
        let records = buffer(&host, Kind::Unordered, 256, 0, &[]);
        let tally = buffer(&host, Kind::Shared, 256, 0, &[0]);
        let mut list = HostList::make(&host).unwrap();
        let mut indirect = ListIndirect::default();
        let write = |list: &HostList| {
            unsafe { list.list().SetComputeRootSignature(&writer_root) };
            unsafe { list.list().SetPipelineState(&writer) };
            unsafe {
                list.list()
                    .SetComputeRootUnorderedAccessView(0, records.gpu);
            }
            unsafe { list.list().Dispatch(1, 1, 1) };
        };
        let execute = |list: &HostList| {
            unsafe { list.list().SetComputeRootSignature(&root) };
            unsafe { list.list().SetPipelineState(&pipeline) };
            unsafe { list.list().SetComputeRootUnorderedAccessView(0, tally.gpu) };
            let none = None::<&ID3D12Resource>;
            unsafe {
                list.list()
                    .ExecuteIndirect(&signature, 1, &records.resource, 0, none, 0);
            }
        };
        let title = |list: &HostList, scope: Scope| {
            if let Ok(newer) = list.list().cast::<ID3D12GraphicsCommandList7>() {
                scopes::record(&newer, &[scope]);
            }
            scopes::orders_arguments(&[scope])
        };
        let fetch = Scope {
            sync: [0x80, 0x800],
            access: [0x10, 0x200],
        };
        let reads = Scope {
            sync: [0x80, 0x80],
            access: [0x10, 0x80],
        };
        let mut barriers = Vec::new();
        for scope in [fetch, reads] {
            write(&list);
            indirect.dispatched();
            indirect.waited();
            if title(&list, scope) {
                indirect.title_ordered(0);
            }
            barriers.push(indirect.made(&host, list.list(), (DISPATCH, 0, true)));
            execute(&list);
        }
        ran(&host, &mut list);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
        ran_on.push((index, barriers, words(&tally, 1)));
    }
    for (index, barriers, tally) in &ran_on {
        assert_eq!(
            (barriers.as_slice(), tally.as_slice()),
            ([Some(false), Some(true)].as_slice(), [4].as_slice()),
            "host {index}: {ran_on:?}"
        );
    }
}

/// Quiet passes, on the run's host, whose device the run's pass is made
/// on, where it takes enhanced barriers: a record a dispatch wrote is
/// clamped by a pass with no wait of the list's before it, and read by its
/// executions from places of the pass's own; a second execution of it
/// joins the pass; after another dispatch, the title's wait for every
/// write and a write of the title's, the next pass writes another region,
/// waiting for nothing more, and its executions run the record the
/// dispatch wrote again: four executions run eight groups.
#[test]
fn quiet_passes_run_what_the_dispatch_wrote() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    QUIET_TESTED.set(true);
    let (writer_root, writer) = program(host, WRITER);
    let (root, pipeline) = counter(host);
    let signature = dispatches(host, 12);
    let records = buffer(host, Kind::Unordered, 256, 0, &[]);
    let tally = buffer(host, Kind::Shared, 256, 0, &[0]);
    let mut list = HostList::make(host).unwrap();
    let recording = list.list().clone();
    let mut indirect = ListIndirect::default();
    let write = || {
        unsafe { recording.SetComputeRootSignature(&writer_root) };
        unsafe { recording.SetPipelineState(&writer) };
        unsafe { recording.SetComputeRootUnorderedAccessView(0, records.gpu) };
        unsafe { recording.Dispatch(1, 1, 1) };
    };
    let execute = |(resource, place): (ID3D12Resource, u64)| {
        unsafe { recording.SetComputeRootSignature(&root) };
        unsafe { recording.SetPipelineState(&pipeline) };
        unsafe { recording.SetComputeRootUnorderedAccessView(0, tally.gpu) };
        let none = None::<&ID3D12Resource>;
        unsafe { recording.ExecuteIndirect(&signature, 1, &resource, place, none, 0) };
        place
    };
    write();
    indirect.dispatched();
    let mut places = Vec::new();
    for _ in 0..2 {
        let read = indirect.batched(
            host,
            &recording,
            &mut list.scratch,
            (records.gpu, 0, DISPATCH, 0),
            &mut || {},
        );
        places.push(read.map(execute));
    }
    write();
    indirect.dispatched();
    indirect.waited();
    unsafe { recording.ResourceBarrier(&[super::all_written()]) };
    indirect.all_waited();
    for _ in 0..2 {
        let read = indirect.batched(
            host,
            &recording,
            &mut list.scratch,
            (records.gpu, 0, DISPATCH, 1),
            &mut || {},
        );
        places.push(read.map(execute));
    }
    QUIET_TESTED.set(false);
    indirect.close(&recording);
    ran(host, &mut list);
    let quiet = u64::from(PLACE_BYTES) * 256;
    assert_eq!(places, [Some(0), Some(0), Some(quiet), Some(quiet)]);
    assert_eq!(words(&tally, 1), [8]);
}

/// `RAVANA_CLAMP_MADE` runs every kind as made unset or with `all`, every
/// kind but mesh dispatches with 1, only dispatches with `dispatches`, and
/// none with `0` or any other text.
#[test]
fn reads_which_kinds_run_as_made() {
    let kinds = [DRAW, INDEXED, DISPATCH, MESH];
    let made = |switch: Option<&str>| kinds.map(|kind| made_by(switch, kind));
    assert_eq!(made(Some("1")), [true, true, true, false]);
    assert_eq!(made(None), [true; 4]);
    assert_eq!(made(Some("dispatches")), [false, false, true, false]);
    assert_eq!(made(Some("all")), [true; 4]);
    for switch in [
        Some("0"),
        Some(""),
        Some("2"),
        Some("Dispatches"),
        Some("All"),
    ] {
        assert_eq!(made(switch), [false; 4], "{switch:?}");
    }
}

/// An execution reading its count from a pass's place runs what it runs
/// reading the record alone, `RAVANA_CLAMP_EMPTY`: over dispatch records of
/// two groups, none along X, one, none along Y and two along Y, each
/// executed from its place once with its count and once without, both
/// ways run five groups, the empty records skipped.
#[test]
fn counted_executions_run_what_the_records_run() {
    use crate::draw::batch::{self, BatchClamp, COPIES, COUNT_BYTE, JOB_LIST_BYTES, JobList};
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;
    let records = [[2, 1, 1], [0, 1, 1], [1, 1, 1], [3, 0, 1], [1, 2, 1]];
    let flat: Vec<u32> = records
        .iter()
        .flat_map(|record| record.iter().copied().chain([0]))
        .collect();
    for (host, _) in hosts() {
        let pass = BatchClamp::new(host.device(), widest(&host)).unwrap();
        let (root, pipeline) = counter(&host);
        let signature = dispatches(&host, 12);
        let source = buffer(&host, Kind::Upload, 256, 0, &flat);
        let table_memory = buffer(&host, Kind::Upload, JOB_LIST_BYTES, 0, &[]);
        let destination = factory::make(&host, Kind::Unordered, batch::DESTINATION_BYTES).unwrap();
        let budget = buffer(&host, Kind::Shared, 256, 0, &[0; 5]);
        let tallies = [
            buffer(&host, Kind::Shared, 256, 0, &[0]),
            buffer(&host, Kind::Shared, 256, 0, &[0]),
        ];
        let copies: [u64; COPIES] = [source.gpu; COPIES];
        let mut table = unsafe { JobList::new(table_memory.cpu, copies) };
        let places: Vec<u64> = (0..records.len())
            .map(|index| {
                let offset = u64::try_from(index * 16).unwrap();
                u64::from(table.slot_of(source.gpu, offset, DISPATCH).unwrap())
            })
            .collect();
        let mut list = HostList::make(&host).unwrap();
        batch::record(
            list.list(),
            &pass,
            (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
            (copies, table_memory.gpu, budget.gpu),
        );
        unsafe { list.list().SetComputeRootSignature(&root) };
        unsafe { list.list().SetPipelineState(&pipeline) };
        for (counted, tally) in [true, false].into_iter().zip(&tallies) {
            unsafe { list.list().SetComputeRootUnorderedAccessView(0, tally.gpu) };
            for &place in &places {
                let count = counted.then_some(&destination.resource);
                let at = if counted {
                    place + u64::from(COUNT_BYTE)
                } else {
                    0
                };
                unsafe {
                    list.list().ExecuteIndirect(
                        &signature,
                        1,
                        &destination.resource,
                        place,
                        count,
                        at,
                    );
                }
            }
        }
        ran(&host, &mut list);
        assert_eq!(
            (words(&tallies[0], 1), words(&tallies[1], 1)),
            (vec![5], vec![5])
        );
    }
}

/// On the run's host, an execution joins the list's open run only as the
/// runs' rules let it: none before a run opens; a title call or a
/// recording since the run's last execution, another pipeline or kind,
/// other bindings, and a pass the title's writes closed each keep it apart
/// and close the run; one that follows the run's last with nothing
/// between joins, and the next after it too.
#[test]
fn executions_join_runs_by_the_rules() {
    use crate::draw::batch::RunRecord;
    use crate::draw::binder::{Bind, Recorder};
    use crate::draw::runs::{Apart, Captured, OpenRun, RUNS_TESTED};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    RUNS_TESTED.set(true);
    let arguments = factory::make(host, Kind::Upload, 4096).unwrap();
    let mut list = HostList::make(host).unwrap();
    let recording = list.list().clone();
    let prefix = [1, 2];
    let record = RunRecord {
        prefix: &prefix,
        stride: 24,
    };
    let none = Captured::default();
    let mut other = Captured::default();
    other.bind(
        false,
        Bind::Table {
            parameter: 3,
            gpu: 0x40,
        },
    );
    let asked = |offset: u64, writes: u64| (arguments.gpu, offset, MESH, writes);
    assert_eq!(
        list.indirect
            .join_run(asked(0, 0), record, (7, &none), (1, 5)),
        Err(Apart::Unopened)
    );
    let open = |list: &mut HostList, offset: u64, writes: u64| {
        let (_, _, fits) = list
            .indirect
            .run_head(
                host,
                &recording,
                &mut list.scratch,
                asked(offset, writes),
                (record, false),
                &mut || {},
            )
            .unwrap();
        assert!(fits > 100);
        list.indirect.run_opened(OpenRun {
            pipeline: 7,
            kind: MESH,
            bound: Captured::default(),
            pass: 0,
            calls: 1,
            recorded: 5,
        });
    };
    let refused = [
        ((7, &none), (3, 5), MESH, Apart::Called),
        ((7, &none), (2, 6), MESH, Apart::Recorded),
        ((8, &none), (2, 5), MESH, Apart::Other),
        ((7, &none), (2, 5), DISPATCH, Apart::Other),
        ((7, &other), (2, 5), MESH, Apart::Bound),
    ];
    for (index, (pipeline, counts, kind, apart)) in refused.into_iter().enumerate() {
        let offset = u64::try_from(index * 16).unwrap();
        open(&mut list, offset, 0);
        let asked_kind = (arguments.gpu, offset + 512, kind, 0);
        assert_eq!(
            list.indirect.join_run(asked_kind, record, pipeline, counts),
            Err(apart)
        );
        assert_eq!(
            list.indirect
                .join_run(asked(offset + 1024, 0), record, (7, &none), (2, 5)),
            Err(Apart::Unopened)
        );
    }
    open(&mut list, 2048, 0);
    assert_eq!(
        list.indirect
            .join_run(asked(2064, 0), record, (7, &none), (2, 5)),
        Ok(())
    );
    assert_eq!(
        list.indirect
            .join_run(asked(2080, 0), record, (7, &none), (3, 5)),
        Ok(())
    );
    open(&mut list, 3072, 0);
    assert_eq!(
        list.indirect
            .join_run(asked(3088, 1), record, (7, &none), (2, 5)),
        Err(Apart::Pass)
    );
    RUNS_TESTED.set(false);
    list.indirect.close(&recording);
    ran(host, &mut list);
}

/// A draw record of three vertices on `host`, and the records asking it.
fn small_draw(host: &Host) -> (Buffer, Records) {
    let small = buffer(host, Kind::Upload, 64, 0, &[3, 1, 0, 0]);
    let draws = Records {
        kind: DRAW,
        stride: 16,
        most: 1,
        source: small.gpu,
        offset: 0,
        count: None,
        ahead: false,
        trail: None,
        fold: false,
    };
    (small, draws)
}

/// On the run's host, with lists giving their clamps' buffers back: a list
/// that clamped a draw and ran gives its budget, the read-back buffer its
/// words come back in and its scratch back at its reset, its budget's
/// words kept for its next submission; the next list that clamps takes
/// those very buffers, its scratch and budget at the same card addresses,
/// none made, and gives them back in turn.
#[test]
fn lists_give_their_clamps_buffers_back() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    spare::SHARED_TESTED.set(true);
    let clamp = Clamp::new(host.device(), widest(host)).unwrap();
    let (_small, draws) = small_draw(host);
    let mut first = HostList::make(host).unwrap();
    let command = first.list().clone();
    let read = first
        .indirect
        .clamp_with(host, &command, &clamp, &draws)
        .unwrap();
    let budget = first.indirect.card.as_ref().unwrap().gpu;
    ran(host, &mut first);
    let kept = spare::kept_bytes();
    let before = spare::counts();
    first.reset().unwrap();
    assert!(first.indirect.card.is_none() && first.indirect.mapped.is_none());
    assert!(first.indirect.scratch.is_none());
    assert!(spare::kept_bytes() > kept);
    assert_eq!(first.indirect.submitting()[..4], [3, 0, 0, 0]);
    let mut second = HostList::make(host).unwrap();
    let command = second.list().clone();
    let again = second
        .indirect
        .clamp_with(host, &command, &clamp, &draws)
        .unwrap();
    assert_eq!(again, read);
    assert_eq!(second.indirect.card.as_ref().unwrap().gpu, budget);
    let after = spare::counts();
    assert_eq!(after[1], before[1]);
    assert!(after[0] >= before[0] + 2);
    ran(host, &mut second);
    second.reset().unwrap();
    assert!(second.indirect.card.is_none() && second.indirect.scratch.is_none());
    assert_eq!(second.indirect.submitting()[..4], [3, 0, 0, 0]);
    spare::SHARED_TESTED.set(false);
}

/// With lists giving their clamps' buffers back, a list on a device other
/// than the run's host keeps its budget and scratch over its reset, as no
/// list of the run's host could use them.
#[test]
fn other_devices_keep_their_clamps_buffers() {
    spare::SHARED_TESTED.set(true);
    for (host, clamp) in hosts() {
        let (_small, draws) = small_draw(&host);
        let mut list = HostList::make(&host).unwrap();
        let command = list.list().clone();
        let _ = list
            .indirect
            .clamp_with(&host, &command, &clamp, &draws)
            .unwrap();
        ran(&host, &mut list);
        list.reset().unwrap();
        assert!(list.indirect.card.is_some() && list.indirect.scratch.is_some());
    }
    spare::SHARED_TESTED.set(false);
}

/// Each item is kept once, in first-kept order, with `once` set or not:
/// repeats of the same item, an item kept earlier, and new ones. Clear
/// releases them, and keeping works again after it.
#[test]
fn kept_once_either_way() {
    let first = Arc::new(1_u32);
    let second = Arc::new(2_u32);
    let third = Arc::new(3_u32);
    for once in [false, true] {
        let mut kept = super::Kept::default();
        for item in [&first, &first, &second, &first, &third, &third, &second] {
            kept.keep(item, once);
        }
        let held: Vec<u32> = kept.items().iter().map(|item| **item).collect();
        assert_eq!(held, [1, 2, 3], "once {once}");
        assert_eq!(Arc::strong_count(&first), 2, "once {once}");
        kept.clear();
        assert_eq!(kept.items(), []);
        assert_eq!(Arc::strong_count(&first), 1);
        kept.keep(&second, once);
        kept.keep(&first, once);
        let held: Vec<u32> = kept.items().iter().map(|item| **item).collect();
        assert_eq!(held, [2, 1], "once {once}");
    }
}

/// The clamp's program for each widest dispatch a card is given is one the
/// build compiled, which the runtime takes under the compatibility layer.
#[test]
fn every_widest_is_built() {
    for widest in [super::WIDEST, super::WIDEST_WIDE] {
        let text = super::source(widest);
        assert!(
            crate::helpers::built(&text, "main", "cs_5_1").is_some(),
            "{widest}"
        );
    }
}
