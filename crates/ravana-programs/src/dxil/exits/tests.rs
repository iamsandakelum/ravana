//! A loop gone back to from two blocks, and a block going back to two
//! loops' headers, each given one latch, and a loop left both by returning
//! and by going on given one return, the shapes checked, the programs
//! validated, and on WARP and the card each storing what the plain one
//! does. With `RAVANA_TEST_LAYER_SHAPES` naming a folder, the programs are
//! written there, plain and given the form, for the layer's translator.

use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, RootParameter};

use super::{dominates, graph};
use crate::dxil::op::{Operation, properties};
use crate::dxil::pairs::dominators as dominators_of;
use crate::dxil::tests::{compute_program, signed};
use crate::dxil::{Binary, Block, Module, Passes, Predicate, Value};
use crate::emit::program::{HeapAccess, Program, Shape};
use crate::lower::card::gpus;
use crate::lower::options::LayerForms;

/// The rounds of the loop gone back to from two blocks.
const ROUNDS: u32 = 20;

/// The outer loop's rounds of the loops sharing a block.
const OUTER: u32 = 4;

/// The inner loop's rounds of the loops sharing a block.
const INNER: u32 = 3;

/// The groups of 64 threads the card tests run.
const GROUPS: u32 = 4;

/// The reads and writes of the raw buffer a test program works on.
struct Access {
    /// The buffer's handle.
    target: Value,
    /// The raw load's declaration.
    load: Value,
    /// The raw store's declaration.
    store: Value,
}

impl Access {
    /// The dword at byte `at` of the buffer, read in `block`.
    fn read(&self, module: &mut Module, block: Block, at: Value) -> Value {
        let int = module.int(32);
        let undef = module.undef(int);
        let mask = module.i8(1);
        let four = module.i32(4);
        let loaded = module.call_operation(
            block,
            self.load,
            Operation::RawBufferLoad,
            &[self.target, at, undef, mask, four],
        );
        module.extract(block, loaded, 0)
    }

    /// Stores `value` at byte `at` of the buffer, in `block`.
    fn write(&self, module: &mut Module, block: Block, at: Value, value: Value) {
        let int = module.int(32);
        let undef = module.undef(int);
        let mask = module.i8(1);
        let four = module.i32(4);
        module.call_operation(
            block,
            self.store,
            Operation::RawBufferStore,
            &[
                self.target,
                at,
                undef,
                value,
                undef,
                undef,
                undef,
                mask,
                four,
            ],
        );
    }
}

/// The raw load and store declarations of `module`, on `target`.
fn access(module: &mut Module, target: Value) -> Access {
    let int = module.int(32);
    let byte = module.int(8);
    let void = module.void();
    let handle = module.handle_type();
    let words = module.result_type(int);
    let load = module.operation(
        Operation::RawBufferLoad,
        int,
        words,
        &[handle, int, int, byte, int],
    );
    let store = module.operation(
        Operation::RawBufferStore,
        int,
        void,
        &[handle, int, int, int, int, int, int, byte, int],
    );
    Access {
        target,
        load,
        store,
    }
}

/// The dispatch thread id along x, read in `block`.
fn thread_id(module: &mut Module, block: Block) -> Value {
    let int = module.int(32);
    let thread = module.operation(Operation::ThreadId, int, int, &[int]);
    let zero = module.i32(0);
    module.call_operation(block, thread, Operation::ThreadId, &[zero])
}

/// The handle of the raw buffer at `u0`, made in `block`.
fn bound_buffer(module: &mut Module, block: Block) -> Value {
    let int = module.int(32);
    let bit = module.int(1);
    let void = module.void();
    let handle = module.handle_type();
    let binding = module.binding_type();
    let props = module.properties_type();
    let from_binding = module.operation(
        Operation::CreateHandleFromBinding,
        void,
        handle,
        &[binding, int, bit],
    );
    let annotate = module.operation(Operation::AnnotateHandle, void, handle, &[handle, props]);
    let zero = module.i32(0);
    let class = module.i8(1);
    let range = module.aggregate(binding, &[zero, zero, zero, class]);
    let no = module.bool(false);
    let bound = module.call_operation(
        block,
        from_binding,
        Operation::CreateHandleFromBinding,
        &[range, zero, no],
    );
    let kind = module.i32(properties::RAW_BUFFER | properties::WRITABLE);
    let described = module.aggregate(props, &[kind, zero]);
    module.call_operation(
        block,
        annotate,
        Operation::AnnotateHandle,
        &[bound, described],
    )
}

