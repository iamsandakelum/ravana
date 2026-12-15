//! The clean-up passes case by case: what each drops, folds, reuses and
//! learns, and what it must leave.

use std::collections::BTreeMap;

use super::Passes;
use crate::dxil::module::{Op, Terminator};
use crate::dxil::op::properties::{RAW_BUFFER, WRITABLE};
use crate::dxil::op::{BARRIER_GROUP_SHARED, Operation};
use crate::dxil::tests::raw;
use crate::dxil::{Binary, Block, Cast, Module, Predicate, Value};

mod random;

/// A module with the entry function `main` and 16 dwords of memory the
/// thread group shares; that memory.
fn shared_module() -> (Module, Value) {
    let mut module = Module::new();
    let int = module.int(32);
    let array = module.array(16, int);
    let lds = module.global("lds", array, 3, None);
    module.entry("main");
    (module, lds)
}

/// The address of dword `at` of `lds`, made in `block`.
fn place(module: &mut Module, block: Block, lds: Value, at: Value) -> Value {
    let zero = module.i32(0);
    module.element(block, lds, &[zero, at])
}

/// Dword `at` of `lds`, read in `block`.
fn read(module: &mut Module, block: Block, lds: Value, at: u32) -> Value {
    let at = module.i32(at);
    let address = place(module, block, lds, at);
    module.load(block, address, false)
}

/// Writes `value` to dword `at` of `lds` in `block`.
fn write(module: &mut Module, block: Block, lds: Value, at: u32, value: Value) {
    let at = module.i32(at);
    let address = place(module, block, lds, at);
    module.store(block, address, value);
}

/// The instructions of `block`.
fn instructions(module: &Module, block: Block) -> Vec<Value> {
    module.blocks[block.0 as usize]
        .instructions
        .iter()
        .map(|&at| Value::Instruction(at))
        .collect()
}

/// What the instruction `value` does.
fn op(module: &Module, value: Value) -> &Op {
    module.op_of(value).unwrap()
}

/// The values the reached blocks store, by the dword each goes to.
fn stores(module: &Module) -> BTreeMap<i64, Value> {
    let mut stored = BTreeMap::new();
    for block in module.layout() {
        for &at in &module.blocks[block].instructions {
            if let Op::Store(address, value) = module.instructions[at as usize].op {
                let Op::Element(_, _, indices) = op(module, address) else {
                    panic!("a store not to an element");
                };
                stored.insert(module.int_value(indices[1]).unwrap(), value);
            }
        }
    }
    stored
}

/// The value `stores` has for dword `at`.
fn stored(module: &Module, at: i64) -> Value {
    stores(module)[&at]
}

/// Dead: a used read, its sum and the store stay; an unused read, what it
/// feeds and an unused call without effect go.
#[test]
fn drops_the_dead() {
    let mut module = Module::new();
    let int = module.int(32);
    let used = module.global("used", int, 3, None);
    let unused = module.global("unused", int, 3, None);
    module.entry("main");
    let block = module.block();
    let value = module.load(block, used, false);
    let one = module.i32(1);
    let sum = module.binary(block, Binary::Add, value, one);
    module.store(block, used, sum);
    let idle = module.load(block, unused, false);
    let squared = module.binary(block, Binary::Mul, idle, idle);
    let minimum = module.operation(Operation::UMin, int, int, &[int, int]);
    module.call_operation(block, minimum, Operation::UMin, &[squared, one]);
    module.ret(block);
    let stored = instructions(&module, block)[2];
    module.tidy(Passes::DEAD);
    assert_eq!(instructions(&module, block), [value, sum, stored]);
    assert_eq!(*op(&module, stored), Op::Store(used, sum));
}

/// Dead in a loop: the counter's phi, its step and its test stay; a cycle
/// of phis through a read nothing uses goes, read and all.
#[test]
fn drops_dead_phi_cycles() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let [entry, header, latch, exit] = [(); 4].map(|()| module.block());
    let start = read(&mut module, entry, lds, 0);
    module.jump(entry, header);
    let count = module.phi(header, int);
    let cycle = module.phi(header, int);
    let one = module.i32(1);
    let next = module.binary(header, Binary::Add, count, one);
    let ten = module.i32(10);
    let again = module.compare(header, Predicate::ULt, next, ten);
    module.branch(header, again, latch, exit);
    let idle = read(&mut module, latch, lds, 1);
    let stepped = module.binary(latch, Binary::Add, cycle, idle);
    module.jump(latch, header);
    for (phi, looped) in [(count, next), (cycle, stepped)] {
        module.incoming(phi, start, entry);
        module.incoming(phi, looped, latch);
    }
    write(&mut module, exit, lds, 2, next);
    module.ret(exit);
    module.tidy(Passes::DEAD);
    assert_eq!(instructions(&module, header), [count, next, again]);
    assert_eq!(instructions(&module, latch), Vec::<Value>::new());
}

