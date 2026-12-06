//! The making of the game's render phases: once, in the session's start
//! after the start press, the game builds every render phase, whose makers
//! create its second batch of pipelines, and the function ends by waiting
//! for all its own pipeline work.

use super::Function;

/// The render phases' making.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderPhases {
    /// `make()`: builds every render phase; no argument, its result in
    /// `rax`.
    pub make: Function,
}

/// Build 1.0.2.1's: four pushes, r15, r14, rsi and rdi.
pub(super) const RENDER_PHASES_1_0_2_1: RenderPhases = RenderPhases {
    make: Function {
        offset: 0x1D8_7EF0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        moved: &[],
    },
};

impl RenderPhases {
    /// The function code is put in the place of, with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 1] {
        [("render phases' making", self.make)]
    }

    /// Checks the function of the image at `base` with `holds`: its offset
    /// from the base when its start differs, else `None`.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}
