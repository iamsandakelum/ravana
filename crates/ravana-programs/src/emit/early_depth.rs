//! Early depth: whether a pixel program asks the host to test depth and
//! stencil before it runs, as the console does where `DB_SHADER_CONTROL`
//! says so; and the process's counts of what each emission was given,
//! which a heartbeat logs. Without the early test the host tests after a
//! program that writes views or discards, and its writes land for pixels
//! the test then rejects.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::dxil::signature::Semantic;
use crate::emit::console_signature::ConsoleElement;
use crate::native::{self, Stage, StageIo};

/// `DB_SHADER_CONTROL`'s bit saying the console tests depth and stencil
/// before the program.
const DEPTH_BEFORE_SHADER: u32 = 1 << 12;

/// `DB_SHADER_CONTROL`'s bits saying the program exports depth, a stencil
/// test value or a stencil operation value.
const EXPORTS: u32 = 0x7;

/// What a program is given of the early test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyDepth {
    /// The console tests after it, or it is no pixel program.
    NotAsked,
    /// The host tests before it.
    Given,
    /// The console tests before it, but the switch is off.
    SwitchOff,
    /// The console tests before it, but it writes depth or stencil.
    Exports,
}

impl EarlyDepth {
    /// What a pixel program whose `DB_SHADER_CONTROL` is `control` and whose
    /// outputs are `outputs` is given, the switch `on` or off: not asked
    /// where the console tests after it; left late where it exports depth
    /// or stencil by the register's bits or an output of depth, a
    /// conservative depth or a stencil reference; else given where the
    /// switch is on, left late where it is off.
    pub fn of(control: u32, outputs: &[ConsoleElement], on: bool) -> Self {
        if control & DEPTH_BEFORE_SHADER == 0 {
            return Self::NotAsked;
        }
        let writes = control & EXPORTS != 0
            || outputs.iter().any(|output| {
                matches!(
                    output.element.semantic,
                    Semantic::Depth
                        | Semantic::DepthLessEqual
                        | Semantic::DepthGreaterEqual
                        | Semantic::StencilRef
                )
            });
        if writes {
            Self::Exports
        } else if on {
            Self::Given
        } else {
            Self::SwitchOff
        }
    }

    /// What `native`, whose outputs are `outputs`, is given, the switch `on`
    /// or off: by its `DB_SHADER_CONTROL` for a pixel program, not asked
    /// for any other.
    pub fn of_program(native: &native::Program, outputs: &[ConsoleElement], on: bool) -> Self {
        match &native.io {
            StageIo::Pixel { shader_control, .. } if native.stage == Stage::Ps => {
                Self::of(*shader_control, outputs, on)
            }
            _ => Self::NotAsked,
        }
    }

    /// Whether the host tests before the program.
    pub const fn given(self) -> bool {
        matches!(self, Self::Given)
    }

    /// Counts one emission that succeeded with this decision in `counts`;
    /// a program not asked is not counted.
    pub fn count(self, counts: &EarlyDepthCounts) {
        let counter = match self {
            Self::NotAsked => return,
            Self::Given => &counts.given,
            Self::SwitchOff => &counts.switch_off,
            Self::Exports => &counts.exports,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// How many emissions were given the early test and how many were left
/// late, by why. Each emission counts, so a program the retries emit twice
/// counts twice.
#[derive(Debug, Default)]
pub struct EarlyDepthCounts {
    /// Emissions given the early test.
    given: AtomicU64,
    /// Emissions left late as the switch is off.
    switch_off: AtomicU64,
    /// Emissions left late as they write depth or stencil.
    exports: AtomicU64,
}

impl EarlyDepthCounts {
    /// No emissions counted.
    pub const fn new() -> Self {
        Self {
            given: AtomicU64::new(0),
            switch_off: AtomicU64::new(0),
            exports: AtomicU64::new(0),
        }
    }

    /// The counts: given, left late as the switch is off, left late as the
    /// program writes depth or stencil.
    pub fn read(&self) -> [u64; 3] {
        [&self.given, &self.switch_off, &self.exports].map(|count| count.load(Ordering::Relaxed))
    }
}

/// The process's counts, which the heartbeat reads.
pub static EARLY_DEPTH: EarlyDepthCounts = EarlyDepthCounts::new();

/// Whether the early-depth switch's text `text` leaves it on: anything but
/// `0`, as the spec's launcher runs it.
pub fn early_depth_switch(text: Option<&str>) -> bool {
    text != Some("0")
}

#[cfg(test)]
mod tests {
    use super::{EarlyDepth, EarlyDepthCounts, early_depth_switch};
    use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
    use crate::emit::console_signature::ConsoleElement;

    /// An output of `semantic`.
    fn output(semantic: Semantic) -> ConsoleElement {
        ConsoleElement {
            element: Element {
                name: "OUT".to_owned(),
                index: 0,
                semantic,
                component: Component::F32,
                interpolation: Interpolation::Undefined,
                rows: 1,
                columns: 1,
                start: Some((0, 0)),
                used: 0,
            },
            half: false,
        }
    }

    /// Spec 12 case 8.1.4: with `DB_SHADER_CONTROL` 0x1450 and a colour
    /// target the switch gives the early test, or leaves it late when off;
    /// 0x50 and 0 are not asked; 0x1450 with bit 0 or bit 2 set exports, as
    /// does any output of depth, a conservative depth or a stencil
    /// reference beside the target.
    #[test]
    fn decides_early_depth() {
        let target = [output(Semantic::Target)];
        assert_eq!(EarlyDepth::of(0x1450, &target, true), EarlyDepth::Given);
        assert_eq!(
            EarlyDepth::of(0x1450, &target, false),
            EarlyDepth::SwitchOff
        );
        for control in [0x50, 0] {
            for on in [true, false] {
                assert_eq!(EarlyDepth::of(control, &target, on), EarlyDepth::NotAsked);
            }
        }
        for control in [0x1451, 0x1454] {
            assert_eq!(EarlyDepth::of(control, &target, true), EarlyDepth::Exports);
        }
        for semantic in [
            Semantic::Depth,
            Semantic::DepthLessEqual,
            Semantic::DepthGreaterEqual,
            Semantic::StencilRef,
        ] {
            let outputs = [output(Semantic::Target), output(semantic)];
            assert_eq!(
                EarlyDepth::of(0x1450, &outputs, true),
                EarlyDepth::Exports,
                "{semantic:?}"
            );
        }
        assert!(EarlyDepth::Given.given());
        assert!(!EarlyDepth::SwitchOff.given());
    }

    /// Each decision counts in its own counter, and a program not asked in
    /// none.
    #[test]
    fn counts_each_decision() {
        let counts = EarlyDepthCounts::new();
        for decision in [
            EarlyDepth::Given,
            EarlyDepth::Given,
            EarlyDepth::SwitchOff,
            EarlyDepth::Exports,
            EarlyDepth::NotAsked,
        ] {
            decision.count(&counts);
        }
        assert_eq!(counts.read(), [2, 1, 1]);
    }

    /// The switch is off for the text 0 alone.
    #[test]
    fn reads_the_switch() {
        assert!(!early_depth_switch(Some("0")));
        for text in [None, Some("1"), Some(" 0"), Some("true"), Some("")] {
            assert!(early_depth_switch(text), "{text:?}");
        }
    }
}
