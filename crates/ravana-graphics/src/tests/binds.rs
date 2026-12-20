//! A bench of binding on the card, run with `--ignored --nocapture`, in
//! release for numbers that mean anything: frames of 4,000 of the title's
//! dispatches in lists of 20, each reading three tables of twenty entries
//! between them, the two holding a constant view made afresh, filled anew
//! at every call by copies of the records of one of 64 materials, as the
//! title fills its tables, with constants, a root constant view and root
//! views of buffers. It tells the microseconds a call took to bind, each
//! frame, with all three tables, with the mirrored one alone, with the
//! fresh ones alone and with none, on one thread and on eight at once,
//! each with its own list and its own part of the ring, as the title's
//! lists are bound, every thread placed as the threads applying list
//! calls are, on the fast cores of a processor mixing core kinds; first
//! as before, then with one more way of binding on at each step: records
//! decoded with no lock, tables made afresh found again by their records,
//! copies of title memory kept by their lists, views kept per record,
//! views made readable once a list, the slots tables read marked taken
//! with no lock, and tables made afresh kept across lists. With `RAVANA_THIN_COSTS=1` each case's line is
//! followed by the binder's parts and the parts of tables made afresh a
//! call. A second bench binds the way main does: the three tables read
//! through lists, records read once, views readied by kind, staged views
//! standing by region and named for mirrored slots whose card views show
//! older records, and the memory table's answers kept by region, over
//! a ring as large as the card's view heap, its tables filled in the
//! mirrored slots and then past them. A third binds the way main does
//! while a move of the memory table's answers over other memory and an
//! event making slots again come every ten calls, as play brings such
//! moves, with views readied once standing on what they rest on alone,
//! `RAVANA_READY_STANDS`, staged slots readied once a list from the views
//! made into them, `RAVANA_STAGED_SEEN`, and a table's list found by its
//! records wherever the calls' tables were filled while the moves it stands
//! on stand, `RAVANA_LISTS_BY_RECORDS`; then without the last, without the
//! last two and with none of the three. The second bench binds main's way
//! with lists found by their records and with lists found at their place
//! alone too, and a fourth binds main's way over tables of buffers and
//! constants alone, as the game's tables hold, with lists found by their
//! records and with lists found at their place alone, three times each.

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::binding::{
    DIRECTORY_SLOT, FAULTS_SLOT, HostWord, IMAGE_SLOT, TABLE_CBVS, UserWord, WordKind,
};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::native::{Binding, ResourceKind, RootKind};
use ravana_programs::picked::Stores;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12DescriptorHeap,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::core::Interface;

use crate::descriptor::copy::simple;
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::write::{constant, shader_resource, unordered};
use crate::draw::binder::Call;
use crate::draw::heap_pass::forget_heap;
use crate::draw::plan::TablePlan;
use crate::draw::run::bind_call;
use crate::host::Host;
use crate::list::host::HostList;
use crate::list::state::{DrawState, Root};
use crate::object::{Object, S_OK, release};
use crate::pipeline::host_build::{HostPipeline, StageBinding};
use crate::pipeline::intern;
use crate::pipeline::root::{RootView, StageRoots, TableCbv};
use crate::pipeline::translation::Translation;
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::{Resource, create_at};

/// Calls a frame.
const CALLS: usize = 4_000;

/// Calls between the moves the third bench brings: one of the memory
/// table's answers over other memory and one event making slots again.
const CHURN: usize = 10;

/// Title memory no bench reads, which the third bench's moves of the
/// memory table's answers reach.
const CHURNED: u64 = 0x7E5D_0000_0000;

/// Calls a list.
const PER_LIST: usize = 20;

/// Frames bound, the first warming what binding keeps.
const FRAMES: usize = 4;

/// Threads binding at once in the crowded frames.
const THREADS: usize = 8;

/// Materials the calls draw on.
pub(super) const MATERIALS: u32 = 64;

/// The records of a material's three tables: a constant view and seven
/// views, eight views, and a constant view with three views.
const TABLES: [u32; 3] = [8, 8, 4];

/// The records a material holds, its tables' together.
pub(super) const RECORDS: u32 = 20;

/// Title buffers to read.
const BUFFERS: u32 = 96;

/// Title buffers to write.
const WRITTEN: u32 = 8;

/// Title textures.
const TEXTURES: u32 = 64;

/// The bytes of a title buffer, and the room a texture takes.
pub(super) const PIECE: u64 = 64 << 10;

/// Slots of the shader-visible view heap the calls' tables are filled
/// into, as a ring.
pub(super) const RING: u32 = 1 << 16;

/// The view heap's root parameters: user constants, a constant view, a
/// table of one shader view and one of one unordered view.
const PROGRAM: &str = r#"
#define BENCH_ROOT "RootConstants(num32BitConstants=8, b0), CBV(b1), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0))"
[RootSignature(BENCH_ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {}
"#;

/// The bench's compute program with two root constant views more, for its
/// tables' constant buffers read as root constant views.
const PROGRAM_ROOTED: &str = r#"
#define BENCH_ROOT "RootConstants(num32BitConstants=8, b0), CBV(b1), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), CBV(b128, space=1), CBV(b129, space=1)"
[RootSignature(BENCH_ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {}
"#;

/// The table entries whose constant buffers a rooted bench program reads
/// as root constant views: the first of the first and of the third table.
const ROOTED: [(u8, u32); 2] = [(2, 0), (4, 0)];

/// Title memory and the objects in it: buffers to read, buffers to
/// write, textures, the materials' records in a heap the title copies
/// from and the ring of slots its calls' tables are filled into.
pub(super) struct Scene {
    /// The memory, kept alive while the objects lie in it.
    pub(super) _memory: Vec<u8>,
    /// Where the buffers to read start.
    pub(super) buffers: Vec<u64>,
    /// Where the buffers to write start.
    pub(super) written: Vec<u64>,
    /// Every object made, by address, to let go at the end.
    pub(super) objects: Vec<usize>,
    /// The heap of the materials' records, by address.
    pub(super) records: usize,
    /// The shader-visible heap the tables are filled into, by address.
    pub(super) ring: usize,
}

/// The title heap at `address`.
pub(super) fn heap_at<'a>(address: usize) -> &'a DescriptorHeap {
    unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance_mut(address)) }
}

/// A title view heap of `count` slots, shader visible when `visible`.
pub(super) fn view_heap(count: u32, visible: bool) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(count) << 32, u64::from(visible), 0, 0];
    let mut out = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// A title object of `description` at `address`.
pub(super) fn object_at(address: u64, description: &ResourceDescription) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const *description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// A buffer of [`PIECE`] bytes, written by shaders when `unordered`.
pub(super) fn buffer_description(unordered: bool) -> ResourceDescription {
    ResourceDescription {
        dimension: 1,
        width: PIECE,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        flags: if unordered { 4 } else { 0 },
        ..ResourceDescription::default()
    }
}

/// A 64 by 32 texture of eight-bit RGBA.
pub(super) fn texture_description() -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        ..ResourceDescription::default()
    }
}

