//! The game's render phases as it records them: the invoke that runs a
//! pushed phase's record function, and the begin and end every record
//! function opens and closes with.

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
}

/// Where a pushed phase's record keeps its object, eight bytes.
pub const RECORD_OBJECT: usize = 0x10;

/// Where it keeps its phase number, four bytes.
pub const RECORD_NUMBER: usize = 0x1C;

/// Build 1.0.2.1's: the invoke's first two loads, from the record.
pub(super) const PASSES_1_0_2_1: Passes = Passes {
    invoke: Function {
        offset: 0x43C_3890,
        start: &[0x8B, 0x51, 0x18, 0x48, 0x8B, 0x41, 0x08],
        moved: &[],
    },
    begin: 0x36_9A80,
    end: 0x500_4160,
};

#[cfg(test)]
mod tests {
    use super::PASSES_1_0_2_1;

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// The invoke, the begin and the end lie in the code, the invoke's start
    /// a jump fits in with nothing moved.
    #[test]
    fn the_phase_records_lie_in_the_code() {
        let passes = &PASSES_1_0_2_1;
        assert!(passes.invoke.offset < CODE_END);
        assert!((5..=19).contains(&passes.invoke.start.len()));
        assert_eq!(passes.invoke.moved, &[] as &[usize]);
        assert!(passes.begin < CODE_END && passes.end < CODE_END);
    }
}