/// A thread's seed: the dword at its index past 16.
fn seed(module: &mut Module, block: Block, buffer: &Access, id: Value) -> (Value, Value) {
    let two = module.i32(2);
    let place = module.binary(block, Binary::Shl, id, two);
    let sixty_four = module.i32(64);
    let from = module.binary(block, Binary::Add, place, sixty_four);
    (buffer.read(module, block, from), place)
}

/// Stores `value` at the thread's index past 512, its byte `place` past
/// 2,048, in `block`, and returns.
fn finish(module: &mut Module, block: Block, buffer: &Access, place: Value, value: Value) {
    let outputs = module.i32(2048);
    let to = module.binary(block, Binary::Add, place, outputs);
    buffer.write(module, block, to, value);
    module.ret(block);
}

/// A loop from `entry` gone back to from two blocks: [`ROUNDS`] rounds, an
/// odd value tripled and one added, an even one halved, each way going
/// back through a latch of its own; the thread's seed in, the result
/// stored. The blocks: entry, header, odd, its latch, even, its latch,
/// exit.
fn two_latches(module: &mut Module, entry: Block, buffer: &Access, id: Value) {
    let int = module.int(32);
    let [header, odd, odd_latch, even, even_latch, exit] = [(); 6].map(|()| module.block());
    let (start, place) = seed(module, entry, buffer, id);
    module.jump(entry, header);
    let round = module.phi(header, int);
    let value = module.phi(header, int);
    let [zero, one, three, rounds] = [0, 1, 3, ROUNDS].map(|constant| module.i32(constant));
    let bit = module.binary(header, Binary::And, value, one);
    let is_odd = module.compare(header, Predicate::Ne, bit, zero);
    module.branch(header, is_odd, odd, even);
    let product = module.binary(odd, Binary::Mul, value, three);
    let tripled = module.binary(odd, Binary::Add, product, one);
    let odd_next = module.binary(odd, Binary::Add, round, one);
    let odd_more = module.compare(odd, Predicate::ULt, odd_next, rounds);
    module.branch(odd, odd_more, odd_latch, exit);
    module.jump(odd_latch, header);
    let halved = module.binary(even, Binary::LShr, value, one);
    let even_next = module.binary(even, Binary::Add, round, one);
    let even_more = module.compare(even, Predicate::ULt, even_next, rounds);
    module.branch(even, even_more, even_latch, exit);
    module.jump(even_latch, header);
    for (phi, first, from_odd, from_even) in [
        (round, zero, odd_next, even_next),
        (value, start, tripled, halved),
    ] {
        module.incoming(phi, first, entry);
        module.incoming(phi, from_odd, odd_latch);
        module.incoming(phi, from_even, even_latch);
    }
    let result = module.phi(exit, int);
    module.incoming(result, tripled, odd);
    module.incoming(result, halved, even);
    finish(module, exit, buffer, place, result);
}

/// What a thread of seed `seed` stores from [`two_latches`].
fn two_latches_result(seed: u32) -> u32 {
    (0..ROUNDS).fold(seed, |value, _| {
        if value & 1 == 1 {
            value.wrapping_mul(3).wrapping_add(1)
        } else {
            value >> 1
        }
    })
}

/// Two loops from `entry` sharing a block: [`OUTER`] rounds of an outer
/// loop, each of [`INNER`] rounds of an inner one multiplying the value by
/// 5 and adding the outer round, whose header ends the inner rounds going
/// back to itself or to the outer header. The blocks: entry, outer header,
/// inner header, exit.
fn shared_latch(module: &mut Module, entry: Block, buffer: &Access, id: Value) {
    let int = module.int(32);
    let [outer, inner, exit] = [(); 3].map(|()| module.block());
    let (start, place) = seed(module, entry, buffer, id);
    module.jump(entry, outer);
    let [zero, one, five, outer_rounds, inner_rounds] =
        [0, 1, 5, OUTER, INNER].map(|constant| module.i32(constant));
    let outer_round = module.phi(outer, int);
    let kept = module.phi(outer, int);
    let go = module.compare(outer, Predicate::ULt, outer_round, outer_rounds);
    module.branch(outer, go, inner, exit);
    let inner_round = module.phi(inner, int);
    let value = module.phi(inner, int);
    let product = module.binary(inner, Binary::Mul, value, five);
    let worked = module.binary(inner, Binary::Add, product, outer_round);
    let inner_next = module.binary(inner, Binary::Add, inner_round, one);
    let outer_next = module.binary(inner, Binary::Add, outer_round, one);
    let again = module.compare(inner, Predicate::ULt, inner_next, inner_rounds);
    module.branch(inner, again, inner, outer);
    module.incoming(outer_round, zero, entry);
    module.incoming(outer_round, outer_next, inner);
    module.incoming(kept, start, entry);
    module.incoming(kept, worked, inner);
    module.incoming(inner_round, zero, outer);
    module.incoming(inner_round, inner_next, inner);
    module.incoming(value, kept, outer);
    module.incoming(value, worked, inner);
    finish(module, exit, buffer, place, kept);
}