/// An unused first-lane read goes and a barrier stays, so the module
/// declares `main` and the barrier alone.
#[test]
fn drops_unused_wave_operations() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let void = module.void();
    let block = module.block();
    let value = read(&mut module, block, lds, 0);
    let first = module.operation(Operation::WaveReadLaneFirst, int, int, &[int]);
    let unused = module.call_operation(block, first, Operation::WaveReadLaneFirst, &[value]);
    let barrier = module.operation(Operation::Barrier, void, void, &[int]);
    let mode = module.i32(BARRIER_GROUP_SHARED);
    module.call_operation(block, barrier, Operation::Barrier, &[mode]);
    module.ret(block);
    module.tidy(Passes::DEAD);
    let left = instructions(&module, block);
    assert!(!left.contains(&unused) && !left.contains(&value));
    assert_eq!(left.len(), 1);
    assert_eq!(module.written_names(), ["main", "dx.op.barrier"]);
}

/// Fold and dead: identities give their operand, integer constants fold
/// with shifts below the width only, a comparison of constants and
/// choices between equal arms or by a known condition fold. The read, the
/// wide shift and two stores are left, besides their addresses.
#[test]
fn folds_identities_and_constants() {
    let (mut module, lds) = shared_module();
    let (int, float, bit) = (module.int(32), module.float(), module.int(1));
    let block = module.block();
    let x = read(&mut module, block, lds, 0);
    let [
        zero,
        one,
        ones,
        sixteen,
        mask,
        packed,
        minus_eight,
        thirty_two,
    ] = [
        0,
        1,
        u32::MAX,
        16,
        127,
        262_168,
        (-8_i32).cast_unsigned(),
        32,
    ]
    .map(|value| module.i32(value));
    let mut unfolded = |ty, op| raw(&mut module, block, ty, op);
    let sum = unfolded(int, Op::Binary(Binary::Add, x, zero));
    let masked = unfolded(int, Op::Binary(Binary::And, ones, sum));
    let shifted = unfolded(int, Op::Binary(Binary::LShr, masked, zero));
    let product = unfolded(int, Op::Binary(Binary::Mul, shifted, one));
    let either = unfolded(int, Op::Binary(Binary::Or, product, product));
    let as_float = unfolded(float, Op::Cast(Cast::Bitcast, either));
    let back = unfolded(int, Op::Cast(Cast::Bitcast, as_float));
    let high = unfolded(int, Op::Binary(Binary::LShr, packed, sixteen));
    let field = unfolded(int, Op::Binary(Binary::And, high, mask));
    let halved = unfolded(int, Op::Binary(Binary::AShr, minus_eight, one));
    let wide = unfolded(int, Op::Binary(Binary::Shl, one, thirty_two));
    let below = unfolded(bit, Op::Compare(Predicate::ULt, zero, one));
    let chosen = unfolded(int, Op::Select(below, wide, halved));
    let small = unfolded(bit, Op::Compare(Predicate::ULt, x, sixteen));
    let same = unfolded(int, Op::Select(small, chosen, chosen));
    let offset = unfolded(int, Op::Binary(Binary::Add, field, halved));
    let first = place(&mut module, block, lds, field);
    module.store(block, first, back);
    let second = place(&mut module, block, lds, offset);
    module.store(block, second, same);
    module.ret(block);
    module.tidy(Passes::FOLD | Passes::DEAD);
    let kept: Vec<&Op> = instructions(&module, block)
        .into_iter()
        .map(|value| op(&module, value))
        .filter(|kind| !matches!(kind, Op::Element(..)))
        .collect();
    assert!(matches!(
        kept[..],
        [
            Op::Load(..),
            Op::Binary(Binary::Shl, ..),
            Op::Store(..),
            Op::Store(..)
        ]
    ));
    assert_eq!(stores(&module), BTreeMap::from([(0, wide), (4, x)]));
}

