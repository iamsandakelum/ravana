//! Gates over work no lane takes, case by case: what moves behind a vote,
//! what stops a cone, the other side and a loop's own block; and on WARP
//! and the card, a gated program writing what the plain one writes with
//! every lane, some lanes and no lane taking the work.

use ravana_d3d::{Buffer, ComputeProgram, Gpu, MemoryKind, RootParameter};

use crate::dxil::module::{Op, Terminator};
use crate::dxil::op::Operation;
use crate::dxil::tests::compute_program;
use crate::dxil::{Binary, Block, Module, Predicate, Value};

/// The fused multiplies and adds of the work the tests' selects take.
const STEPS: usize = 18;

/// A module with the entry function `main`, its first block, and 16 dwords
/// of memory the thread group shares; that block and that memory.
fn shared_module() -> (Module, Block, Value) {
    let mut module = Module::new();
    let int = module.int(32);
    let array = module.array(16, int);
    let lds = module.global("lds", array, 3, None);
    module.entry("main");
    let entry = module.block();
    (module, entry, lds)
}

/// The address of dword `at` of `lds`, made in `block`.
fn place(module: &mut Module, block: Block, lds: Value, at: u32) -> Value {
    let zero = module.i32(0);
    let at = module.i32(at);
    module.element(block, lds, &[zero, at])
}

/// Dword `at` of `lds` as a float, read in `block`.
fn read(module: &mut Module, block: Block, lds: Value, at: u32) -> Value {
    let address = place(module, block, lds, at);
    let word = module.load(block, address, false);
    let float = module.float();
    module.cast(block, crate::dxil::Cast::Bitcast, word, float)
}

/// Writes the bits of `value` to dword `at` of `lds` in `block`.
fn write(module: &mut Module, block: Block, lds: Value, at: u32, value: Value) {
    let address = place(module, block, lds, at);
    let int = module.int(32);
    let bits = if module.type_of(value) == int {
        value
    } else {
        module.cast(block, crate::dxil::Cast::Bitcast, value, int)
    };
    module.store(block, address, bits);
}

/// `steps` fused multiplies and adds of `start` in `block`, each step's
/// `between` called after it with the step and its result.
fn fused(
    module: &mut Module,
    block: Block,
    start: Value,
    steps: usize,
    mut between: impl FnMut(&mut Module, usize, Value),
) -> Value {
    let float = module.float();
    let fma = module.operation(Operation::FMad, float, float, &[float, float, float]);
    let half = module.f32(0.5_f32.to_bits());
    let mut value = start;
    for step in 0..steps {
        value = module.call_operation(block, fma, Operation::FMad, &[value, half, start]);
        between(module, step, value);
    }
    value
}

/// The condition the tests' selects take: dword 0 of `lds` below 7.
fn condition(module: &mut Module, block: Block, lds: Value) -> Value {
    let address = place(module, block, lds, 0);
    let word = module.load(block, address, false);
    let seven = module.i32(7);
    module.compare(block, Predicate::ULt, word, seven)
}

/// The operations of `block`'s calls, by code.
fn calls(module: &Module, block: usize) -> Vec<i64> {
    module.blocks[block]
        .instructions
        .iter()
        .filter_map(|&at| match &module.instructions[at as usize].op {
            Op::Call(_, arguments) => module.int_value(arguments[0]),
            _ => None,
        })
        .collect()
}

/// A module whose entry block reads dword 1 of `lds`, then works
/// [`STEPS`] steps on it with `between` after each, then selects the work
/// where dword 0 is below 7, `taken` on the true side, 0 otherwise, and
/// stores the choice in dword 2.
fn selected(taken: bool, between: impl FnMut(&mut Module, usize, Value)) -> (Module, Block, Value) {
    let (mut module, entry, lds) = shared_module();
    let start = read(&mut module, entry, lds, 1);
    let condition = condition(&mut module, entry, lds);
    let work = fused(&mut module, entry, start, STEPS, between);
    let zero = module.f32(0);
    let choice = if taken {
        module.select(entry, condition, work, zero)
    } else {
        module.select(entry, condition, zero, work)
    };
    write(&mut module, entry, lds, 2, choice);
    module.ret(entry);
    (module, entry, condition)
}

