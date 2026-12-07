//! Folded dispatches: the rows a dispatch folds into and the groups a
//! direct dispatch runs; and on WARP and the card, dispatches of 100,000
//! and of 200,001 groups along X, and of 70,000 by 3, direct and indirect
//! through the clamp of one execution and the pass of many, folded as on a
//! card whose widest dispatch is 65,535: a program working out its group's
//! number as a translated one does finds every group asked for exactly
//! once, and on a card that runs wide dispatches the clamp keeps one whole,
//! its word 0.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_RESOURCE_STATE_COMMON, D3D12_SHADER_BYTECODE,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{FOLDED, ROW, direct, make, rows};
use crate::draw::batch::{self, BatchClamp, COPIES, DESTINATION_BYTES, JOB_LIST_BYTES, JobList};
use crate::draw::clamp::{Clamp, ListIndirect, Records, count_place, widest};
use crate::draw::indirect::DISPATCH;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The widest dispatch along X of a card that runs no wider, which the
/// clamps under test are made for.
const NARROW: u32 = 65_535;

/// The widest dispatch along X of a card whose dispatch counts are 32
/// bits.
const WIDE: u32 = 1 << 20;

/// What a group adds for each step of its number along Y.
const STEP: u32 = 1000;

/// A program numbering its groups as a translated program of a folded
/// dispatch does: its root constant the groups asked for along X, 0 for a
/// dispatch not folded, its group's number worked out of the card's, the
/// groups past those asked for leaving; each adds 1 plus 1,000 times its
/// number along Y at its number along X.
const MARKING: &str = r#"
RWByteAddressBuffer marks : register(u0);
cbuffer Fold : register(b0) { uint asked; };
[RootSignature("RootConstants(num32BitConstants = 1, b0), UAV(u0)")]
[numthreads(1, 1, 1)]
void main(uint3 group : SV_GroupID)
{
    uint rows = asked == 0 ? 1 : (asked + 65534) / 65535;
    uint length = (asked + rows - 1) / rows;
    uint x = asked == 0 ? group.x : (group.y % rows) * length + group.x;
    uint y = asked == 0 ? group.y : group.y / rows;
    if (asked != 0 && x >= asked)
    {
        return;
    }
    uint before;
    marks.InterlockedAdd(x * 4, 1 + 1000 * y, before);
}
"#;

/// How a dispatch reaches the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Folded here and dispatched.
    Direct,
    /// Executed from a record the clamp of one execution made for a card
    /// whose widest is the one given.
    Alone(u32),
    /// Executed from a record a pass of many made for a card whose widest
    /// is 65,535.
    Together,
}

/// Hosts on WARP and on the card when there is one.
fn hosts() -> Vec<Host> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<Host> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::on(Some(&adapter)).ok())
        .collect();
    assert!(!hosts.is_empty());
    hosts
}