/// Float arithmetic is not folded, even by an identity's constant;
/// comparisons of float constants are, a NaN unordered.
#[test]
fn keeps_float_arithmetic() {
    let (mut module, lds) = shared_module();
    let (int, float, bit) = (module.int(32), module.float(), module.int(1));
    let block = module.block();
    let bits = read(&mut module, block, lds, 0);
    let x = module.cast(block, Cast::Bitcast, bits, float);
    let [zero, one, two, nan] =
        [0, 0x3F80_0000, 0x4000_0000, 0x7FC0_0000].map(|pattern| module.f32(pattern));
    let sum = raw(&mut module, block, float, Op::Binary(Binary::FAdd, x, zero));
    let product = raw(
        &mut module,
        block,
        float,
        Op::Binary(Binary::FMul, sum, one),
    );
    let result = module.cast(block, Cast::Bitcast, product, int);
    write(&mut module, block, lds, 1, result);
    let comparisons = [
        (Predicate::Olt, one, two),
        (Predicate::Oeq, nan, nan),
        (Predicate::Une, nan, one),
    ];
    for (at, (predicate, a, b)) in (2..).zip(comparisons) {
        let holds = raw(&mut module, block, bit, Op::Compare(predicate, a, b));
        let widened = module.cast(block, Cast::ZExt, holds, int);
        write(&mut module, block, lds, at, widened);
    }
    module.ret(block);
    module.tidy(Passes::FOLD | Passes::DEAD);
    assert_eq!(*op(&module, sum), Op::Binary(Binary::FAdd, x, zero));
    assert_eq!(*op(&module, product), Op::Binary(Binary::FMul, sum, one));
    let flags: Vec<Option<i64>> = (2..5)
        .map(|at| module.int_value(stored(&module, at)))
        .collect();
    assert_eq!(flags, [Some(1), Some(0), Some(1)]);
}

/// Reuse: a call without effect in the entry serves a block it dominates;
/// a sum in one arm serves neither the other arm nor the join; a
/// commutative operation's operands may come in either order.
#[test]
fn reuses_dominating_results() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let [entry, left, right, join] = [(); 4].map(|()| module.block());
    let x = read(&mut module, entry, lds, 0);
    let y = read(&mut module, entry, lds, 1);
    let minimum = module.operation(Operation::UMin, int, int, &[int, int]);
    let early = module.call_operation(entry, minimum, Operation::UMin, &[x, y]);
    write(&mut module, entry, lds, 2, early);
    let less = module.compare(entry, Predicate::ULt, x, y);
    module.branch(entry, less, left, right);
    let late = module.call_operation(left, minimum, Operation::UMin, &[x, y]);
    let left_sum = module.binary(left, Binary::Add, x, y);
    write(&mut module, left, lds, 3, late);
    write(&mut module, left, lds, 4, left_sum);
    module.jump(left, join);
    let right_sum = module.binary(right, Binary::Add, x, y);
    let product = module.binary(right, Binary::Mul, x, y);
    let swapped = module.binary(right, Binary::Mul, y, x);
    write(&mut module, right, lds, 5, right_sum);
    write(&mut module, right, lds, 6, product);
    write(&mut module, right, lds, 7, swapped);
    module.jump(right, join);
    let join_sum = module.binary(join, Binary::Add, y, x);
    write(&mut module, join, lds, 8, join_sum);
    module.ret(join);
    module.tidy(Passes::REUSE);
    let expected = [
        (2, early),
        (3, early),
        (4, left_sum),
        (5, right_sum),
        (6, product),
        (7, product),
        (8, join_sum),
    ];
    assert_eq!(stores(&module), BTreeMap::from(expected));
}

/// Reuse leaves an instruction kept apart alone: it takes no alike
/// result before it and gives its own to no alike one after it, which
/// takes the first alike result instead, so a heap index kept apart for an
/// AMD card's compiler stays a value of its own.
#[test]
fn keeps_apart_what_is_kept_apart() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let entry = module.block();
    let x = read(&mut module, entry, lds, 0);
    let y = read(&mut module, entry, lds, 1);
    let minimum = module.operation(Operation::UMin, int, int, &[int, int]);
    let first = module.call_operation(entry, minimum, Operation::UMin, &[x, y]);
    let apart = module.call_operation(entry, minimum, Operation::UMin, &[x, y]);
    let later = module.call_operation(entry, minimum, Operation::UMin, &[x, y]);
    let Value::Instruction(at) = apart else {
        panic!("{apart:?} is no instruction");
    };
    module.keep_apart(at);
    write(&mut module, entry, lds, 2, first);
    write(&mut module, entry, lds, 3, apart);
    write(&mut module, entry, lds, 4, later);
    module.ret(entry);
    module.tidy(Passes::ALL);
    let expected = [(2, first), (3, apart), (4, first)];
    assert_eq!(stores(&module), BTreeMap::from(expected));
}

