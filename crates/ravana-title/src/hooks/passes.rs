//! The game's render phases as it records them: the invoke that runs a
//! pushed phase's record function, the begin and end every record function
//! opens and closes with, and the compute graph runner's test of whether to
//! record a queued job, with the job lists it reads.

use super::Function;

/// The phases' records as the game runs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passes {
    /// `invoke(record)`: runs the record's function with its object and its
    /// argument, `mov edx, [rcx+0x18]; mov rax, [rcx+8]; mov rcx,
    /// [rcx+0x10]; jmp rax`; the render thread and the five recording
    /// threads run every pushed phase through it.
    pub invoke: Function,
    /// `begin(object, number, 1)`: what every record function calls first,
    /// as an offset from the image's base.
    pub begin: usize,
    /// `end()`: what every record function jumps to last.
    pub end: usize,
    /// `take_job(context, job, &first, &count) -> bool`: whether the
    /// compute graph's runner, in render phase 36, records the queued job
    /// now; the runner asks it of each job of the frame's list, between its
    /// queue wait and its signal.
    pub graph_job: Function,
    /// The compute graph's two job lists, as an offset from the image's
    /// base, each [`GRAPH_LIST_BYTES`] long: the game queues a frame's jobs
    /// in one while the runner records the other's, and the two change
    /// places each frame.
    pub graph_jobs: usize,
}

/// Where a pushed phase's record keeps its object, eight bytes.
pub const RECORD_OBJECT: usize = 0x10;

/// Where it keeps its phase number, four bytes.
pub const RECORD_NUMBER: usize = 0x1C;

/// The length of each of the compute graph's job lists: room for 1,024 jobs
/// of 104 bytes.
pub const GRAPH_LIST_BYTES: usize = 0x1_A000;

/// Build 1.0.2.1's: the invoke's first two loads, from the record, the
/// runner's test's first four pushes, and the job lists in the data.
pub(super) const PASSES_1_0_2_1: Passes = Passes {
    invoke: Function {
        offset: 0x43C_3890,
        start: &[0x8B, 0x51, 0x18, 0x48, 0x8B, 0x41, 0x08],
        moved: &[],
    },
    begin: 0x36_9A80,
    end: 0x500_4160,
    graph_job: Function {
        offset: 0x4E8_9820,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        moved: &[],
    },
    graph_jobs: 0x98F_C320,
};

#[cfg(test)]
mod tests {
    use super::{GRAPH_LIST_BYTES, PASSES_1_0_2_1};

    /// The end of build 1.0.2.1's code, its data's start and its image's
    /// end, as offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// See [`CODE_END`].
    const IMAGE_END: usize = 0xB0A_8000;

    /// The invoke, the begin, the end and the runner's test lie in the code,
    /// the invoke's and the test's starts a jump fits in with nothing moved,
    /// and both job lists lie in the data, whole jobs of 104 bytes each.
    #[test]
    fn the_phase_records_lie_in_the_code() {
        let passes = &PASSES_1_0_2_1;
        for function in [passes.invoke, passes.graph_job] {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        assert!(passes.begin < CODE_END && passes.end < CODE_END);
        assert!(passes.graph_jobs >= DATA_START);
        assert!(passes.graph_jobs + 2 * GRAPH_LIST_BYTES <= IMAGE_END);
        assert_eq!(GRAPH_LIST_BYTES, 1_024 * 104);
    }
}
