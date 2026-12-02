//! The rectangle stage's cases: what it declares, what it refuses, and
//! rectangles drawn whole on the card.

use ravana_d3d::{
    Buffer, DescriptorHeap, Gpu, GraphicsProgram, InputKind, MemoryKind, VertexInput,
};

use super::rectangle_stage;
use crate::container::{Container, Tag};
use crate::dxil::container::build;
use crate::dxil::op::{Operation, properties};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic, part};
use crate::dxil::tests::signed;
use crate::dxil::{Binary, Cast, Passes};
use crate::emit::EmitError;
use crate::emit::program::{HeapAccess, Program, Shape};
use crate::signature::Signature;

/// The side of the target drawn on the card, in pixels.
const SIDE: u32 = 8;

/// The bits a texel holds until the pixel program writes it.
const UNDRAWN: u32 = u32::MAX;

/// An element `name` of `semantic`: `columns` of `component` from `start`,
/// all of them used, not interpolated.
fn element(
    name: &str,
    semantic: Semantic,
    component: Component,
    columns: u8,
    start: Option<(u32, u8)>,
) -> Element {
    Element {
        name: name.to_owned(),
        index: 0,
        semantic,
        component,
        interpolation: Interpolation::Undefined,
        rows: 1,
        columns,
        start,
        used: (1 << columns) - 1,
    }
}

/// The position, in register 0.
fn position() -> Element {
    element(
        "SV_Position",
        Semantic::Position,
        Component::F32,
        4,
        Some((0, 0)),
    )
}

/// A value of `columns` of `component` the programs define, at `start`,
/// its row the index of its name.
fn value(component: Component, columns: u8, start: (u32, u8)) -> Element {
    Element {
        index: start.0,
        ..element(
            "TEXCOORD",
            Semantic::Arbitrary,
            component,
            columns,
            Some(start),
        )
    }
}

/// The primitive id, at `start`.
fn primitive_id(start: (u32, u8)) -> Element {
    element(
        "SV_PrimitiveID",
        Semantic::PrimitiveId,
        Component::U32,
        1,
        Some(start),
    )
}

/// A container holding only the signature part `tag` of `elements`.
fn signature(tag: Tag, elements: &[Element]) -> Vec<u8> {
    build(&[(tag, part(elements, tag == Tag::ISG1).as_slice())])
}

/// The stage behind a vertex program writing `outputs`, before a pixel
/// program reading `inputs`.
fn stage(outputs: &[Element], inputs: &[Element]) -> Result<Vec<u8>, EmitError> {
    let vertex = signature(Tag::OSG1, outputs);
    let pixel = signature(Tag::ISG1, inputs);
    rectangle_stage(&vertex, Some(&pixel), Passes::ALL).map(|finished| finished.container)
}

/// The registers and system values of the signature part `tag` of
/// `container`, in order.
fn registers(container: &[u8], tag: Tag) -> Vec<(Option<u32>, u32)> {
    let parsed = Container::parse(container).unwrap();
    Signature::parse(parsed.part(tag).unwrap())
        .unwrap()
        .elements
        .iter()
        .map(|element| (element.register, element.system_value))
        .collect()
}

/// The stage is a geometry program reading triangles and making strips of
/// six vertices on the first stream; its inputs are the vertex program's
/// outputs register for register, and the primitive id the pixel program
/// reads is added after them. It validates with the id and without.
#[test]
fn makes_a_geometry_program() {
    let outputs = [
        position(),
        value(Component::F32, 4, (1, 0)),
        value(Component::I32, 2, (2, 0)),
    ];
    let mut inputs = outputs.to_vec();
    inputs.push(primitive_id((3, 0)));
    let container = stage(&outputs, &inputs).unwrap();
    assert_eq!(signed(&container), container);
    let parsed = Container::parse(&container).unwrap();
    assert_eq!(parsed.part(Tag::DXIL).unwrap()[..4], [0x66, 0, 2, 0]);
    let info = &parsed.part(Tag::PSV0).unwrap()[4..];
    let word = |at: usize| u32::from_le_bytes(info[at..at + 4].try_into().unwrap());
    assert_eq!((word(0), word(4), word(8), info[12]), (3, 5, 1, 1));
    assert_eq!(
        (info[24], &info[26..28], info[28], info[29]),
        (2, &[6, 0][..], 3, 4)
    );
    let read = [(Some(0), 1), (Some(1), 0), (Some(2), 0)];
    assert_eq!(registers(&container, Tag::ISG1), read);
    let mut written = read.to_vec();
    written.push((Some(3), 7));
    assert_eq!(registers(&container, Tag::OSG1), written);
    let alone = stage(&outputs, &outputs).unwrap();
    assert_eq!(signed(&alone), alone);
    assert_eq!(registers(&alone, Tag::OSG1), read);
    let vertex = signature(Tag::OSG1, &outputs);
    let unpaired = rectangle_stage(&vertex, None, Passes::ALL).unwrap();
    assert_eq!(unpaired.container, alone);
}

