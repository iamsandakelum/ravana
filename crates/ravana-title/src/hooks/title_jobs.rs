//! Four small functions the game runs many times a frame, each replaced
//! whole by Ravana's own: a key's place in an index, the spheres around a
//! point, a bucket table emptied onto its free list, and a finished job's
//! dependants released in a job graph. None calls another function, and
//! only the spheres' names memory by its own address: its packing table,
//! the numbers of a block's eight lanes and their step.

use super::Function;

/// The four functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleJobs {
    /// `find(index, key, found) -> bool`: the place of `key` in an index
    /// of the game's, written to `found` where there is one. 283 places in
    /// the game's code call it.
    pub find: Function,
    /// `choose(numbers, distances, count, spheres, first, end, point) ->
    /// count`: the spheres of blocks `first` to `end` of a record, eight
    /// to a block, that hold `point`, their numbers and squared distances
    /// packed from place `count` on.
    pub choose: Function,
    /// `empty(owner) -> table`: every node of the bucket table its owner
    /// keeps put on the table's free list.
    pub empty: Function,
    /// `release(graph, job)`: the counts of the jobs of a job graph that
    /// wait on `job` lowered by one.
    pub release: Function,
}

impl TitleJobs {
    /// The functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 4] {
        [
            ("key lookup", self.find),
            ("sphere choice", self.choose),
            ("bucket emptying", self.empty),
            ("dependants' release", self.release),
        ]
    }
}

/// Build 1.0.2.1's: `push rsi` and the test of the index's entries; two
/// pushes and the frame; `push rsi` and the load of the table; the job's
/// widening and the loop's first offset.
pub(super) const TITLE_JOBS_1_0_2_1: TitleJobs = TitleJobs {
    find: Function {
        offset: 0x4_7DC0,
        start: &[0x56, 0x83, 0x79, 0x1C, 0x00],
        moved: &[],
    },
    choose: Function {
        offset: 0x54C_03E0,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x48],
        moved: &[],
    },
    empty: Function {
        offset: 0x55A_E100,
        start: &[0x56, 0x48, 0x8B, 0x81, 0x10, 0x00, 0x0F, 0x00],
        moved: &[],
    },
    release: Function {
        offset: 0x4E5_3AD0,
        start: &[
            0x48, 0x0F, 0xBF, 0xC2, 0x48, 0xC7, 0xC2, 0xE0, 0xFD, 0xFF, 0xFF,
        ],
        moved: &[],
    },
};

#[cfg(test)]
mod tests {
    use super::TITLE_JOBS_1_0_2_1;

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// Each function lies in the code apart from the others, its start
    /// whole instructions a jump fits in, with nothing to aim again.
    #[test]
    fn the_functions_lie_in_the_code() {
        let functions = TITLE_JOBS_1_0_2_1.functions();
        for (name, function) in functions {
            assert!(function.offset < CODE_END, "{name}");
            assert!((5..=19).contains(&function.start.len()), "{name}");
            assert!(function.moved.is_empty(), "{name}");
        }
        for (index, (_, function)) in functions.iter().enumerate() {
            for (_, other) in &functions[index + 1..] {
                assert!(
                    function.offset + function.start.len() <= other.offset
                        || other.offset + other.start.len() <= function.offset
                );
            }
        }
    }
}
