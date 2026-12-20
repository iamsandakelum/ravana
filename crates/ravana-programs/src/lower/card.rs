//! What the lowering's card tests share: compute programs reading four
//! root constants and a root view, lowered tidied and untidied and taken
//! by the validator, and run once over a buffer on WARP and on the card;
//! and lane programs, in which every lane of one wave loads four dwords,
//! runs a body and stores what it wrote.

use ravana_d3d::probe::device_capabilities;
use ravana_d3d::{
    Buffer, BufferView, ComputeProgram, DescriptorHeap, Gpu, MemoryKind, RootParameter as Root,
    RootView, SamplerHeap, SamplerState, StaticSampler as HostSampler, TexelFormat, Texture,
    TextureView, Timestamps, TopLevel,
};

use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, LowerOutput, Refusal, lower_program};
use crate::dxil::tests::signed;
use crate::emit::binding::ROOT_SPACE;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::samplers::StaticSampler;
use crate::emit::switches::Optimisation;
use crate::encode::{LITERAL, code, int, mubuf, sop1, sop2, sopp, vgpr, vop1, vop2, vopc};
use crate::native::{
    self, Binding, Dispatch, ResourceKind, RootKind, RootParameter, Stage, StageIo,
};
use crate::prepare::prepare;

/// The root parameter slot of the root view.
pub(super) const SLOT: u8 = 1;

/// The user-data dword the root view's address starts at.
pub(super) const VIEW_WORD: u8 = 4;

/// The first of the SGPRs a program builds its descriptor in.
pub(super) const DESCRIPTOR: u32 = 8;

/// The inline constant -1.
pub(super) const MINUS_ONE: u32 = 193;

/// Dword 3 of the descriptors the programs build.
const KIND: u32 = 0x1101_4FAC;

/// The VGPRs a program has.
const VGPRS: u16 = 24;

/// The threads of the one group a lane program runs, one wave.
pub(super) const LANES: u32 = 32;

/// How lane programs read the root view.
pub(super) const UAV_VIEW: Reading = Some((ResourceKind::Uav, 1));

/// The VGPR holding a lane's byte offset into the buffer.
const OFFSET: u32 = 1;

/// The first of the four VGPRs a lane's dwords are put in.
pub(super) const LOADED: u32 = 2;

/// The first of the four VGPRs a body writes, each first given the lane's
/// fourth dword.
pub(super) const STORED: u32 = 6;

/// The bytes of a block of the buffer: the lanes' dwords, then each block
/// of dwords stored.
const BLOCK: u32 = 512;

/// The bytes of a further root view's buffer at least: a constant buffer's
/// whole declared size, so no read through it leaves the buffer.
const EXTRA_BYTES: usize = 65_536;

/// The root constants a program is given: the layout's own words and the
/// host's words past them.
pub(super) const USER_WORDS: u32 = 16;

/// The bytes of a heap view's buffer at least: a constant buffer view's
/// smallest size.
pub(crate) const VIEW_BYTES: usize = 256;

/// A view the host's heap holds for a program: its slot, whether it is
/// for writing, and what it sees.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeapView<'a> {
    /// Its slot in the heap.
    pub(crate) slot: u32,
    /// Whether it is for writing.
    pub(crate) writable: bool,
    /// What it sees.
    pub(crate) held: Held<'a>,
}

/// What a heap view sees.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Held<'a> {
    /// A buffer of these dwords, seen as the view says.
    Buffer(BufferView, &'a [u32]),
    /// A texture of this format and width, height and layers, its first
    /// level these texels, seen as the view says.
    Texture(TexelFormat, [u32; 3], TextureView, &'a [u8]),
    /// A texture of this format and first level's width, height and
    /// layers, its levels these texels, seen as the view says.
    Levels(TexelFormat, [u32; 3], TextureView, &'a [Vec<u8>]),
    /// No texture: a 2D view for reading of nothing, which reads zero and
    /// has no size.
    Nothing,
}

/// What a lane program is bound to besides its root constants and its
/// own root view: further root views, the views of the host's heap, and
/// the host's stride table.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bound<'a> {
    /// Further root views.
    pub(super) extras: &'a [Extra<'a>],
    /// The views of the host's heap.
    pub(super) views: &'a [HeapView<'a>],
    /// The stride table's dwords, bound as root SRV 255.
    pub(super) strides: Option<&'a [u32]>,
    /// The tables' lists' dwords, bound as root SRV
    /// [`crate::emit::binding::LISTS_SLOT`].
    pub(super) lists: Option<&'a [u32]>,
    /// The samplers of the host's sampler heap, by slot.
    pub(super) samplers: &'a [SamplerState],
    /// The title memory the program reaches by address.
    pub(super) reached: Option<Reached<'a>>,
    /// The image of the title's view heap, its dwords, bound as root SRV
    /// [`crate::emit::binding::IMAGE_SLOT`].
    pub(super) image: Option<&'a [u32]>,
    /// The groups dispatched along X; 0 for one.
    pub(super) groups: u32,
    /// The groups dispatched along Y; 0 for one.
    pub(super) rows: u32,
    /// The top level the program's ray queries trace, bound as a root SRV
    /// at each of these registers of the root views' space.
    pub(super) traced: Option<(&'a TopLevel, &'a [u32])>,
}

/// What the host binds for title memory a program reaches by address: the
/// memory directory's dwords, two a page, bound as root SRV 254, and a
/// fault list of `faults` dwords, bound as root UAV 253.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reached<'a> {
    /// The directory's dwords.
    pub(super) directory: &'a [u32],
    /// The fault list's dwords.
    pub(super) faults: usize,
}

/// The root SRV slot of the memory directory.
const DIRECTORY: u32 = 254;

/// The root UAV slot of the fault list.
const FAULTS: u32 = 253;

/// The root SRV slot of the host's stride table.
const STRIDES: u32 = 255;

/// The root SRV slot of the host's stride table for the views tables hold,
/// bound to the same table.
const TABLE_STRIDES: u32 = 252;

