//! Texel loads through views declared as four floats: read as integers
//! where their channels are used as integers alone, left where they are
//! used as floats or only kept, and on WARP and the card an integer
//! texture's texels read as they are, with the form and, on Direct3D 12,
//! without it. With `RAVANA_TEST_LAYER_SHAPES` naming a folder, the
//! programs are written there for the layer's translator; in the test
//! lane on Linux the program the switches give runs under the layer.

use ravana_d3d::{
    Buffer, ComputeProgram, DescriptorHeap, MemoryKind, TexelFormat, Texture, TextureView,
};

use crate::dxil::op::{Operation, properties};
use crate::dxil::pairs::operation_code;
use crate::dxil::tests::signed;
use crate::dxil::{Binary, Cast, Passes, Value};
use crate::emit::program::{HeapAccess, Program, Shape};
use crate::emit::switches::lower_switches;
use crate::lower::card::gpus;
use crate::lower::options::LayerForms;

/// The kind code of a 2D texture.
const TEXTURE_2D: u32 = 2;

/// The threads of the tests' group, one texel each.
const THREADS: u32 = 64;

/// How the tests' program uses the channel it loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// Adds 1 to its bits as an integer.
    Integer,
    /// Adds 1.0 to it as a float and keeps the sum's bits.
    Float,
    /// Keeps its bits as they are.
    Bits,
}

/// A program of [`THREADS`] threads given `forms`, its module open: each
/// thread loads texel `(thread, 0)` of the texture at slot 1 of the heap
/// through a view declared as four floats, uses its first channel as
/// `used` says, and stores the result at its dword of the raw view at
/// slot 0.
fn texel_program(forms: LayerForms, used: Use) -> Program {
    let mut program = Program::new(
        Shape::Compute {
            threads: [THREADS, 1, 1],
        },
        3,
    )
    .with_layer(forms);
    let entry = program.entry;
    let [zero, one] = [0, 1].map(|value| program.module.i32(value));
    let view = |properties| HeapAccess {
        sampler: false,
        non_uniform: false,
        properties,
        bounded: false,
    };
    let output = program.heap(
        entry,
        zero,
        view([properties::RAW_BUFFER | properties::WRITABLE, 0]),
    );
    let texture = program.heap(entry, one, view([TEXTURE_2D, properties::FOUR_FLOATS]));
    let types = program.types;
    let int = types.int;
    let module = &mut program.module;
    let thread = module.operation(Operation::ThreadId, int, int, &[int]);
    let x = module.call_operation(entry, thread, Operation::ThreadId, &[zero]);
    let texel_type = module.result_type(types.float);
    let load = module.operation(
        Operation::TextureLoad,
        types.float,
        texel_type,
        &[types.handle, int, int, int, int, int, int, int],
    );
    let undef = module.undef(int);
    let texel = module.call_operation(
        entry,
        load,
        Operation::TextureLoad,
        &[texture, zero, x, zero, undef, undef, undef, undef],
    );
    let channel = module.extract(entry, texel, 0);
    let value = match used {
        Use::Integer => {
            let bits = module.cast(entry, Cast::Bitcast, channel, int);
            module.binary(entry, Binary::Add, bits, one)
        }
        Use::Float => {
            let unit = module.f32(1.0_f32.to_bits());
            let sum = module.binary(entry, Binary::FAdd, channel, unit);
            module.cast(entry, Cast::Bitcast, sum, int)
        }
        Use::Bits => module.cast(entry, Cast::Bitcast, channel, int),
    };
    let two = module.i32(2);
    let at = module.binary(entry, Binary::Shl, x, two);
    let store = module.operation(
        Operation::RawBufferStore,
        int,
        types.void,
        &[types.handle, int, int, int, int, int, int, types.byte, int],
    );
    let mask = module.i8(1);
    let four = module.i32(4);
    module.call_operation(
        entry,
        store,
        Operation::RawBufferStore,
        &[output, at, undef, value, undef, undef, undef, mask, four],
    );
    module.ret(entry);
    program
}

/// The validated container of `program`, finished.
fn finished(program: Program) -> Vec<u8> {
    signed(&program.finish(Passes::ALL).container)
}

/// The names of the functions `module`'s texel loads call.
fn load_names(module: &crate::dxil::Module) -> Vec<String> {
    module
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter().copied())
        .filter(|&at| operation_code(module, at) == Some(Operation::TextureLoad as u32))
        .filter_map(|at| match &module.instructions[at as usize].op {
            crate::dxil::Op::Call(Value::Function(function), _) => {
                Some(module.functions[*function as usize].name.clone())
            }
            _ => None,
        })
        .collect()
}