/// Facts: where `x < y` was taken, `less and nonzero` is `nonzero`, the
/// choice by it chooses by `nonzero`, and `x >= y` is false; where it was
/// not, a choice by `less` takes its second arm; the join learns nothing.
/// Under a branch on `less and nonzero` both hold.
#[test]
fn learns_branch_conditions() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let [entry, taken, other, join, both, end] = [(); 6].map(|()| module.block());
    let x = read(&mut module, entry, lds, 0);
    let y = read(&mut module, entry, lds, 1);
    let z = read(&mut module, entry, lds, 2);
    let zero = module.i32(0);
    let less = module.compare(entry, Predicate::SLt, x, y);
    let nonzero = module.compare(entry, Predicate::Ne, z, zero);
    module.branch(entry, less, taken, other);
    let together = module.binary(taken, Binary::And, less, nonzero);
    let chosen = module.select(taken, together, x, y);
    let at_least = module.compare(taken, Predicate::SGe, x, y);
    let widened = module.cast(taken, Cast::ZExt, at_least, int);
    write(&mut module, taken, lds, 3, chosen);
    write(&mut module, taken, lds, 4, widened);
    module.jump(taken, join);
    let picked = module.select(other, less, x, y);
    write(&mut module, other, lds, 5, picked);
    module.jump(other, join);
    let joined = module.select(join, less, x, y);
    write(&mut module, join, lds, 6, joined);
    let together_again = module.binary(join, Binary::And, less, nonzero);
    module.branch(join, together_again, both, end);
    let by_less = module.select(both, less, x, y);
    let by_nonzero = module.select(both, nonzero, x, y);
    write(&mut module, both, lds, 7, by_less);
    write(&mut module, both, lds, 8, by_nonzero);
    module.jump(both, end);
    module.ret(end);
    module.tidy(Passes::FOLD | Passes::FACTS);
    assert_eq!(*op(&module, chosen), Op::Select(nonzero, x, y));
    assert_eq!(module.int_value(stored(&module, 4)), Some(0));
    assert_eq!(stored(&module, 5), y);
    assert_eq!(*op(&module, stored(&module, 6)), Op::Select(less, x, y));
    assert_eq!([stored(&module, 7), stored(&module, 8)], [x, x]);
}

/// A branch on a condition the facts know goes one way: the side never
/// reached is emptied, its join's phi takes the one value left, and an
/// outer join drops its entry from that side.
#[test]
fn prunes_known_branches() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let [entry, inner, kept, dropped, join, outer] = [(); 6].map(|()| module.block());
    let x = read(&mut module, entry, lds, 0);
    let y = read(&mut module, entry, lds, 1);
    let less = module.compare(entry, Predicate::ULt, x, y);
    module.branch(entry, less, inner, outer);
    module.branch(inner, less, kept, dropped);
    let one = module.i32(1);
    let raised = module.binary(kept, Binary::Add, x, one);
    module.jump(kept, join);
    let two = module.i32(2);
    let other = module.binary(dropped, Binary::Add, y, two);
    let equal = module.compare(dropped, Predicate::Eq, x, y);
    module.branch(dropped, equal, join, outer);
    let inner_phi = module.phi(join, int);
    module.incoming(inner_phi, raised, kept);
    module.incoming(inner_phi, other, dropped);
    write(&mut module, join, lds, 2, inner_phi);
    module.jump(join, outer);
    let outer_phi = module.phi(outer, int);
    module.incoming(outer_phi, x, entry);
    module.incoming(outer_phi, y, dropped);
    module.incoming(outer_phi, inner_phi, join);
    write(&mut module, outer, lds, 3, outer_phi);
    module.ret(outer);
    module.tidy(Passes::FOLD | Passes::FACTS | Passes::DEAD);
    assert_eq!(
        module.blocks[inner.0 as usize].terminator,
        Some(Terminator::Jump(kept))
    );
    assert_eq!(instructions(&module, dropped), Vec::<Value>::new());
    assert_eq!(stored(&module, 2), raised);
    assert_eq!(
        module.incoming_values(stored(&module, 3)),
        [(x, entry), (raised, join)]
    );
}