/// What a heap view's resource is.
pub(crate) enum Resource {
    /// A buffer.
    Buffer(Buffer),
    /// A texture.
    Texture(Texture),
    /// None, for a view of nothing.
    Nothing,
}

/// The dwords of such a block.
const BLOCK_DWORDS: usize = 128;

/// How a program reads its root view, as its binding says: the kind and
/// the stride; none without a binding.
pub(super) type Reading = Option<(ResourceKind, u32)>;

/// A root view a program reads besides its own: its kind, its root
/// parameter's slot and user-data dword, and the dwords of the buffer the
/// host binds to it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Extra<'a> {
    /// What the program does with it.
    pub(super) kind: ResourceKind,
    /// Its root parameter's slot.
    pub(super) slot: u8,
    /// The user-data dword its address starts at.
    pub(super) user_data: u8,
    /// The dwords of its buffer.
    pub(super) dwords: &'a [u32],
}

/// How a program builds its descriptor around the root view's address.
#[derive(Debug, Clone, Copy)]
pub(super) enum Around {
    /// At the address.
    Plain,
    /// At the address a mesh program finds in s12 and s13, its user data
    /// starting at s8.
    Mesh,
    /// At the address plus a constant.
    Constant(u32),
    /// At the address plus root constant 2.
    Computed,
}

/// The words building a descriptor in s8 to s11 around the root view's
/// address in s4 and s5, or a mesh program's in s12 and s13, as `around`
/// says.
pub(super) fn descriptor(around: Around) -> Vec<u32> {
    let mut words = match around {
        Around::Plain => vec![
            sop1("s_mov_b32", DESCRIPTOR, 4),
            sop1("s_mov_b32", DESCRIPTOR + 1, 5),
        ],
        Around::Mesh => vec![
            sop1("s_mov_b32", DESCRIPTOR, 12),
            sop1("s_mov_b32", DESCRIPTOR + 1, 13),
        ],
        Around::Constant(offset) => vec![
            sop2("s_add_u32", DESCRIPTOR, 4, LITERAL),
            offset,
            sop2("s_addc_u32", DESCRIPTOR + 1, 5, int(0)),
        ],
        Around::Computed => vec![
            sop2("s_add_u32", DESCRIPTOR, 4, 2),
            sop2("s_addc_u32", DESCRIPTOR + 1, 5, int(0)),
        ],
    };
    words.extend([
        sop1("s_mov_b32", DESCRIPTOR + 2, MINUS_ONE),
        sop1("s_mov_b32", DESCRIPTOR + 3, LITERAL),
        KIND,
    ]);
    words
}

/// The root parameter of `kind` at user data `user_data`, `dwords` long,
/// in `slot`.
pub(super) const fn parameter(
    kind: RootKind,
    user_data: u8,
    dwords: u32,
    slot: u8,
) -> RootParameter {
    RootParameter {
        kind,
        table_offset: 0,
        dwords,
        base_register: 0,
        user_data,
        slot,
    }
}

/// A compute program of `threads` threads a group running `words`, with
/// four dwords of root constants in s0 to s3 and a root view's address in
/// s4 and s5, read as `binding` says: a kind and a stride.
pub(super) fn viewing(words: &[u32], binding: Reading, threads: u32) -> native::Program {
    viewing_with(words, binding, threads, &[])
}

/// As [`viewing`], with the root views `extras` besides, each address in
/// the SGPRs of its user data.
pub(super) fn viewing_with(
    words: &[u32],
    binding: Reading,
    threads: u32,
    extras: &[Extra<'_>],
) -> native::Program {
    let mut program = native::Program {
        stage: Stage::Cs,
        wave64: false,
        vgprs: VGPRS,
        sgprs: 106,
        lds_bytes: 0,
        layout: vec![
            parameter(RootKind::Constants, 0, 4, 0),
            parameter(RootKind::Descriptor, VIEW_WORD, 2, SLOT),
        ],
        bindings: binding
            .map(|(kind, stride)| Binding {
                kind,
                root: RootKind::Descriptor,
                table_offset: 0,
                lower_bound: 0,
                stride,
                descriptor_dwords: 4,
                user_data: VIEW_WORD,
                slot: SLOT,
            })
            .into_iter()
            .collect(),
        io: StageIo::Compute(Dispatch {
            rsrc2: 6 << 1,
            threads: [threads, 1, 1],
        }),
        code: code(words),
    };
    let mut sgprs = 6;
    for extra in extras {
        program.layout.push(parameter(
            RootKind::Descriptor,
            extra.user_data,
            2,
            extra.slot,
        ));
        program.bindings.push(Binding {
            kind: extra.kind,
            root: RootKind::Descriptor,
            table_offset: 0,
            lower_bound: 0,
            stride: 1,
            descriptor_dwords: 4,
            user_data: extra.user_data,
            slot: extra.slot,
        });
        sgprs = sgprs.max(u32::from(extra.user_data) + 2);
    }
    program.io = StageIo::Compute(Dispatch {
        rsrc2: sgprs << 1,
        threads: [threads, 1, 1],
    });
    program
}

/// The user-data dword a table's start, or a heap's, is in: s6.
pub(super) const TABLE_WORD: u8 = 6;

/// The root parameter slot of the table or heap.
pub(super) const TABLE_SLOT: u8 = 2;

/// An entry of the table a program reads: its kind, the table's dword it
/// starts at, and the bytes of its elements.
pub(super) type Entry = (ResourceKind, u32, u32);

/// A compute program of one wave running `words`, reading its lanes' root
/// view as [`viewing`]'s do, and a table of `entries` at user dword 6, or
/// the view heap there when `heap`.
pub(super) fn table_program(words: &[u32], entries: &[Entry], heap: bool) -> native::Program {
    let mut program = viewing(words, UAV_VIEW, LANES);
    let kind = if heap {
        RootKind::ResourceHeap
    } else {
        RootKind::Table
    };
    program
        .layout
        .push(parameter(kind, TABLE_WORD, 1, TABLE_SLOT));
    program
        .bindings
        .extend(entries.iter().map(|&(kind, table_offset, stride)| Binding {
            kind,
            root: RootKind::Table,
            table_offset,
            lower_bound: 0,
            stride,
            descriptor_dwords: 4,
            user_data: TABLE_WORD,
            slot: TABLE_SLOT,
        }));
    program.io = StageIo::Compute(Dispatch {
        rsrc2: 7 << 1,
        threads: [LANES, 1, 1],
    });
    program
}

/// `native` lowered with every clean-up pass on, or with none when
/// `untidied`.
pub(super) fn lowered(native: &native::Program, untidied: bool) -> Result<LowerOutput, Refusal> {
    lowered_for(native, untidied, HostFacts::default())
}

/// `native` lowered for `host`, with every clean-up pass on or with none
/// when `untidied`.
pub(super) fn lowered_for(
    native: &native::Program,
    untidied: bool,
    host: HostFacts,
) -> Result<LowerOutput, Refusal> {
    lowered_with(native, untidied, host, LowerSwitches::default())
}

/// `native` lowered for `host` with `switches`, or with no clean-up pass
/// when `untidied`.
pub(super) fn lowered_with(
    native: &native::Program,
    untidied: bool,
    host: HostFacts,
    switches: LowerSwitches,
) -> Result<LowerOutput, Refusal> {
    lowered_as(native, untidied, (host, switches), 0)
}

/// `native` lowered as the program of key `program` for the host facts
/// and switches `told`, or with no clean-up pass when `untidied`.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "the tests build the facts and switches in place for each call"
)]
pub(super) fn lowered_as(
    native: &native::Program,
    untidied: bool,
    told: (HostFacts, LowerSwitches),
    program: u64,
) -> Result<LowerOutput, Refusal> {
    lowered_in(native, untidied, told, (program, LowerModes::default()))
}

