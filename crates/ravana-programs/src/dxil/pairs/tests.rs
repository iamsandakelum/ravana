//! Lane pairs over modules built for waves of 64 lanes: a ballot, a read
//! at a lane, a sum over the wave and a store in a branch the odd lanes
//! take are carried, every lane storing for itself and the ballot's high
//! dword taken from the second lanes; a group of several console waves
//! counts its host waves in its dword; a wave operation in the branch, a
//! barrier, memory the group shares and a loop a lane goes round alone are
//! refused.

use super::{Counter, IN_REGION, LOOPS, MEMORY, operation_code};
use crate::dxil::module::Op;
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Module, Predicate};

/// The mode of the barrier a group meets at before counting its waves.
const MODE: u32 = 9;

/// How a test body differs from the plain one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Twist {
    /// It does not.
    None,
    /// A ballot inside the branch the odd lanes take.
    WaveInBranch,
    /// A barrier before the branch.
    Barrier,
}

/// A module for waves of 64 lanes: each lane's number and flat id, the
/// ballot of the lanes below 40, the flat id at lane 33 and the sum of the
/// flat ids over the wave; then, in the odd lanes alone, a store of the
/// ballot's two dwords, the read and the sum at the flat id. `twist` adds
/// a ballot in that branch or a barrier before it.
fn body(twist: Twist) -> Module {
    let mut module = Module::new();
    let int = module.int(32);
    let bit = module.int(1);
    let byte = module.int(8);
    let void = module.void();
    let handle = module.handle_type();
    let four = module.four_type();
    module.entry("main");
    let entry = module.block();
    let inside = module.block();
    let after = module.block();
    let lane_index = module.operation(Operation::WaveGetLaneIndex, int, int, &[]);
    let flat_id = module.operation(Operation::FlattenedThreadIdInGroup, int, int, &[]);
    let ballot = module.operation(Operation::WaveActiveBallot, void, four, &[bit]);
    let read_at = module.operation(Operation::WaveReadLaneAt, int, int, &[int, int]);
    let active = module.operation(Operation::WaveActiveOp, int, int, &[int, byte, byte]);
    let store = module.operation(
        Operation::BufferStore,
        int,
        void,
        &[handle, int, int, int, int, int, int, byte],
    );
    let barrier = module.operation(Operation::Barrier, void, void, &[int]);
    let lane = module.call_operation(entry, lane_index, Operation::WaveGetLaneIndex, &[]);
    let flat = module.call_operation(entry, flat_id, Operation::FlattenedThreadIdInGroup, &[]);
    let forty = module.i32(40);
    let below = module.compare(entry, Predicate::ULt, lane, forty);
    let voted = module.call_operation(entry, ballot, Operation::WaveActiveBallot, &[below]);
    let low = module.extract(entry, voted, 0);
    let high = module.extract(entry, voted, 1);
    let at = module.i32(33);
    let read = module.call_operation(entry, read_at, Operation::WaveReadLaneAt, &[flat, at]);
    let sum = module.i8(0);
    let unsigned = module.i8(1);
    let summed = module.call_operation(
        entry,
        active,
        Operation::WaveActiveOp,
        &[flat, sum, unsigned],
    );
    if twist == Twist::Barrier {
        let mode = module.i32(MODE);
        module.call_operation(entry, barrier, Operation::Barrier, &[mode]);
    }
    let one = module.i32(1);
    let parity = module.binary(entry, Binary::And, lane, one);
    let odd = module.compare(entry, Predicate::Eq, parity, one);
    module.branch(entry, odd, inside, after);
    if twist == Twist::WaveInBranch {
        module.call_operation(inside, ballot, Operation::WaveActiveBallot, &[below]);
    }
    let target = module.undef(handle);
    let undef = module.undef(int);
    let mask = module.i8(15);
    module.call_operation(
        inside,
        store,
        Operation::BufferStore,
        &[target, flat, undef, low, high, read, summed, mask],
    );
    module.jump(inside, after);
    module.ret(after);
    module
}

