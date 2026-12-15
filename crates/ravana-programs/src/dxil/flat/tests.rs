//! Groups declared as one row: which groups are, the body's reads of each
//! thread's place made from its flat number, a body reading a quad's lanes
//! left as it is, and on the card a group of 8 by 4 threads declared as one
//! row storing what the plain one does. With `RAVANA_TEST_LAYER_SHAPES`
//! naming a folder, both programs are written there for the layer's
//! translator.

use ravana_d3d::{Buffer, ComputeProgram, DescriptorHeap, MemoryKind};

use super::flat_group;
use crate::dxil::op::{Operation, properties};
use crate::dxil::pairs::operation_code;
use crate::dxil::tests::signed;
use crate::dxil::{Binary, Block, Module, Passes, Value};
use crate::emit::program::{HeapAccess, Program, Shape};
use crate::lower::card::gpus_of_wave;
use crate::lower::options::LayerForms;

/// The group the tests declare: 8 by 4 threads, a wave of 32 lanes.
const THREADS: [u32; 3] = [8, 4, 1];

/// The lanes of the tests' waves.
const LANES: u32 = 32;

/// The groups the card test dispatches along x.
const GROUPS: u32 = 2;

/// A group is declared as one row where its width is no multiple of the
/// wave and its threads are.
#[test]
fn groups_of_a_width_no_wave_divides_are_declared_as_one_row() {
    assert!(flat_group([8, 4, 1], 32));
    assert!(flat_group([16, 2, 2], 32));
    assert!(!flat_group([64, 1, 1], 32));
    assert!(!flat_group([32, 2, 1], 32));
    assert!(!flat_group([8, 2, 1], 32));
    assert!(!flat_group([6, 4, 1], 32));
    assert!(!flat_group([8, 4, 1], 0));
}

/// The codes of the DXIL operations the blocks of `module` call.
fn codes(module: &Module) -> Vec<u32> {
    module
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter().copied())
        .filter_map(|at| operation_code(module, at))
        .collect()
}

/// A compute body reading each thread's place in its group along every
/// axis and in the dispatch along x and y, summed, and with `quad` a
/// quad's sum too, in one block.
fn reads(module: &mut Module, quad: bool) -> Block {
    let int = module.int(32);
    let byte = module.int(8);
    module.entry("main");
    let entry = module.block();
    let in_group = module.operation(Operation::ThreadIdInGroup, int, int, &[int]);
    let in_dispatch = module.operation(Operation::ThreadId, int, int, &[int]);
    let axes = [0, 1, 2].map(|axis| module.i32(axis));
    let mut sum = module.i32(0);
    for axis in axes {
        let place = module.call_operation(entry, in_group, Operation::ThreadIdInGroup, &[axis]);
        sum = module.binary(entry, Binary::Add, sum, place);
    }
    for axis in &axes[..2] {
        let place = module.call_operation(entry, in_dispatch, Operation::ThreadId, &[*axis]);
        sum = module.binary(entry, Binary::Add, sum, place);
    }
    if quad {
        let across = module.operation(Operation::QuadOp, int, int, &[int, byte]);
        let kind = module.i8(0);
        module.call_operation(entry, across, Operation::QuadOp, &[sum, kind]);
    }
    module.ret(entry);
    entry
}

/// Every read of a thread's place goes, the flat number read once at the
/// entry block's start and the group's place along each axis of the
/// dispatch read once; a body reading a quad's lanes is left as it is.
#[test]
fn places_are_made_from_the_flat_number() {
    let mut module = Module::new();
    let entry = reads(&mut module, false);
    let before = codes(&module);
    assert_eq!(before.iter().filter(|&&code| code == 95).count(), 3);
    assert_eq!(before.iter().filter(|&&code| code == 93).count(), 2);
    assert!(module.flat_threads(THREADS));
    let after = codes(&module);
    assert!(!after.contains(&95) && !after.contains(&93), "{after:?}");
    assert_eq!(after.iter().filter(|&&code| code == 96).count(), 1);
    assert_eq!(after.iter().filter(|&&code| code == 94).count(), 2);
    let first = module.blocks[entry.0 as usize].instructions[0];
    assert_eq!(operation_code(&module, first), Some(96));
    let mut quad = Module::new();
    reads(&mut quad, true);
    let instructions = quad.blocks[0].instructions.clone();
    assert!(!quad.flat_threads(THREADS));
    assert_eq!(quad.blocks[0].instructions, instructions);
}