/// As [`lowered_as`], in the lowering modes `modes`.
pub(super) fn lowered_in(
    native: &native::Program,
    untidied: bool,
    (host, mut switches): (HostFacts, LowerSwitches),
    (program, modes): (u64, LowerModes),
) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    if untidied {
        switches.optimisation = Optimisation::parse(Some("0"));
    }
    lower_program(&LowerInput {
        program,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host,
        switches,
        modes,
    })
}

/// `native` lowered tidied and untidied, each program as the validator
/// takes it; the tidied one.
pub(super) fn validated(native: &native::Program) -> LowerOutput {
    validated_for(native, HostFacts::default())
}

/// `native` lowered for `host` tidied and untidied, each program as the
/// validator takes it; the tidied one.
pub(super) fn validated_for(native: &native::Program, host: HostFacts) -> LowerOutput {
    validated_with(native, host, LowerSwitches::default())
}

/// `native` lowered for `host` with `switches`, tidied and untidied, each
/// program as the validator takes it; the tidied one.
pub(super) fn validated_with(
    native: &native::Program,
    host: HostFacts,
    switches: LowerSwitches,
) -> LowerOutput {
    validated_as(native, (host, switches), 0)
}

/// `native` lowered as the program of key `program` for the host facts
/// and switches `told`, tidied and untidied, each program as the validator
/// takes it; the tidied one.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "the tests build the facts and switches in place for each call"
)]
pub(super) fn validated_as(
    native: &native::Program,
    told: (HostFacts, LowerSwitches),
    program: u64,
) -> LowerOutput {
    let raw = lowered_as(native, true, told, program).unwrap();
    assert_eq!(signed(&raw.finished.container), raw.finished.container);
    let tidied = lowered_as(native, false, told, program).unwrap();
    assert_eq!(
        signed(&tidied.finished.container),
        tidied.finished.container
    );
    tidied
}

/// `native` lowered for the host facts and switches `told` in the
/// lowering modes `modes`, tidied and untidied, each program as the
/// validator takes it; the tidied one.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "the tests build the facts and switches in place for each call"
)]
pub(super) fn validated_in(
    native: &native::Program,
    told: (HostFacts, LowerSwitches),
    modes: LowerModes,
) -> LowerOutput {
    let raw = lowered_in(native, true, told, (0, modes)).unwrap();
    assert_eq!(signed(&raw.finished.container), raw.finished.container);
    let tidied = lowered_in(native, false, told, (0, modes)).unwrap();
    assert_eq!(
        signed(&tidied.finished.container),
        tidied.finished.container
    );
    tidied
}

/// WARP, and the card when there is one.
pub(crate) fn gpus() -> Vec<Gpu> {
    [Gpu::warp(), Gpu::new()].into_iter().flatten().collect()
}

/// Those of WARP and the card whose waves can have `lanes` lanes: the card
/// for 32, as WARP's waves have 4.
pub(crate) fn gpus_of_wave(lanes: u32) -> Vec<Gpu> {
    gpus()
        .into_iter()
        .filter(|gpu| {
            let capabilities = device_capabilities(gpu.device());
            (capabilities.wave_lanes_min..=capabilities.wave_lanes_max).contains(&lanes)
        })
        .collect()
}

/// The buffer's dwords after one group of `output`'s program runs on
/// `gpu` with `user_data` as its root constants and a buffer of `start`'s
/// dwords as its root view.
pub(super) fn ran(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32; 8],
    start: &[u32],
) -> Vec<u32> {
    let program = program_on(gpu, output, Bound::default());
    run(gpu, &program, user_data, start, Bound::default()).0
}