/// The words of a raw view of a whole buffer of [`PIECE`] bytes, a shader
/// view's or, `unordered`, an unordered view's.
pub(super) fn raw_words(unordered: bool) -> [u32; 10] {
    let elements = u32::try_from(PIECE / 4).unwrap_or(0);
    if unordered {
        [39, 1, 0, 0, elements, 0, 0, 0, 1, 0]
    } else {
        [39, 1, 0x1688, 0, 0, 0, elements, 0, 1, 0]
    }
}

/// The title objects a material's records name: the buffers to read,
/// their addresses, the buffers to write and the textures; and whether its
/// tables name buffers where they would name textures, as tables of a
/// program that takes its textures from the heap by index hold buffers and
/// constants alone.
pub(super) struct Named<'a> {
    /// The buffers to read.
    pub(super) readable: &'a [*mut c_void],
    /// Where they start.
    pub(super) buffers: &'a [u64],
    /// The buffers to write.
    pub(super) writable: &'a [*mut c_void],
    /// The textures.
    pub(super) textures: &'a [*mut c_void],
    /// Whether buffers stand where textures would.
    pub(super) bindless: bool,
}

/// Writes the records of `material` into its twenty slots of `heap`, its
/// three tables in order, naming objects of `named`: a constant view on
/// 256 bytes, three textures, two buffers and two textures; four buffers
/// and four textures; a constant view off 256 bytes, two buffers and a
/// buffer written; buffers in the textures' places where `named` says the
/// tables hold none.
pub(super) fn write_material(heap: &DescriptorHeap, material: u32, named: &Named<'_>) {
    let base = material * RECORDS;
    let slot = |offset: u32| heap.handle(base + offset).unwrap_or(0);
    let pick = |objects: &[*mut c_void], index: u32| {
        objects[usize::try_from(index).unwrap_or(0) % objects.len()]
    };
    let (reading, writing) = (raw_words(false), raw_words(true));
    let read_buffer = |offset: u32, index: u32| unsafe {
        shader_resource(
            std::ptr::null_mut(),
            pick(named.readable, index),
            &raw const reading,
            slot(offset),
        );
    };
    let read_texture = |offset: u32, index: u32| {
        let (object, words) = if named.bindless {
            (pick(named.readable, index + 40), &raw const reading)
        } else {
            (pick(named.textures, index), std::ptr::null())
        };
        unsafe { shader_resource(std::ptr::null_mut(), object, words, slot(offset)) };
    };
    let constant_at = |offset: u32, address: u64, size: u32| {
        let words = [
            u32::try_from(address & 0xFFFF_FFFF).unwrap_or(0),
            u32::try_from(address >> 32).unwrap_or(0),
            size,
            0,
        ];
        unsafe { constant(std::ptr::null_mut(), &raw const words, slot(offset)) };
    };
    let start =
        |index: u32| named.buffers[usize::try_from(index).unwrap_or(0) % named.buffers.len()];
    constant_at(0, start(material) + 256 * u64::from(material % 64), 256);
    for offset in 1..4 {
        read_texture(offset, 3 * material + offset - 1);
    }
    read_buffer(4, material + 5);
    read_buffer(5, material + 6);
    read_texture(6, 3 * material + 7);
    read_texture(7, 3 * material + 8);
    for step in 0..4 {
        read_buffer(8 + step, material + 10 + step);
        read_texture(12 + step, material + 20 + step);
    }
    constant_at(
        16,
        start(material + 2) + 16 + 64 * u64::from(material % 8),
        64,
    );
    read_buffer(17, material + 30);
    read_buffer(18, material + 31);
    unsafe {
        unordered(
            std::ptr::null_mut(),
            pick(named.writable, material),
            std::ptr::null_mut(),
            &raw const writing,
            slot(19),
        );
    }
}

/// The objects of the scene in fresh title memory, and the materials'
/// records, each material's at its twenty slots, with a ring of [`RING`]
/// slots.
fn scene() -> Scene {
    scene_sized(RING, false)
}

/// [`scene`] with a ring of `slots` slots, its card side made with a staged
/// region for views read through lists when `staged`.
fn scene_sized(slots: u32, staged: bool) -> Scene {
    scene_shaped(slots, staged, false)
}