/// Loads: a read repeated before a store is the first; after the store it
/// reads again, once; another block reads for itself; constant-buffer
/// rows read in a block serve the blocks it dominates.
#[test]
fn reuses_reads_until_a_write() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let [entry, next] = [(); 2].map(|()| module.block());
    let zero = module.i32(0);
    let address = place(&mut module, entry, lds, zero);
    let loads: Vec<Value> = (0..2).map(|_| module.load(entry, address, false)).collect();
    write(&mut module, entry, lds, 1, loads[0]);
    let reloads: Vec<Value> = (0..2).map(|_| module.load(entry, address, false)).collect();
    let handle = module.handle_type();
    let row_type = module.row_type(int);
    let rows = module.operation(Operation::CBufferLoadLegacy, int, row_type, &[handle, int]);
    let undefined = module.undef(handle);
    let row = module.call_operation(
        entry,
        rows,
        Operation::CBufferLoadLegacy,
        &[undefined, zero],
    );
    let word = module.extract(entry, row, 0);
    for (at, value) in (2..).zip([loads[1], reloads[0], reloads[1], word]) {
        write(&mut module, entry, lds, at, value);
    }
    module.jump(entry, next);
    let later = module.load(next, address, false);
    let row_again =
        module.call_operation(next, rows, Operation::CBufferLoadLegacy, &[undefined, zero]);
    let word_again = module.extract(next, row_again, 0);
    write(&mut module, next, lds, 6, later);
    write(&mut module, next, lds, 7, word_again);
    module.ret(next);
    module.tidy(Passes::LOADS | Passes::REUSE);
    let expected = [
        (1, loads[0]),
        (2, loads[0]),
        (3, reloads[0]),
        (4, reloads[0]),
        (5, word),
        (6, later),
        (7, word),
    ];
    assert_eq!(stores(&module), BTreeMap::from(expected));
}

/// A phi of one value is that value; two phis taking the same values from
/// the same blocks, listed in another order, are one.
#[test]
fn merges_phis() {
    let (mut module, lds) = shared_module();
    let int = module.int(32);
    let [entry, left, right, join] = [(); 4].map(|()| module.block());
    let x = read(&mut module, entry, lds, 0);
    let y = read(&mut module, entry, lds, 1);
    let less = module.compare(entry, Predicate::ULt, x, y);
    module.branch(entry, less, left, right);
    module.jump(left, join);
    module.jump(right, join);
    let [single, first, second] = [(); 3].map(|()| module.phi(join, int));
    for (phi, pairs) in [
        (single, [(x, left), (x, right)]),
        (first, [(x, left), (y, right)]),
        (second, [(y, right), (x, left)]),
    ] {
        for (value, from) in pairs {
            module.incoming(phi, value, from);
        }
    }
    for (at, phi) in (2..).zip([single, first, second]) {
        write(&mut module, join, lds, at, phi);
    }
    module.ret(join);
    module.tidy(Passes::FOLD | Passes::REUSE);
    let expected = [(2, x), (3, first), (4, first)];
    assert_eq!(stores(&module), BTreeMap::from(expected));
}

/// The pass bits name the passes, and other bits are not passes.
#[test]
fn names_passes() {
    assert_eq!(Passes::from_bits(1023), Passes::ALL);
    assert_eq!(Passes::from_bits(127), Passes::from_bits(31));
    assert!(Passes::ALL.contains(Passes::FIXED));
    assert!(Passes::ALL.contains(Passes::GATES));
    assert!(!Passes::from_bits(511).contains(Passes::GATES));
    assert_eq!(Passes::from_bits(2 | 8), Passes::FOLD | Passes::FACTS);
    assert!(Passes::ALL.contains(Passes::LOADS | Passes::DEAD));
    assert!(!Passes::FOLD.contains(Passes::FOLD | Passes::REUSE));
    assert_eq!(Passes::default(), Passes::NONE);
}

