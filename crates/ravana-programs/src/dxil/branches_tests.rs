//! An AMD card's branches on negated bits: a branch on a bit negated once
//! takes the bit, its targets swapped; negated twice, the bit with its
//! targets as they were; a branch on a compare, and one whose two targets
//! are one block, stay as they are.

use super::module::{Module, Terminator};
use super::{Binary, Block, Predicate, Value};

/// A module whose entry negates a compare `negations` times and branches on
/// the result to two blocks that return, the first where it holds; with
/// the compare and the two blocks.
fn negated(negations: usize) -> (Module, Value, [Block; 2]) {
    let mut module = Module::new();
    let entry = module.block();
    let [taken, other] = [module.block(), module.block()];
    let int = module.int(32);
    let input = module.undef(int);
    let two = module.i32(2);
    let compare = module.compare(entry, Predicate::Eq, input, two);
    let set = module.bool(true);
    let mut condition = compare;
    for _ in 0..negations {
        condition = module.binary(entry, Binary::Xor, condition, set);
    }
    module.branch(entry, condition, taken, other);
    module.ret(taken);
    module.ret(other);
    (module, compare, [taken, other])
}

/// The entry's terminator of `module`.
fn ending(module: &Module) -> Option<Terminator> {
    module.blocks[0].terminator.clone()
}

/// Negated once, the branch takes the compare with its targets swapped;
/// twice, the compare with its targets as they were; not at all, as it is.
#[test]
fn negated_bits_branch_plainly() {
    for (negations, swapped) in [(0, false), (1, true), (2, false)] {
        let (mut module, compare, [taken, other]) = negated(negations);
        module.branch_on_plain_bits();
        let wanted = if swapped {
            Terminator::Branch(compare, other, taken)
        } else {
            Terminator::Branch(compare, taken, other)
        };
        assert_eq!(ending(&module), Some(wanted), "{negations} negations");
    }
}

/// A branch whose two targets are one block keeps its condition.
#[test]
fn a_branch_to_one_block_stays() {
    let (mut module, _, [taken, _]) = negated(1);
    let condition = match ending(&module) {
        Some(Terminator::Branch(condition, ..)) => condition,
        other => panic!("{other:?}"),
    };
    module.blocks[0].terminator = Some(Terminator::Branch(condition, taken, taken));
    module.branch_on_plain_bits();
    assert_eq!(
        ending(&module),
        Some(Terminator::Branch(condition, taken, taken))
    );
}