/// A module for waves of 64 lanes whose one loop each lane leaves once its
/// count passes its lane's number.
fn looping() -> Module {
    let mut module = Module::new();
    let int = module.int(32);
    module.entry("main");
    let entry = module.block();
    let header = module.block();
    let exit = module.block();
    let lane_index = module.operation(Operation::WaveGetLaneIndex, int, int, &[]);
    let lane = module.call_operation(entry, lane_index, Operation::WaveGetLaneIndex, &[]);
    module.jump(entry, header);
    let count = module.phi(header, int);
    let zero = module.i32(0);
    let one = module.i32(1);
    let next = module.binary(header, Binary::Add, count, one);
    module.incoming(count, zero, entry);
    module.incoming(count, next, header);
    let going = module.compare(header, Predicate::ULt, next, lane);
    module.branch(header, going, header, exit);
    module.ret(exit);
    module
}

/// The calls of `operation` in the blocks control reaches in `module`.
fn calls(module: &Module, operation: Operation) -> usize {
    module
        .layout()
        .into_iter()
        .flat_map(|block| module.blocks[block].instructions.clone())
        .filter(|&at| operation_code(module, at) == Some(operation as u32))
        .count()
}

/// The instructions doing what `kind` holds of in the blocks control
/// reaches in `module`.
fn counted(module: &Module, kind: impl Fn(&Op) -> bool) -> usize {
    module
        .layout()
        .into_iter()
        .flat_map(|block| module.blocks[block].instructions.clone())
        .filter(|&at| kind(&module.instructions[at as usize].op))
        .count()
}

/// A ballot, a read at lane 33 and a sum over the wave are made once for
/// each lane of the thread, the store the odd lanes make runs once for
/// each, the lane's number is asked once and its flat id never, and no
/// ballot's high dword is read: the second lanes' ballot gives it.
#[test]
fn carries_ballots_reads_sums_and_guarded_stores() {
    let mut module = body(Twist::None);
    assert_eq!(module.pair_lanes(None), Ok(()));
    assert_eq!(calls(&module, Operation::BufferStore), 2);
    assert_eq!(calls(&module, Operation::WaveGetLaneIndex), 1);
    assert_eq!(calls(&module, Operation::FlattenedThreadIdInGroup), 0);
    assert_eq!(calls(&module, Operation::WaveActiveBallot), 2);
    assert_eq!(calls(&module, Operation::WaveReadLaneAt), 2);
    assert_eq!(calls(&module, Operation::WaveActiveOp), 2);
    assert_eq!(calls(&module, Operation::Barrier), 0);
    assert_eq!(counted(&module, |op| matches!(op, Op::Extract(_, 1))), 0);
}

/// A group of several console waves counts its host waves in its dword:
/// every thread zeroes it, the group meets once, and each thread adds to
/// it once.
#[test]
fn groups_of_several_waves_count_their_host_waves() {
    let mut module = body(Twist::None);
    let int = module.int(32);
    let array = module.array(1, int);
    let shared = module.global("lds", array, 3, None);
    let counter = Counter {
        shared,
        dword: 0,
        mode: MODE,
    };
    assert_eq!(module.pair_lanes(Some(counter)), Ok(()));
    assert_eq!(calls(&module, Operation::Barrier), 1);
    assert_eq!(counted(&module, |op| matches!(op, Op::Atomic(..))), 1);
    assert_eq!(counted(&module, |op| matches!(op, Op::Store(..))), 1);
}

/// A wave operation inside the branch the odd lanes take, a barrier,
/// memory the group shares that is not the counter, and a loop a lane
/// goes round alone are refused.
#[test]
fn refuses_what_two_lanes_a_thread_cannot_carry() {
    assert_eq!(body(Twist::WaveInBranch).pair_lanes(None), Err(IN_REGION));
    assert_eq!(body(Twist::Barrier).pair_lanes(None), Err(MEMORY));
    let mut shared = body(Twist::None);
    let int = shared.int(32);
    let array = shared.array(4, int);
    shared.global("lds", array, 3, None);
    assert_eq!(shared.pair_lanes(None), Err(MEMORY));
    assert_eq!(looping().pair_lanes(None), Err(LOOPS));
}