/// A module like [`shared_module`]'s; a handle to view 0 of the heap as a
/// raw buffer for reading alone and one for writing, made in `entry`; and
/// the function reading a row of a view.
fn viewed_module() -> (Module, Value, [Value; 3], Block) {
    let (mut module, lds) = shared_module();
    let entry = module.block();
    let int = module.int(32);
    let bit = module.int(1);
    let void = module.void();
    let handle_type = module.handle_type();
    let row_type = module.row_type(int);
    let props = module.properties_type();
    let create = module.operation(
        Operation::CreateHandleFromHeap,
        void,
        handle_type,
        &[int, bit, bit],
    );
    let annotate = module.operation(
        Operation::AnnotateHandle,
        void,
        handle_type,
        &[handle_type, props],
    );
    let zero = module.i32(0);
    let no = module.bool(false);
    let created = module.call_operation(
        entry,
        create,
        Operation::CreateHandleFromHeap,
        &[zero, no, no],
    );
    let [read_only, writable] = [RAW_BUFFER, RAW_BUFFER | WRITABLE].map(|kind| {
        let kind = module.i32(kind);
        let described = module.aggregate(props, &[kind, zero]);
        module.call_operation(
            entry,
            annotate,
            Operation::AnnotateHandle,
            &[created, described],
        )
    });
    let reads = module.operation(
        Operation::RawBufferLoad,
        int,
        row_type,
        &[handle_type, int, int, int, int],
    );
    (module, lds, [reads, read_only, writable], entry)
}

/// Dword 0 of the row at byte `at` of the view `handle`, read in `block`
/// by `reads`.
fn view_read(module: &mut Module, block: Block, (reads, handle): (Value, Value), at: u32) -> Value {
    let at = module.i32(at);
    let int = module.int(32);
    let undefined = module.undef(int);
    let mask = module.i32(1);
    let row = module.call_operation(
        block,
        reads,
        Operation::RawBufferLoad,
        &[handle, at, undefined, mask, mask],
    );
    module.extract(block, row, 0)
}

/// A write of zeros to the view `handle` at its start, in `block`.
fn view_write(module: &mut Module, block: Block, handle: Value) {
    let int = module.int(32);
    let void = module.void();
    let handle_type = module.handle_type();
    let writes = module.operation(
        Operation::RawBufferStore,
        int,
        void,
        &[handle_type, int, int, int, int, int, int, int, int],
    );
    let zero = module.i32(0);
    let mut arguments = vec![handle];
    arguments.extend([zero; 8]);
    module.call_operation(block, writes, Operation::RawBufferStore, &arguments);
}

/// The read whose dword 0 is stored at dword `at`.
fn row_stored(module: &Module, at: i64) -> Value {
    match op(module, stored(module, at)) {
        Op::Extract(row, 0) => *row,
        other => panic!("not a read's dword: {other:?}"),
    }
}

/// Fixed: in a module that writes no view, a read through a view for
/// reading alone in a branch gives the alike read before the branch; a
/// read one side makes serves neither the other side nor the join, and a
/// read of another place stays. Without the pass, where the module writes
/// a view, or through a view for writing, each read stays.
#[test]
fn reuses_reads_of_unwritten_views() {
    let cases = [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ];
    for (fixed, writes, writable) in cases {
        let (mut module, lds, [reads, read_only, for_writing], entry) = viewed_module();
        let view = (reads, if writable { for_writing } else { read_only });
        let [left, right, join] = [(); 3].map(|()| module.block());
        let first = view_read(&mut module, entry, view, 0);
        write(&mut module, entry, lds, 0, first);
        let seven = module.i32(7);
        let less = module.compare(entry, Predicate::ULt, first, seven);
        module.branch(entry, less, left, right);
        let again = view_read(&mut module, left, view, 0);
        let only_left = view_read(&mut module, left, view, 4);
        write(&mut module, left, lds, 1, again);
        write(&mut module, left, lds, 2, only_left);
        module.jump(left, join);
        let other = view_read(&mut module, right, view, 4);
        write(&mut module, right, lds, 3, other);
        module.jump(right, join);
        let late = view_read(&mut module, join, view, 4);
        write(&mut module, join, lds, 4, late);
        if writes {
            view_write(&mut module, join, for_writing);
        }
        module.ret(join);
        let passes = if fixed {
            Passes::REUSE | Passes::FIXED
        } else {
            Passes::REUSE
        };
        module.tidy(passes);
        let rows: Vec<Value> = (0..5).map(|at| row_stored(&module, at)).collect();
        let case = format!("fixed {fixed}, writes {writes}, writable {writable}");
        assert_eq!(rows[1] == rows[0], fixed && !writes && !writable, "{case}");
        assert_ne!(rows[2], rows[0], "{case}");
        assert_ne!(rows[3], rows[2], "{case}");
        assert_ne!(rows[4], rows[2], "{case}");
        assert_ne!(rows[4], rows[3], "{case}");
    }
}