/// Work a select alone takes moves into a block of its own after a vote
/// on its side: the entry block ends in a branch on the vote to that block
/// and the block after, which starts with the phi of the select inside and
/// 0, and the work and the select are inside.
#[test]
fn a_cone_moves_behind_a_vote() {
    let (mut module, entry, condition) = selected(true, |_, _, _| {});
    let blocks = module.blocks.len();
    assert_eq!(module.gate(), 1);
    assert_eq!(module.blocks.len(), blocks + 2);
    let (inside, after) = (blocks, blocks + 1);
    let Some(Terminator::Branch(any, if_true, if_false)) =
        module.blocks[entry.0 as usize].terminator.clone()
    else {
        panic!("the entry block does not branch");
    };
    assert_eq!((if_true.0 as usize, if_false.0 as usize), (inside, after));
    let Some(Op::Call(_, arguments)) = module.op_of(any) else {
        panic!("the branch is not on a call");
    };
    assert_eq!(
        module.int_value(arguments[0]),
        Some(Operation::WaveAnyTrue as i64)
    );
    assert_eq!(arguments[1], condition);
    assert_eq!(calls(&module, inside).len(), STEPS);
    let last = *module.blocks[inside].instructions.last().unwrap();
    assert!(matches!(module.instructions[last as usize].op, Op::Select(c, ..) if c == condition));
    let first = module.blocks[after].instructions[0];
    let Op::Phi(incoming) = &module.instructions[first as usize].op else {
        panic!("the block after does not start with a phi");
    };
    assert_eq!(
        incoming[0],
        (
            Value::Instruction(last),
            Block(u32::try_from(inside).unwrap())
        )
    );
    assert_eq!(incoming[1].1, entry);
    assert!(calls(&module, entry.0 as usize).contains(&(Operation::WaveAnyTrue as i64)));
}

/// Work taken where the condition fails votes on the condition turned
/// over.
#[test]
fn the_other_side_votes_on_the_condition_turned_over() {
    let (mut module, entry, condition) = selected(false, |_, _, _| {});
    assert_eq!(module.gate(), 1);
    let turned = module.blocks[entry.0 as usize].instructions.iter().any(|&at| {
        matches!(module.instructions[at as usize].op, Op::Binary(Binary::Xor, c, _) if c == condition)
    });
    assert!(turned);
}

/// A write, a barrier, a read of the shared memory, a wave operation or a
/// sample with the quad's derivatives halfway through the work stops the
/// cone there, and what is left behind it is too light for a gate.
#[test]
fn writes_barriers_reads_waves_and_derivatives_stop_the_cone() {
    let stoppers: [fn(&mut Module, Block, Value); 5] = [
        |module, block, value| write(module, block, Value::Global(0), 3, value),
        |module, block, _| {
            let int = module.int(32);
            let void = module.void();
            let barrier = module.operation(Operation::Barrier, void, void, &[int]);
            let mode = module.i32(9);
            module.call_operation(block, barrier, Operation::Barrier, &[mode]);
        },
        |module, block, _| {
            let lds = Value::Global(0);
            let _ = read(module, block, lds, 4);
        },
        |module, block, value| {
            let float = module.float();
            let first = module.operation(Operation::WaveReadLaneFirst, float, float, &[float]);
            module.call_operation(block, first, Operation::WaveReadLaneFirst, &[value]);
        },
        |module, block, _| {
            let float = module.float();
            let handle = module.handle_type();
            let result = module.result_type(float);
            let sample = module.operation(
                Operation::Sample,
                float,
                result,
                &[handle, handle, float, float],
            );
            let undef_handle = module.undef(handle);
            let undef_float = module.undef(float);
            module.call_operation(
                block,
                sample,
                Operation::Sample,
                &[undef_handle, undef_handle, undef_float, undef_float],
            );
        },
    ];
    for (index, stop) in stoppers.into_iter().enumerate() {
        let (mut module, ..) = selected(true, |module, step, value| {
            if step == STEPS / 2 {
                stop(module, Block(0), value);
            }
        });
        assert_eq!(module.gate(), 0, "stopper {index}");
    }
}