/// [`scene_sized`], the materials' tables holding buffers in the textures'
/// places when `bindless`.
pub(super) fn scene_shaped(slots: u32, staged: bool, bindless: bool) -> Scene {
    let pieces = u64::from(BUFFERS + WRITTEN + TEXTURES) + 1;
    let memory = vec![0_u8; usize::try_from(pieces * PIECE).unwrap_or(0)];
    let first = (memory.as_ptr().expose_provenance() as u64).next_multiple_of(PIECE);
    let at = |piece: u32| first + u64::from(piece) * PIECE;
    let buffers: Vec<u64> = (0..BUFFERS).map(at).collect();
    let written: Vec<u64> = (BUFFERS..BUFFERS + WRITTEN).map(at).collect();
    let readable: Vec<*mut c_void> = buffers
        .iter()
        .map(|&address| object_at(address, &buffer_description(false)))
        .collect();
    let writable: Vec<*mut c_void> = written
        .iter()
        .map(|&address| object_at(address, &buffer_description(true)))
        .collect();
    let textures: Vec<*mut c_void> = (BUFFERS + WRITTEN..BUFFERS + WRITTEN + TEXTURES)
        .map(|piece| object_at(at(piece), &texture_description()))
        .collect();
    let records = view_heap(MATERIALS * RECORDS, false);
    let heap = unsafe { Object::<DescriptorHeap>::state(records) };
    let named = Named {
        readable: &readable,
        buffers: &buffers,
        writable: &writable,
        textures: &textures,
        bindless,
    };
    for material in 0..MATERIALS {
        write_material(heap, material, &named);
    }
    let objects = [readable, writable, textures]
        .concat()
        .into_iter()
        .map(<*mut c_void>::expose_provenance)
        .collect();
    Scene {
        _memory: memory,
        buffers,
        written,
        objects,
        records: records.expose_provenance(),
        ring: ring_heap(slots, staged).expose_provenance(),
    }
}

/// A shader-visible ring of `slots` slots, its card side made with a staged
/// region when `staged`.
pub(super) fn ring_heap(slots: u32, staged: bool) -> *mut c_void {
    let ring = view_heap(slots, true);
    if staged {
        crate::descriptor::staged::TESTED.set(true);
        let card = unsafe { Object::<DescriptorHeap>::state(ring) }.card_side();
        crate::descriptor::staged::TESTED.set(false);
        assert!(card.is_some_and(|pc| pc.staged().is_some()));
    }
    ring
}

/// The entries of the table at root `slot` of `size` records, a constant
/// buffer first where `constant`, an unordered view last where `writes`.
fn entries(slot: u8, size: u32, constant: bool, writes: bool) -> Vec<Binding> {
    (0..size)
        .map(|entry| {
            let kind = match entry {
                0 if constant => ResourceKind::Cbv,
                last if writes && last + 1 == size => ResourceKind::Uav,
                _ => ResourceKind::Srv,
            };
            Binding {
                kind,
                root: RootKind::Table,
                table_offset: entry * 8,
                lower_bound: 0,
                stride: 32,
                descriptor_dwords: 8,
                user_data: 0,
                slot,
            }
        })
        .collect()
}

/// The bench's compute program on `host`, with its root signature, two
/// root constant views more where `rooted`.
fn program(host: &Host, rooted: bool) -> (ID3D12RootSignature, ID3D12PipelineState) {
    compiled_program(host, if rooted { PROGRAM_ROOTED } else { PROGRAM })
}

/// The root signature of the bench's programs reading their tables through
/// their records: sixteen user dwords, [`PROGRAM`]'s root views, the two
/// root constant views more where `rooted`, then the image of the view
/// heap, and the directory and the fault list where they read `buffers`.
pub(super) fn reading_root(rooted: bool, buffers: bool) -> String {
    let constants = if rooted {
        ", CBV(b128, space=1), CBV(b129, space=1)"
    } else {
        ""
    };
    let memory = if buffers {
        ", SRV(t254, space=1), UAV(u253, space=1)"
    } else {
        ""
    };
    format!(
        "RootConstants(num32BitConstants=16, b0), CBV(b1), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)){constants}, SRV(t246, space=1){memory}"
    )
}

/// The entries of a material's tables, by root slot and number, that name
/// textures where its tables hold them ([`write_material`]): three and two
/// of the first table, four of the second.
pub(super) const TEXTURE_ENTRIES: [(u8, u32); 9] = [
    (2, 1),
    (2, 2),
    (2, 3),
    (2, 6),
    (2, 7),
    (3, 4),
    (3, 5),
    (3, 6),
    (3, 7),
];