/// What a thread of seed `seed` stores from [`shared_latch`].
fn shared_latch_result(seed: u32) -> u32 {
    (0..OUTER).fold(seed, |value, round| {
        (0..INNER).fold(value, |value, _| value.wrapping_mul(5).wrapping_add(round))
    })
}

/// A loop from `entry` with two ways out, one returning and one going on
/// to code the entry also reaches: a thread whose seed is a multiple of 4
/// skips the loop; otherwise up to [`ROUNDS`] rounds of tripling and
/// adding one, a round whose value is 5 past a multiple of 8 storing its
/// round past `0xFFFF_0000` and returning, the others storing the value
/// after. The blocks: entry, header, returning, body, latch, after.
fn return_and_go_on(module: &mut Module, entry: Block, buffer: &Access, id: Value) {
    let int = module.int(32);
    let [header, returning, body, latch, after] = [(); 5].map(|()| module.block());
    let (start, place) = seed(module, entry, buffer, id);
    let [zero, one, three, five, seven, rounds, marker] =
        [0, 1, 3, 5, 7, ROUNDS, 0xFFFF_0000].map(|constant| module.i32(constant));
    let low = module.binary(entry, Binary::And, start, three);
    let skip = module.compare(entry, Predicate::Eq, low, zero);
    module.branch(entry, skip, after, header);
    let round = module.phi(header, int);
    let value = module.phi(header, int);
    let eighth = module.binary(header, Binary::And, value, seven);
    let stop = module.compare(header, Predicate::Eq, eighth, five);
    module.branch(header, stop, returning, body);
    let stopped = module.binary(returning, Binary::Or, round, marker);
    finish(module, returning, buffer, place, stopped);
    let product = module.binary(body, Binary::Mul, value, three);
    let next_value = module.binary(body, Binary::Add, product, one);
    let next_round = module.binary(body, Binary::Add, round, one);
    let more = module.compare(body, Predicate::ULt, next_round, rounds);
    module.branch(body, more, latch, after);
    module.jump(latch, header);
    module.incoming(round, zero, entry);
    module.incoming(round, next_round, latch);
    module.incoming(value, start, entry);
    module.incoming(value, next_value, latch);
    let result = module.phi(after, int);
    module.incoming(result, start, entry);
    module.incoming(result, next_value, body);
    finish(module, after, buffer, place, result);
}

/// What a thread of seed `seed` stores from [`return_and_go_on`].
fn return_and_go_on_result(seed: u32) -> u32 {
    if seed.trailing_zeros() >= 2 {
        return seed;
    }
    let mut value = seed;
    for round in 0..ROUNDS {
        if value & 7 == 5 {
            return round | 0xFFFF_0000;
        }
        value = value.wrapping_mul(3).wrapping_add(1);
    }
    value
}

/// A shape: its name, its builder, the result a seed gives and the form
/// that changes it.
type LoopShape = (
    &'static str,
    fn(&mut Module, Block, &Access, Value),
    fn(u32) -> u32,
    LayerForms,
);

/// The shapes the forms change.
const SHAPES: [LoopShape; 3] = [
    (
        "two-latches",
        two_latches,
        two_latches_result,
        LayerForms::ONE_LATCH,
    ),
    (
        "shared-latch",
        shared_latch,
        shared_latch_result,
        LayerForms::ONE_LATCH,
    ),
    (
        "return-and-go-on",
        return_and_go_on,
        return_and_go_on_result,
        LayerForms::ONE_RETURN,
    ),
];

/// The body of a compute program on the raw buffer at `u0` doing `shape`,
/// given `forms` as a program is finished, each of them changing it.
fn body(
    module: &mut Module,
    shape: fn(&mut Module, Block, &Access, Value),
    forms: LayerForms,
) -> Value {
    let main = module.entry("main");
    let entry = module.block();
    let target = bound_buffer(module, entry);
    let buffer = access(module, target);
    let id = thread_id(module, entry);
    shape(module, entry, &buffer, id);
    if forms.keeps(LayerForms::ONE_RETURN) {
        assert!(module.one_return());
    }
    if forms.keeps(LayerForms::ONE_LATCH) {
        assert!(module.one_latch());
        module.keep_latches = true;
    }
    main
}

