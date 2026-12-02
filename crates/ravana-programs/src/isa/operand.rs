//! What an operand field's value names: registers, inline constants and
//! literals, as the scalar and vector source and destination fields share
//! them.

use std::fmt;

/// A float the hardware has as an inline constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineFloat {
    /// 0.5.
    Half,
    /// -0.5.
    MinusHalf,
    /// 1.0.
    One,
    /// -1.0.
    MinusOne,
    /// 2.0.
    Two,
    /// -2.0.
    MinusTwo,
    /// 4.0.
    Four,
    /// -4.0.
    MinusFour,
    /// 1 / (2π).
    InverseTwoPi,
}

impl InlineFloat {
    /// The value as a 32-bit float.
    pub const fn value(self) -> f32 {
        match self {
            Self::Half => 0.5,
            Self::MinusHalf => -0.5,
            Self::One => 1.0,
            Self::MinusOne => -1.0,
            Self::Two => 2.0,
            Self::MinusTwo => -2.0,
            Self::Four => 4.0,
            Self::MinusFour => -4.0,
            Self::InverseTwoPi => 0.159_154_94,
        }
    }
}

/// A source the hardware reads as a constant from the wave's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Special {
    /// The shared aperture's base.
    SharedBase,
    /// The shared aperture's limit.
    SharedLimit,
    /// The private aperture's base.
    PrivateBase,
    /// The private aperture's limit.
    PrivateLimit,
    /// The exiting wave of primitive-ordered pixel shading.
    PopsExitingWaveId,
    /// Whether `VCC` is zero.
    Vccz,
    /// Whether `EXEC` is zero.
    Execz,
    /// The scalar condition code.
    Scc,
    /// A local data share read addressed by `M0`.
    LdsDirect,
}

/// What an operand field names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operand {
    /// A scalar register, 0 to 105.
    Sgpr(u8),
    /// `VCC`'s low dword; with two dwords, all of `VCC`.
    VccLo,
    /// `VCC`'s high dword.
    VccHi,
    /// A trap handler register, 0 to 15.
    Ttmp(u8),
    /// `M0`.
    M0,
    /// Reads zero; writes are dropped.
    Null,
    /// `EXEC`'s low dword; with two dwords, all of `EXEC`.
    ExecLo,
    /// `EXEC`'s high dword.
    ExecHi,
    /// An integer constant, -16 to 64.
    Int(i8),
    /// A float constant.
    Float(InlineFloat),
    /// A constant from the wave's state.
    Special(Special),
    /// The 32-bit literal that follows the instruction.
    Literal(u32),
    /// A vector register, 0 to 255.
    Vgpr(u8),
    /// A field value only some encodings give a meaning (DPP, SDWA), or none.
    Other(u16),
}

impl Operand {
    /// What source field value `field` names (nine bits for vector sources,
    /// eight for scalar ones), `literal` being the dword that follows the
    /// instruction.
    pub fn source(field: u16, literal: u32) -> Self {
        match field {
            0..=127 => Self::scalar(low_byte(field)),
            128..=192 => Self::Int(small(field - 128)),
            193..=208 => Self::Int(-small(field - 192)),
            235 => Self::Special(Special::SharedBase),
            236 => Self::Special(Special::SharedLimit),
            237 => Self::Special(Special::PrivateBase),
            238 => Self::Special(Special::PrivateLimit),
            239 => Self::Special(Special::PopsExitingWaveId),
            240 => Self::Float(InlineFloat::Half),
            241 => Self::Float(InlineFloat::MinusHalf),
            242 => Self::Float(InlineFloat::One),
            243 => Self::Float(InlineFloat::MinusOne),
            244 => Self::Float(InlineFloat::Two),
            245 => Self::Float(InlineFloat::MinusTwo),
            246 => Self::Float(InlineFloat::Four),
            247 => Self::Float(InlineFloat::MinusFour),
            248 => Self::Float(InlineFloat::InverseTwoPi),
            251 => Self::Special(Special::Vccz),
            252 => Self::Special(Special::Execz),
            253 => Self::Special(Special::Scc),
            254 => Self::Special(Special::LdsDirect),
            255 => Self::Literal(literal),
            256..=511 => Self::Vgpr(low_byte(field - 256)),
            _ => Self::Other(field),
        }
    }

    /// What scalar register field value `field` (seven bits) names.
    pub fn scalar(field: u8) -> Self {
        match field {
            0..=105 => Self::Sgpr(field),
            106 => Self::VccLo,
            107 => Self::VccHi,
            108..=123 => Self::Ttmp(field - 108),
            124 => Self::M0,
            125 => Self::Null,
            126 => Self::ExecLo,
            127 => Self::ExecHi,
            _ => Self::Other(field.into()),
        }
    }