/// `output`'s program made on `gpu`, its root constants, the root view, the
/// root views `bound` names and the stride table when it has one its
/// parameters and its immediate samplers static ones, indexing the heaps
/// when they hold views or samplers.
fn program_on(gpu: &Gpu, output: &LowerOutput, bound: Bound<'_>) -> ComputeProgram {
    let Bound {
        extras,
        views,
        strides,
        lists,
        samplers,
        reached,
        image,
        groups: _,
        rows: _,
        traced,
    } = bound;
    let mut parameters = vec![
        Root::Constants {
            register: 0,
            count: USER_WORDS,
        },
        Root::View {
            kind: RootView::Uav,
            register: u32::from(SLOT),
            space: ROOT_SPACE,
        },
    ];
    parameters.extend(extras.iter().map(|extra| Root::View {
        kind: root_view(extra.kind),
        register: u32::from(extra.slot),
        space: ROOT_SPACE,
    }));
    if strides.is_some() {
        parameters.extend([STRIDES, TABLE_STRIDES].map(|register| Root::View {
            kind: RootView::Srv,
            register,
            space: ROOT_SPACE,
        }));
    }
    if reached.is_some() {
        parameters.extend([(RootView::Srv, DIRECTORY), (RootView::Uav, FAULTS)].map(
            |(kind, register)| Root::View {
                kind,
                register,
                space: ROOT_SPACE,
            },
        ));
    }
    if lists.is_some() {
        parameters.push(Root::View {
            kind: RootView::Srv,
            register: crate::emit::binding::LISTS_SLOT,
            space: ROOT_SPACE,
        });
    }
    if image.is_some() {
        parameters.push(Root::View {
            kind: RootView::Srv,
            register: crate::emit::binding::IMAGE_SLOT,
            space: ROOT_SPACE,
        });
    }
    if let Some((_, registers)) = traced {
        parameters.extend(registers.iter().map(|&register| Root::View {
            kind: RootView::Srv,
            register,
            space: ROOT_SPACE,
        }));
    }
    ComputeProgram::from_dxil_sampled(
        gpu,
        &signed(&output.finished.container),
        &parameters,
        &static_samplers(output),
        !views.is_empty() || !samplers.is_empty(),
    )
    .unwrap()
}

/// The static samplers of `output`'s immediate samplers, by slot, as a
/// host without anisotropic filters of a point mip filter takes them.
fn static_samplers(output: &LowerOutput) -> Vec<HostSampler> {
    (0..)
        .zip(&output.samplers)
        .map(|(register, &words)| {
            let comparison = (output.finished.comparisons >> register) & 1 == 1;
            let sampler = StaticSampler::decode(words, comparison).for_host(false);
            HostSampler {
                register,
                filter: sampler.filter,
                address: sampler.address,
                mip_lod_bias: sampler.mip_lod_bias,
                max_anisotropy: sampler.max_anisotropy,
                comparison: sampler.comparison,
                border: sampler.border,
                min_lod: sampler.min_lod,
                max_lod: sampler.max_lod,
            }
        })
        .collect()
}

/// The host's kind of root view for a view of `kind`.
const fn root_view(kind: ResourceKind) -> RootView {
    match kind {
        ResourceKind::Cbv => RootView::Cbv,
        ResourceKind::Srv => RootView::Srv,
        _ => RootView::Uav,
    }
}

/// A buffer holding `dwords`, at least `least` bytes, on `gpu`.
pub(crate) fn filled(gpu: &Gpu, dwords: &[u32], least: usize) -> Buffer {
    let mut bytes: Vec<u8> = dwords
        .iter()
        .flat_map(|dword| dword.to_le_bytes())
        .collect();
    bytes.resize(bytes.len().max(least), 0);
    let size = u64::try_from(bytes.len()).unwrap();
    let buffer = Buffer::committed(gpu, MemoryKind::System, size, true).unwrap();
    assert!(buffer.write(0, &bytes));
    buffer
}

