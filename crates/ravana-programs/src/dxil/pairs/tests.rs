//! Lane pairs over modules built for waves of 64 lanes: a ballot, a read
//! at a lane, a sum over the wave and a store in a branch the odd lanes
//! take are carried, every lane storing for itself and the ballot's high
//! dword taken from the second lanes; a group of several console waves
//! counts its host waves in its dword; memory the group shares is written
//! and read once a lane and a barrier met once, and one write of it in the
//! branch runs once a lane, as do updates of it there whose old values
//! nothing reads and writes there at distinct constant places; a wave
//! operation or a barrier in the branch, that memory written and read
//! there, an update there whose old value is read, two writes there at one
//! place, stack memory and a loop a lane goes round alone are refused.

use super::{
    BARRIER_IN_REGION, Counter, IN_REGION, LOOPS, MEMORY, SHARED_IN_REGION, operation_code,
};
use crate::dxil::module::Op;
use crate::dxil::op::Operation;
use crate::dxil::{Atomic, Binary, Block, Module, Predicate, Value};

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
    /// A barrier inside the branch.
    BarrierInBranch,
    /// Each lane's flat id stored to the group's memory at its own dword,
    /// a barrier, and the dword past it read, before the branch.
    Shared,
    /// A store of the flat id to the group's memory inside the branch.
    StoreInBranch,
    /// A store to the group's memory and a read of it inside the branch.
    SharedInBranch,
    /// An or and a lesser-of of the group's memory inside the branch, their
    /// old values unread but by a join after it that nothing reads.
    UpdatesInBranch,
    /// An or of the group's memory inside the branch whose old value the
    /// branch's store writes out.
    UpdateReadInBranch,
    /// Stores of the flat id and of the lane's number to the group's
    /// memory's first and second dwords inside the branch.
    StoresAtPlaces,
    /// Stores of the flat id and of the lane's number both to the group's
    /// memory's first dword inside the branch.
    StoresAtOnePlace,
    /// Stack memory before the branch.
    Stack,
}

/// A module for waves of 64 lanes: each lane's number and flat id, the
/// ballot of the lanes below 40, the flat id at lane 33 and the sum of the
/// flat ids over the wave; then, in the odd lanes alone, a store of the
/// ballot's two dwords, the read and the sum at the flat id. `twist` adds
/// a ballot or a barrier in that branch or a barrier before it, uses of
/// the group's memory of 64 dwords before it or in it, updates of it in
/// it, or stack memory.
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
    let array = module.array(64, int);
    let shared = module.global("lds", array, 3, None);
    let zero = module.i32(0);
    let mode = module.i32(MODE);
    match twist {
        Twist::Barrier => {
            module.call_operation(entry, barrier, Operation::Barrier, &[mode]);
        }
        Twist::Shared => {
            let own = module.element(entry, shared, &[zero, flat]);
            module.store(entry, own, flat);
            module.call_operation(entry, barrier, Operation::Barrier, &[mode]);
            let one = module.i32(1);
            let mask = module.i32(63);
            let past = module.binary(entry, Binary::Add, flat, one);
            let past = module.binary(entry, Binary::And, past, mask);
            let next = module.element(entry, shared, &[zero, past]);
            module.load(entry, next, false);
        }
        Twist::Stack => {
            module.alloca(entry, int);
        }
        _ => {}
    }
    let one = module.i32(1);
    let parity = module.binary(entry, Binary::And, lane, one);
    let odd = module.compare(entry, Predicate::Eq, parity, one);
    module.branch(entry, odd, inside, after);
    match twist {
        Twist::WaveInBranch => {
            module.call_operation(inside, ballot, Operation::WaveActiveBallot, &[below]);
        }
        Twist::BarrierInBranch => {
            module.call_operation(inside, barrier, Operation::Barrier, &[mode]);
        }
        Twist::StoreInBranch | Twist::SharedInBranch => {
            let own = module.element(inside, shared, &[zero, flat]);
            module.store(inside, own, flat);
            if twist == Twist::SharedInBranch {
                module.load(inside, own, false);
            }
        }
        _ => {}
    }
    let blocks = [entry, inside, after];
    let summed = updated(&mut module, twist, blocks, [shared, flat, lane, summed]);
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

