//! The builder's cases: a program of every stage validates under the
//! validator's own signature and builds a pipeline on the card; programs
//! taking every handle, or writing what their stage must declare,
//! validate; the user data reaches a program on the card.

use ravana_d3d::{
    Buffer, ComputeProgram, DescriptorHeap, Gpu, GraphicsProgram, MemoryKind, RootParameter,
};

use super::program::{Finished, HeapAccess, Program, Shape};
use crate::container::{Container, Tag};
use crate::dxil::op::{Operation, properties};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::dxil::{Binary, Block, Cast, MeshOutputs, Passes, Value};

/// The bits of the float 1.
const ONE: u32 = 0x3F80_0000;

/// The bits of the float 0.5.
const HALF: u32 = 0x3F00_0000;

/// The kind code of a 2D texture.
const TEXTURE_2D: u32 = 2;

/// A typed view's second property word: four 32-bit float channels.
const FOUR_FLOATS: u32 = 9 | 4 << 8;

/// An element `name` of `semantic`: `columns` of `component` from the
/// first column of `row`, or of no register, all of them used.
fn element(
    name: &str,
    semantic: Semantic,
    component: Component,
    interpolation: Interpolation,
    columns: u8,
    row: Option<u32>,
) -> Element {
    Element {
        name: name.to_owned(),
        index: 0,
        semantic,
        component,
        interpolation,
        rows: 1,
        columns,
        start: row.map(|row| (row, 0)),
        used: (1 << columns) - 1,
    }
}

/// The position a vertex, geometry or mesh program writes.
fn position() -> Element {
    element(
        "SV_Position",
        Semantic::Position,
        Component::F32,
        Interpolation::NoPerspective,
        4,
        Some(0),
    )
}

/// The colour a pixel program writes to the first render target.
fn target() -> Element {
    element(
        "SV_Target",
        Semantic::Target,
        Component::F32,
        Interpolation::Undefined,
        4,
        Some(0),
    )
}

/// The floats of bits `bits`.
fn floats(program: &mut Program, bits: [u32; 4]) -> [Value; 4] {
    bits.map(|bits| program.module.f32(bits))
}

/// Stores `values` to the columns of output `id` from the first, in
/// `block`.
fn store(program: &mut Program, block: Block, id: u32, values: &[Value]) {
    let types = program.types;
    let ty = program.module.type_of(values[0]);
    let function = program.module.operation(
        Operation::StoreOutput,
        ty,
        types.void,
        &[types.int, types.int, types.byte, ty],
    );
    let id = program.module.i32(id);
    let row = program.module.i32(0);
    for (column, &value) in (0_u8..).zip(values) {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            function,
            Operation::StoreOutput,
            &[id, row, column, value],
        );
    }
}

/// Stores `value` at byte `offset` of the raw buffer `view`, in `block`.
fn store_raw(program: &mut Program, block: Block, view: Value, offset: Value, value: Value) {
    let types = program.types;
    let function = program.module.operation(
        Operation::RawBufferStore,
        types.int,
        types.void,
        &[
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
            types.byte,
            types.int,
        ],
    );
    let undef = program.module.undef(types.int);
    let mask = program.module.i8(1);
    let align = program.module.i32(4);
    program.module.call_operation(
        block,
        function,
        Operation::RawBufferStore,
        &[view, offset, undef, value, undef, undef, undef, mask, align],
    );
}

/// The `SFI0` flags of `container`.
fn features(container: &[u8]) -> u64 {
    let parsed = Container::parse(container).unwrap();
    u64::from_le_bytes(parsed.part(Tag::SFI0).unwrap().try_into().unwrap())
}