/// The view heap on `gpu` of `views`, each made over its resource of
/// `viewed`, a slot past the highest; of one slot where there are none but
/// `samplers` are bound; none without either.
fn view_heap(
    gpu: &Gpu,
    (views, viewed): (&[HeapView<'_>], &[Resource]),
    samplers: bool,
) -> Option<DescriptorHeap> {
    let slots = views.iter().map(|view| view.slot + 1).max();
    let slots = slots.or_else(|| samplers.then_some(1));
    slots.map(|count| {
        let heap = DescriptorHeap::new(gpu, count).unwrap();
        for (view, resource) in views.iter().zip(viewed) {
            match (view.held, resource) {
                (Held::Buffer(seen, _), Resource::Buffer(buffer)) => heap
                    .buffer_view(gpu, view.slot, buffer, seen, view.writable)
                    .unwrap(),
                (
                    Held::Texture(_, _, seen, _) | Held::Levels(_, _, seen, _),
                    Resource::Texture(texture),
                ) => heap
                    .texture_view(gpu, view.slot, texture, seen, view.writable)
                    .unwrap(),
                (Held::Nothing, Resource::Nothing) => {
                    heap.null_texture_view(gpu, view.slot).unwrap();
                }
                _ => unreachable!("each view holds what it was made of"),
            }
        }
        heap
    })
}

/// The buffer's dwords after one group of `program` runs on `gpu` with
/// `user_data` as its first root constants, the rest 0, a buffer of
/// `start`'s dwords as its root view, and what `bound` names; and the
/// fault list's dwords after it, none without one.
fn run(
    gpu: &mut Gpu,
    program: &ComputeProgram,
    user_data: &[u32],
    start: &[u32],
    bound: Bound<'_>,
) -> (Vec<u32>, Vec<u32>, Vec<Vec<u32>>) {
    let Bound {
        extras,
        views,
        strides,
        lists,
        samplers,
        reached,
        image,
        groups,
        rows,
        traced,
    } = bound;
    let stride_table = strides.map(|dwords| filled(gpu, dwords, VIEW_BYTES));
    let list_buffer = lists.map(|dwords| filled(gpu, dwords, VIEW_BYTES));
    let image_buffer = image.map(|dwords| filled(gpu, dwords, VIEW_BYTES));
    let memory = reached.map(|reached| {
        (
            filled(gpu, reached.directory, VIEW_BYTES),
            filled(gpu, &vec![0; reached.faults], VIEW_BYTES),
        )
    });
    let buffer = filled(gpu, start, 0);
    let bytes = start.len() * 4;
    let others: Vec<Buffer> = extras
        .iter()
        .map(|extra| filled(gpu, extra.dwords, EXTRA_BYTES))
        .collect();
    let viewed: Vec<Resource> = views.iter().map(|view| resource(gpu, view)).collect();
    let heap = view_heap(gpu, (views, &viewed), !samplers.is_empty());
    let sampler_heap = (!samplers.is_empty()).then(|| {
        let count = u32::try_from(samplers.len()).unwrap();
        let heap = SamplerHeap::new(gpu, count).unwrap();
        for (slot, &state) in (0..).zip(samplers) {
            heap.sampler(gpu, slot, state).unwrap();
        }
        heap
    });
    let mut constants = [0; USER_WORDS as usize];
    constants[..user_data.len()].copy_from_slice(user_data);
    gpu.run(|commands| {
        match (&heap, &sampler_heap) {
            (Some(heap), Some(samplers)) => commands.use_heaps(heap, samplers),
            (Some(heap), None) => commands.use_heap(heap),
            _ => {}
        }
        commands.use_program(program);
        commands.root_constants(0, &constants);
        commands.root_uav(1, &buffer);
        for ((index, extra), other) in (2..).zip(extras).zip(&others) {
            match extra.kind {
                ResourceKind::Cbv => commands.root_cbv(index, other),
                ResourceKind::Srv => commands.root_srv(index, other),
                _ => commands.root_uav(index, other),
            }
        }
        let mut index = 2 + u32::try_from(extras.len()).unwrap();
        if let Some(table) = &stride_table {
            commands.root_srv(index, table);
            commands.root_srv(index + 1, table);
            index += 2;
        }
        if let Some((directory, faults)) = &memory {
            commands.root_srv(index, directory);
            commands.root_uav(index + 1, faults);
            index += 2;
        }
        if let Some(listed) = &list_buffer {
            commands.root_srv(index, listed);
            index += 1;
        }
        if let Some(imaged) = &image_buffer {
            commands.root_srv(index, imaged);
            index += 1;
        }
        if let Some((top, registers)) = traced {
            for place in (index..).take(registers.len()) {
                commands.root_structure(place, top);
            }
        }
        commands.dispatch(groups.max(1), rows.max(1), 1);
    })
    .unwrap();
    let faults = memory.map_or_else(Vec::new, |(_, faults)| {
        dwords_of(&faults, reached.map_or(0, |reached| reached.faults * 4))
    });
    let held = views
        .iter()
        .zip(&viewed)
        .map(|(view, resource)| match (view.held, resource) {
            (Held::Buffer(_, dwords), Resource::Buffer(buffer)) => {
                dwords_of(buffer, dwords.len() * 4)
            }
            _ => Vec::new(),
        })
        .collect();
    (dwords_of(&buffer, bytes), faults, held)
}

/// The root view's dwords after one group of `output`'s program runs on
/// `gpu` with `user_data` as its root constants, a buffer of `start`'s
/// dwords as its root view and the view heap holding `views`.
pub(super) fn group_ran_in_heap(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    start: &[u32],
    views: &[HeapView<'_>],
) -> Vec<u32> {
    let bound = Bound {
        views,
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    run(gpu, &program, user_data, start, bound).0
}

/// The dwords of each of `views`' buffers, empty for a texture, after one
/// group of `output`'s program runs on `gpu` with `user_data` as its root
/// constants, reaching title memory as `reached` says.
pub(super) fn group_ran_reaching(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (views, reached): (&[HeapView<'_>], Reached<'_>),
) -> Vec<Vec<u32>> {
    groups_ran_reaching(gpu, output, user_data, (views, reached), 1)
}

/// The buffer's dwords after `output`'s program runs on `gpu` with
/// `user_data` as its root constants and a buffer of `start`'s dwords as
/// its root view, dispatched as `groups` groups along X and `rows` along
/// Y.
pub(super) fn rows_ran(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    start: &[u32],
    (groups, rows): (u32, u32),
) -> Vec<u32> {
    let bound = Bound {
        groups,
        rows,
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    run(gpu, &program, user_data, start, bound).0
}

/// The registers of the root views' space `output`'s program traces its
/// structures at.
fn traced_registers(output: &LowerOutput) -> Vec<u32> {
    output.structures.iter().map(|view| view.register).collect()
}

/// The buffer's dwords after one group of `output`'s program runs on
/// `gpu` with a buffer of `start`'s dwords as its root view and the top
/// level `top` bound at every structure register it traces, its user
/// data 0; and the dwords of each of `views`' buffers after it, the view
/// heap holding them, read with `strides` as the stride table where it is
/// given.
pub(super) fn traced_ran(
    gpu: &mut Gpu,
    output: &LowerOutput,
    (start, top): (&[u32], &TopLevel),
    (views, strides): (&[HeapView<'_>], Option<&[u32]>),
) -> (Vec<u32>, Vec<Vec<u32>>) {
    let registers = traced_registers(output);
    let bound = Bound {
        views,
        strides,
        traced: Some((top, &registers)),
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    let (after, _, held) = run(gpu, &program, &[0; 8], start, bound);
    (after, held)
}

/// The card's times of `runs` runs of `groups` groups of `output`'s
/// program on `gpu`, each group as [`traced_ran`]'s, after as many runs
/// that warm the card, shortest first.
pub(super) fn traced_timed(
    gpu: &mut Gpu,
    output: &LowerOutput,
    (start, top): (&[u32], &TopLevel),
    (groups, runs): (u32, usize),
) -> Vec<std::time::Duration> {
    let registers = traced_registers(output);
    let bound = Bound {
        traced: Some((top, &registers)),
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    let buffer = filled(gpu, start, 0);
    let constants = [0; USER_WORDS as usize];
    let timestamps = Timestamps::new(gpu, 2).unwrap();
    let mut times = Vec::with_capacity(runs);
    for timing in [false, true] {
        for _ in 0..runs {
            gpu.run(|commands| {
                commands.use_program(&program);
                commands.root_constants(0, &constants);
                commands.root_uav(1, &buffer);
                for place in (2..).take(registers.len()) {
                    commands.root_structure(place, top);
                }
                if timing {
                    commands.timestamp(&timestamps, 0);
                }
                commands.dispatch(groups, 1, 1);
                if timing {
                    commands.timestamp(&timestamps, 1);
                    commands.resolve(&timestamps);
                }
            })
            .unwrap();
            if timing {
                times.push(timestamps.between(0, 1).unwrap());
            }
        }
    }
    times.sort();
    times
}

/// As [`group_ran_reaching`], with `groups` groups dispatched along X.
pub(super) fn groups_ran_reaching(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (views, reached): (&[HeapView<'_>], Reached<'_>),
    groups: u32,
) -> Vec<Vec<u32>> {
    let bound = Bound {
        views,
        reached: Some(reached),
        groups,
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    run(gpu, &program, user_data, &[0; 4], bound).2
}

/// The resource `view` sees, made on `gpu` and filled: a volume for a
/// view of slices, a one-dimensional texture for a view of rows, else a
/// two-dimensional one.
pub(crate) fn resource(gpu: &mut Gpu, view: &HeapView<'_>) -> Resource {
    match view.held {
        Held::Buffer(_, dwords) => Resource::Buffer(filled(gpu, dwords, VIEW_BYTES)),
        Held::Texture(format, size, seen, texels) => {
            let texture = match seen {
                TextureView::Volume => Texture::volume(gpu, format, size, view.writable).unwrap(),
                TextureView::Row | TextureView::Rows => {
                    Texture::rows(gpu, format, size[0], size[2], view.writable).unwrap()
                }
                _ => Texture::new(gpu, format, size, view.writable).unwrap(),
            };
            texture.upload(gpu, texels).unwrap();
            Resource::Texture(texture)
        }
        Held::Levels(format, size, _, levels) => {
            let count = u32::try_from(levels.len()).unwrap();
            let texture = Texture::with_levels(gpu, format, size, count, view.writable).unwrap();
            for (level, texels) in (0..).zip(levels) {
                texture.upload_level(gpu, level, texels).unwrap();
            }
            Resource::Texture(texture)
        }
        Held::Nothing => Resource::Nothing,
    }
}

/// The first `bytes` bytes of `buffer`, as dwords.
pub(crate) fn dwords_of(buffer: &Buffer, bytes: usize) -> Vec<u32> {
    let mut after = vec![0; bytes];
    assert!(buffer.read(0, &mut after));
    after
        .as_chunks::<4>()
        .0
        .iter()
        .map(|dword| u32::from_le_bytes(*dword))
        .collect()
}

/// The words of a lane program running `body`: the lane's offset into the
/// buffer; its dwords loaded from there, or set as literals with the root
/// constants when `constant` gives them; the four VGPRs from [`STORED`]
/// given the fourth dword; the body; and a store of the four VGPRs from
/// each of `stored`, a block each.
pub(super) fn lane_program(
    body: &[u32],
    stored: &[u32],
    constant: Option<([u32; 4], [u32; 4])>,
) -> Vec<u32> {
    let mut words = descriptor(Around::Plain);
    words.push(vop2("v_lshlrev_b32", OFFSET, int(4), 0));
    match constant {
        None => words.extend(mubuf(
            "buffer_load_dwordx4",
            LOADED,
            OFFSET,
            DESCRIPTOR,
            int(0),
            0,
        )),
        Some((lane, constants)) => {
            for (register, constant) in (0..).zip(constants) {
                words.extend([sop1("s_mov_b32", register, LITERAL), constant]);
            }
            for (register, dword) in (LOADED..).zip(lane) {
                words.extend([vop1("v_mov_b32", register, LITERAL), dword]);
            }
        }
    }
    for register in STORED..STORED + 4 {
        words.push(vop1("v_mov_b32", register, vgpr(LOADED + 3)));
    }
    words.extend_from_slice(body);
    for (block, &first) in (1..).zip(stored) {
        words.extend(mubuf(
            "buffer_store_dwordx4",
            first,
            OFFSET,
            DESCRIPTOR,
            int(0),
            BLOCK * block,
        ));
    }
    words.push(sopp("s_endpgm", 0));
    words
}

/// The dwords each of `lanes` stores, `blocks` blocks of four, when the
/// lane program `output` runs on `gpu` with `constants` as its root
/// constants and each lane's dwords from `lanes`, a group for every
/// [`LANES`] of them.
pub(super) fn lanes_ran(
    gpu: &mut Gpu,
    output: &LowerOutput,
    constants: [u32; 4],
    lanes: &[[u32; 4]],
    blocks: usize,
) -> Vec<Vec<u32>> {
    lanes_ran_with(gpu, output, constants, lanes, blocks, &[])
}

/// As [`lanes_ran`], with the root views `extras` besides.
pub(super) fn lanes_ran_with(
    gpu: &mut Gpu,
    output: &LowerOutput,
    constants: [u32; 4],
    lanes: &[[u32; 4]],
    blocks: usize,
    extras: &[Extra<'_>],
) -> Vec<Vec<u32>> {
    let bound = Bound {
        extras,
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, &constants, (lanes, blocks), bound)
}

/// As [`lanes_ran`], with `user_data` as the first root constants and the
/// view heap holding `views`.
pub(super) fn lanes_ran_in_heap(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    views: &[HeapView<'_>],
) -> Vec<Vec<u32>> {
    let bound = Bound {
        views,
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, user_data, (lanes, blocks), bound)
}

/// As [`lanes_ran_in_heap`], with the host's sampler heap holding
/// `samplers`.
pub(super) fn lanes_ran_sampling(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    (views, samplers): (&[HeapView<'_>], &[SamplerState]),
) -> Vec<Vec<u32>> {
    let bound = Bound {
        views,
        samplers,
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, user_data, (lanes, blocks), bound)
}

/// The dwords each of `lanes`, one group, stores, `blocks` blocks of
/// four, when the lane program `output` runs on `gpu` with `user_data` as
/// its first root constants, the view heap holding `views` and the title
/// memory `reached` behind the memory directory; and the fault list's
/// dwords after the run.
pub(super) fn lanes_ran_reaching(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    (views, reached): (&[HeapView<'_>], Reached<'_>),
) -> (Vec<Vec<u32>>, Vec<u32>) {
    let bound = Bound {
        views,
        reached: Some(reached),
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    let mut start = vec![0; BLOCK_DWORDS * (1 + blocks)];
    for (place, lane) in start.chunks_mut(4).zip(lanes) {
        place.copy_from_slice(lane);
    }
    let (after, faults, _) = run(gpu, &program, user_data, &start, bound);
    let stored = (0..lanes.len())
        .map(|index| {
            (1..=blocks)
                .flat_map(|block| {
                    let at = BLOCK_DWORDS * block + 4 * index;
                    after[at..at + 4].iter().copied()
                })
                .collect()
        })
        .collect();
    (stored, faults)
}

/// The dwords each of `lanes`, one group, stores, `blocks` blocks of four,
/// when the lane program `output` runs on `gpu` with `user_data` as its
/// first root constants, the view heap holding `views`, the title memory
/// `reached` behind the memory directory, the tables' lists of `lists`
/// where given and the image of the title's view heap `image`; and the
/// fault list's dwords after the run.
pub(super) fn lanes_ran_recorded(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    (views, reached): (&[HeapView<'_>], Reached<'_>),
    (lists, image): (Option<&[u32]>, &[u32]),
) -> (Vec<Vec<u32>>, Vec<u32>) {
    let bound = Bound {
        views,
        reached: Some(reached),
        lists,
        image: Some(image),
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    let mut start = vec![0; BLOCK_DWORDS * (1 + blocks)];
    for (place, lane) in start.chunks_mut(4).zip(lanes) {
        place.copy_from_slice(lane);
    }
    let (after, faults, _) = run(gpu, &program, user_data, &start, bound);
    let stored = (0..lanes.len())
        .map(|index| {
            (1..=blocks)
                .flat_map(|block| {
                    let at = BLOCK_DWORDS * block + 4 * index;
                    after[at..at + 4].iter().copied()
                })
                .collect()
        })
        .collect();
    (stored, faults)
}

/// As [`lanes_ran_with_strides`] for one group of `lanes`, with the
/// dwords of each of `views`' buffers after the run, empty for a texture.
pub(super) fn lanes_ran_keeping(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    lanes: &[[u32; 4]],
    (views, strides): (&[HeapView<'_>], &[u32]),
) -> (Vec<Vec<u32>>, Vec<Vec<u32>>) {
    let bound = Bound {
        views,
        strides: Some(strides),
        ..Bound::default()
    };
    let program = program_on(gpu, output, bound);
    let mut start = vec![0; BLOCK_DWORDS * 2];
    for (place, lane) in start.chunks_mut(4).zip(lanes) {
        place.copy_from_slice(lane);
    }
    let (after, _, held) = run(gpu, &program, user_data, &start, bound);
    let stored = (0..lanes.len())
        .map(|index| {
            let at = BLOCK_DWORDS + 4 * index;
            after[at..at + 4].to_vec()
        })
        .collect();
    (stored, held)
}

/// As [`lanes_ran_in_heap`], with the tables' lists of `lists`.
pub(super) fn lanes_ran_listed(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    (views, lists): (&[HeapView<'_>], &[u32]),
) -> Vec<Vec<u32>> {
    let bound = Bound {
        views,
        lists: Some(lists),
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, user_data, (lanes, blocks), bound)
}

/// As [`lanes_ran_in_heap`], with the tables' lists of `lists` where given
/// and the image of the title's view heap `image`.
pub(super) fn lanes_ran_imaged(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    (views, lists, image): (&[HeapView<'_>], Option<&[u32]>, &[u32]),
) -> Vec<Vec<u32>> {
    let bound = Bound {
        views,
        lists,
        image: Some(image),
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, user_data, (lanes, blocks), bound)
}

/// As [`lanes_ran_in_heap`], with the root views `extras` and no heap.
pub(super) fn lanes_ran_rooted(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    extras: &[Extra<'_>],
) -> Vec<Vec<u32>> {
    let bound = Bound {
        extras,
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, user_data, (lanes, blocks), bound)
}

/// As [`lanes_ran_in_heap`], with the host's stride table of `strides`.
pub(super) fn lanes_ran_with_strides(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    (views, strides): (&[HeapView<'_>], &[u32]),
) -> Vec<Vec<u32>> {
    let bound = Bound {
        views,
        strides: Some(strides),
        ..Bound::default()
    };
    lanes_ran_all(gpu, output, user_data, (lanes, blocks), bound)
}

/// The dwords each of `lanes` stores, `blocks` blocks of four, when the
/// lane program `output` runs on `gpu` with `user_data` as its first root
/// constants, the root views `extras` and the heap views `views`, a group
/// for every [`LANES`] of them.
fn lanes_ran_all(
    gpu: &mut Gpu,
    output: &LowerOutput,
    user_data: &[u32],
    (lanes, blocks): (&[[u32; 4]], usize),
    bound: Bound<'_>,
) -> Vec<Vec<u32>> {
    let program = program_on(gpu, output, bound);
    let mut stored = Vec::with_capacity(lanes.len());
    for group in lanes.chunks(LANES as usize) {
        let mut start = vec![0; BLOCK_DWORDS * (1 + blocks)];
        for (place, lane) in start.chunks_mut(4).zip(group) {
            place.copy_from_slice(lane);
        }
        let (after, _, _) = run(gpu, &program, user_data, &start, bound);
        stored.extend((0..group.len()).map(|index| {
            (1..=blocks)
                .flat_map(|block| {
                    let at = BLOCK_DWORDS * block + 4 * index;
                    after[at..at + 4].iter().copied()
                })
                .collect()
        }));
    }
    stored
}

/// The SGPR code of VCC's low dword.
const VCC_CODE: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_CODE: u32 = 126;

/// The SGPR `EXEC` is saved in around the guard's branch, in waves of 32 lanes.
const GUARD_SAVED: u32 = 40;

/// The inline constant 1.0.
const ONE: u32 = 242;

/// The words making, in the four VGPRs from `channels`, the dwords the
/// NaN guard's store tests write: 1 times infinity in every lane, joined
/// with 0 times infinity, a NaN, made under the `EXEC` of the lanes whose
/// VGPR `lane` is even; a choice of that NaN for even lanes and the
/// infinity for odd ones; a choice of the NaN for even lanes and the
/// integer -1 for odd ones; and `packed`'s two words put together by an
/// integer or. The floats are made in the four VGPRs from `temps`.
pub(super) fn guard_channels(
    channels: u32,
    temps: u32,
    lane: u32,
    [high, low]: [u32; 2],
) -> Vec<u32> {
    vec![
        vop1("v_mov_b32", temps, LITERAL),
        0x7F80_0000,
        vop2("v_mul_f32", temps + 1, ONE, temps),
        vop2("v_mul_f32", temps + 2, int(0), temps),
        vop2("v_and_b32", temps + 3, int(1), lane),
        vopc("v_cmp_eq_u32", int(0), temps + 3),
        vop1("v_mov_b32", channels, vgpr(temps + 1)),
        sop1("s_and_saveexec_b32", GUARD_SAVED, VCC_CODE),
        sopp("s_cbranch_execz", 1),
        vop1("v_mov_b32", channels, vgpr(temps + 2)),
        sop2("s_or_b32", EXEC_CODE, EXEC_CODE, GUARD_SAVED),
        vop2("v_cndmask_b32", channels + 1, vgpr(temps + 1), temps + 2),
        vop2("v_cndmask_b32", channels + 2, LITERAL, temps + 2),
        u32::MAX,
        vop1("v_mov_b32", channels + 3, LITERAL),
        high,
        vop2("v_or_b32", channels + 3, LITERAL, channels + 3),
        low,
    ]
}

/// Whether `got`, the four floats a store of [`guard_channels`] wrote as
/// read back, is what the lane of parity `lane` must hold: where the
/// switches `scrub`, the joined and the chosen floats 0; otherwise the NaN
/// in even lanes and the infinity in odd ones; the choice beside -1, the
/// NaN in even lanes and -1 in odd ones, and the packed word `packed`,
/// either way.
pub(super) fn guarded_as_made(got: &[u32], lane: u32, scrub: bool, packed: u32) -> bool {
    let even = lane.is_multiple_of(2);
    let nan = |dword: u32| f32::from_bits(dword).is_nan();
    let made = |dword: u32| {
        if scrub {
            dword == 0
        } else if even {
            nan(dword)
        } else {
            dword == 0x7F80_0000
        }
    };
    let beside = if even {
        nan(got[2])
    } else {
        got[2] == u32::MAX
    };
    got.len() == 4 && made(got[0]) && made(got[1]) && beside && got[3] == packed
}

/// The words making, in the four VGPRs from `channels`, the dwords the
/// NaN guard's test of masked writes stores, with no branch round them:
/// the integer -1 with 0 times infinity, a NaN, worked out over it in the
/// lanes whose VGPR `lane` is even; 1 times infinity with that NaN worked
/// out over it there; -1 with the NaN moved over it there; and `packed`'s
/// two words put together by an integer or. The floats are made in the
/// three VGPRs from `temps`.
pub(super) fn kept_channels(
    channels: u32,
    temps: u32,
    lane: u32,
    [high, low]: [u32; 2],
) -> Vec<u32> {
    vec![
        vop1("v_mov_b32", temps, LITERAL),
        0x7F80_0000,
        vop2("v_mul_f32", temps + 1, int(0), temps),
        vop2("v_and_b32", temps + 2, int(1), lane),
        vopc("v_cmp_eq_u32", int(0), temps + 2),
        vop1("v_mov_b32", channels, LITERAL),
        u32::MAX,
        vop2("v_mul_f32", channels + 1, ONE, temps),
        vop1("v_mov_b32", channels + 2, LITERAL),
        u32::MAX,
        vop1("v_mov_b32", channels + 3, LITERAL),
        high,
        vop2("v_or_b32", channels + 3, LITERAL, channels + 3),
        low,
        sop1("s_and_saveexec_b32", GUARD_SAVED, VCC_CODE),
        vop2("v_mul_f32", channels, int(0), temps),
        vop2("v_mul_f32", channels + 1, int(0), temps),
        vop1("v_mov_b32", channels + 2, vgpr(temps + 1)),
        sop2("s_or_b32", EXEC_CODE, EXEC_CODE, GUARD_SAVED),
    ]
}

/// Whether `got`, the four floats a store of [`kept_channels`] wrote as
/// read back, is what the lane of parity `lane` must hold: where the NaN
/// went over -1, the NaN in even lanes and -1 in odd ones, scrubbing or
/// not; where it went over the infinity, 0 where the switches `scrub`,
/// else the NaN in even lanes and the infinity in odd ones; and the packed
/// word `packed`.
pub(super) fn kept_as_made(got: &[u32], lane: u32, scrub: bool, packed: u32) -> bool {
    let &[over_marker, over_float, moved, packed_word] = got else {
        return false;
    };
    let even = lane.is_multiple_of(2);
    let nan = |dword: u32| f32::from_bits(dword).is_nan();
    let kept = |dword: u32| if even { nan(dword) } else { dword == u32::MAX };
    let float = if scrub {
        over_float == 0
    } else if even {
        nan(over_float)
    } else {
        over_float == 0x7F80_0000
    };
    kept(over_marker) && float && kept(moved) && packed_word == packed
}