/// For each block of `module` control reaches that some block goes back
/// to, how many blocks go back to it, in block order.
fn back_edges(module: &Module) -> Vec<(usize, usize)> {
    let successors = graph(module);
    let dominator = dominators_of(&successors, 0);
    let mut counts = vec![0; successors.len()];
    for (block, targets) in successors.iter().enumerate() {
        if dominator[block] == usize::MAX {
            continue;
        }
        let mut back: Vec<usize> = targets
            .iter()
            .copied()
            .filter(|&to| dominates(&dominator, to, block))
            .collect();
        back.sort_unstable();
        back.dedup();
        for to in back {
            counts[to] += 1;
        }
    }
    counts
        .into_iter()
        .enumerate()
        .filter(|&(_, count)| count > 0)
        .collect()
}

/// Whether some block of `module` goes back to two headers.
fn shares_a_latch(module: &Module) -> bool {
    let successors = graph(module);
    let dominator = dominators_of(&successors, 0);
    successors.iter().enumerate().any(|(block, targets)| {
        let mut back: Vec<usize> = targets
            .iter()
            .copied()
            .filter(|&to| dominator[block] != usize::MAX && dominates(&dominator, to, block))
            .collect();
        back.sort_unstable();
        back.dedup();
        back.len() > 1
    })
}

/// The header gone back to from two blocks gets one latch they both go
/// back through, joining the round and the value they give in phis of its
/// own; the header's phis then take the latch's.
#[test]
fn a_loop_gone_back_to_from_two_blocks_gets_one_latch() {
    let mut module = Module::new();
    body(&mut module, two_latches, LayerForms::NONE);
    let header = 1;
    assert_eq!(back_edges(&module), [(header, 2)]);
    assert!(module.one_latch());
    let latch = module.blocks.len() - 1;
    assert_eq!(latch, 7);
    assert_eq!(back_edges(&module), [(header, 1)]);
    assert_eq!(module.jump_target(Block(3)), Some(Block(7)));
    assert_eq!(module.jump_target(Block(5)), Some(Block(7)));
    assert_eq!(module.jump_target(Block(7)), Some(Block(1)));
    assert_eq!(module.phis(latch).len(), 2);
    for &phi in module.phis(header) {
        let incoming = module.incoming_values(Value::Instruction(phi));
        assert_eq!(incoming.len(), 2);
        assert_eq!(incoming[1].1, Block(7));
    }
    assert!(!module.one_latch());
}

/// A block going back both to its own loop's header and the outer one's
/// goes back to the outer one through a latch of its own, the outer
/// header's phis taking from it what they took from the block.
#[test]
fn a_block_going_back_to_two_headers_goes_back_to_the_outer_one_through_a_latch() {
    let mut module = Module::new();
    body(&mut module, shared_latch, LayerForms::NONE);
    let (outer, inner) = (1, 2);
    assert!(shares_a_latch(&module));
    assert!(module.one_latch());
    assert!(!shares_a_latch(&module));
    let latch = module.blocks.len() - 1;
    assert_eq!(latch, 4);
    assert_eq!(module.jump_target(Block(4)), Some(Block(outer)));
    assert_eq!(back_edges(&module), [(outer as usize, 1), (inner, 1)]);
    for &phi in module.phis(outer as usize) {
        let froms: Vec<Block> = module
            .incoming_values(Value::Instruction(phi))
            .iter()
            .map(|&(_, from)| from)
            .collect();
        assert_eq!(froms, [Block(0), Block(4)]);
    }
}

/// A module whose every loop has one latch is left as it is.
#[test]
fn loops_of_one_latch_are_left_as_they_are() {
    let mut module = Module::new();
    body(&mut module, two_latches, LayerForms::ONE_LATCH);
    let blocks = module.blocks.len();
    assert!(!module.one_latch());
    assert!(!module.one_return());
    assert_eq!(module.blocks.len(), blocks);
}