    /// The operand as text, spanning `dwords` registers.
    pub const fn sized(self, dwords: u8) -> Shown {
        Shown {
            operand: self,
            dwords,
        }
    }
}

/// The low byte of `value`.
const fn low_byte(value: u16) -> u8 {
    value.to_le_bytes()[0]
}

/// `value`, at most 64, as a signed byte.
fn small(value: u16) -> i8 {
    i8::try_from(value).unwrap_or(i8::MAX)
}

/// An operand spanning a number of registers, for writing as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// The operand.
    operand: Operand,
    /// How many registers it spans.
    dwords: u8,
}

/// Writes a register range: `s4` or `s[4:5]`.
fn range(formatter: &mut fmt::Formatter<'_>, file: &str, first: u8, dwords: u8) -> fmt::Result {
    if dwords > 1 {
        let last = u16::from(first) + u16::from(dwords) - 1;
        write!(formatter, "{file}[{first}:{last}]")
    } else {
        write!(formatter, "{file}{first}")
    }
}

impl fmt::Display for Shown {
    /// Writes the operand the way AMD's assembler does.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.dwords > 1;
        match self.operand {
            Operand::Sgpr(first) => range(formatter, "s", first, self.dwords),
            Operand::Vgpr(first) => range(formatter, "v", first, self.dwords),
            Operand::Ttmp(first) => range(formatter, "ttmp", first, self.dwords),
            Operand::VccLo if whole => formatter.write_str("vcc"),
            Operand::VccLo => formatter.write_str("vcc_lo"),
            Operand::VccHi => formatter.write_str("vcc_hi"),
            Operand::ExecLo if whole => formatter.write_str("exec"),
            Operand::ExecLo => formatter.write_str("exec_lo"),
            Operand::ExecHi => formatter.write_str("exec_hi"),
            Operand::M0 => formatter.write_str("m0"),
            Operand::Null => formatter.write_str("null"),
            Operand::Int(value) => write!(formatter, "{value}"),
            Operand::Float(InlineFloat::InverseTwoPi) => formatter.write_str("0.15915494"),
            Operand::Float(value) => write!(formatter, "{:.1}", value.value()),
            Operand::Special(special) => formatter.write_str(match special {
                Special::SharedBase => "src_shared_base",
                Special::SharedLimit => "src_shared_limit",
                Special::PrivateBase => "src_private_base",
                Special::PrivateLimit => "src_private_limit",
                Special::PopsExitingWaveId => "src_pops_exiting_wave_id",
                Special::Vccz => "src_vccz",
                Special::Execz => "src_execz",
                Special::Scc => "src_scc",
                Special::LdsDirect => "src_lds_direct",
            }),
            Operand::Literal(value) => write!(formatter, "{value:#x}"),
            Operand::Other(value) => write!(formatter, "?{value}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InlineFloat, Operand, Special};

    /// Every range of the source field decodes to its kind.
    #[test]
    fn decodes_sources() {
        assert_eq!(Operand::source(5, 0), Operand::Sgpr(5));
        assert_eq!(Operand::source(106, 0), Operand::VccLo);
        assert_eq!(Operand::source(110, 0), Operand::Ttmp(2));
        assert_eq!(Operand::source(126, 0), Operand::ExecLo);
        assert_eq!(Operand::source(128, 0), Operand::Int(0));
        assert_eq!(Operand::source(192, 0), Operand::Int(64));
        assert_eq!(Operand::source(193, 0), Operand::Int(-1));
        assert_eq!(Operand::source(208, 0), Operand::Int(-16));
        assert_eq!(Operand::source(242, 0), Operand::Float(InlineFloat::One));
        assert_eq!(Operand::source(253, 0), Operand::Special(Special::Scc));
        assert_eq!(Operand::source(255, 7), Operand::Literal(7));
        assert_eq!(Operand::source(300, 0), Operand::Vgpr(44));
        assert_eq!(Operand::source(250, 0), Operand::Other(250));
    }

    /// Registers print as single registers or ranges.
    #[test]
    fn writes_text() {
        assert_eq!(Operand::Sgpr(4).sized(2).to_string(), "s[4:5]");
        assert_eq!(Operand::Vgpr(7).sized(1).to_string(), "v7");
        assert_eq!(Operand::VccLo.sized(2).to_string(), "vcc");
        assert_eq!(Operand::VccLo.sized(1).to_string(), "vcc_lo");
        assert_eq!(Operand::Int(-3).sized(1).to_string(), "-3");
        assert_eq!(
            Operand::Float(InlineFloat::MinusFour).sized(1).to_string(),
            "-4.0"
        );
    }
}
