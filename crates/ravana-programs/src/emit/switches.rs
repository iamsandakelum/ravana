//! The emitter's switches as text sets them: how far a program is tidied
//! and which shortcuts the lowering takes, and how many rounds a loop runs
//! before the program gives it up. A number is decimal or `0x`
//! hexadecimal, spaces around it ignored.

use crate::dxil::Passes;
use crate::dxil::container::Kind;

/// What the emitter does beyond the plain translation: the clean-up passes
/// in the low five bits, then the lowering's first-lane shortcut and wide
/// loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Optimisation(u32);

impl Optimisation {
    /// Every pass and the first-lane shortcut; no wide loads, as the driver
    /// joins neighbouring loads itself.
    pub const DEFAULT: Self = Self(63);

    /// The bits that mean something.
    const BITS: u32 = 127;

    /// The first-lane shortcut's bit.
    const FIRST_LANE: u32 = 32;

    /// The wide loads' bit.
    const WIDE_LOADS: u32 = 64;

    /// The setting `text` makes: the default when there is none or it is
    /// no number, bits that mean nothing dropped.
    pub fn parse(text: Option<&str>) -> Self {
        text.and_then(number)
            .map_or(Self::DEFAULT, |bits| Self(bits & Self::BITS))
    }

    /// Its bits.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The clean-up passes it runs.
    pub const fn passes(self) -> Passes {
        Passes::from_bits(self.0)
    }

    /// Whether a first-lane read of a wave64 program on 32 lanes skips the
    /// round that asks which half has a lane, where every lane runs.
    pub const fn first_lane_shortcut(self) -> bool {
        self.0 & Self::FIRST_LANE != 0
    }

    /// Whether the dwords of one console load are read four per call
    /// instead of one.
    pub const fn wide_loads(self) -> bool {
        self.0 & Self::WIDE_LOADS != 0
    }
}

/// How many rounds a lane runs a loop, from each entry, before the program
/// gives it up: per stage by default, else one number for every stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoopLimit(u32);

impl LoopLimit {
    /// The per-stage limits. Set to this value, the limit is still per
    /// stage.
    pub const DEFAULT: Self = Self(1 << 20);

    /// The setting `text` makes: the default when there is none or it is
    /// not a number of at least 1.
    pub fn parse(text: Option<&str>) -> Self {
        text.and_then(number)
            .filter(|&rounds| rounds >= 1)
            .map_or(Self::DEFAULT, Self)
    }

    /// Its value.
    pub const fn value(self) -> u32 {
        self.0
    }

    /// The rounds of a loop in a `kind` program: by default 128 in a pixel
    /// program, 4,096 in a compute program and 256 in the others; else the
    /// value set.
    pub const fn rounds(self, kind: Kind) -> u32 {
        if self.0 != Self::DEFAULT.0 {
            return self.0;
        }
        match kind {
            Kind::Pixel => 128,
            Kind::Compute => 4096,
            Kind::Vertex | Kind::Geometry | Kind::Mesh => 256,
        }
    }
}

/// How far barriers wait for the whole thread group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupSync {
    /// None waits: barriers and meetings only fence.
    Fences,
    /// The title's barriers wait only in blocks every lane runs of a
    /// program no lane can be cut out of at a loop's limit; meetings wait.
    Partly,
    /// Every barrier and meeting waits.
    Every,
}

impl GroupSync {
    /// Every barrier waits.
    pub const DEFAULT: Self = Self::Every;

    /// The setting `text` makes, spaces around it ignored: `0` fences only,
    /// `1` waits partly, anything else or nothing waits everywhere.
    pub fn parse(text: Option<&str>) -> Self {
        match text.map(str::trim) {
            Some("0") => Self::Fences,
            Some("1") => Self::Partly,
            _ => Self::Every,
        }
    }

    /// Whether any barrier waits.
    pub const fn waits(self) -> bool {
        !matches!(self, Self::Fences)
    }
}