/// A step of the work read past the selects stays with every step before
/// it, and what is left behind it is too light for a gate.
#[test]
fn work_read_elsewhere_stays() {
    let mut kept = None;
    let (mut module, entry, _) = selected(true, |_, step, value| {
        if step == STEPS / 3 {
            kept = Some(value);
        }
    });
    let lds = Value::Global(0);
    let kept = kept.unwrap();
    let last = module.blocks[entry.0 as usize].terminator.take();
    write(&mut module, entry, lds, 5, kept);
    module.blocks[entry.0 as usize].terminator = last;
    assert_eq!(module.gate(), 0);
}

/// A gate in a loop's own block: the loop's phi names the block after the
/// gate for the edge back, and the work moves.
#[test]
fn a_gate_in_a_loop_moves_the_edge_back() {
    let (mut module, entry, lds) = shared_module();
    let looping = module.block();
    let done = module.block();
    module.jump(entry, looping);
    let int = module.int(32);
    let round = module.phi(looping, int);
    let zero = module.i32(0);
    module.incoming(round, zero, entry);
    let start = read(&mut module, looping, lds, 1);
    let condition = condition(&mut module, looping, lds);
    let work = fused(&mut module, looping, start, STEPS, |_, _, _| {});
    let nothing = module.f32(0);
    let choice = module.select(looping, condition, work, nothing);
    write(&mut module, looping, lds, 2, choice);
    let one = module.i32(1);
    let next = module.binary(looping, Binary::Add, round, one);
    module.incoming(round, next, looping);
    let four = module.i32(4);
    let again = module.compare(looping, Predicate::ULt, next, four);
    module.branch(looping, again, looping, done);
    module.ret(done);
    let blocks = module.blocks.len();
    assert_eq!(module.gate(), 1);
    let after = Block(u32::try_from(blocks + 1).unwrap());
    let Some(Op::Phi(incoming)) = module.op_of(round) else {
        panic!("the round is no phi");
    };
    assert_eq!(incoming.as_slice(), [(zero, entry), (next, after)]);
    assert_eq!(calls(&module, blocks).len(), STEPS);
}