/// The compute program `source` on `host`, with the root signature it
/// names.
fn compiled_program(host: &Host, source: &str) -> (ID3D12RootSignature, ID3D12PipelineState) {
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

/// The bench's compute program as its translation would give it: eight
/// user dwords, the words `user_words` name, and, where `rooted`, the
/// constant buffers of [`ROOTED`] read as root constant views from
/// register [`TABLE_CBVS`].
fn bench_program(user_words: Vec<UserWord>, rooted: bool) -> HostProgram {
    HostProgram {
        kind: Kind::Compute,
        finished: Finished {
            container: Vec::new(),
            user_dwords: 8,
            samplers: 0,
            comparisons: 0,
            root_cbvs: if rooted {
                vec![TABLE_CBVS, TABLE_CBVS + 1]
            } else {
                Vec::new()
            },
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            structures: Vec::new(),
            copies: Vec::new(),
            wave_size: None,
            inexact: Vec::new(),
            ordered: Vec::new(),
        },
        user_words,
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
        listed: if rooted { ROOTED.to_vec() } else { Vec::new() },
        list_reads: None,
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        effects: None,
    }
}

/// A compute pipeline on `host` reading the tables `read` says of the
/// three, at root slots 2 to 4, their offsets in user dwords 4 to 6, or
/// with `lists` the places of their lists there, four constants from root
/// slot 0, a root constant view from slot 5 and one shader and one
/// unordered view, tabled, from slots 6 and 7.
pub(super) fn pipeline(host: &Host, read: [bool; 3], lists: bool) -> HostPipeline {
    pipeline_with(host, read, lists, false)
}

/// [`pipeline`], with the constant buffers of the first and the third
/// table read as root constant views where `rooted` and the tables are
/// read through lists, as a program translated with
/// `RAVANA_LISTS_BY_ADDRESS` on reads them.
pub(super) fn pipeline_with(
    host: &Host,
    read: [bool; 3],
    lists: bool,
    rooted: bool,
) -> HostPipeline {
    let rooted = rooted && lists && read[0] && read[2];
    let (root, made) = program(host, rooted);
    let mut resources = Vec::new();
    let mut user_words: Vec<UserWord> = (0..4)
        .map(|dword| UserWord {
            index: dword,
            slot: 0,
            kind: WordKind::Constants,
            dword,
        })
        .collect();
    for (table, (&size, &reads)) in TABLES.iter().zip(&read).enumerate() {
        if !reads {
            continue;
        }
        let place = u32::try_from(table).unwrap_or(0);
        let slot = 2 + u8::try_from(table).unwrap_or(0);
        resources.extend(entries(slot, size, table != 1, table == 2));
        user_words.push(UserWord {
            index: 4 + place,
            slot: u32::from(slot),
            kind: if lists {
                WordKind::Host(HostWord::TableList)
            } else {
                WordKind::Table
            },
            dword: 0,
        });
    }
    let view = |slot: u32, parameter: u32, tabled: bool| RootView {
        slot,
        parameter,
        tabled,
    };
    let program = bench_program(user_words, rooted);
    let plan = TablePlan::of(&resources, &program.views).given(&program.listed);
    let table_cbvs = (4..)
        .zip(&program.listed)
        .map(|(parameter, &entry)| TableCbv {
            entry,
            parameter,
            tabled: None,
        })
        .collect();
    let stage = StageBinding {
        shader: intern("compute", &[0xC5; 32]),
        plan,
        translation: Arc::new(Translation::held_whole(
            program,
            Stores {
                any: true,
                by_address: false,
            },
            [64, 1, 1],
            resources,
        )),
        roots: StageRoots {
            user: Some((0, 8)),
            cbvs: vec![view(5, 1, false)],
            srvs: vec![view(6, 2, true)],
            uavs: vec![view(7, 3, true)],
            structures: Vec::new(),
            copies: Vec::new(),
            ordered: None,
            table_cbvs,
        },
    };
    HostPipeline {
        compute: true,
        mesh: false,
        pipeline: made,
        root,
        stages: vec![stage],
        vertex_slots: 0,
        inputs: Vec::new(),
        rectangles: false,
        composite: false,
        movie: false,
        name: "bench".to_owned(),
        key: "bench".to_owned(),
        summary: String::new(),
        folded: OnceLock::new(),
        runs: Default::default(),
    }
}

/// [`pipeline_with`] reading all three tables through lists, as a program
/// translated to read through their records reads them: the textures of
/// `textures`, by root slot and number, through their records, and, where
/// it reads `buffers`, every other shader view of its tables too; the image
/// bound as a root view after its other parameters, and the directory and
/// the fault list with the buffers; sixteen user dwords, the copies' base,
/// the fed heap's start and bytes, the image's slots and each table's byte
/// in it among them; its constant buffers as root constant views where
/// `rooted`.
pub(super) fn pipeline_reading(
    host: &Host,
    rooted: bool,
    (buffers, textures): (bool, &[(u8, u32)]),
) -> HostPipeline {
    let mut made = pipeline_with(host, [true; 3], true, rooted);
    let rooted = made
        .stages
        .first()
        .is_some_and(|stage| !stage.roots.table_cbvs.is_empty());
    let source = format!(
        "#define BENCH_ROOT \"{}\"\n[RootSignature(BENCH_ROOT)]\n[numthreads(64, 1, 1)]\nvoid main(uint3 id : SV_DispatchThreadID) {{}}\n",
        reading_root(rooted, buffers)
    );
    let (root, pipeline) = compiled_program(host, &source);
    made.root = root;
    made.pipeline = pipeline;
    let stage = &mut made.stages[0];
    let resources = stage.translation.resources.clone();
    let reads: Vec<(u8, u32)> = resources
        .iter()
        .filter(|binding| binding.kind == ResourceKind::Srv)
        .map(|binding| (binding.slot, binding.table_offset / 8))
        .filter(|entry| buffers && !textures.contains(entry))
        .collect();
    let mut program = stage.translation.program.clone();
    let host_word = |index: u32, slot: u32, kind: HostWord| UserWord {
        index,
        slot,
        kind: WordKind::Host(kind),
        dword: 0,
    };
    program.user_words.extend([
        host_word(7, 0, HostWord::CopiesBase),
        host_word(8, 0, HostWord::FedStart),
        host_word(9, 0, HostWord::FedLength),
        host_word(10, 0, HostWord::ImageSlots),
        host_word(11, 2, HostWord::TableRecords),
        host_word(12, 3, HostWord::TableRecords),
        host_word(13, 4, HostWord::TableRecords),
    ]);
    program.finished.user_dwords = 16;
    program.finished.root_srvs.push(IMAGE_SLOT);
    if buffers {
        program.finished.root_srvs.push(DIRECTORY_SLOT);
        program.finished.root_uavs.push(FAULTS_SLOT);
    }
    program.record_reads = reads.clone();
    program.record_reads.sort_unstable();
    stage.translation = Arc::new(Translation::held_whole(
        program,
        stage.translation.stores,
        stage.translation.group,
        resources,
    ));
    stage.plan = std::mem::take(&mut stage.plan)
        .records(&reads)
        .images(textures);
    let own = if rooted { 6 } else { 4 };
    let view = |slot: u32, parameter: u32| RootView {
        slot,
        parameter,
        tabled: false,
    };
    stage.roots.user = Some((0, 16));
    stage.roots.srvs.push(view(IMAGE_SLOT, own));
    if buffers {
        stage.roots.srvs.push(view(DIRECTORY_SLOT, own + 1));
        stage.roots.uavs.push(view(FAULTS_SLOT, own + 2));
    }
    made
}

/// The materials of a frame's calls: runs of one to six calls of one
/// material, low materials picked more often, the same for every frame.
pub(super) fn materials() -> Vec<u32> {
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut picked = Vec::with_capacity(CALLS);
    while picked.len() < CALLS {
        let run = 1 + next() % 6;
        let (a, b) = (next() % u64::from(MATERIALS), next() % u64::from(MATERIALS));
        let material = u32::try_from(a * b / u64::from(MATERIALS)).unwrap_or(0);
        for _ in 0..run {
            picked.push(material);
        }
    }
    picked.truncate(CALLS);
    picked
}

/// The slots of a ring a bench fills its calls' tables into: the first and
/// how many.
pub(super) type Span = (u32, u32);

/// Fills the tables of call `call` of `material` into part `part` of
/// `parts` of the slots `span` of the ring of `scene` as the title does, by
/// copies of the material's records: the handles of its three tables.
pub(super) fn fill(
    scene: &Scene,
    (part, parts, span): (usize, usize, Span),
    call: usize,
    material: u32,
) -> [u64; 3] {
    let records = heap_at(scene.records);
    let ring = heap_at(scene.ring);
    let room = usize::try_from(span.1).unwrap_or(0) / parts;
    let records_each = usize::try_from(RECORDS).unwrap_or(1);
    let from = usize::try_from(span.0).unwrap_or(0);
    let place = from + part * room + call % (room / records_each) * records_each;
    let first = u32::try_from(place).unwrap_or(0);
    let mut handles = [0; 3];
    let mut offset = 0;
    for (table, &size) in TABLES.iter().enumerate() {
        let destination = ring.handle(first + offset).unwrap_or(0);
        let source = records.handle(material * RECORDS + offset).unwrap_or(0);
        unsafe { simple(std::ptr::null_mut(), size, destination, source, 0) };
        handles[table] = destination as u64;
        offset += size;
    }
    handles
}

/// The ways of binding a frame is bound with, each a switch of its own
/// that the bench turns on for its thread alone.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own the bench turns on for its thread"
)]
pub(super) struct Ways {
    /// Tables made afresh found again by their records alone,
    /// `RAVANA_TABLES_BY_RECORDS`.
    by_records: bool,
    /// Copies of title memory kept by the lists that found them,
    /// `RAVANA_FIND_MEMO`.
    find_memo: bool,
    /// Views made once per record and kept, `RAVANA_KEPT_VIEWS`.
    kept_views: bool,
    /// Records decoded with no lock, `RAVANA_VIEW_TABLE_UNLOCKED`.
    unlocked: bool,
    /// A record's view made readable once a list while nothing it rests
    /// on moved, `RAVANA_READY_ONCE`.
    ready_once: bool,
    /// Slots tables read marked taken with no lock, `RAVANA_TABLED_MARKS`.
    marks: bool,
    /// Tables made afresh kept across lists, `RAVANA_KEPT_TABLES`.
    kept_tables: bool,
    /// Main's newer ways: tables read through lists with staged views
    /// standing by region and named for mirrored slots whose card views
    /// show older records (`RAVANA_TABLE_LISTS`, `RAVANA_STAGED_BY_REGION`,
    /// `RAVANA_STAGED_MIRRORED`),
    /// records read once (`RAVANA_RECORDS_ONCE`), views readied by kind
    /// (`RAVANA_READY_BY_KIND`) and the memory table's answers kept by region
    /// (`RAVANA_ANSWERS_BY_REGION`).
    lists: bool,
    /// With main's newer ways, staged views looked up through their
    /// region's front first, with no lock.
    front: bool,
    /// With main's newer ways, views readied once standing on what they
    /// rest on alone, `RAVANA_READY_STANDS`.
    stands: bool,
    /// With main's newer ways, staged slots readied once a list from the
    /// views made into them, `RAVANA_STAGED_SEEN`.
    seen: bool,
    /// With main's newer ways, a table's list standing on the moves read
    /// before it was made and found by its records wherever the calls'
    /// tables were filled, `RAVANA_LISTS_BY_RECORDS`.
    lists_by_records: bool,
    /// A move of the memory table's answers over other memory and an event
    /// making slots again every [`CHURN`] calls, outside the time binding
    /// takes.
    churn: bool,
}