/// The number `text` holds, spaces around it ignored: decimal, or
/// hexadecimal after `0x`; none when it holds anything else or more than
/// 32 bits.
fn number(text: &str) -> Option<u32> {
    let text = text.trim();
    match text.strip_prefix("0x") {
        Some(digits) => u32::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::{GroupSync, LoopLimit, Optimisation};
    use crate::dxil::Passes;
    use crate::dxil::container::Kind;

    /// The optimisation setting is trimmed, decimal or `0x` hexadecimal
    /// and masked to 127; unset or unreadable, it is 63.
    #[test]
    fn reads_the_optimisation() {
        let cases = [
            (None, 63),
            (Some("0"), 0),
            (Some(" 1 "), 1),
            (Some("0x1"), 1),
            (Some("127"), 127),
            (Some("0xffffffff"), 127),
            (Some("on"), 63),
        ];
        for (text, bits) in cases {
            assert_eq!(Optimisation::parse(text).bits(), bits, "{text:?}");
        }
    }

    /// The low five bits are the passes; 32 is the first-lane shortcut and
    /// 64 wide loads, off by default.
    #[test]
    fn names_what_the_bits_turn_on() {
        let default = Optimisation::DEFAULT;
        assert_eq!(default.passes(), Passes::ALL);
        assert!(default.first_lane_shortcut() && !default.wide_loads());
        assert!(Optimisation::parse(Some("127")).wide_loads());
        let some = Optimisation::parse(Some("0x12"));
        assert_eq!(some.passes(), Passes::LOADS | Passes::FOLD);
        assert!(!some.first_lane_shortcut());
        assert_eq!(Optimisation::parse(Some("0")).passes(), Passes::NONE);
    }

    /// The loop limit is trimmed, decimal or `0x` hexadecimal and at least
    /// 1; anything else is the default.
    #[test]
    fn reads_the_loop_limit() {
        let set = [
            (Some("4096"), 4096),
            (Some(" 0x1000 "), 4096),
            (Some("1"), 1),
        ];
        for (text, rounds) in set {
            assert_eq!(LoopLimit::parse(text).value(), rounds, "{text:?}");
        }
        let unread = [
            None,
            Some(""),
            Some("0"),
            Some("-5"),
            Some("\u{2212}5"),
            Some("lots"),
            Some("0x"),
            Some("4294967296"),
        ];
        for text in unread {
            assert_eq!(LoopLimit::parse(text), LoopLimit::DEFAULT, "{text:?}");
        }
    }

    /// The default limit is per stage, even when set to its own value; any
    /// other value holds for every stage.
    #[test]
    fn limits_loops_per_stage() {
        let kinds = [
            Kind::Pixel,
            Kind::Vertex,
            Kind::Geometry,
            Kind::Compute,
            Kind::Mesh,
        ];
        let rounds = |limit: LoopLimit| kinds.map(|kind| limit.rounds(kind));
        assert_eq!(rounds(LoopLimit::DEFAULT), [128, 256, 256, 4096, 256]);
        assert_eq!(
            rounds(LoopLimit::parse(Some("1048576"))),
            [128, 256, 256, 4096, 256]
        );
        assert_eq!(rounds(LoopLimit::parse(Some("7"))), [7; 5]);
    }

    /// Barriers wait unless set to 0, which fences only, or 1, which waits
    /// partly; spaces around the value are ignored.
    #[test]
    fn reads_the_group_sync() {
        let cases = [
            (None, GroupSync::Every),
            (Some("2"), GroupSync::Every),
            (Some(" 0 "), GroupSync::Fences),
            (Some("1"), GroupSync::Partly),
            (Some("yes"), GroupSync::Every),
        ];
        for (text, sync) in cases {
            assert_eq!(GroupSync::parse(text), sync, "{text:?}");
        }
        assert!(!GroupSync::Fences.waits() && GroupSync::Partly.waits());
    }
}
