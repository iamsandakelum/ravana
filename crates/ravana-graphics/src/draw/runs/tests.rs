//! Runs of indirect executions: where a pipeline's records carry their
//! root arguments, what two binds kept have alike and the words a record
//! carries; on WARP and the card, a pass writing runs' records whole with
//! each run's count, and one execution by a run's command signature
//! running each record with its own root constants and constant view, as
//! the records run one by one would, an empty record among them.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_FEATURE_D3D12_OPTIONS7,
    D3D12_FEATURE_DATA_D3D12_OPTIONS7, D3D12_MESH_SHADER_TIER_NOT_SUPPORTED,
    D3D12_RESOURCE_STATE_COMMON, D3D12_SHADER_BYTECODE, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{Captured, Carried, Layout, MOST_PREFIX, RUN_HEADER_BYTES, make};
use crate::draw::batch::{
    self, BatchClamp, COPIES, JobList, RUN_DESTINATION_BYTES, RUN_JOB_LIST_BYTES, RunRecord,
};
use crate::draw::binder::{Bind, Recorder};
use crate::draw::clamp::widest;
use crate::draw::indirect::{DISPATCH, DRAW, INDEXED, MESH};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};
use crate::pipeline::root::{RootView, StageRoots, TableCbv, ViewKind};

/// A stage's roots of user data at `user` and root constant views at
/// `views`, each a host parameter, the tabled ones marked.
fn roots(user: Option<(u32, u32)>, views: &[(u32, bool)]) -> StageRoots {
    StageRoots {
        user,
        cbvs: views
            .iter()
            .enumerate()
            .map(|(slot, &(parameter, tabled))| RootView {
                slot: u32::try_from(slot).unwrap(),
                parameter,
                tabled,
            })
            .collect(),
        ..StageRoots::default()
    }
}

/// A pipeline's records carry its stages' root constants and root
/// constant views, an address each, by increasing root parameter as the
/// device takes a signature's arguments, then the draw or dispatch, each
/// record on 8 bytes; a view bound through a table, a stage of no user
/// words, a kind not run, a parameter named twice and more words than a
/// root signature holds carry nothing or refuse.
#[test]
fn layouts_carry_arguments_by_parameter() {
    let stages = [
        roots(Some((3, 4)), &[(1, false), (2, true)]),
        roots(Some((0, 2)), &[(4, false)]),
        roots(Some((5, 0)), &[]),
    ];
    let mesh = Layout::of_roots(stages.iter(), MESH).unwrap();
    assert_eq!(
        mesh.carried,
        [
            Carried::Constants(0, 2),
            Carried::View(1),
            Carried::Constants(3, 4),
            Carried::View(4),
        ]
    );
    assert_eq!((mesh.prefix, mesh.stride, mesh.kind), (10, 56, MESH));
    let twice = [roots(Some((1, 2)), &[(1, false)])];
    assert_eq!(Layout::of_roots(twice.iter(), MESH), None);
    let indexed = Layout::of_roots(stages.iter(), INDEXED).unwrap();
    assert_eq!(indexed.stride, 64);
    let draw = Layout::of_roots(stages[..1].iter(), DRAW).unwrap();
    assert_eq!((draw.prefix, draw.stride), (6, 40));
    assert_eq!(Layout::of_roots(stages.iter(), 3), None);
    let wide = [roots(Some((0, MOST_PREFIX - 1)), &[(1, false)])];
    assert_eq!(Layout::of_roots(wide.iter(), DISPATCH), None);
    let fits = [roots(Some((0, MOST_PREFIX - 2)), &[(1, false)])];
    assert_eq!(
        Layout::of_roots(fits.iter(), DISPATCH).unwrap().prefix,
        MOST_PREFIX
    );
}