/// The raw store of `value` at byte `at` of `view`, in `block`.
fn store(program: &mut Program, block: Block, view: Value, at: Value, value: Value) {
    let types = program.types;
    let module = &mut program.module;
    let function = module.operation(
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
    let undef = module.undef(types.int);
    let mask = module.i8(1);
    let four = module.i32(4);
    module.call_operation(
        block,
        function,
        Operation::RawBufferStore,
        &[view, at, undef, value, undef, undef, undef, mask, four],
    );
}

/// A compute program of a group of [`THREADS`] in waves of [`LANES`],
/// given `forms`: each thread stores its place in its group, x, y and z a
/// byte each, and its place in the dispatch, x and y 16 bits each, at its
/// group's 32 threads past its group and its flat number, two dwords a
/// thread, through the raw view at slot 0 of the heap.
fn grid(forms: LayerForms) -> Vec<u8> {
    let mut program = Program::new(Shape::Compute { threads: THREADS }, 3).with_layer(forms);
    program.wave_size = Some(LANES);
    let entry = program.entry;
    let zero = program.module.i32(0);
    let view = program.heap(
        entry,
        zero,
        HeapAccess {
            sampler: false,
            non_uniform: false,
            properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
            bounded: false,
        },
    );
    let int = program.types.int;
    let module = &mut program.module;
    let in_group = module.operation(Operation::ThreadIdInGroup, int, int, &[int]);
    let in_dispatch = module.operation(Operation::ThreadId, int, int, &[int]);
    let flat_id = module.operation(Operation::FlattenedThreadIdInGroup, int, int, &[]);
    let group_id = module.operation(Operation::GroupId, int, int, &[int]);
    let axes = [0, 1, 2].map(|axis| module.i32(axis));
    let local = axes
        .map(|axis| module.call_operation(entry, in_group, Operation::ThreadIdInGroup, &[axis]));
    let global = [axes[0], axes[1]]
        .map(|axis| module.call_operation(entry, in_dispatch, Operation::ThreadId, &[axis]));
    let flat = module.call_operation(entry, flat_id, Operation::FlattenedThreadIdInGroup, &[]);
    let group = module.call_operation(entry, group_id, Operation::GroupId, &[axes[0]]);
    let [eight, sixteen, lanes, three, four] = [8, 16, LANES, 3, 4].map(|value| module.i32(value));
    let y = module.binary(entry, Binary::Shl, local[1], eight);
    let z = module.binary(entry, Binary::Shl, local[2], sixteen);
    let packed = module.binary(entry, Binary::Or, local[0], y);
    let packed = module.binary(entry, Binary::Or, packed, z);
    let row = module.binary(entry, Binary::Shl, global[1], sixteen);
    let spread = module.binary(entry, Binary::Or, global[0], row);
    let base = module.binary(entry, Binary::Mul, group, lanes);
    let thread = module.binary(entry, Binary::Add, base, flat);
    let at = module.binary(entry, Binary::Shl, thread, three);
    let next = module.binary(entry, Binary::Add, at, four);
    store(&mut program, entry, view, at, packed);
    store(&mut program, entry, view, next, spread);
    program.module.ret(entry);
    let container = program.finish(Passes::ALL).container;
    signed(&container)
}

/// What the threads of [`grid`]'s program store, two dwords a thread.
fn expected() -> Vec<u32> {
    let mut words = Vec::new();
    for group in 0..GROUPS {
        for flat in 0..THREADS[0] * THREADS[1] {
            let (x, y) = (flat % THREADS[0], flat / THREADS[0]);
            words.push(x | y << 8);
            words.push((group * THREADS[0] + x) | y << 16);
        }
    }
    words
}

/// The group of 8 by 4 threads declared as one row stores on the card what
/// the plain one does, each thread its own places, and both validate;
/// where `RAVANA_TEST_LAYER_SHAPES` names a folder, both are written there.
#[test]
fn a_group_declared_as_one_row_stores_what_the_plain_one_does() {
    let plain = grid(LayerForms::NONE);
    let flat = grid(LayerForms::FLAT_GROUPS);
    assert_ne!(plain, flat);
    assert_eq!(
        grid(LayerForms::ALL.without(LayerForms::FLAT_GROUPS)),
        plain
    );
    if let Some(folder) = std::env::var_os("RAVANA_TEST_LAYER_SHAPES") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("group-8x4.plain.dxil"), &plain).unwrap();
        std::fs::write(folder.join("group-8x4.formed.dxil"), &flat).unwrap();
    }
    let words = expected();
    for mut gpu in gpus_of_wave(LANES) {
        for program in [&plain, &flat] {
            let code = ComputeProgram::from_dxil(&gpu, program, &[], true).unwrap();
            let bytes = u64::try_from(words.len() * 4).unwrap();
            let output = Buffer::committed(&gpu, MemoryKind::System, bytes, true).unwrap();
            let heap = DescriptorHeap::new(&gpu, 4).unwrap();
            heap.raw_view(&gpu, 0, Some(&output)).unwrap();
            gpu.run(|commands| {
                commands.use_heap(&heap);
                commands.use_program(&code);
                commands.dispatch(GROUPS, 1, 1);
            })
            .unwrap();
            let mut read = vec![0; words.len() * 4];
            assert!(output.read(0, &mut read));
            let stored: Vec<u32> = read
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_le_bytes(*word))
                .collect();
            assert_eq!(stored, words);
        }
    }
}
