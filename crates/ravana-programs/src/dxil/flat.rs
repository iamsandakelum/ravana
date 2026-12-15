//! A compute program's group declared as one row, under the compatibility
//! layer that runs Windows programs on Linux: the D3D12-to-Vulkan layer
//! asks Vulkan for whole waves only of a group whose width is a multiple
//! of a wave's lanes, and otherwise the driver may make a wave of any of
//! the group's threads, where Direct3D 12 makes each wave of a run of the
//! group's flat thread numbers, which a translation of the console's waves
//! reads its lanes by. The same threads declared in one row make the
//! layer ask for whole waves; each thread's place in the group, and in the
//! dispatch, is then made from its flat number, which both shapes number
//! alike. Exact: every thread reads the places it read before.

use super::module::{Binary, Block, Module, Op, Value};
use super::op::Operation;
use super::pairs::operation_code;

#[cfg(test)]
mod tests;

/// The operations that read a quad's lanes or take derivatives over a
/// quad, whose quads a group's shape decides.
const QUADS: [Operation; 6] = [
    Operation::Sample,
    Operation::SampleBias,
    Operation::SampleCmp,
    Operation::CalculateLod,
    Operation::QuadReadLaneAt,
    Operation::QuadOp,
];

/// Whether a group of `threads` running waves of `lanes` lanes is declared
/// as one row: its width is no multiple of the wave and its threads are.
pub(crate) fn flat_group(threads: [u32; 3], lanes: u32) -> bool {
    let total: u32 = threads.iter().product();
    lanes != 0 && !threads[0].is_multiple_of(lanes) && total.is_multiple_of(lanes)
}

impl Module {
    /// Has the body of a compute program whose group is `threads` read
    /// each thread's place in its group, and in the dispatch, from its flat
    /// number, as a group of the same threads declared as one row needs:
    /// worked out once at the start of the entry block, in place of every
    /// read of them. Whether it did; it does nothing to a body that reads a
    /// quad's lanes or takes derivatives over a quad.
    pub(crate) fn flat_threads(&mut self, threads: [u32; 3]) -> bool {
        let calls: Vec<(u32, u32)> = self
            .blocks
            .iter()
            .flat_map(|block| block.instructions.iter().copied())
            .filter_map(|at| operation_code(self, at).map(|code| (at, code)))
            .collect();
        if calls
            .iter()
            .any(|&(_, code)| QUADS.iter().any(|&quad| quad as u32 == code))
        {
            return false;
        }
        let read: Vec<(u32, Operation, usize)> = calls
            .iter()
            .filter_map(|&(at, code)| {
                let operation = [Operation::ThreadIdInGroup, Operation::ThreadId]
                    .into_iter()
                    .find(|&operation| operation as u32 == code)?;
                let Op::Call(_, arguments) = &self.instructions[at as usize].op else {
                    return None;
                };
                let axis = self.int_value(*arguments.get(1)?)?;
                Some((at, operation, usize::try_from(axis).ok()?.min(2)))
            })
            .collect();
        let entry = Block(0);
        let before = self.blocks[0].instructions.len();
        let places = self.places(entry, threads);
        let mut dispatched: [Option<Value>; 3] = [None; 3];
        let mut replaced = std::collections::HashMap::new();
        for &(at, operation, axis) in &read {
            let place = if operation == Operation::ThreadId {
                if let Some(place) = dispatched[axis] {
                    place
                } else {
                    let place = self.dispatch_place(entry, threads, places[axis], axis);
                    dispatched[axis] = Some(place);
                    place
                }
            } else {
                places[axis]
            };
            replaced.insert(Value::Instruction(at), place);
        }
        let made: Vec<u32> = self.blocks[0].instructions.drain(before..).collect();
        self.blocks[0].instructions.splice(0..0, made);
        self.substitute(&replaced);
        let gone: Vec<u32> = read.iter().map(|&(at, _, _)| at).collect();
        for block in &mut self.blocks {
            block.instructions.retain(|at| !gone.contains(at));
        }
        true
    }

    /// Each thread's place along each axis of a group of `threads`, from
    /// its flat number, worked out at the end of `block`.
    fn places(&mut self, block: Block, threads: [u32; 3]) -> [Value; 3] {
        let int = self.int(32);
        let function = self.operation(Operation::FlattenedThreadIdInGroup, int, int, &[]);
        let flat = self.call_operation(block, function, Operation::FlattenedThreadIdInGroup, &[]);
        let width = self.i32(threads[0]);
        let height = self.i32(threads[1]);
        let plane = self.i32(threads[0] * threads[1]);
        let across = self.binary(block, Binary::URem, flat, width);
        let rows = self.binary(block, Binary::UDiv, flat, width);
        let down = self.binary(block, Binary::URem, rows, height);
        let deep = self.binary(block, Binary::UDiv, flat, plane);
        [across, down, deep]
    }

    /// The thread's place along `axis` of the dispatch: its group's place
    /// times the group's `threads` along it, plus its own `place` in the
    /// group, worked out at the end of `block`.
    fn dispatch_place(
        &mut self,
        block: Block,
        threads: [u32; 3],
        place: Value,
        axis: usize,
    ) -> Value {
        let int = self.int(32);
        let function = self.operation(Operation::GroupId, int, int, &[int]);
        let axis_code = self.i32(u32::try_from(axis).unwrap_or(0));
        let group = self.call_operation(block, function, Operation::GroupId, &[axis_code]);
        let size = self.i32(threads[axis]);
        let start = self.binary(block, Binary::Mul, group, size);
        self.binary(block, Binary::Add, start, place)
    }
}