/// A stage's table constants read as root constant views ride in each
/// record as the title's root constant views do; one bound through a table
/// of constant views rides in none.
#[test]
fn layouts_carry_table_constants_read_as_root_views() {
    let stage = StageRoots {
        user: Some((0, 2)),
        table_cbvs: vec![
            TableCbv {
                entry: (2, 0),
                parameter: 1,
                tabled: None,
            },
            TableCbv {
                entry: (3, 0),
                parameter: 2,
                tabled: Some(0),
            },
        ],
        ..StageRoots::default()
    };
    let layout = Layout::of_roots(std::iter::once(&stage), DISPATCH).unwrap();
    assert_eq!(layout.carried, [Carried::Constants(0, 2), Carried::View(1)]);
}

/// A bind kept with root constants at parameter 0, a constant view at
/// parameter 1 and a table at parameter 2 holding `values`, the view's
/// address and the table's handle.
fn kept(values: &[u32], view: u64, table: u64) -> Captured {
    let mut kept = Captured::default();
    kept.bind(
        false,
        Bind::Constants {
            parameter: 0,
            words: values.to_vec(),
        },
    );
    kept.bind(
        false,
        Bind::View {
            parameter: 1,
            kind: ViewKind::Cbv,
            gpu: view,
        },
    );
    kept.bind(
        false,
        Bind::Table {
            parameter: 2,
            gpu: table,
        },
    );
    kept
}

/// Two binds are alike when they set the same in the same order but for
/// the values of root constants and constant views; constants of another
/// length, another table, a shader-resource view at another address,
/// another stage's arguments or a step more keep them apart.
#[test]
fn binds_are_alike_but_for_carried_arguments() {
    let first = kept(&[1, 2], 0x1000, 0x50);
    assert!(first.alike(&kept(&[7, 9], 0x2000, 0x50)));
    assert!(!first.alike(&kept(&[1, 2, 3], 0x1000, 0x50)));
    assert!(!first.alike(&kept(&[1, 2], 0x1000, 0x60)));
    let mut more = kept(&[1, 2], 0x1000, 0x50);
    more.bind(
        false,
        Bind::View {
            parameter: 3,
            kind: ViewKind::Srv,
            gpu: 0x3000,
        },
    );
    assert!(!first.alike(&more));
    let mut other = kept(&[1, 2], 0x1000, 0x50);
    other.bind(
        false,
        Bind::View {
            parameter: 3,
            kind: ViewKind::Srv,
            gpu: 0x4000,
        },
    );
    assert!(!more.alike(&other));
    let mut compute = Captured::default();
    compute.bind(
        true,
        Bind::Constants {
            parameter: 0,
            words: vec![1, 2],
        },
    );
    let mut graphics = Captured::default();
    graphics.bind(
        false,
        Bind::Constants {
            parameter: 0,
            words: vec![1, 2],
        },
    );
    assert!(!compute.alike(&graphics));
}

/// A record carries its root arguments in its layout's order, a constant
/// view's address low word first, the last value each parameter was set
/// to; a parameter never set or set to another length gives none.
#[test]
fn prefixes_carry_the_last_values() {
    let layout = Layout {
        carried: vec![Carried::Constants(0, 2), Carried::View(1)],
        prefix: 4,
        stride: 32,
        kind: DISPATCH,
    };
    let mut set = kept(&[1, 2], 0x1_2345_6780, 0x50);
    assert_eq!(set.prefix(&layout), Some(vec![1, 2, 0x2345_6780, 1]));
    set.bind(
        false,
        Bind::Constants {
            parameter: 0,
            words: vec![5, 6],
        },
    );
    assert_eq!(set.prefix(&layout), Some(vec![5, 6, 0x2345_6780, 1]));
    let shorter = Layout {
        carried: vec![Carried::Constants(0, 3), Carried::View(1)],
        ..layout.clone()
    };
    assert_eq!(set.prefix(&shorter), None);
    let unset = Layout {
        carried: vec![Carried::Constants(0, 2), Carried::View(7)],
        ..layout
    };
    assert_eq!(set.prefix(&unset), None);
}