/// A load whose first channel is used as an integer reads integers through
/// a view declared so, its channel's cast to bits gone; one used as a
/// float, and one whose bits are only kept, are left.
#[test]
fn channels_used_as_integers_alone_are_read_as_integers() {
    let mut program = texel_program(LayerForms::NONE, Use::Integer);
    assert_eq!(load_names(&program.module), ["dx.op.textureLoad.f32"]);
    assert!(program.module.integer_loads());
    assert_eq!(load_names(&program.module), ["dx.op.textureLoad.i32"]);
    let casts = program.module.blocks[0]
        .instructions
        .iter()
        .filter(|&&at| {
            matches!(
                program.module.instructions[at as usize].op,
                crate::dxil::Op::Cast(Cast::Bitcast, _)
            )
        })
        .count();
    assert_eq!(casts, 0);
    assert!(!program.module.integer_loads());
    for used in [Use::Float, Use::Bits] {
        let mut program = texel_program(LayerForms::NONE, used);
        assert!(!program.module.integer_loads(), "{used:?}");
        assert_eq!(load_names(&program.module), ["dx.op.textureLoad.f32"]);
    }
}

/// A finished program reads integers where it is told the form, as
/// written without it where this switch's form is left out.
#[test]
fn programs_take_the_form_where_told() {
    let plain = finished(texel_program(LayerForms::NONE, Use::Integer));
    assert_ne!(
        finished(texel_program(LayerForms::INTEGER_LOADS, Use::Integer)),
        plain
    );
    assert_eq!(
        finished(texel_program(
            LayerForms::ALL.without(LayerForms::INTEGER_LOADS),
            Use::Integer
        )),
        plain
    );
}

/// The texels of a 64 by 1 texture of 32-bit unsigned integers.
fn texels() -> Vec<u32> {
    (0..THREADS).map(|texel| texel * 3 + 7).collect()
}

/// On WARP and the card, and under the layer in the test lane, a program
/// adding 1 to each texel of a texture of 32-bit unsigned integers it
/// loads through a view declared as four floats stores each texel plus 1,
/// given the integer form; and so does the program the switches give,
/// which on Direct3D 12 reads the bits either way. Where
/// `RAVANA_TEST_LAYER_SHAPES` names a folder, both programs are written
/// there.
#[test]
fn integer_texels_are_read_as_they_are() {
    let kept = lower_switches(|name| std::env::var(name).ok()).layer;
    let switched = if kept.keeps(LayerForms::INTEGER_LOADS) {
        LayerForms::INTEGER_LOADS
    } else {
        LayerForms::NONE
    };
    let formed = finished(texel_program(LayerForms::INTEGER_LOADS, Use::Integer));
    let told = finished(texel_program(switched, Use::Integer));
    if let Some(folder) = std::env::var_os("RAVANA_TEST_LAYER_SHAPES") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let plain = finished(texel_program(LayerForms::NONE, Use::Integer));
        std::fs::write(folder.join("integer-texels.plain.dxil"), &plain).unwrap();
        std::fs::write(folder.join("integer-texels.formed.dxil"), &formed).unwrap();
    }
    let texels = texels();
    let expected: Vec<u32> = texels.iter().map(|texel| texel + 1).collect();
    let bytes: Vec<u8> = texels
        .iter()
        .flat_map(|texel| texel.to_le_bytes())
        .collect();
    for mut gpu in gpus() {
        let texture = Texture::new(&gpu, TexelFormat::R32Uint, [THREADS, 1, 1], false).unwrap();
        texture.upload(&mut gpu, &bytes).unwrap();
        for program in [&formed, &told] {
            let code = ComputeProgram::from_dxil(&gpu, program, &[], true).unwrap();
            let output =
                Buffer::committed(&gpu, MemoryKind::System, u64::from(THREADS) * 4, true).unwrap();
            let heap = DescriptorHeap::new(&gpu, 4).unwrap();
            heap.raw_view(&gpu, 0, Some(&output)).unwrap();
            heap.texture_view(&gpu, 1, &texture, TextureView::Single, false)
                .unwrap();
            gpu.run(|commands| {
                commands.use_heap(&heap);
                commands.use_program(&code);
                commands.dispatch(1, 1, 1);
            })
            .unwrap();
            let mut read = vec![0; THREADS as usize * 4];
            assert!(output.read(0, &mut read));
            let stored: Vec<u32> = read
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_le_bytes(*word))
                .collect();
            assert_eq!(stored, expected, "integer form {}", program == &formed);
        }
    }
}