/// The interpolation modes the `PSV0` part of `container` gives its
/// inputs, in order.
fn input_modes(container: &[u8]) -> Vec<u8> {
    let parsed = Container::parse(container).unwrap();
    let part = parsed.part(Tag::PSV0).unwrap();
    let word = |at: usize| {
        usize::try_from(u32::from_le_bytes(part[at..at + 4].try_into().unwrap())).unwrap()
    };
    let inputs = usize::from(part[4 + 28]);
    let mut at = 4 + word(0);
    let resources = word(at);
    at += 4;
    if resources > 0 {
        at += 4 + resources * word(at);
    }
    at += 4 + word(at);
    at += 4 + 4 * word(at);
    let record = word(at);
    at += 4;
    (0..inputs)
        .map(|input| part[at + input * record + 13])
        .collect()
}

/// A vertex program putting every vertex at the origin.
fn vertex() -> Finished {
    let mut program = Program::new(Shape::Vertex, 0);
    program.outputs.push(position());
    let block = program.entry;
    let at = floats(&mut program, [0, 0, 0, ONE]);
    store(&mut program, block, 0, &at);
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A pixel program writing one colour, `early_depth` asking for the depth
/// test first.
fn pixel(early_depth: bool) -> Finished {
    let mut program = Program::new(Shape::Pixel { early_depth }, 0);
    program.outputs.push(target());
    let block = program.entry;
    let colour = floats(&mut program, [ONE, HALF, 0, ONE]);
    store(&mut program, block, 0, &colour);
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A geometry program passing each triangle on.
fn geometry() -> Finished {
    let mut program = Program::new(Shape::Geometry { vertices: 3 }, 0);
    let mut input = position();
    input.interpolation = Interpolation::Undefined;
    program.inputs.push(input);
    program.outputs.push(position());
    let block = program.entry;
    let types = program.types;
    let load = program.module.operation(
        Operation::LoadInput,
        types.float,
        types.float,
        &[types.int, types.int, types.byte, types.int],
    );
    let emit =
        program
            .module
            .operation(Operation::EmitStream, types.void, types.void, &[types.byte]);
    let zero = program.module.i32(0);
    let stream = program.module.i8(0);
    for vertex in 0..3 {
        let vertex = program.module.i32(vertex);
        let mut values = Vec::new();
        for column in 0..4 {
            let column = program.module.i8(column);
            values.push(program.module.call_operation(
                block,
                load,
                Operation::LoadInput,
                &[zero, zero, column, vertex],
            ));
        }
        store(&mut program, block, 0, &values);
        program
            .module
            .call_operation(block, emit, Operation::EmitStream, &[stream]);
    }
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A mesh program of 32 threads writing one triangle to render target
/// slice 2.
fn mesh() -> Finished {
    let mut program = Program::new(
        Shape::Mesh(MeshOutputs {
            threads: [32, 1, 1],
            vertices: 3,
            primitives: 1,
            topology: 2,
        }),
        0,
    );
    program.outputs.push(position());
    program.primitives.push(element(
        "SV_RenderTargetArrayIndex",
        Semantic::RenderTargetArrayIndex,
        Component::U32,
        Interpolation::Constant,
        1,
        Some(0),
    ));
    let block = program.entry;
    let types = program.types;
    let counts = program.module.operation(
        Operation::SetMeshOutputCounts,
        types.void,
        types.void,
        &[types.int, types.int],
    );
    let indices = program.module.operation(
        Operation::EmitIndices,
        types.void,
        types.void,
        &[types.int, types.int, types.int, types.int],
    );
    let vertex = program.module.operation(
        Operation::StoreVertexOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float, types.int],
    );
    let primitive = program.module.operation(
        Operation::StorePrimitiveOutput,
        types.int,
        types.void,
        &[types.int, types.int, types.byte, types.int, types.int],
    );
    let [zero, one, two, three] = [0, 1, 2, 3].map(|value| program.module.i32(value));
    program
        .module
        .call_operation(block, counts, Operation::SetMeshOutputCounts, &[three, one]);
    program.module.call_operation(
        block,
        indices,
        Operation::EmitIndices,
        &[zero, zero, one, two],
    );
    for (at, [x, y]) in [zero, one, two]
        .into_iter()
        .zip([[0, 0], [ONE, 0], [0, ONE]])
    {
        let place = floats(&mut program, [x, y, 0, ONE]);
        for (column, value) in (0_u8..).zip(place) {
            let column = program.module.i8(column);
            program.module.call_operation(
                block,
                vertex,
                Operation::StoreVertexOutput,
                &[zero, zero, column, value, at],
            );
        }
    }
    let first = program.module.i8(0);
    program.module.call_operation(
        block,
        primitive,
        Operation::StorePrimitiveOutput,
        &[zero, zero, first, two, zero],
    );
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A compute program of 64 threads doing nothing.
fn compute() -> Finished {
    let mut program = Program::new(
        Shape::Compute {
            threads: [64, 1, 1],
        },
        0,
    );
    let block = program.entry;
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A program of every stage validates with the digest the validator
/// signs it with, and each builds a pipeline on the card.
#[test]
fn builds_every_stage() {
    let [vertex, pixel, late, geometry, mesh, compute] = [
        vertex(),
        pixel(true),
        pixel(false),
        geometry(),
        mesh(),
        compute(),
    ]
    .map(|finished| finished.container);
    for container in [&vertex, &pixel, &late, &geometry, &mesh, &compute] {
        assert_eq!(&signed(container), container);
    }
    let Ok(gpu) = Gpu::new() else {
        return;
    };
    for pixel in [&pixel, &late] {
        GraphicsProgram::vertex(&gpu, &vertex, pixel, &[], &[], false).unwrap();
    }
    GraphicsProgram::geometry(&gpu, [&vertex, &geometry, &late], &[], &[], false).unwrap();
    GraphicsProgram::mesh(&gpu, &mesh, &late, &[], false).unwrap();
    ComputeProgram::from_dxil(&gpu, &compute, &[], false).unwrap();
}

/// The runtime takes a pixel program under its digest and refuses it
/// with the digest zeroed or one bit of it changed.
#[test]
fn refuses_wrong_digests() {
    let Ok(gpu) = Gpu::new() else {
        return;
    };
    let vertex = vertex().container;
    let pixel = pixel(false).container;
    GraphicsProgram::vertex(&gpu, &vertex, &pixel, &[], &[], false).unwrap();
    let mut zero = pixel.clone();
    zero[4..20].fill(0);
    let mut flipped = pixel;
    flipped[11] ^= 0x40;
    for wrong in [zero, flipped] {
        assert!(GraphicsProgram::vertex(&gpu, &vertex, &wrong, &[], &[], false).is_err());
    }
}

/// Word 1 of row `index` of root CBV 2 and the word at byte `base` of
/// root SRV 255, read in `block`.
fn root_reads(program: &mut Program, block: Block, index: Value, base: Value) -> [Value; 2] {
    let types = program.types;
    let cbv = program.root_cbv(2);
    let load_row = program.module.operation(
        Operation::CBufferLoadLegacy,
        types.int,
        types.row,
        &[types.handle, types.int],
    );
    let row =
        program
            .module
            .call_operation(block, load_row, Operation::CBufferLoadLegacy, &[cbv, index]);
    let srv = program.root_srv(255);
    let words = program.module.result_type(types.int);
    let load = program.module.operation(
        Operation::RawBufferLoad,
        types.int,
        words,
        &[types.handle, types.int, types.int, types.byte, types.int],
    );
    let undef = program.module.undef(types.int);
    let mask = program.module.i8(1);
    let four = program.module.i32(4);
    let loaded = program.module.call_operation(
        block,
        load,
        Operation::RawBufferLoad,
        &[srv, base, undef, mask, four],
    );
    [
        program.module.extract(block, row, 1),
        program.module.extract(block, loaded, 0),
    ]
}

/// The sum of the bits of three samples, in `block`, of the 2D texture at
/// `index` of the view heap: through immediate sampler 0, through the
/// sampler at `base` of the sampler heap, and compared through immediate
/// sampler 1.
fn samples(program: &mut Program, block: Block, index: Value, base: Value) -> Value {
    let types = program.types;
    let texture = program.heap(
        block,
        index,
        HeapAccess {
            sampler: false,
            non_uniform: false,
            properties: [TEXTURE_2D, FOUR_FLOATS],
            bounded: false,
        },
    );
    let from_heap = program.heap(
        block,
        base,
        HeapAccess {
            sampler: true,
            non_uniform: true,
            properties: [properties::SAMPLER, 0],
            bounded: false,
        },
    );
    let plain = program.sampler(0, false).unwrap();
    let comparing = program.sampler(1, true).unwrap();
    let texels = program.module.result_type(types.float);
    let parameters = [
        types.handle,
        types.handle,
        types.float,
        types.float,
        types.float,
        types.float,
        types.int,
        types.int,
        types.int,
        types.float,
    ];
    let sample = program
        .module
        .operation(Operation::SampleLevel, types.float, texels, &parameters);
    let compare = program.module.operation(
        Operation::SampleCmpLevelZero,
        types.float,
        texels,
        &parameters,
    );
    let half = program.module.f32(HALF);
    let none = program.module.undef(types.float);
    let undef = program.module.undef(types.int);
    let level = program.module.f32(0);
    let mut sum = program.module.i32(0);
    for (function, operation, sampler, last) in [
        (sample, Operation::SampleLevel, plain, level),
        (sample, Operation::SampleLevel, from_heap, level),
        (compare, Operation::SampleCmpLevelZero, comparing, half),
    ] {
        let texel = program.module.call_operation(
            block,
            function,
            operation,
            &[
                texture, sampler, half, half, none, none, undef, undef, undef, last,
            ],
        );
        let red = program.module.extract(block, texel, 0);
        let bits = program.module.cast(block, Cast::Bitcast, red, types.int);
        sum = program.module.binary(block, Binary::Add, sum, bits);
    }
    sum
}

/// A program taking every kind of handle declares them all and
/// validates: user words, a root view of each class, a plain and a
/// comparing immediate sampler, a texture and a sampler from the heaps
/// with their indices clamped, and shared memory.
#[test]
fn declares_every_handle() {
    let mut program = Program::new(
        Shape::Compute {
            threads: [64, 1, 1],
        },
        1023,
    );
    let block = program.entry;
    let types = program.types;
    let index = program.user_word(5);
    let base = program.user_word(0);
    assert_eq!(program.user_word(5), index);
    let [zero, two] = [0, 2].map(|value| program.module.i32(value));
    let thread = program
        .module
        .operation(Operation::ThreadId, types.int, types.int, &[types.int]);
    let id = program
        .module
        .call_operation(block, thread, Operation::ThreadId, &[zero]);
    let [row, word] = root_reads(&mut program, block, index, base);
    let sampled = samples(&mut program, block, index, base);
    assert_eq!(program.sampler(64, false), None);
    assert_eq!(program.reserve_shared(64), Some(0));
    let shared = program.shared();
    assert_eq!(program.reserve_shared(1), None);
    let slot = program.module.element(block, shared, &[zero, id]);
    program.module.store(block, slot, word);
    let back = program.module.load(block, slot, false);
    let sum = program.module.binary(block, Binary::Add, row, sampled);
    let sum = program.module.binary(block, Binary::Add, sum, back);
    let uav = program.root_uav(253);
    let offset = program.module.binary(block, Binary::Shl, id, two);
    store_raw(&mut program, block, uav, offset, sum);
    program.module.ret(block);
    let finished = program.finish(Passes::ALL);
    assert_eq!(signed(&finished.container), finished.container);
    assert_eq!(
        (
            finished.user_dwords,
            finished.samplers,
            finished.comparisons
        ),
        (6, 2, 0b10)
    );
    assert_eq!(finished.root_cbvs, [2]);
    assert_eq!(finished.root_srvs, [255]);
    assert_eq!(finished.root_uavs, [253]);
    assert_eq!(features(&finished.container), 0x200_0000 | 0x400_0000);
}

/// A vertex program writing a root view and the render target slice
/// declares views at every stage and the slice; a pixel program writing
/// depth and the stencil reference declares the stencil export and says
/// it writes depth. Both validate.
#[test]
fn declares_stage_needs() {
    let mut program = Program::new(Shape::Vertex, 0);
    program.outputs.push(position());
    program.outputs.push(element(
        "SV_RenderTargetArrayIndex",
        Semantic::RenderTargetArrayIndex,
        Component::U32,
        Interpolation::Undefined,
        1,
        Some(1),
    ));
    let block = program.entry;
    let at = floats(&mut program, [0, 0, 0, ONE]);
    store(&mut program, block, 0, &at);
    let slice = program.module.i32(2);
    store(&mut program, block, 1, &[slice]);
    let view = program.root_uav(0);
    let zero = program.module.i32(0);
    store_raw(&mut program, block, view, zero, slice);
    program.module.ret(block);
    let finished = program.finish(Passes::ALL);
    assert_eq!(signed(&finished.container), finished.container);
    assert_eq!(features(&finished.container), 0x4 | 0x2000);

    let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
    program.outputs.extend([
        target(),
        element(
            "SV_Depth",
            Semantic::Depth,
            Component::F32,
            Interpolation::Undefined,
            1,
            None,
        ),
        element(
            "SV_StencilRef",
            Semantic::StencilRef,
            Component::U32,
            Interpolation::Undefined,
            1,
            None,
        ),
    ]);
    let block = program.entry;
    let colour = floats(&mut program, [ONE, HALF, 0, ONE]);
    store(&mut program, block, 0, &colour);
    let depth = program.module.f32(HALF);
    store(&mut program, block, 1, &[depth]);
    let reference = program.module.i32(7);
    store(&mut program, block, 2, &[reference]);
    program.module.ret(block);
    let finished = program.finish(Passes::ALL);
    assert_eq!(signed(&finished.container), finished.container);
    assert_eq!(features(&finished.container), 0x200);
    let parsed = Container::parse(&finished.container).unwrap();
    assert_eq!(parsed.part(Tag::PSV0).unwrap()[4], 1);
}

/// Values packed on one row interpolate alike: an unread float beside
/// constant reads becomes constant and one beside linear reads linear, an
/// unread integer beside constant reads becomes constant, one alone keeps
/// its mode, and the program validates.
#[test]
fn settles_packed_inputs() {
    let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
    let packed = |name: &str, component, interpolation, (row, column), columns, used| Element {
        name: name.to_owned(),
        index: 0,
        semantic: Semantic::Arbitrary,
        component,
        interpolation,
        rows: 1,
        columns,
        start: Some((row, column)),
        used,
    };
    program.inputs.extend([
        packed(
            "A",
            Component::F32,
            Interpolation::Constant,
            (0, 0),
            2,
            0b11,
        ),
        packed("B", Component::F32, Interpolation::Linear, (0, 2), 2, 0),
        packed("C", Component::F32, Interpolation::Linear, (1, 0), 2, 0b11),
        packed("D", Component::F32, Interpolation::Undefined, (1, 2), 2, 0),
        packed("E", Component::U32, Interpolation::Constant, (2, 0), 1, 0b1),
        packed("F", Component::U32, Interpolation::Undefined, (2, 1), 1, 0),
        packed("G", Component::U32, Interpolation::Undefined, (3, 0), 1, 0),
    ]);
    program.outputs.push(target());
    let block = program.entry;
    let types = program.types;
    let parameters = [types.int, types.int, types.byte, types.int];
    let floats =
        program
            .module
            .operation(Operation::LoadInput, types.float, types.float, &parameters);
    let integers =
        program
            .module
            .operation(Operation::LoadInput, types.int, types.int, &parameters);
    let undef = program.module.undef(types.int);
    let zero = program.module.i32(0);
    let mut read = |function, id: u32, column: u8| {
        let id = program.module.i32(id);
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            function,
            Operation::LoadInput,
            &[id, zero, column, undef],
        )
    };
    let mut values = [(0, 0), (0, 1), (2, 0), (2, 1)].map(|(id, column)| read(floats, id, column));
    let integer = read(integers, 4, 0);
    let bits = program
        .module
        .cast(block, Cast::Bitcast, integer, types.float);
    values[3] = program.module.binary(block, Binary::FAdd, values[3], bits);
    store(&mut program, block, 0, &values);
    program.module.ret(block);
    let finished = program.finish(Passes::ALL);
    assert_eq!(signed(&finished.container), finished.container);
    assert_eq!(input_modes(&finished.container), [1, 1, 2, 2, 1, 1, 0]);
}

/// The user data reaches a program on the card as root constants, and a
/// view from the heap, its index clamped to the null slot, takes the
/// words it reads.
#[test]
fn reads_user_data_on_the_gpu() {
    let Ok(mut gpu) = Gpu::new() else {
        return;
    };
    let mut program = Program::new(Shape::Compute { threads: [1, 1, 1] }, 3);
    let block = program.entry;
    let zero = program.module.i32(0);
    let view = program.heap(
        block,
        zero,
        HeapAccess {
            sampler: false,
            non_uniform: false,
            properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
            bounded: false,
        },
    );
    for index in [5, 0, 3, 1, 2, 4] {
        let word = program.user_word(index);
        let offset = program.module.i32(index * 4);
        store_raw(&mut program, block, view, offset, word);
    }
    program.module.ret(block);
    let finished = program.finish(Passes::ALL);
    assert_eq!(finished.user_dwords, 6);
    let container = signed(&finished.container);
    let code = ComputeProgram::from_dxil(
        &gpu,
        &container,
        &[RootParameter::Constants {
            register: 0,
            count: 8,
        }],
        true,
    )
    .unwrap();
    let output = Buffer::committed(&gpu, MemoryKind::System, 64, true).unwrap();
    let heap = DescriptorHeap::new(&gpu, 4).unwrap();
    heap.raw_view(&gpu, 0, Some(&output)).unwrap();
    let words = [11, 22, 33, 44, 55, 66, 77, 88];
    gpu.run(|commands| {
        commands.use_heap(&heap);
        commands.use_program(&code);
        commands.root_constants(0, &words);
        commands.dispatch(1, 1, 1);
    })
    .unwrap();
    let mut bytes = vec![0; 64];
    assert!(output.read(0, &mut bytes));
    let read: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    assert_eq!(read[..6], words[..6]);
    assert_eq!(read[6..], [0; 10]);
}

/// Words read at their rows plus a word the host sets to 0, each row read
/// once, give on WARP and the card the words read at their rows; with that
/// word at 1 they give the words a row on, as a row worked out on the card
/// does.
#[test]
fn reads_user_data_at_hidden_rows_on_the_gpu() {
    let mut program = Program::new(Shape::Compute { threads: [1, 1, 1] }, 3);
    let block = program.entry;
    let zero = program.module.i32(0);
    let view = program.heap(
        block,
        zero,
        HeapAccess {
            sampler: false,
            non_uniform: false,
            properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
            bounded: false,
        },
    );
    let hidden = program.user_word(8);
    for index in [5, 0, 3, 1, 2, 4] {
        let word = program.user_word_hidden(index, hidden);
        assert_eq!(program.user_word_hidden(index, hidden), word);
        let offset = program.module.i32(index * 4);
        store_raw(&mut program, block, view, offset, word);
    }
    program.module.ret(block);
    let finished = program.finish(Passes::ALL);
    assert_eq!(finished.user_dwords, 9);
    let container = signed(&finished.container);
    let gpus: Vec<Gpu> = [Gpu::warp(), Gpu::new()].into_iter().flatten().collect();
    assert!(!gpus.is_empty());
    for mut gpu in gpus {
        let code = ComputeProgram::from_dxil(
            &gpu,
            &container,
            &[RootParameter::Constants {
                register: 0,
                count: 12,
            }],
            true,
        )
        .unwrap();
        for (set, shift) in [(0, 0), (1, 4)] {
            let mut words: [u32; 12] =
                std::array::from_fn(|index| 11 * (u32::try_from(index).unwrap() + 1));
            words[8] = set;
            let output = Buffer::committed(&gpu, MemoryKind::System, 64, true).unwrap();
            let heap = DescriptorHeap::new(&gpu, 4).unwrap();
            heap.raw_view(&gpu, 0, Some(&output)).unwrap();
            gpu.run(|commands| {
                commands.use_heap(&heap);
                commands.use_program(&code);
                commands.root_constants(0, &words);
                commands.dispatch(1, 1, 1);
            })
            .unwrap();
            let mut bytes = vec![0; 64];
            assert!(output.read(0, &mut bytes));
            let read: Vec<u32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_le_bytes(*word))
                .collect();
            assert_eq!(read[..6], words[shift..shift + 6], "zero {set}");
        }
    }
}

/// A compute program of 64 threads storing user word 5 plus each thread's
/// id at the thread's place through the raw view at the heap index user
/// word 6 holds, that index read from the wave's first lane before its
/// clamp where `first_lane`, and marked as differing between lanes where
/// `non_uniform`.
fn first_lane_program(first_lane: bool, non_uniform: bool) -> Finished {
    let mut program = Program::new(
        Shape::Compute {
            threads: [64, 1, 1],
        },
        3,
    );
    program.heap_first_lane = first_lane;
    let block = program.entry;
    let types = program.types;
    let index = program.user_word(6);
    let view = program.heap(
        block,
        index,
        HeapAccess {
            sampler: false,
            non_uniform,
            properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
            bounded: false,
        },
    );
    let [zero, two] = [0, 2].map(|value| program.module.i32(value));
    let thread = program
        .module
        .operation(Operation::ThreadId, types.int, types.int, &[types.int]);
    let id = program
        .module
        .call_operation(block, thread, Operation::ThreadId, &[zero]);
    let word = program.user_word(5);
    let value = program.module.binary(block, Binary::Add, word, id);
    let offset = program.module.binary(block, Binary::Shl, id, two);
    store_raw(&mut program, block, view, offset, value);
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A heap index read from the wave's first lane before its clamp, as a
/// pixel program for an AMD card takes it, picks the same view: the
/// program made so stores the same words on WARP and the card as the
/// program made without it, from slot 2 of the heap; an index marked as
/// differing between lanes keeps its own lane's, the program unchanged.
#[test]
fn heap_index_from_the_first_lane() {
    let plain = first_lane_program(false, false);
    let first = first_lane_program(true, false);
    assert_eq!(signed(&first.container), first.container);
    assert_ne!(plain.container, first.container);
    assert_eq!(
        first_lane_program(true, true).container,
        first_lane_program(false, true).container
    );
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let stored: Vec<Vec<u32>> = [&plain, &first]
            .into_iter()
            .map(|finished| {
                let code = ComputeProgram::from_dxil(
                    &gpu,
                    &signed(&finished.container),
                    &[RootParameter::Constants {
                        register: 0,
                        count: 8,
                    }],
                    true,
                )
                .unwrap();
                let output = Buffer::committed(&gpu, MemoryKind::System, 256, true).unwrap();
                let heap = DescriptorHeap::new(&gpu, 4).unwrap();
                heap.raw_view(&gpu, 2, Some(&output)).unwrap();
                let words = [0, 0, 0, 0, 0, 7000, 2, 0];
                gpu.run(|commands| {
                    commands.use_heap(&heap);
                    commands.use_program(&code);
                    commands.root_constants(0, &words);
                    commands.dispatch(1, 1, 1);
                })
                .unwrap();
                let mut bytes = vec![0; 256];
                assert!(output.read(0, &mut bytes));
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|word| u32::from_le_bytes(*word))
                    .collect()
            })
            .collect();
        let expected: Vec<u32> = (7000..7064).collect();
        assert_eq!(stored[0], expected);
        assert_eq!(stored[1], expected);
    }
}