/// The stage is refused for an output without a register, no position of
/// four floats, a primitive id sharing a register with a value that is
/// not constant or takes its column, and over 1024 values to emit; a
/// constant value beside the id is taken.
#[test]
fn refuses_what_it_cannot_draw() {
    let refused = |outputs: &[Element], inputs: &[Element]| match stage(outputs, inputs) {
        Err(EmitError::Refused(reason)) => reason,
        other => panic!("not refused: {other:?}"),
    };
    let unplaced = element("SV_Depth", Semantic::Depth, Component::F32, 1, None);
    assert_eq!(
        refused(&[position(), unplaced], &[]),
        "a rectangle list output without a register"
    );
    let narrow = element(
        "SV_Position",
        Semantic::Position,
        Component::F32,
        2,
        Some((0, 0)),
    );
    for outputs in [vec![value(Component::F32, 4, (0, 0))], vec![narrow]] {
        assert_eq!(
            refused(&outputs, &[]),
            "a rectangle list without a four-component position"
        );
    }
    let crowded = "a rectangle list whose primitive id shares a register with a vertex output";
    let id = [primitive_id((1, 0))];
    for beside in [
        value(Component::F32, 1, (1, 1)),
        value(Component::I32, 2, (1, 0)),
    ] {
        assert_eq!(refused(&[position(), beside], &id), crowded);
    }
    let constant = [position(), value(Component::I32, 2, (1, 1))];
    assert!(stage(&constant, &id).is_ok());
    let wide = |count: u32| {
        let mut outputs = vec![position()];
        outputs.extend((1..=count).map(|row| value(Component::F32, 4, (row, 0))));
        outputs
    };
    assert_eq!(
        refused(&wide(42), &[]),
        "a rectangle list emitting over 1024 values"
    );
    assert!(stage(&wide(41), &[]).is_ok());
}

/// A vertex program passing a position of four floats and a float on.
fn vertex_program() -> Vec<u8> {
    let mut program = Program::new(Shape::Vertex, 0);
    program.inputs = vec![
        element(
            "POSITION",
            Semantic::Arbitrary,
            Component::F32,
            4,
            Some((0, 0)),
        ),
        element(
            "TEXCOORD",
            Semantic::Arbitrary,
            Component::F32,
            1,
            Some((1, 0)),
        ),
    ];
    program.outputs = vec![
        Element {
            interpolation: Interpolation::NoPerspective,
            ..position()
        },
        Element {
            interpolation: Interpolation::Linear,
            ..element(
                "TEXCOORD",
                Semantic::Arbitrary,
                Component::F32,
                1,
                Some((1, 0)),
            )
        },
    ];
    let block = program.entry;
    let types = program.types;
    let module = &mut program.module;
    let load = module.operation(
        Operation::LoadInput,
        types.float,
        types.float,
        &[types.int, types.int, types.byte, types.int],
    );
    let store = module.operation(
        Operation::StoreOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float],
    );
    let undef = module.undef(types.int);
    let zero = module.i32(0);
    for (id, columns) in [(0, 4), (1, 1)] {
        let id = module.i32(id);
        for column in 0..columns {
            let column = module.i8(column);
            let read = module.call_operation(
                block,
                load,
                Operation::LoadInput,
                &[id, zero, column, undef],
            );
            module.call_operation(
                block,
                store,
                Operation::StoreOutput,
                &[id, zero, column, read],
            );
        }
    }
    module.ret(block);
    program.finish(Passes::ALL).container
}