impl Ways {
    /// Every way on but the marks.
    const ALL: Self = Self {
        by_records: true,
        find_memo: true,
        kept_views: true,
        unlocked: true,
        ready_once: true,
        marks: false,
        kept_tables: false,
        lists: false,
        front: true,
        stands: true,
        seen: true,
        lists_by_records: true,
        churn: false,
    };

    /// No way on.
    pub(super) const NONE: Self = Self {
        by_records: false,
        find_memo: false,
        kept_views: false,
        unlocked: false,
        ready_once: false,
        marks: false,
        kept_tables: false,
        lists: false,
        front: true,
        stands: false,
        seen: false,
        lists_by_records: false,
        churn: false,
    };

    /// Every way main binds with: every way on but the marks and kept
    /// tables, and main's newer ways.
    pub(super) const MAIN: Self = Self {
        lists: true,
        ..Self::ALL
    };

    /// The ways the game binds with as its switches stand by default: main's,
    /// the slots tables read marked taken with no lock and tables made
    /// afresh kept across lists, `RAVANA_TABLED_MARKS` and
    /// `RAVANA_KEPT_TABLES` being on unless 0, and no view kept per record,
    /// `RAVANA_KEPT_VIEWS` being off unless 1.
    pub(super) const GAME: Self = Self {
        marks: true,
        kept_tables: true,
        kept_views: false,
        ..Self::MAIN
    };

