//! Programs that complete a pipeline of one translated program, so it can
//! be built alone: a vertex program that feeds a pixel program, writing 0
//! to every input the pixel program reads that a vertex program gives, as
//! the pixel program declares it, and the position where it reads none,
//! the inputs the rasteriser makes itself being left to it; and a pixel
//! program writing 0, after a vertex or mesh program.

use crate::dxil::Passes;
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::emit::console_signature::default_interpolation;
use crate::emit::program::{Finished, Program, Shape};

/// Whether a vertex program gives an input of `semantic` to the pixel
/// program, rather than the rasteriser.
const fn fed(semantic: Semantic) -> bool {
    matches!(
        semantic,
        Semantic::Arbitrary
            | Semantic::Position
            | Semantic::ClipDistance
            | Semantic::CullDistance
            | Semantic::RenderTargetArrayIndex
            | Semantic::ViewportArrayIndex
    )
}

/// The vertex program feeding a pixel program whose inputs are `inputs`:
/// the inputs a vertex program gives, each written 0 in every row and
/// column and declared so, interpolated as the input says or, where it
/// says nothing, as an element of its kind is by default; and a position
/// in the first free row where the pixel program reads none. A signature
/// read from a container says neither, and the host refuses a pixel
/// program's input that the vertex program declares never written.
pub fn feeding(inputs: &[Element]) -> Finished {
    let mut outputs: Vec<Element> = inputs
        .iter()
        .filter(|input| fed(input.semantic))
        .map(|input| Element {
            interpolation: match input.interpolation {
                Interpolation::Undefined => default_interpolation(input.semantic, input.component),
                given => given,
            },
            used: (1 << input.columns) - 1,
            ..input.clone()
        })
        .collect();
    if !outputs
        .iter()
        .any(|output| output.semantic == Semantic::Position)
    {
        let row = outputs
            .iter()
            .filter_map(|output| output.start.map(|(row, _)| row + output.rows))
            .max()
            .unwrap_or(0);
        outputs.push(Element {
            name: String::from("SV_Position"),
            index: 0,
            semantic: Semantic::Position,
            component: Component::F32,
            interpolation: Interpolation::NoPerspective,
            rows: 1,
            columns: 4,
            start: Some((row, 0)),
            used: 0xF,
        });
    }
    let mut program = Program::new(Shape::Vertex, 0);
    let block = program.entry;
    for (id, output) in (0_u32..).zip(&outputs) {
        let types = program.types;
        let (ty, zero) = match output.component {
            Component::F32 => (types.float, program.module.f32(0)),
            _ => (types.int, program.module.i32(0)),
        };
        let function = program.module.operation(
            Operation::StoreOutput,
            ty,
            types.void,
            &[types.int, types.int, types.byte, ty],
        );
        let id = program.module.i32(id);
        for row in 0..output.rows {
            let row = program.module.i32(row);
            for column in 0..output.columns {
                let column = program.module.i8(column);
                program.module.call_operation(
                    block,
                    function,
                    Operation::StoreOutput,
                    &[id, row, column, zero],
                );
            }
        }
    }
    program.outputs = outputs;
    program.module.ret(block);
    program.finish(Passes::ALL)
}

/// A pixel program writing 0 to its one render target, which finishes the
/// pipeline of a vertex or mesh program built alone.
pub fn plain_pixel() -> Finished {
    let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
    program.outputs = vec![Element {
        name: String::from("SV_Target"),
        index: 0,
        semantic: Semantic::Target,
        component: Component::F32,
        interpolation: Interpolation::Undefined,
        rows: 1,
        columns: 4,
        start: Some((0, 0)),
        used: 0xF,
    }];
    let block = program.entry;
    let types = program.types;
    let zero = program.module.f32(0);
    let function = program.module.operation(
        Operation::StoreOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float],
    );
    let id = program.module.i32(0);
    let row = program.module.i32(0);
    for column in 0..4 {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            function,
            Operation::StoreOutput,
            &[id, row, column, zero],
        );
    }
    program.module.ret(block);
    program.finish(Passes::ALL)
}

#[cfg(test)]
mod tests {
    use ravana_d3d::{Gpu, GraphicsProgram};

    use super::{feeding, plain_pixel};
    use crate::container::{Container, Tag};
    use crate::dxil::Passes;
    use crate::dxil::op::Operation;
    use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
    use crate::dxil::tests::signed;
    use crate::dxil::{Binary, Cast};
    use crate::emit::console_signature::elements;
    use crate::emit::program::{Finished, Program, Shape};