/// The dwords the threads of a gated or plain program store, run on `gpu`
/// with `threshold` in dword 0: each thread below it reads dword 16 on of
/// its own, works it and stores the result at byte 2,048 on of its own;
/// the others store 0.
fn stored(gpu: &mut Gpu, program: &[u8], threshold: u32) -> Vec<u32> {
    let program = ComputeProgram::from_dxil(gpu, program, &[RootParameter::Uav(0)], false).unwrap();
    let output = Buffer::committed(gpu, MemoryKind::System, 4096, true).unwrap();
    let mut words = vec![0_u32; 1024];
    words[0] = threshold;
    for (thread, word) in (0_u32..).zip(words[16..272].iter_mut()) {
        *word = thread * 7 + 3;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(output.write(0, &bytes));
    gpu.run(|commands| {
        commands.use_program(&program);
        commands.root_uav(0, &output);
        commands.dispatch(4, 1, 1);
    })
    .unwrap();
    let mut read = vec![0; 1024];
    assert!(output.read(2048, &mut read));
    read.as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}

/// What a thread of index `thread` stores with `threshold` in dword 0.
fn expected(thread: u32, threshold: u32) -> u32 {
    if thread >= threshold {
        return 0;
    }
    let mut value = thread * 7 + 3;
    for _ in 0..STEPS {
        value = value.wrapping_mul(3).wrapping_add(1);
    }
    value
}

/// The body of the card test's program: a thread whose index is below the
/// dword 0 of the raw buffer at `u0` reads the dword at its index past 16,
/// multiplies it by 3 and adds 1 [`STEPS`] times and stores it at its
/// index past 512, the others storing 0; gated when `gated`.
fn threshold_body(module: &mut Module, gated: bool) -> Value {
    let int = module.int(32);
    let bit = module.int(1);
    let byte = module.int(8);
    let void = module.void();
    let handle = module.handle_type();
    let binding = module.binding_type();
    let props = module.properties_type();
    let words = module.result_type(int);
    let main = module.entry("main");
    let entry = module.block();
    let from_binding = module.operation(
        Operation::CreateHandleFromBinding,
        void,
        handle,
        &[binding, int, bit],
    );
    let annotate = module.operation(Operation::AnnotateHandle, void, handle, &[handle, props]);
    let thread = module.operation(Operation::ThreadId, int, int, &[int]);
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
    let zero = module.i32(0);
    let class = module.i8(1);
    let range = module.aggregate(binding, &[zero, zero, zero, class]);
    let no = module.bool(false);
    let bound = module.call_operation(
        entry,
        from_binding,
        Operation::CreateHandleFromBinding,
        &[range, zero, no],
    );
    let kind =
        module.i32(crate::dxil::op::properties::RAW_BUFFER | crate::dxil::op::properties::WRITABLE);
    let described = module.aggregate(props, &[kind, zero]);
    let target = module.call_operation(
        entry,
        annotate,
        Operation::AnnotateHandle,
        &[bound, described],
    );
    let id = module.call_operation(entry, thread, Operation::ThreadId, &[zero]);
    let undef = module.undef(int);
    let [one, two, three, four] = [1, 2, 3, 4].map(|value| module.i32(value));
    let mask = module.i8(1);
    let first = module.call_operation(
        entry,
        load,
        Operation::RawBufferLoad,
        &[target, zero, undef, mask, four],
    );
    let threshold = module.extract(entry, first, 0);
    let below = module.compare(entry, Predicate::ULt, id, threshold);
    let place = module.binary(entry, Binary::Shl, id, two);
    let sixty_four = module.i32(64);
    let from = module.binary(entry, Binary::Add, place, sixty_four);
    let read = module.call_operation(
        entry,
        load,
        Operation::RawBufferLoad,
        &[target, from, undef, mask, four],
    );
    let mut value = module.extract(entry, read, 0);
    for _ in 0..STEPS {
        let tripled = module.binary(entry, Binary::Mul, value, three);
        value = module.binary(entry, Binary::Add, tripled, one);
    }
    let chosen = module.select(entry, below, value, zero);
    let outputs = module.i32(2048);
    let to = module.binary(entry, Binary::Add, place, outputs);
    module.call_operation(
        entry,
        store,
        Operation::RawBufferStore,
        &[target, to, undef, chosen, undef, undef, undef, mask, four],
    );
    module.ret(entry);
    if gated {
        assert_eq!(module.gate(), 1);
    }
    main
}

/// On WARP and the card, the gated program stores what the plain one does,
/// and what each thread should, with no thread, some threads of a wave and
/// every thread taking the work.
#[test]
fn a_gated_program_stores_what_the_plain_one_does() {
    let gated = compute_program(|module| threshold_body(module, true));
    let plain = compute_program(|module| threshold_body(module, false));
    assert_ne!(gated, plain);
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        for threshold in [0, 100, 1 << 20] {
            let from_gated = stored(&mut gpu, &gated, threshold);
            let from_plain = stored(&mut gpu, &plain, threshold);
            assert_eq!(from_gated, from_plain, "threshold {threshold}");
            for (thread, &word) in (0_u32..).zip(&from_gated) {
                assert_eq!(word, expected(thread, threshold), "thread {thread}");
            }
        }
    }
}