    /// Turns the ways on for this thread, or off.
    pub(super) fn take(self) {
        crate::draw::tables::TESTED.set(self.by_records);
        crate::list::found::TESTED.set(self.find_memo);
        crate::descriptor::kept::TESTED.set(self.kept_views);
        crate::descriptor::table::LOCKED_TESTED.set(!self.unlocked);
        crate::draw::tables::READY_TESTED.set(self.ready_once);
        crate::draw::backlog::MARKS_TESTED.set(self.marks);
        crate::draw::kept_tables::TESTED.set(self.kept_tables);
        crate::descriptor::staged::TESTED.set(self.lists);
        crate::descriptor::staged::BY_REGION_TESTED.set(self.lists);
        crate::descriptor::staged::MIRRORED_TESTED.set(self.lists);
        crate::draw::tables::RECORDS_TESTED.set(self.lists);
        crate::draw::tables::KIND_TESTED.set(self.lists);
        crate::memory::table::BY_REGION_TESTED.set((self.lists, false));
        crate::descriptor::staged::FRONT_TESTED.set(self.front);
        crate::draw::tables::STANDS_TESTED.set(self.lists && self.stands);
        crate::draw::seen::TESTED.set((self.lists && self.seen, false));
        crate::draw::lists::TESTED.set((self.lists && self.lists_by_records, false));
        crate::draw::lists::SLOTS_TESTED
            .set(self.lists && crate::draw::lists::record_slots_switched());
    }

    /// What the ways are called on the bench's lines.
    pub(super) fn told(self) -> String {
        if self.lists {
            let mut told = String::from("as main binds");
            let apart = [
                (
                    self.marks && self.kept_tables && !self.kept_views,
                    ", as the game's switches stand",
                ),
                (!self.front, ", views looked up under their shards' locks"),
                (self.churn, ", memory and slots moving"),
                (!self.stands, ", readied views not standing alone"),
                (!self.seen, ", staged slots readied as their records"),
                (
                    !self.lists_by_records,
                    ", lists found again at their place alone",
                ),
            ];
            for (_, words) in apart.iter().filter(|(apart, _)| *apart) {
                told.push_str(words);
            }
            return told;
        }
        match (
            self.unlocked,
            self.by_records,
            self.find_memo,
            self.kept_views,
            self.ready_once,
            self.marks,
            self.kept_tables,
        ) {
            (false, false, false, false, false, false, false) => "as before",
            (true, false, false, false, false, false, false) => "records read unlocked",
            (true, true, false, false, false, false, false) => "and tables by records",
            (true, true, true, false, false, false, false) => "and copies kept",
            (true, true, true, true, false, false, false) => "and views kept",
            (true, true, true, true, true, false, false) => "every way on",
            (true, true, true, true, true, true, false) => "and slots marked",
            (true, true, true, true, true, true, true) => "and tables kept",
            _ => "some ways on",
        }
        .to_owned()
    }
}

/// The ways the bench binds with, one more on at each step.
const WAYS: [Ways; 8] = [
    Ways::NONE,
    Ways {
        unlocked: true,
        ..Ways::NONE
    },
    Ways {
        unlocked: true,
        by_records: true,
        ..Ways::NONE
    },
    Ways {
        unlocked: true,
        by_records: true,
        find_memo: true,
        ..Ways::NONE
    },
    Ways {
        ready_once: false,
        ..Ways::ALL
    },
    Ways::ALL,
    Ways {
        marks: true,
        ..Ways::ALL
    },
    Ways {
        marks: true,
        kept_tables: true,
        ..Ways::ALL
    },
];

/// Binds [`FRAMES`] frames of calls of `pipeline` over part `part` of
/// `parts` of the slots `span` of the ring of `scene` on `host`, with a
/// list of its own and the ways `ways`: the time binding took, each frame.
fn bind_part(
    host: &Host,
    scene: &Scene,
    (pipeline, ways): (&HostPipeline, Ways),
    (part, parts, span): (usize, usize, Span),
) -> Vec<Duration> {
    ways.take();
    let mut picked = materials();
    picked.rotate_left(part * 97 % CALLS);
    let mut list = HostList::fresh(host).unwrap();
    let mut state = DrawState {
        compute: vec![Root::None; 8],
        ..DrawState::default()
    };
    let heaps = [scene.ring, 0];
    let mut frames = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES {
        let mut spent = Duration::ZERO;
        for (call, &material) in picked.iter().enumerate() {
            let tables = fill(scene, (part, parts, span), frame * CALLS + call, material);
            let index = u32::try_from(call).unwrap_or(0);
            state.compute[0] = Root::Constants(vec![index, index ^ 0x55, material, 0]);
            for (place, handle) in tables.into_iter().enumerate() {
                state.compute[2 + place] = Root::Table(handle);
            }
            if ways.churn && call % CHURN == 0 {
                crate::memory::table::answers_moved_over(CHURNED, 0x40);
                crate::descriptor::pc::views_moved_elsewhere();
            }
            let buffer = |index: u32| scene.buffers[usize::try_from(index % BUFFERS).unwrap_or(0)];
            state.compute[5] = Root::View(buffer(material) + 512);
            state.compute[6] = Root::View(buffer(material + 1));
            state.compute[7] =
                Root::View(scene.written[usize::try_from(material % WRITTEN).unwrap_or(0)]);
            let began = Instant::now();
            let bound = bind_call(
                host,
                &mut list,
                (&state, heaps),
                pipeline,
                (Call::Dispatch, false, 0, 0, crate::draw::quad_mask::WHOLE),
            );
            spent += began.elapsed();
            assert!(bound, "call {call} of frame {frame} was not bound");
            unsafe { list.list().Dispatch(1, 1, 1) };
            if (call + 1) % PER_LIST == 0 {
                list.close().unwrap();
                list.reset().unwrap();
            }
        }
        frames.push(spent);
    }
    list.close().unwrap();
    Ways::NONE.take();
    frames
}

/// The microseconds a call took, `spent` binding `calls` calls.
fn per_call(spent: Duration, calls: usize) -> f64 {
    spent.as_secs_f64() * 1e6 / f64::from(u32::try_from(calls).unwrap_or(1))
}

/// Binds [`FRAMES`] frames of calls of `pipeline` over the slots `span` of
/// the ring of `scene` on `host` the ways `ways`: the microseconds a call
/// took to bind, each frame.
fn bind_frames(host: &Host, scene: &Scene, made: (&HostPipeline, Ways), span: Span) -> Vec<f64> {
    bind_part(host, scene, made, (0, 1, span))
        .into_iter()
        .map(|spent| per_call(spent, CALLS))
        .collect()
}

