//! The emitter's switches as text sets them: how far a program is tidied
//! and which shortcuts the lowering takes, and how many rounds a loop runs
//! before the program gives it up. A number is decimal or `0x`
//! hexadecimal, spaces around it ignored.

use crate::dxil::Passes;
use crate::dxil::container::Kind;
use crate::emit::early_depth::early_depth_switch;
use crate::lower::options::LowerSwitches;

/// The float forms an NVIDIA host takes by default, and the bits that
/// mean something there.
const NVIDIA_FLOAT: u32 = 0x17;

/// The float forms an RDNA host takes by default, and the bits that mean
/// something there.
const RDNA_FLOAT: u32 = 15;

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

/// The lowering's switches as `read` gives each one's text by name:
/// `RAVANA_SHADER_OPT` the optimisation; `RAVANA_STRICT_JOINS` and
/// `RAVANA_MESH_OUTPUT_STRICT` on at any value; `RAVANA_F16_NEAREST`,
/// `RAVANA_EARLY_DEPTH` and `RAVANA_FILTER_3D` on at `1`. The loop limit
/// keeps its default, as only a diagnostics build reads it.
pub fn lower_switches(read: impl Fn(&str) -> Option<String>) -> LowerSwitches {
    let one = |name: &str| read(name).as_deref() == Some("1");
    LowerSwitches {
        optimisation: Optimisation::parse(read("RAVANA_SHADER_OPT").as_deref()),
        strict_joins: read("RAVANA_STRICT_JOINS").is_some(),
        f16_nearest: one("RAVANA_F16_NEAREST"),
        early_depth: early_depth_switch(read("RAVANA_EARLY_DEPTH").as_deref()),
        filter_3d: one("RAVANA_FILTER_3D"),
        mesh_output_strict: read("RAVANA_MESH_OUTPUT_STRICT").is_some(),
        ..LowerSwitches::default()
    }
}

/// The float forms an NVIDIA host takes, as `RAVANA_HOST_FLOAT`'s `text`
/// sets them: masked to the bits exact there; all of them when unset or
/// unreadable, none at 0.
pub fn host_float(text: Option<&str>) -> u32 {
    text.and_then(number)
        .map_or(NVIDIA_FLOAT, |bits| bits & NVIDIA_FLOAT)
}

/// The float forms an RDNA host takes, as `RAVANA_RDNA_FLOAT`'s `text`
/// sets them: masked to 15; all of them when unset or unreadable.
pub fn rdna_float(text: Option<&str>) -> u32 {
    text.and_then(number)
        .map_or(RDNA_FLOAT, |bits| bits & RDNA_FLOAT)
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
    use super::{LoopLimit, Optimisation, host_float, lower_switches, rdna_float};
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

    /// The lowering's switches read by name: the optimisation's number,
    /// strict joins and strict mesh outputs at any value, the 16-bit
    /// rounding, early depth and the hand filter only at 1; nothing set
    /// gives the defaults.
    #[test]
    fn reads_the_lowering_switches() {
        let none = lower_switches(|_| None);
        assert_eq!(none, super::LowerSwitches::default());
        let set = lower_switches(|name| {
            Some(String::from(match name {
                "RAVANA_SHADER_OPT" => "0x3",
                "RAVANA_STRICT_JOINS" | "RAVANA_MESH_OUTPUT_STRICT" => "no",
                _ => "1",
            }))
        });
        assert_eq!(set.optimisation.bits(), 3);
        assert!(set.strict_joins && set.mesh_output_strict);
        assert!(set.f16_nearest && set.early_depth && set.filter_3d);
        let other = lower_switches(|name| (name != "RAVANA_SHADER_OPT").then(|| String::from("2")));
        assert!(!other.f16_nearest && !other.early_depth && !other.filter_3d);
        assert!(other.strict_joins);
    }

    /// The host float forms: NVIDIA's all four exact bits by default, masked
    /// to them, none at 0; RDNA's 15 by default, masked to 15.
    #[test]
    fn reads_the_float_forms() {
        assert_eq!(host_float(None), 0x17);
        assert_eq!(host_float(Some("0")), 0);
        assert_eq!(host_float(Some("0xff")), 0x17);
        assert_eq!(host_float(Some(" 3 ")), 3);
        assert_eq!(host_float(Some("all")), 0x17);
        assert_eq!(rdna_float(None), 15);
        assert_eq!(rdna_float(Some("0x1f")), 15);
        assert_eq!(rdna_float(Some("8")), 8);
    }
}