/// A table's runs lie one after another past its records alone: a run's
/// first record past its count's bytes on 8, the next each a stride on,
/// the run's count in the table's word before the first record's words
/// of root arguments; a record alone after a run, another stride, or a
/// run with no room take nothing more into it.
#[test]
fn runs_lie_one_after_another() {
    let mut memory = vec![0_u32; usize::try_from(RUN_JOB_LIST_BYTES / 4).unwrap()];
    let copies = [0x1_0000; COPIES];
    let mut table = unsafe {
        JobList::sized(
            memory.as_mut_ptr().expose_provenance(),
            copies,
            (RUN_JOB_LIST_BYTES, RUN_DESTINATION_BYTES),
        )
    };
    let prefix = [1, 2, 3];
    let record = RunRecord {
        prefix: &prefix,
        stride: 32,
    };
    let room = u32::try_from(RUN_DESTINATION_BYTES).unwrap();
    assert_eq!(table.slot_of(0x1_0000, 0, DISPATCH), Some(0));
    let first = 32 + RUN_HEADER_BYTES;
    assert_eq!(
        table.run_head((0x1_0000, 16, MESH), record, true),
        Some((first, (room - first) / 32))
    );
    assert_eq!(
        table.run_member((0x1_0000, 32, MESH), record),
        Some(first + 32)
    );
    assert_eq!(
        table.run_member((0x1_0000, 48, MESH), record),
        Some(first + 64)
    );
    let words = usize::try_from(batch::JOB_LIST_BYTES / 4).unwrap();
    assert_eq!(memory[words], 3);
    assert_eq!(memory[words + 1..words + 4], prefix);
    assert_eq!(memory[0], 4);
    assert_eq!(memory[8 + 2], first);
    assert_eq!(memory[8 + 3] >> 29, 0b111);
    assert_eq!(
        memory[8 + 3] & ((1 << 18) - 1),
        u32::try_from(words + 1).unwrap()
    );
    assert_eq!((memory[8 + 3] >> 18) & 255, 3);
    assert_eq!(memory[12 + 3] >> 29, 0b100);
    let other = RunRecord {
        prefix: &prefix,
        stride: 40,
    };
    assert_eq!(table.run_member((0x1_0000, 64, MESH), other), None);
    assert_eq!(table.slot_of(0x1_0000, 80, DISPATCH), Some(first + 96));
    assert_eq!(table.run_member((0x1_0000, 64, MESH), record), None);
    let huge = RunRecord {
        prefix: &prefix,
        stride: room,
    };
    assert_eq!(table.run_head((0x1_0000, 96, MESH), huge, false), None);
}

/// A run's record carrying the words `prefix`, `stride` bytes from the
/// next.
fn run_record(prefix: &[u32], stride: u32) -> RunRecord<'_> {
    RunRecord { prefix, stride }
}

/// Hosts on WARP and on the card when there is one, each with the pass.
fn hosts() -> Vec<(Host, BatchClamp)> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<(Host, BatchClamp)> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::on(Some(&adapter)).ok())
        .map(|host| {
            let clamp = BatchClamp::new(host.device(), widest(&host)).unwrap();
            (host, clamp)
        })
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