/// A pixel program storing at its texel's dword of the raw buffer at slot
/// 0 of the view heap, rows of [`SIDE`] texels, the bits of the float it
/// reads or, when `numbered`, the primitive id it reads at register 2.
fn pixel_program(numbered: bool) -> Vec<u8> {
    let mut program = Program::new(Shape::Pixel { early_depth: false }, 3);
    program.inputs = vec![
        Element {
            interpolation: Interpolation::NoPerspective,
            used: 0b11,
            ..position()
        },
        Element {
            interpolation: Interpolation::Linear,
            ..element(
                "TEXCOORD",
                Semantic::Arbitrary,
                Component::F32,
                1,
                Some((1, 0)),
            )
        },
    ];
    if numbered {
        program.inputs.push(Element {
            interpolation: Interpolation::Constant,
            ..primitive_id((2, 0))
        });
    }
    let block = program.entry;
    let types = program.types;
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
    let module = &mut program.module;
    let parameters = [types.int, types.int, types.byte, types.int];
    let floats = module.operation(Operation::LoadInput, types.float, types.float, &parameters);
    let integers = module.operation(Operation::LoadInput, types.int, types.int, &parameters);
    let undef = module.undef(types.int);
    let mut read = |function, id: u32, column: u8| {
        let id = module.i32(id);
        let column = module.i8(column);
        module.call_operation(
            block,
            function,
            Operation::LoadInput,
            &[id, zero, column, undef],
        )
    };
    let [x, y] = [read(floats, 0, 0), read(floats, 0, 1)];
    let bits = if numbered {
        read(integers, 2, 0)
    } else {
        let carried = read(floats, 1, 0);
        module.cast(block, Cast::Bitcast, carried, types.int)
    };
    let [x, y] = [x, y].map(|at| module.cast(block, Cast::FpToUi, at, types.int));
    let [side, two] = [SIDE, 2].map(|constant| module.i32(constant));
    let row = module.binary(block, Binary::Mul, y, side);
    let texel = module.binary(block, Binary::Add, row, x);
    let offset = module.binary(block, Binary::Shl, texel, two);
    let store = module.operation(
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
    let mask = module.i8(1);
    let align = module.i32(4);
    module.call_operation(
        block,
        store,
        Operation::RawBufferStore,
        &[view, offset, undef, bits, undef, undef, undef, mask, align],
    );
    module.ret(block);
    program.finish(Passes::ALL).container
}

/// The float carried at `x`, `y` in clip space: linear, so a rectangle
/// carries it on into its fourth corner unchanged.
fn carried([x, y]: [f32; 2]) -> f32 {
    0.25 + 0.5 * x + 0.125 * y
}

/// The card, with a heap whose first view is the buffer of texels the
/// pixel programs write.
struct Card {
    /// The card.
    gpu: Gpu,
    /// The heap.
    heap: DescriptorHeap,
    /// The texels, a dword each.
    texels: Buffer,
}

impl Card {
    /// The card, if there is one.
    fn new() -> Option<Self> {
        let gpu = Gpu::new().ok()?;
        let heap = DescriptorHeap::new(&gpu, 4).unwrap();
        let size = u64::from(SIDE * SIDE * 4);
        let texels = Buffer::committed(&gpu, MemoryKind::System, size, true).unwrap();
        heap.raw_view(&gpu, 0, Some(&texels)).unwrap();
        Some(Self { gpu, heap, texels })
    }

    /// The pipeline of the vertex, geometry and pixel programs, an empty
    /// geometry program standing for none, the vertex program reading
    /// four floats of position and a float from input slots 0 and 1.
    fn pipeline(&self, [vertex, geometry, pixel]: [&[u8]; 3]) -> GraphicsProgram {
        let inputs = [("POSITION", 4), ("TEXCOORD", 1)].map(|(name, columns)| VertexInput {
            name: name.to_owned(),
            index: 0,
            kind: InputKind::Float,
            columns,
        });
        if geometry.is_empty() {
            GraphicsProgram::vertex(&self.gpu, vertex, pixel, &inputs, &[], true)
        } else {
            GraphicsProgram::geometry(&self.gpu, [vertex, geometry, pixel], &inputs, &[], true)
        }
        .unwrap()
    }

    /// The texels the pixel program writes when `program` draws
    /// `vertices`, each its x, y and w, over the target.
    fn draw(&mut self, program: &GraphicsProgram, vertices: &[[f32; 3]]) -> Vec<u32> {
        let bytes: Vec<u8> = vertices
            .iter()
            .flat_map(|&[x, y, w]| [x, y, 0.0, w, carried([x, y])])
            .flat_map(f32::to_le_bytes)
            .collect();
        let size = u64::try_from(bytes.len()).unwrap();
        let buffer = Buffer::committed(&self.gpu, MemoryKind::System, size, false).unwrap();
        assert!(buffer.write(0, &bytes));
        let count = u32::try_from(vertices.len()).unwrap();
        let undrawn = vec![0xFF; usize::try_from(self.texels.size()).unwrap()];
        assert!(self.texels.write(0, &undrawn));
        let heap = &self.heap;
        self.gpu
            .run(|commands| {
                commands.use_heap(heap);
                commands.use_graphics(program);
                commands.draw_triangles((&buffer, 20, &[0, 16]), count, [SIDE, SIDE]);
            })
            .unwrap();
        let mut read = undrawn;
        assert!(self.texels.read(0, &mut read));
        read.as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect()
    }
}

/// The centre of texel `at` of a row or column, in clip space.
fn centre(at: u32) -> f32 {
    (f32::from(u16::try_from(at).unwrap()) + 0.5) / 4.0 - 1.0
}

/// Three corners of the whole target, the corner first, second or third:
/// with the stage every texel is drawn, the float carried on into the
/// fourth corner's half; without it, at least 24 of the 64 texels are
/// not. Three such corners of which one differs in w draw the triangle
/// they make, as without the stage.
#[test]
fn draws_whole_rectangles() {
    let vertex = vertex_program();
    let pixel = pixel_program(false);
    let stage = rectangle_stage(&vertex, Some(&pixel), Passes::ALL)
        .unwrap()
        .container;
    for container in [&vertex, &pixel, &stage] {
        assert_eq!(&signed(container), container);
    }
    let Some(mut card) = Card::new() else {
        return;
    };
    let staged = card.pipeline([&vertex, &stage, &pixel]);
    let plain = card.pipeline([&vertex, &[], &pixel]);
    let [top_left, bottom_left, top_right, bottom_right] = [
        [-1.0, 1.0, 1.0],
        [-1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, -1.0, 1.0],
    ];
    for corners in [
        [top_left, bottom_left, top_right],
        [top_left, bottom_left, bottom_right],
        [top_right, bottom_left, top_left],
    ] {
        let drawn = card.draw(&staged, &corners);
        for (texel, bits) in (0..SIDE * SIDE).zip(drawn) {
            let at = [centre(texel % SIDE), -centre(texel / SIDE)];
            assert_ne!(bits, UNDRAWN, "{corners:?}: texel {texel} not drawn");
            let error = (f32::from_bits(bits) - carried(at)).abs();
            assert!(error < 1e-4, "{corners:?}: texel {texel} off by {error}");
        }
        let undrawn = card
            .draw(&plain, &corners)
            .into_iter()
            .filter(|&bits| bits == UNDRAWN)
            .count();
        assert!(undrawn >= 24, "{corners:?}: {undrawn} texels undrawn");
    }
    for uneven in [1, 2] {
        let mut corners = [top_left, bottom_left, top_right];
        corners[uneven][2] = 2.0;
        let with = card.draw(&staged, &corners);
        let without = card.draw(&plain, &corners);
        assert_eq!(with, without, "w of vertex {uneven} differs");
    }
}

/// Two rectangles side by side before a pixel program reading the
/// primitive id the vertex program does not write: each texel holds the
/// number of the rectangle drawing it.
#[test]
fn numbers_rectangles() {
    let vertex = vertex_program();
    let pixel = pixel_program(true);
    let stage = rectangle_stage(&vertex, Some(&pixel), Passes::ALL)
        .unwrap()
        .container;
    for container in [&pixel, &stage] {
        assert_eq!(&signed(container), container);
    }
    let Some(mut card) = Card::new() else {
        return;
    };
    let staged = card.pipeline([&vertex, &stage, &pixel]);
    let [top, bottom] = [1.0, -1.0];
    let rectangles: Vec<[f32; 3]> = [[-1.0, 0.0], [0.0, 1.0]]
        .into_iter()
        .flat_map(|[left, right]| [[left, top, 1.0], [left, bottom, 1.0], [right, top, 1.0]])
        .collect();
    let numbers = card.draw(&staged, &rectangles);
    for (texel, number) in (0..SIDE * SIDE).zip(numbers) {
        let right = texel % SIDE >= SIDE / 2;
        assert_eq!(number, u32::from(right), "texel {texel}");
    }
}