/// Binds [`FRAMES`] frames of calls of `pipeline` over the slots `span` of
/// the ring of `scene` on `host` the ways `ways` on [`THREADS`] threads at
/// once, each with its own list and part of the slots: the microseconds a
/// call took to bind on its thread, each frame, the threads' together.
fn bind_crowded(host: &Host, scene: &Scene, made: (&HostPipeline, Ways), span: Span) -> Vec<f64> {
    let parts: Vec<Vec<Duration>> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|part| {
                scope.spawn(move || {
                    ravana_watch::place_helper();
                    bind_part(host, scene, made, (part, THREADS, span))
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    (0..FRAMES)
        .map(|frame| {
            let spent = parts.iter().map(|part| part[frame]).sum();
            per_call(spent, CALLS * THREADS)
        })
        .collect()
}

/// The binder's parts' microseconds a call over `calls` calls since they
/// were last taken, with `RAVANA_THIN_COSTS=1`; none without it.
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's nanoseconds are far below 2^52"
)]
fn parts(calls: usize) -> Option<String> {
    let nanos = crate::draw::binder::take_parts();
    let fresh = crate::draw::run::take_fresh_parts();
    if nanos.iter().all(|&spent| spent == 0) {
        return None;
    }
    let calls = f64::from(u32::try_from(calls).unwrap_or(u32::MAX));
    let told: Vec<String> = crate::draw::binder::PART_NAMES
        .iter()
        .zip(nanos)
        .chain(crate::draw::run::FRESH_PART_NAMES.iter().zip(fresh))
        .map(|(name, spent)| format!("{name} {:.2}", spent as f64 / 1e3 / calls))
        .collect();
    Some(told.join(" "))
}

/// The line of the staged slots readied from the views made into them a
/// call, `readied` over `calls` calls, `name`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn tell_seen(name: &str, readied: u64, calls: usize) {
    let calls = f64::from(u32::try_from(calls).unwrap_or(u32::MAX));
    println!(
        "staged slots readied from their views, {name}: {:.2} a call",
        readied as f64 / calls
    );
}

/// The line of `frames`' microseconds a call, `name`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn tell(name: &str, frames: &[f64], calls: usize) {
    let told: Vec<String> = frames.iter().map(|us| format!("{us:.2}")).collect();
    println!(
        "binding, {name}: {} us a call, frame by frame",
        told.join(" ")
    );
    if let Some(parts) = parts(calls) {
        println!("binder parts, {name}: {parts} us a call");
    }
}

/// The bench: microseconds a call takes to bind, frame by frame, with all
/// three tables, the mirrored table alone, the fresh tables alone and
/// none, as before and with every way on, on one thread and then on
/// [`THREADS`] threads at once.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
fn binds_frames_of_dispatches() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let scene = scene();
    for ways in WAYS {
        for (name, read) in [
            ("all three tables", [true; 3]),
            ("the mirrored table", [false, true, false]),
            ("the fresh tables", [true, false, true]),
            ("no tables", [false; 3]),
        ] {
            let made = pipeline(host, read, false);
            let _ = crate::draw::binder::take_parts();
            let _ = crate::draw::run::take_fresh_parts();
            tell(
                &format!("{name}, {}", ways.told()),
                &bind_frames(host, &scene, (&made, ways), (0, RING)),
                CALLS * FRAMES,
            );
        }
    }
    for ways in WAYS {
        for (name, read) in [
            ("all three tables", [true; 3]),
            ("the mirrored table", [false, true, false]),
            ("the fresh tables", [true, false, true]),
            ("no tables", [false; 3]),
        ] {
            let made = pipeline(host, read, false);
            let told = format!("{name} on {THREADS} threads, {}", ways.told());
            let _ = crate::draw::binder::take_parts();
            let _ = crate::draw::run::take_fresh_parts();
            tell(
                &told,
                &bind_crowded(host, &scene, (&made, ways), (0, RING)),
                CALLS * FRAMES * THREADS,
            );
        }
    }
    forget_heap(heap_at(scene.ring));
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>;
    assert_eq!(unsafe { release::<DescriptorHeap>(pointer(scene.ring)) }, 0);
    assert_eq!(
        unsafe { release::<DescriptorHeap>(pointer(scene.records)) },
        0
    );
    for &made in &scene.objects {
        assert_eq!(unsafe { release::<Resource>(pointer(made)) }, 0);
    }
}

/// The bench of main's way: microseconds a call takes to bind its three
/// tables through lists, frame by frame, over a ring as large as the card's
/// view heap, the tables filled in its mirrored slots and then past them,
/// with lists found by their records, with lists found at their place
/// alone and with views looked up under their shards' locks, each twice, on
/// one thread and then on [`THREADS`] threads at once.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
fn binds_frames_through_lists() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let slots = host.views().views;
    let scene = scene_sized(slots, true);
    let mirrored = heap_at(scene.ring)
        .card_ref()
        .map_or(slots, |pc| pc.sizing().mirrored);
    let made = pipeline(host, [true; 3], true);
    let spans = [
        ("in the mirrored slots", (0, RING.min(mirrored))),
        (
            "past the mirrored slots",
            (mirrored, RING.min(slots - mirrored)),
        ),
    ];
    let unfronted = Ways {
        front: false,
        ..Ways::MAIN
    };
    let placed = Ways {
        lists_by_records: false,
        ..Ways::MAIN
    };
    for (crowded, ways) in [false, true].into_iter().flat_map(|crowded| {
        [
            (crowded, Ways::MAIN),
            (crowded, placed),
            (crowded, unfronted),
            (crowded, Ways::MAIN),
            (crowded, placed),
            (crowded, unfronted),
        ]
    }) {
        for (name, span) in spans {
            if span.1 < RECORDS * u32::try_from(THREADS).unwrap_or(1) {
                continue;
            }
            let _ = crate::draw::binder::take_parts();
            let _ = crate::draw::run::take_fresh_parts();
            if crowded {
                tell(
                    &format!(
                        "all three tables {name} on {THREADS} threads, {}",
                        ways.told()
                    ),
                    &bind_crowded(host, &scene, (&made, ways), span),
                    CALLS * FRAMES * THREADS,
                );
            } else {
                tell(
                    &format!("all three tables {name}, {}", ways.told()),
                    &bind_frames(host, &scene, (&made, ways), span),
                    CALLS * FRAMES,
                );
            }
        }
    }
    forget_heap(heap_at(scene.ring));
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>;
    assert_eq!(unsafe { release::<DescriptorHeap>(pointer(scene.ring)) }, 0);
    assert_eq!(
        unsafe { release::<DescriptorHeap>(pointer(scene.records)) },
        0
    );
    for &made in &scene.objects {
        assert_eq!(unsafe { release::<Resource>(pointer(made)) }, 0);
    }
}