/// What the branch's store writes as its sum in `body`, whose entry, branch
/// and join are `blocks`, of the group's memory, the flat id, the lane's
/// number and the sum over the wave in `values`: for the update twists, an
/// or of the flat id into the memory's first dword and a lesser-of of the
/// lane's number into its second, in the branch, then the or's old value
/// where `twist` reads it, else the sum, the old value then joined after
/// the branch by a phi nothing reads; for the store twists, the flat id
/// and the lane's number stored at the places they name, and the sum;
/// else the sum.
fn updated(module: &mut Module, twist: Twist, blocks: [Block; 3], values: [Value; 4]) -> Value {
    let [entry, inside, after] = blocks;
    let [shared, flat, lane, summed] = values;
    let int = module.int(32);
    let zero = module.i32(0);
    let one = module.i32(1);
    if matches!(twist, Twist::StoresAtPlaces | Twist::StoresAtOnePlace) {
        let first = module.element(inside, shared, &[zero, zero]);
        module.store(inside, first, flat);
        let index = if twist == Twist::StoresAtPlaces {
            one
        } else {
            zero
        };
        let second = module.element(inside, shared, &[zero, index]);
        module.store(inside, second, lane);
        return summed;
    }
    if !matches!(twist, Twist::UpdatesInBranch | Twist::UpdateReadInBranch) {
        return summed;
    }
    let first = module.element(inside, shared, &[zero, zero]);
    let old = module.atomic(inside, Atomic::Or, first, flat);
    let second = module.element(inside, shared, &[zero, one]);
    module.atomic(inside, Atomic::UMin, second, lane);
    if twist == Twist::UpdateReadInBranch {
        return old;
    }
    let joined = module.phi(after, int);
    module.incoming(joined, old, inside);
    module.incoming(joined, zero, entry);
    summed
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

/// The group's memory written at each lane's own dword is written once a
/// lane, the barrier after it met once, and the dword past each lane's read
/// once a lane; a barrier before the branch is met once.
#[test]
fn carries_the_groups_memory_and_barriers() {
    let mut module = body(Twist::Shared);
    assert_eq!(module.pair_lanes(None), Ok(()));
    assert_eq!(counted(&module, |op| matches!(op, Op::Store(..))), 2);
    assert_eq!(counted(&module, |op| matches!(op, Op::Load(..))), 2);
    assert_eq!(calls(&module, Operation::Barrier), 1);
    let mut met = body(Twist::Barrier);
    assert_eq!(met.pair_lanes(None), Ok(()));
    assert_eq!(calls(&met, Operation::Barrier), 1);
}

/// One store to the group's memory in the branch the odd lanes take runs
/// once for each lane, in the branch's two runs.
#[test]
fn carries_one_write_of_the_groups_memory_in_a_branch() {
    let mut module = body(Twist::StoreInBranch);
    assert_eq!(module.pair_lanes(None), Ok(()));
    assert_eq!(counted(&module, |op| matches!(op, Op::Store(..))), 2);
}

/// Updates of the group's memory in the branch the odd lanes take whose
/// old values nothing reads, an or and a lesser-of, run once for each lane
/// in the branch's two runs.
#[test]
fn carries_unread_updates_of_the_groups_memory_in_a_branch() {
    let mut module = body(Twist::UpdatesInBranch);
    assert_eq!(module.pair_lanes(None), Ok(()));
    assert_eq!(counted(&module, |op| matches!(op, Op::Atomic(..))), 4);
}

/// Two stores to the group's memory in the branch the odd lanes take, at
/// its first and second dwords, run once for each lane in the branch's two
/// runs.
#[test]
fn carries_writes_at_distinct_places_of_the_groups_memory_in_a_branch() {
    let mut module = body(Twist::StoresAtPlaces);
    assert_eq!(module.pair_lanes(None), Ok(()));
    assert_eq!(counted(&module, |op| matches!(op, Op::Store(..))), 4);
}

/// A wave operation or a barrier inside the branch the odd lanes take, the
/// group's memory written and read there, an update there whose old value
/// is read, two writes there at one place, stack memory, and a loop a lane
/// goes round alone are refused.
#[test]
fn refuses_what_two_lanes_a_thread_cannot_carry() {
    assert_eq!(body(Twist::WaveInBranch).pair_lanes(None), Err(IN_REGION));
    assert_eq!(
        body(Twist::BarrierInBranch).pair_lanes(None),
        Err(BARRIER_IN_REGION)
    );
    assert_eq!(
        body(Twist::SharedInBranch).pair_lanes(None),
        Err(SHARED_IN_REGION)
    );
    assert_eq!(
        body(Twist::UpdateReadInBranch).pair_lanes(None),
        Err(SHARED_IN_REGION)
    );
    assert_eq!(
        body(Twist::StoresAtOnePlace).pair_lanes(None),
        Err(SHARED_IN_REGION)
    );
    assert_eq!(body(Twist::Stack).pair_lanes(None), Err(MEMORY));
    assert_eq!(looping().pair_lanes(None), Err(LOOPS));
}
