//! The game's test of whether its ray-tracing structures stand, which
//! every tracer of its light asks with slot 0: on yes it runs its traced
//! programs, on no its own fallback programs that trace no structure, and
//! the loops that resolve traced hits and the light cache's trace skip
//! their work. Code put in its place answers no where no structures are
//! built, so the game lights its scenes as it does without them. Beside it,
//! the pass that skins the vertices the structures are built from, which
//! the game records every frame without asking.

use super::Function;

/// The game's ray-tracing work that only its structures need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnbuiltWork {
    /// `structures_stand(slot) -> bool`: whether the ray-tracing scene
    /// exists, holds a structure in slot `slot` and has instances or a top
    /// level; 46 places ask it, every tracer of the game's light among
    /// them. Fourteen others ask the scene's own test behind it directly,
    /// the structures' binds among them.
    pub structures_stand: Function,
    /// `skin_for_structures(context, ...)`, five arguments: records the pass
    /// that skins the vertices the structures are built from, called every
    /// frame by the skinning recorder with no test of its own, once on the
    /// async queue between its wait and its signal and once on the graphics
    /// queue; neither caller reads what it returns.
    pub skin_for_structures: Function,
}

/// Build 1.0.2.1's: the test's `mov edx, ecx` and the scene's load,
/// relative to `rip`, its displacement at byte 5; the skinning pass's first
/// three pushes.
pub(super) const UNBUILT_WORK_1_0_2_1: UnbuiltWork = UnbuiltWork {
    structures_stand: Function {
        offset: 0x4FD_8550,
        start: &[0x89, 0xCA, 0x48, 0x8B, 0x0D, 0x6F, 0xF8, 0x54, 0x03],
        moved: &[5],
    },
    skin_for_structures: Function {
        offset: 0x326_0DB0,
        start: &[0x55, 0x41, 0x57, 0x41, 0x56],
        moved: &[],
    },
};

impl UnbuiltWork {
    /// The functions code is put in the place of, each with its name for
    /// the log.
    pub fn functions(&self) -> [(&'static str, Function); 2] {
        [
            ("structures' test", self.structures_stand),
            ("structures' skinning", self.skin_for_structures),
        ]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when
    /// all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::UNBUILT_WORK_1_0_2_1;

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// The structures' test and the skinning pass lie in the code with
    /// starts a jump fits in, their moved displacements inside them, and the
    /// check names the first whose start differs.
    #[test]
    fn the_structures_test_lies_in_the_code() {
        let work = &UNBUILT_WORK_1_0_2_1;
        for (_, function) in work.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert!(
                function
                    .moved
                    .iter()
                    .all(|&at| at + 4 <= function.start.len())
            );
        }
        let base = 0x1_4000_0000;
        assert_eq!(work.verify(base, |_, _| true), None);
        assert_eq!(
            work.verify(base, |_, _| false),
            Some(work.structures_stand.offset)
        );
    }
}