/// A pass writes a run's records whole, each record's words of root
/// arguments then its record clamped, a mesh record as X by one by one,
/// beside a record alone with its count; the run's count in front of its
/// first record counts every record, or with trimming those up to the
/// last asking for any work.
#[test]
fn passes_write_runs_whole() {
    for (host, clamp) in hosts() {
        for trim in [false, true] {
            let source = buffer(
                &host,
                Kind::Upload,
                256,
                &[2, 2, 1, 0, 5, 9, 9, 0, 0, 1, 1, 0, 7, 0, 0, 0, 0, 3, 3],
            );
            let table_memory = buffer(&host, Kind::Upload, RUN_JOB_LIST_BYTES, &[]);
            let fill = vec![0xDEAD_BEEF; usize::try_from(RUN_DESTINATION_BYTES / 4).unwrap()];
            let destination = buffer(&host, Kind::Shared, RUN_DESTINATION_BYTES, &fill);
            let budget = buffer(&host, Kind::Shared, 256, &[0; 6]);
            let copies = [source.gpu; COPIES];
            let mut table = unsafe {
                JobList::sized(
                    table_memory.cpu,
                    copies,
                    (RUN_JOB_LIST_BYTES, RUN_DESTINATION_BYTES),
                )
            };
            assert_eq!(table.slot_of(source.gpu, 0, DISPATCH), Some(0));
            let prefixes = [[11, 12], [13, 14], [15, 16], [17, 18]];
            let (first, _) = table
                .run_head((source.gpu, 16, MESH), run_record(&prefixes[0], 24), trim)
                .unwrap();
            for (offset, prefix) in [32, 48, 64].into_iter().zip(&prefixes[1..]) {
                table
                    .run_member((source.gpu, offset, MESH), run_record(prefix, 24))
                    .unwrap();
            }
            let mut list = HostList::make(&host).unwrap();
            batch::record(
                list.list(),
                &clamp,
                (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
                (copies, table_memory.gpu, budget.gpu),
            );
            list.close().unwrap();
            host.run_now(&[list.command_list()]).unwrap();
            let placed = words(&destination, 64);
            assert_eq!(placed[0..3], [2, 2, 1]);
            assert_eq!(placed[7], 1);
            let at = usize::try_from(first / 4).unwrap();
            let counted = if trim { 3 } else { 4 };
            assert_eq!(placed[at - 2], counted, "trim {trim}");
            assert_eq!(placed[at..at + 5], [11, 12, 5, 1, 1]);
            assert_eq!(placed[at + 6..at + 11], [13, 14, 0, 1, 1]);
            assert_eq!(placed[at + 12..at + 17], [15, 16, 7, 1, 1]);
            assert_eq!(placed[at + 18..at + 23], [17, 18, 0, 1, 1]);
        }
    }
}

/// Adds for each group its first root constant and the first word of the
/// constant view bound, times its second root constant, and its third, to
/// the tally: three constants put the view's address 12 bytes into a
/// record, off 8 bytes.
const ADDER: &str = r#"
cbuffer Words : register(b0) { uint add; uint times; uint more; };
cbuffer Viewed : register(b1) { uint base; };
RWByteAddressBuffer tally : register(u0);
[RootSignature("RootConstants(num32BitConstants=3, b0), CBV(b1), UAV(u0)")]
[numthreads(1, 1, 1)]
void main() { uint before; tally.InterlockedAdd(0, (add + base) * times + more, before); }
"#;

/// The adding program on `host`, with its root signature.
fn adder(host: &Host) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let code = ravana_d3d::compile_hlsl(ADDER, "main", "cs_5_1").unwrap();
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

/// One execution by a run's command signature, made from the layout of
/// the program's roots, runs each record of the run with its own root
/// constants and constant view, the view's address off 8 bytes in the
/// record: four dispatch records, one asking for no groups, add what the
/// same records add run one by one with their arguments set, trimmed or
/// not.
#[test]
fn a_run_runs_each_record_with_its_arguments() {
    let records: [[u32; 3]; 4] = [[2, 1, 1], [0, 1, 1], [1, 3, 1], [1, 1, 1]];
    let constants: [[u32; 3]; 4] = [[1, 1, 7], [2, 1, 9], [3, 2, 5], [4, 1, 11]];
    let stages = [roots(Some((0, 3)), &[(1, false)])];
    let layout = Layout::of_roots(stages.iter(), DISPATCH).unwrap();
    assert_eq!(
        (layout.carried.as_slice(), layout.prefix, layout.stride),
        (
            [Carried::Constants(0, 3), Carried::View(1)].as_slice(),
            5,
            32
        )
    );
    for (host, clamp) in hosts() {
        let (root, pipeline) = adder(&host);
        let signature = make(host.device(), &root, &layout).unwrap();
        let views = [
            buffer(&host, Kind::Upload, 256, &[100]),
            buffer(&host, Kind::Upload, 256, &[1000]),
        ];
        let flat: Vec<u32> = records
            .iter()
            .flat_map(|record| record.iter().copied().chain([0]))
            .collect();
        let source = buffer(&host, Kind::Upload, 256, &flat);
        let mut expected = 0;
        for (index, (record, words)) in records.iter().zip(&constants).enumerate() {
            let base = if index == 3 { 1000 } else { 100 };
            expected += record.iter().product::<u32>() * ((words[0] + base) * words[1] + words[2]);
        }
        for trim in [false, true] {
            let table_memory = buffer(&host, Kind::Upload, RUN_JOB_LIST_BYTES, &[]);
            let destination = factory::make(&host, Kind::Unordered, RUN_DESTINATION_BYTES).unwrap();
            let budget = buffer(&host, Kind::Shared, 256, &[0; 6]);
            let tally = buffer(&host, Kind::Shared, 256, &[0]);
            let copies = [source.gpu; COPIES];
            let mut table = unsafe {
                JobList::sized(
                    table_memory.cpu,
                    copies,
                    (RUN_JOB_LIST_BYTES, RUN_DESTINATION_BYTES),
                )
            };
            let prefixes: Vec<[u32; 5]> = constants
                .iter()
                .enumerate()
                .map(|(index, words)| {
                    let view = views[usize::from(index == 3)].gpu;
                    let [low, high] = [view & u64::from(u32::MAX), view >> 32]
                        .map(|half| u32::try_from(half).unwrap());
                    [words[0], words[1], words[2], low, high]
                })
                .collect();
            let (first, fits) = table
                .run_head(
                    (source.gpu, 0, DISPATCH),
                    run_record(&prefixes[0], layout.stride),
                    trim,
                )
                .unwrap();
            for (index, prefix) in prefixes.iter().enumerate().skip(1) {
                let offset = u64::try_from(index * 16).unwrap();
                table
                    .run_member(
                        (source.gpu, offset, DISPATCH),
                        run_record(prefix, layout.stride),
                    )
                    .unwrap();
            }
            let mut list = HostList::make(&host).unwrap();
            batch::record(
                list.list(),
                &clamp,
                (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
                (copies, table_memory.gpu, budget.gpu),
            );
            unsafe { list.list().SetComputeRootSignature(&root) };
            unsafe { list.list().SetPipelineState(&pipeline) };
            unsafe { list.list().SetComputeRootUnorderedAccessView(2, tally.gpu) };
            let at = u64::from(first);
            let resource: &ID3D12Resource = &destination.resource;
            unsafe {
                list.list().ExecuteIndirect(
                    &signature,
                    fits,
                    resource,
                    at,
                    resource,
                    at - u64::from(RUN_HEADER_BYTES),
                );
            }
            list.close().unwrap();
            host.run_now(&[list.command_list()]).unwrap();
            assert_eq!(words(&tally, 1), [expected], "trim {trim}");
        }
    }
}

/// Whether the card behind `host` runs mesh shaders.
fn meshes(host: &Host) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
    let size = u32::try_from(size_of_val(&data)).unwrap();
    let pointer = (&raw mut data).cast::<std::ffi::c_void>();
    unsafe {
        host.device()
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7, pointer, size)
    }
    .is_ok_and(|()| data.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED)
}

/// On WARP and the card the device takes a run's signature of every kind,
/// mesh dispatches where the card runs mesh shaders, over constants and a
/// constant view by increasing parameter, the view's address off 8 bytes;
/// the same arguments by decreasing parameter it refuses.
#[test]
fn the_device_takes_run_signatures_of_every_kind() {
    let stages = [roots(Some((0, 3)), &[(1, false)])];
    for (host, _) in hosts() {
        let (root, _) = adder(&host);
        for kind in [DRAW, INDEXED, DISPATCH, MESH] {
            if kind == MESH && !meshes(&host) {
                continue;
            }
            let layout = Layout::of_roots(stages.iter(), kind).unwrap();
            assert!(make(host.device(), &root, &layout).is_some(), "kind {kind}");
            let reversed = Layout {
                carried: layout.carried.iter().rev().copied().collect(),
                ..layout
            };
            assert!(
                make(host.device(), &root, &reversed).is_none(),
                "kind {kind}"
            );
        }
    }
}