/// The bench of main's way over tables of buffers and constants alone, as
/// the game's tables hold, its programs taking textures from the heap by
/// index: microseconds a call takes to bind its three tables through lists,
/// frame by frame, over a ring as large as the card's view heap, the tables
/// filled in its mirrored slots and then past them, with lists found by
/// their records and with lists found at their place alone, each three
/// times, on one thread and then on [`THREADS`] threads at once.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
fn binds_buffer_tables_through_lists() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let slots = host.views().views;
    let scene = scene_shaped(slots, true, true);
    let mirrored = heap_at(scene.ring)
        .card_ref()
        .map_or(slots, |pc| pc.sizing().mirrored);
    let made = pipeline(host, [true; 3], true);
    let spans = [
        ("in the mirrored slots", (0, RING.min(mirrored))),
        (
            "past the mirrored slots",
            (mirrored, RING.min(slots - mirrored)),
        ),
    ];
    let placed = Ways {
        lists_by_records: false,
        ..Ways::MAIN
    };
    for crowded in [false, true] {
        for ways in [Ways::MAIN, placed].repeat(3) {
            for (name, span) in spans {
                if span.1 < RECORDS * u32::try_from(THREADS).unwrap_or(1) {
                    continue;
                }
                let _ = crate::draw::binder::take_parts();
                let _ = crate::draw::run::take_fresh_parts();
                let told = format!("buffer tables {name}, {}", ways.told());
                if crowded {
                    tell(
                        &format!("{told} on {THREADS} threads"),
                        &bind_crowded(host, &scene, (&made, ways), span),
                        CALLS * FRAMES * THREADS,
                    );
                } else {
                    tell(
                        &told,
                        &bind_frames(host, &scene, (&made, ways), span),
                        CALLS * FRAMES,
                    );
                }
            }
        }
    }
    forget_heap(heap_at(scene.ring));
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>;
    assert_eq!(unsafe { release::<DescriptorHeap>(pointer(scene.ring)) }, 0);
    assert_eq!(
        unsafe { release::<DescriptorHeap>(pointer(scene.records)) },
        0
    );
    for &made in &scene.objects {
        assert_eq!(unsafe { release::<Resource>(pointer(made)) }, 0);
    }
}

/// The bench of main's way while memory and slots move: microseconds a call
/// takes to bind its three tables through lists, frame by frame, over a
/// ring as large as the card's view heap, the tables filled past its
/// mirrored slots, while a move of the memory table's answers over other
/// memory and an event making slots again come every [`CHURN`] calls, with
/// views readied once standing on what they rest on alone, staged slots
/// readied once a list from their views and lists found by their records
/// while the moves they stand on stand; then without the last, without the
/// last two and with none of the three, on one thread and then on
/// [`THREADS`] threads at once.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
fn binds_through_lists_while_memory_and_slots_move() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    ravana_watch::place_helper();
    let slots = host.views().views;
    let scene = scene_sized(slots, true);
    let mirrored = heap_at(scene.ring)
        .card_ref()
        .map_or(slots, |pc| pc.sizing().mirrored);
    let made = pipeline(host, [true; 3], true);
    let span = (mirrored, RING.min(slots - mirrored));
    let moving = Ways {
        churn: true,
        ..Ways::MAIN
    };
    let alone = [
        moving,
        Ways {
            lists_by_records: false,
            ..moving
        },
        Ways {
            lists_by_records: false,
            seen: false,
            ..moving
        },
        Ways {
            lists_by_records: false,
            stands: false,
            seen: false,
            ..moving
        },
    ];
    for crowded in [false, true] {
        for ways in alone.into_iter().chain(alone) {
            if span.1 < RECORDS * u32::try_from(THREADS).unwrap_or(1) {
                continue;
            }
            let _ = crate::draw::binder::take_parts();
            let _ = crate::draw::run::take_fresh_parts();
            if crowded {
                tell(
                    &format!("all three tables on {THREADS} threads, {}", ways.told()),
                    &bind_crowded(host, &scene, (&made, ways), span),
                    CALLS * FRAMES * THREADS,
                );
            } else {
                crate::draw::seen::COUNTED_TESTED.set([0; 3]);
                let name = format!("all three tables, {}", ways.told());
                tell(
                    &name,
                    &bind_frames(host, &scene, (&made, ways), span),
                    CALLS * FRAMES,
                );
                let counted = crate::draw::seen::COUNTED_TESTED.get();
                tell_seen(&name, counted[crate::draw::seen::READIED], CALLS * FRAMES);
            }
        }
    }
    forget_heap(heap_at(scene.ring));
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>;
    assert_eq!(unsafe { release::<DescriptorHeap>(pointer(scene.ring)) }, 0);
    assert_eq!(
        unsafe { release::<DescriptorHeap>(pointer(scene.records)) },
        0
    );
    for &made in &scene.objects {
        assert_eq!(unsafe { release::<Resource>(pointer(made)) }, 0);
    }
}