    /// An input `name` of `semantic`, `columns` of `component` at `row`.
    fn input(
        name: &str,
        semantic: Semantic,
        component: Component,
        columns: u8,
        row: u32,
    ) -> Element {
        Element {
            name: name.to_owned(),
            index: 0,
            semantic,
            component,
            interpolation: if component == Component::F32 {
                Interpolation::Linear
            } else {
                Interpolation::Constant
            },
            rows: 1,
            columns,
            start: Some((row, 0)),
            used: (1 << columns) - 1,
        }
    }

    /// A pixel program reading a coordinate pair, an integer and whether
    /// its primitive faces the viewer is fed a program writing the pair, the
    /// integer and a position after them, not the facing, which the
    /// validator takes; one reading the position is fed it where it reads
    /// it.
    #[test]
    fn feeds_what_a_vertex_program_gives() {
        let inputs = [
            input("TEXCOORD", Semantic::Arbitrary, Component::F32, 2, 0),
            input("MATERIAL", Semantic::Arbitrary, Component::U32, 1, 1),
            input(
                "SV_IsFrontFace",
                Semantic::IsFrontFace,
                Component::U32,
                1,
                2,
            ),
        ];
        let fed = feeding(&inputs);
        assert_eq!(signed(&fed.container), fed.container);
        let mut positioned = vec![input(
            "SV_Position",
            Semantic::Position,
            Component::F32,
            4,
            0,
        )];
        positioned.push(input("TEXCOORD", Semantic::Arbitrary, Component::F32, 4, 1));
        let fed = feeding(&positioned);
        assert_eq!(signed(&fed.container), fed.container);
        let plain = plain_pixel();
        assert_eq!(signed(&plain.container), plain.container);
    }

    /// A pixel program reading every column of its inputs, three float
    /// coordinates of four, four and two columns and an integer, and
    /// writing their sum to each channel of its target.
    fn reading_pixel() -> Finished {
        let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
        program.inputs = [(0, 4), (1, 4), (2, 2)]
            .into_iter()
            .map(|(index, columns)| Element {
                index,
                ..input(
                    "TEXCOORD",
                    Semantic::Arbitrary,
                    Component::F32,
                    columns,
                    index,
                )
            })
            .chain([input("MATERIAL", Semantic::Arbitrary, Component::U32, 1, 3)])
            .collect();
        program.outputs = plain_pixel_target();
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
        let zero = program.module.i32(0);
        let vertex = program.module.undef(types.int);
        let mut sum = program.module.f32(0);
        for (id, element) in (0_u32..).zip(program.inputs.clone()) {
            let id = program.module.i32(id);
            for column in 0..element.columns {
                let column = program.module.i8(column);
                let arguments = [id, zero, column, vertex];
                let value = if element.component == Component::F32 {
                    program
                        .module
                        .call_operation(block, floats, Operation::LoadInput, &arguments)
                } else {
                    let loaded = program.module.call_operation(
                        block,
                        integers,
                        Operation::LoadInput,
                        &arguments,
                    );
                    program
                        .module
                        .cast(block, Cast::UiToFp, loaded, types.float)
                };
                sum = program.module.binary(block, Binary::FAdd, sum, value);
            }
        }
        let store = program.module.operation(
            Operation::StoreOutput,
            types.float,
            types.void,
            &[types.int, types.int, types.byte, types.float],
        );
        for column in 0..4 {
            let column = program.module.i8(column);
            program.module.call_operation(
                block,
                store,
                Operation::StoreOutput,
                &[zero, zero, column, sum],
            );
        }
        program.module.ret(block);
        program.finish(Passes::ALL)
    }

    /// The one render target of a pixel program, four floats.
    fn plain_pixel_target() -> Vec<Element> {
        vec![Element {
            name: String::from("SV_Target"),
            index: 0,
            semantic: Semantic::Target,
            component: Component::F32,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns: 4,
            start: Some((0, 0)),
            used: 0xF,
        }]
    }

    /// A pixel program's inputs as its own container's signature gives
    /// them, which say nothing of how they are interpolated or which
    /// channels a vertex program writes, are fed by a vertex program the
    /// host links to it: the pipeline of the two builds on WARP and on the
    /// card, where a program declaring them never written was refused.
    #[test]
    fn feeds_inputs_read_from_a_container() {
        let pixel = reading_pixel();
        assert_eq!(signed(&pixel.container), pixel.container);
        let container = Container::parse(&pixel.container).unwrap();
        let inputs: Vec<Element> = elements(container.part(Tag::ISG1))
            .unwrap()
            .into_iter()
            .map(|console| console.element)
            .collect();
        assert_eq!(inputs.len(), 4);
        let fed = feeding(&inputs);
        assert_eq!(signed(&fed.container), fed.container);
        for gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
            let built = GraphicsProgram::vertex_sampled(
                &gpu,
                [&fed.container, &pixel.container],
                &[],
                &[],
                &[],
                false,
            );
            assert!(built.is_ok(), "{:?}", built.err());
        }
    }
}