/// A buffer of `kind` of `bytes` on `host` holding `words` from its start.
fn buffer(host: &Host, kind: Kind, bytes: u64, words: &[u32]) -> Buffer {
    let made = factory::make(host, kind, bytes).unwrap();
    let start = std::ptr::with_exposed_provenance_mut::<u32>(made.cpu);
    for (index, &word) in words.iter().enumerate() {
        unsafe { start.wrapping_add(index).write_volatile(word) };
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

/// The marking program on `host`, with its root signature.
fn marking(host: &Host) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let code = ravana_d3d::compile_hlsl(MARKING, "main", "cs_5_1").unwrap();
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

/// Where an indirect execution reads its record: the buffer, the byte,
/// and the buffer and byte of its count when it has one.
type Reading = (ID3D12Resource, u64, Option<(ID3D12Resource, u64)>);

/// The marks each group along X leaves when a dispatch of `asked` groups
/// along X and Y reaches `host`'s card by `way`, one dword for each group
/// along X the dispatch may run.
fn marks(host: &Host, asked: [u32; 2], way: Way) -> Vec<u32> {
    let (root, pipeline) = marking(host);
    let signature = make(host.device(), &root, (0, 0)).unwrap();
    let (rows, length) = rows(asked[0]);
    let places = usize::try_from(rows * length).unwrap();
    let seen = buffer(
        host,
        Kind::Shared,
        u64::from(rows * length) * 4,
        &vec![0; places],
    );
    let source = buffer(host, Kind::Upload, 16, &[asked[0], asked[1], 1]);
    let table_memory = buffer(host, Kind::Upload, JOB_LIST_BYTES, &[]);
    let destination = factory::make(host, Kind::Shared, DESTINATION_BYTES).unwrap();
    let budget = buffer(host, Kind::Shared, 256, &[0; 5]);
    let widest = match way {
        Way::Alone(widest) => widest,
        Way::Direct | Way::Together => NARROW,
    };
    let alone = Clamp::new(host.device(), widest).unwrap();
    let together = BatchClamp::new(host.device(), NARROW).unwrap();
    let mut list = HostList::make(host).unwrap();
    let mut indirect = ListIndirect::default();
    let reading: Option<Reading> = match way {
        Way::Direct => None,
        Way::Alone(_) => {
            let records = Records {
                kind: DISPATCH,
                stride: 12,
                most: 1,
                source: source.gpu,
                offset: 0,
                count: None,
                ahead: false,
                trail: None,
                fold: true,
            };
            indirect
                .clamp_with(host, list.list(), &alone, &records)
                .unwrap();
            let scratch = indirect.scratch().unwrap().clone();
            Some((scratch.clone(), 0, Some((scratch, count_place(&records)))))
        }
        Way::Together => {
            let copies = [source.gpu; COPIES];
            let mut table = unsafe { JobList::new(table_memory.cpu, copies) };
            let place = table.slot_of(source.gpu, 0, FOLDED).unwrap();
            batch::record(
                list.list(),
                &together,
                (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
                (copies, table_memory.gpu, budget.gpu),
            );
            Some((destination.resource.clone(), u64::from(place), None))
        }
    };
    unsafe { list.list().SetComputeRootSignature(&root) };
    unsafe { list.list().SetPipelineState(&pipeline) };
    unsafe { list.list().SetComputeRootUnorderedAccessView(1, seen.gpu) };
    match &reading {
        None => {
            let ([x, y, z], word) = direct([asked[0], asked[1], 1], true, NARROW);
            unsafe { list.list().SetComputeRoot32BitConstant(0, word, 0) };
            unsafe { list.list().Dispatch(x, y, z) };
        }
        Some((arguments, at, count)) => {
            unsafe { list.list().SetComputeRoot32BitConstant(0, 0, 0) };
            let (count_in, count_at) = count
                .as_ref()
                .map_or((None, 0), |(buffer, at)| (Some(buffer), *at));
            unsafe {
                list.list()
                    .ExecuteIndirect(&signature, 1, arguments, *at, count_in, count_at);
            }
        }
    }
    indirect.close(list.list());
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    words(&seen, places)
}

/// The mark a group along X leaves at a dispatch of `height` groups along
/// Y: 1 for each, plus 1,000 times each one's number along Y.
const fn marked(height: u32) -> u32 {
    height + STEP * (height * height.saturating_sub(1) / 2)
}

/// A dispatch folds into as many rows of at most 65,535 as hold its groups,
/// each of equal length; a direct one folds only where its program takes
/// the word, X passes 65,535 and the rows fit along Y, and otherwise keeps
/// X up to the card's widest, each other axis and X past it cut at
/// 65,535.
#[test]
fn folds_into_rows_of_equal_length() {
    assert_eq!(rows(100_000), (2, 50_000));
    assert_eq!(rows(200_001), (4, 50_001));
    assert_eq!(rows(ROW), (1, ROW));
    assert_eq!(rows(0), (1, 0));
    assert_eq!(
        direct([100_000, 1, 1], true, NARROW),
        ([50_000, 2, 1], 100_000)
    );
    assert_eq!(direct([70_000, 3, 2], true, WIDE), ([35_000, 6, 2], 70_000));
    assert_eq!(direct([100_000, 1, 1], false, NARROW), ([ROW, 1, 1], 0));
    assert_eq!(direct([100_000, 1, 1], false, WIDE), ([100_000, 1, 1], 0));
    assert_eq!(direct([ROW, 9, 1], true, NARROW), ([ROW, 9, 1], 0));
    assert_eq!(
        direct([1 << 20, 40_000, 1], true, NARROW),
        ([ROW, 40_000, 1], 0)
    );
    assert_eq!(
        direct([1 << 20, 40_000, 1], true, WIDE),
        ([1 << 20, 40_000, 1], 0)
    );
    assert_eq!(
        direct([70_000, 1, 70_000], true, NARROW),
        ([ROW, 1, ROW], 0)
    );
    assert_eq!(direct([(1 << 20) + 1, 1, 1], false, WIDE), ([ROW, 1, 1], 0));
}

/// Dispatches of 100,000 and 200,001 groups along X and of 70,000 by 3,
/// direct, alone and together, folded as on a card whose widest is 65,535:
/// every group asked for leaves its mark once at its own number, and none
/// past them.
#[test]
fn folded_dispatches_run_every_group_once() {
    for host in hosts() {
        for asked in [[100_000, 1], [200_001, 1], [70_000, 3]] {
            for way in [Way::Direct, Way::Alone(NARROW), Way::Together] {
                let marks = marks(&host, asked, way);
                for (x, &mark) in (0..).zip(&marks) {
                    let expected = if x < asked[0] { marked(asked[1]) } else { 0 };
                    assert_eq!(mark, expected, "{way:?}, group {x} of {asked:?}");
                }
            }
        }
    }
}

/// The marks a dispatch of `asked` groups along X and Y leaves when it
/// runs on `host` from its record as made, by the dispatch's own command
/// signature, its program's word 0, as an unfolded indirect dispatch runs.
fn marks_as_made(host: &Host, asked: [u32; 2]) -> Vec<u32> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_SIGNATURE_DESC, D3D12_INDIRECT_ARGUMENT_DESC,
        D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ID3D12CommandSignature,
    };
    let (root, pipeline) = marking(host);
    let arguments = [D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
        ..Default::default()
    }];
    let description = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: 12,
        NumArgumentDescs: 1,
        pArgumentDescs: arguments.as_ptr(),
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    unsafe {
        host.device()
            .CreateCommandSignature(&raw const description, None, &raw mut signature)
    }
    .unwrap();
    let signature = signature.unwrap();
    let places = usize::try_from(asked[0]).unwrap();
    let seen = buffer(
        host,
        Kind::Shared,
        u64::from(asked[0]) * 4,
        &vec![0; places],
    );
    let source = buffer(host, Kind::Upload, 16, &[asked[0], asked[1], 1]);
    let mut list = HostList::make(host).unwrap();
    unsafe { list.list().SetComputeRootSignature(&root) };
    unsafe { list.list().SetPipelineState(&pipeline) };
    unsafe { list.list().SetComputeRootUnorderedAccessView(1, seen.gpu) };
    unsafe { list.list().SetComputeRoot32BitConstant(0, 0, 0) };
    unsafe {
        list.list()
            .ExecuteIndirect(&signature, 1, &source.resource, 0, None, 0);
    }
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    words(&seen, places)
}

/// On a card that runs wide dispatches, a dispatch of 100,000 groups, and
/// one of 70,000 by 3, run from the record as made with the program's word
/// 0 leave the same marks as through the clamp: every group found once at
/// the card's own number.
#[test]
fn wide_cards_run_records_as_made() {
    for host in hosts() {
        if widest(&host) < WIDE {
            continue;
        }
        for asked in [[100_000, 1], [70_000, 3]] {
            let marks = marks_as_made(&host, asked);
            assert!(
                marks.iter().all(|&mark| mark == marked(asked[1])),
                "{asked:?}"
            );
        }
        assert_eq!(
            marks_as_made(&host, [100_000, 1]),
            marks(&host, [100_000, 1], Way::Alone(WIDE))
        );
    }
}

/// On a card that runs wide dispatches, the clamp keeps a dispatch of
/// 100,000 groups whole with its word 0, and the program finds every group
/// at the card's own number.
#[test]
fn wide_cards_keep_dispatches_whole() {
    for host in hosts() {
        if widest(&host) < WIDE {
            continue;
        }
        let marks = marks(&host, [100_000, 1], Way::Alone(WIDE));
        assert!(marks.iter().all(|&mark| mark == 1));
    }
}