/// Every block that returned goes to one block of its own that returns,
/// once two blocks return; a body of one return is left as it is.
#[test]
fn every_return_goes_to_one_block() {
    let returns = |module: &Module| {
        (0..module.blocks.len())
            .filter(|&block| {
                matches!(
                    module.blocks[block].terminator,
                    Some(super::Terminator::Return)
                )
            })
            .collect::<Vec<usize>>()
    };
    let mut module = Module::new();
    body(&mut module, return_and_go_on, LayerForms::NONE);
    let (returning, after) = (2, 5);
    assert_eq!(returns(&module), [returning, after]);
    assert!(module.one_return());
    let exit = module.blocks.len() - 1;
    assert_eq!(returns(&module), [exit]);
    assert_eq!(module.jump_target(Block(2)), Some(Block(6)));
    assert_eq!(module.jump_target(Block(5)), Some(Block(6)));
    assert_eq!(exit, 6);
    assert!(!module.one_return());
}

/// The dwords the threads of `program` store on `gpu`, each from the seed
/// at its index past 16.
fn stored(gpu: &mut Gpu, program: &[u8]) -> Vec<u32> {
    let program = ComputeProgram::from_dxil(gpu, program, &[RootParameter::Uav(0)], false).unwrap();
    let output = Buffer::committed(gpu, MemoryKind::System, 4096, true).unwrap();
    let mut words = vec![0_u32; 1024];
    for (thread, word) in (0_u32..).zip(words[16..16 + 64 * GROUPS as usize].iter_mut()) {
        *word = thread * 7 + 3;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(output.write(0, &bytes));
    gpu.run(|commands| {
        commands.use_program(&program);
        commands.root_uav(0, &output);
        commands.dispatch(GROUPS, 1, 1);
    })
    .unwrap();
    let mut read = vec![0; 4 * 64 * GROUPS as usize];
    assert!(output.read(2048, &mut read));
    read.as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}

/// Each shape plain and given the form that changes it validates, and on
/// WARP and the card both store what each thread should; where
/// `RAVANA_TEST_LAYER_SHAPES` names a folder, both are written there.
#[test]
fn programs_given_the_forms_store_what_the_plain_ones_do() {
    let folder = std::env::var_os("RAVANA_TEST_LAYER_SHAPES").map(std::path::PathBuf::from);
    for (name, shape, result, form) in SHAPES {
        let plain = signed(&compute_program(|module| {
            body(module, shape, LayerForms::NONE)
        }));
        let formed = signed(&compute_program(|module| body(module, shape, form)));
        assert_ne!(plain, formed, "{name}");
        if let Some(folder) = &folder {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(format!("{name}.plain.dxil")), &plain).unwrap();
            std::fs::write(folder.join(format!("{name}.formed.dxil")), &formed).unwrap();
        }
        for mut gpu in gpus() {
            for program in [&plain, &formed] {
                for (thread, word) in (0_u32..).zip(stored(&mut gpu, program)) {
                    assert_eq!(word, result(thread * 7 + 3), "{name} thread {thread}");
                }
            }
        }
    }
}

/// A finished program takes each form only where it is told it: a loop
/// gone back to from two blocks is written as without the forms where the
/// latch's form is left out, a loop left by returning and going on as with
/// the latch's form alone where the return's is, and all validate.
#[test]
fn programs_take_each_form_where_told() {
    let built = |shape: fn(&mut Module, Block, &Access, Value), forms: LayerForms| {
        let mut program = Program::new(
            Shape::Compute {
                threads: [64, 1, 1],
            },
            3,
        )
        .with_layer(forms);
        let entry = program.entry;
        let zero = program.module.i32(0);
        let target = program.heap(
            entry,
            zero,
            HeapAccess {
                sampler: false,
                non_uniform: false,
                properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
                bounded: false,
            },
        );
        let buffer = access(&mut program.module, target);
        let id = thread_id(&mut program.module, entry);
        shape(&mut program.module, entry, &buffer, id);
        let container = program.finish(Passes::ALL).container;
        assert_eq!(signed(&container), container);
        container
    };
    let plain = built(two_latches, LayerForms::NONE);
    assert_ne!(built(two_latches, LayerForms::ONE_LATCH), plain);
    assert_eq!(
        built(two_latches, LayerForms::ALL.without(LayerForms::ONE_LATCH)),
        plain
    );
    let plain = built(return_and_go_on, LayerForms::NONE);
    assert_ne!(built(return_and_go_on, LayerForms::ONE_RETURN), plain);
    assert_eq!(
        built(
            return_and_go_on,
            LayerForms::ALL.without(LayerForms::ONE_RETURN)
        ),
        built(return_and_go_on, LayerForms::ONE_LATCH)
    );
}
