//! Buffer elements of the format a `tbuffer` load names, decoded in the
//! program from the raw bytes. The GFX10 formats are numbered from 1 in
//! families of channel widths, low bits first, each in its numeric kinds.
//! A normalized channel is the float nearest its code's quotient, as the
//! console's buffer unit gives it, which the host's division is not: a
//! title truncating `x * d` back to the code finds the code below where a
//! quotient falls one ulp short.

use super::attempt::Attempt;
use super::descriptor::Need;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory};
use crate::native::ResourceKind;
use crate::trace::Source;

/// Why a typed-format load by index is refused.
const BY_INDEX: &str = "a typed-format load by index";

/// Why a format field naming no format is refused.
const NO_FORMAT: &str = "a buffer format";

/// Why a normalized channel whose quotient the float form misses is
/// refused.
const ELEVEN_BITS: &str = "an 11-bit normalized channel";

/// The bits of the float 1.0.
const ONE: u32 = 0x3F80_0000;

/// The bits of the float -1.0.
const MINUS_ONE: u32 = 0xBF80_0000;

/// The bits of the half 1.0.
const HALF_ONE: u32 = 0x3C00;

/// The sign bit of a float.
const SIGN: u32 = 0x8000_0000;

/// The significant bits a quotient keeps: a float's.
const SIGNIFICANT: u32 = 24;

/// A float's exponent bias less the 32 bits of a quotient's fraction.
const SCALE_BIAS: u32 = 127 - 32;

/// What a format's channels hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A code over its largest, 0 to 1.
    Unorm,
    /// A signed code over its largest, -1 to 1.
    Snorm,
    /// An unsigned integer as a float.
    Uscaled,
    /// A signed integer as a float.
    Sscaled,
    /// An unsigned integer.
    Uint,
    /// A signed integer.
    Sint,
    /// A float of the channel's width.
    Float,
}

/// The kinds of a family of channels narrower than 32 bits without
/// floats.
const SIX: [Kind; 6] = [
    Kind::Unorm,
    Kind::Snorm,
    Kind::Uscaled,
    Kind::Sscaled,
    Kind::Uint,
    Kind::Sint,
];

/// The same with floats.
const SEVEN: [Kind; 7] = [
    Kind::Unorm,
    Kind::Snorm,
    Kind::Uscaled,
    Kind::Sscaled,
    Kind::Uint,
    Kind::Sint,
    Kind::Float,
];

/// The kinds of a family of 32-bit channels.
const THREE: [Kind; 3] = [Kind::Uint, Kind::Sint, Kind::Float];

/// The format families: the first number, the channel widths from the
/// lowest bits up, and the kinds in number order.
const FAMILIES: [(u8, &[u32], &[Kind]); 14] = [
    (1, &[8], &SIX),
    (7, &[16], &SEVEN),
    (14, &[8, 8], &SIX),
    (20, &[32], &THREE),
    (23, &[16, 16], &SEVEN),
    (30, &[11, 11, 10], &SEVEN),
    (37, &[10, 11, 11], &SEVEN),
    (44, &[2, 10, 10, 10], &SIX),
    (50, &[10, 10, 10, 2], &SIX),
    (56, &[8, 8, 8, 8], &SIX),
    (62, &[32, 32], &THREE),
    (65, &[16, 16, 16, 16], &SEVEN),
    (72, &[32, 32, 32], &THREE),
    (75, &[32, 32, 32, 32], &THREE),
];

/// A buffer format: its channels' widths, low bits first, and their kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Format {
    /// The widths.
    widths: &'static [u32],
    /// The kind.
    kind: Kind,
}

impl Format {
    /// The format numbered `number`; none for 0 and past 77.
    pub(super) fn of(number: u8) -> Option<Self> {
        FAMILIES.iter().find_map(|&(first, widths, kinds)| {
            let at = number.checked_sub(first)?;
            kinds
                .get(usize::from(at))
                .map(|&kind| Self { widths, kind })
        })
    }

    /// The bits of an element.
    fn bits(self) -> u32 {
        self.widths.iter().sum()
    }

    /// Whether its channels are integers, whose halves are their low bits.
    fn integers(self) -> bool {
        matches!(self.kind, Kind::Uint | Kind::Sint)
    }
}

/// `K = floor(2^32 / d)` and `r = 2^32 mod d` for `d = 2^bits - 1`.
fn reciprocal(bits: u32) -> (u32, u32) {
    let divisor = (1_u64 << bits) - 1;
    let whole = (1_u64 << 32) / divisor;
    let rest = (1_u64 << 32) % divisor;
    (
        u32::try_from(whole).unwrap_or(u32::MAX),
        u32::try_from(rest).unwrap_or(0),
    )
}

impl<'a> Attempt<'a> {
    /// Lowers the `tbuffer` load `op` of `count` channels, halves where
    /// `d16`, whose memory fields are `memory`, through the view `source`
    /// names, used as `kind`: the element at its byte decoded from the
    /// format its format field names, the channels written under the
    /// guard.
    ///
    /// # Errors
    ///
    /// Refuses a format field naming no format, a load by index, an
    /// 11-bit normalized channel, data in anything but VGPRs, and whatever
    /// the address, the view or the guard cannot have.
    pub(super) fn formatted(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        (count, d16): (u8, bool),
        kind: Option<ResourceKind>,
    ) -> Result<(), &'static str> {
        let format = Format::of(memory.format).ok_or(NO_FORMAT)?;
        let (index, offset) = self.address(op, memory)?;
        if index.is_some() {
            return Err(BY_INDEX);
        }
        let unordered = kind == Some(ResourceKind::Uav);
        let resource = self.resource(source, Need::Raw { unordered })?;
        let offset = match resource.offset {
            Some(bytes) => Some(self.plus(offset, bytes)),
            None => offset,
        };
        let offset = offset.unwrap_or_else(|| self.int(0));
        let words = self.element(resource.handle, offset, format.bits());
        let channels = (0..count)
            .map(|channel| self.channel(&words, format, channel, d16))
            .collect::<Result<Vec<_>, _>>()?;
        let words = if d16 {
            self.packed_halves(&channels)
        } else {
            channels
        };
        let Some(Field::Vector { register, .. }) = memory.data else {
            return Err(op.machine.name());
        };
        let guard = self.guard()?;
        for (register, word) in (u16::from(register)..).zip(words) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The dwords of an element of `bits` bits at byte `offset` of the raw
    /// view `handle`: below 32 bits, the dword holding it shifted down to
    /// its first byte; else its whole dwords.
    fn element(&mut self, handle: dxil::Value, offset: dxil::Value, bits: u32) -> Vec<dxil::Value> {
        let undefined = self.out.module.undef(self.out.types.int);
        if bits >= 32 {
            let dwords = u8::try_from(bits / 32).unwrap_or(4);
            return self.load_raw(handle, [offset, undefined], dwords);
        }
        let aligned = self.masked(offset, !3);
        let dword = self.load_raw(handle, [aligned, undefined], 1)[0];
        let byte = self.masked(offset, 3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, byte, three);
        vec![self.binary(Binary::LShr, dword, shift)]
    }

    /// Channel `channel` of the element `words` of `format`, as the bits a
    /// VGPR receives, or where `halves` as a half in the low bits: an
    /// integer's own, a half or smaller float's bits, any other narrowed;
    /// for a channel the format lacks, 0, or 1 for the fourth.
    ///
    /// # Errors
    ///
    /// Refuses an 11-bit normalized channel and a float of a width no
    /// format has.
    fn channel(
        &mut self,
        words: &[dxil::Value],
        format: Format,
        channel: u8,
        halves: bool,
    ) -> Result<dxil::Value, &'static str> {
        let at = usize::from(channel);
        let Some(&width) = format.widths.get(at) else {
            let value = match (channel, format.integers(), halves) {
                (3, true, _) => 1,
                (3, false, false) => ONE,
                (3, false, true) => HALF_ONE,
                _ => 0,
            };
            return Ok(self.int(value));
        };
        let low: u32 = format.widths[..at].iter().sum();
        let word = words
            .get(usize::try_from(low / 32).unwrap_or(usize::MAX))
            .copied()
            .ok_or(NO_FORMAT)?;
        let field = if low.is_multiple_of(32) {
            word
        } else {
            let shift = self.int(low % 32);
            self.binary(Binary::LShr, word, shift)
        };
        let field = if width == 32 {
            field
        } else {
            self.masked(field, (1 << width) - 1)
        };
        let float = self.out.types.float;
        let value = match format.kind {
            Kind::Uint => field,
            Kind::Sint => self.extended(field, width),
            Kind::Uscaled => {
                let value = self
                    .out
                    .module
                    .cast(self.current, Cast::UiToFp, field, float);
                self.bits_of(value)
            }
            Kind::Sscaled => {
                let signed = self.extended(field, width);
                let value = self
                    .out
                    .module
                    .cast(self.current, Cast::SiToFp, signed, float);
                self.bits_of(value)
            }
            Kind::Float => match width {
                32 => field,
                16 | 11 | 10 => {
                    let half = if width == 16 {
                        field
                    } else {
                        let shift = self.int(16 - width - 1);
                        self.binary(Binary::Shl, field, shift)
                    };
                    if halves {
                        return Ok(half);
                    }
                    let value = self.widened(half);
                    self.bits_of(value)
                }
                _ => return Err(NO_FORMAT),
            },
            Kind::Unorm => {
                let top = self.int((1 << width) - 1);
                let at_top = self.compare(Predicate::Eq, field, top);
                let quotient = self.quotient(field, width)?;
                let one = self.int(ONE);
                self.select(at_top, one, quotient)
            }
            Kind::Snorm => self.snorm(field, width)?,
        };
        if halves && !format.integers() {
            let value = self.float_of(value);
            return Ok(self.narrowed(value));
        }
        Ok(value)
    }

    /// The signed code `field`, `width` bits wide, over its largest,
    /// `2^(width-1) - 1`: 1.0 at or above it, -1.0 at or below its
    /// negation, else the magnitude's quotient with the sign put back.
    ///
    /// # Errors
    ///
    /// As [`Attempt::quotient`].
    fn snorm(&mut self, field: dxil::Value, width: u32) -> Result<dxil::Value, &'static str> {
        let signed = self.extended(field, width);
        let largest = (1_u32 << (width - 1)) - 1;
        let zero = self.int(0);
        let negative = self.compare(Predicate::SLt, signed, zero);
        let negated = self.binary(Binary::Sub, zero, signed);
        let magnitude = self.select(negative, negated, signed);
        let quotient = self.quotient(magnitude, width - 1)?;
        let sign = self.int(SIGN);
        let signed_quotient = self.binary(Binary::Or, quotient, sign);
        let value = self.select(negative, signed_quotient, quotient);
        let top = self.int(largest);
        let bottom = self.int(largest.wrapping_neg());
        let high = self.compare(Predicate::SGe, signed, top);
        let low = self.compare(Predicate::SLe, signed, bottom);
        let minus_one = self.int(MINUS_ONE);
        let one = self.int(ONE);
        let value = self.select(low, minus_one, value);
        Ok(self.select(high, one, value))
    }

    /// The bits of the float nearest `code / (2^bits - 1)`, for a code
    /// below that divisor; 0 for 0. The quotient's 32 fraction bits are
    /// `code * K + floor(code * r / d)`, with `K = floor(2^32 / d)` and
    /// `r = 2^32 mod d`; rounded up to 24 significant bits where the
    /// highest bit dropped is set, as `code / d` is never a tie, then
    /// converted, at most 2^24 and so exactly, and scaled by a power of
    /// two.
    ///
    /// # Errors
    ///
    /// Refuses 11 and 12 bits, whose quotients this misses.
    fn quotient(&mut self, code: dxil::Value, bits: u32) -> Result<dxil::Value, &'static str> {
        if bits <= 1 {
            return Ok(self.int(0));
        }
        if matches!(bits, 11 | 12) {
            return Err(ELEVEN_BITS);
        }
        let (whole, rest) = reciprocal(bits);
        let whole = self.int(whole);
        let mut fraction = self.binary(Binary::Mul, code, whole);
        if rest != 1 {
            let rest = self.int(rest);
            let product = self.binary(Binary::Mul, code, rest);
            let divisor = self.int((1 << bits) - 1);
            let carried = self.binary(Binary::UDiv, product, divisor);
            fraction = self.binary(Binary::Add, fraction, carried);
        }
        let leading = self.unary(Operation::FirstbitHi, fraction);
        let spare = self.int(32 - SIGNIFICANT);
        let long = self.compare(Predicate::ULt, leading, spare);
        let dropped = self.binary(Binary::Sub, spare, leading);
        let zero = self.int(0);
        let shift = self.select(long, dropped, zero);
        let kept = self.binary(Binary::LShr, fraction, shift);
        let one = self.int(1);
        let below = self.binary(Binary::Sub, shift, one);
        let below = self.masked(below, 31);
        let highest = self.binary(Binary::LShr, fraction, below);
        let highest = self.masked(highest, 1);
        let round = self.select(long, highest, zero);
        let rounded = self.binary(Binary::Add, kept, round);
        let float = self.out.types.float;
        let value = self
            .out
            .module
            .cast(self.current, Cast::UiToFp, rounded, float);
        let offset = self.int(SCALE_BIAS);
        let exponent = self.binary(Binary::Add, shift, offset);
        let mantissa = self.int(23);
        let scale = self.binary(Binary::Shl, exponent, mantissa);
        let scale = self.float_of(scale);
        let scaled = self.binary(Binary::FMul, value, scale);
        Ok(self.bits_of(scaled))
    }

    /// The `width`-bit `field` extended by its sign.
    fn extended(&mut self, field: dxil::Value, width: u32) -> dxil::Value {
        if width >= 32 {
            return field;
        }
        let shift = self.int(32 - width);
        let up = self.binary(Binary::Shl, field, shift);
        self.binary(Binary::AShr, up, shift)
    }

    /// The halves in the low bits of `channels`, two a dword, the first in
    /// the low half; a last one alone.
    fn packed_halves(&mut self, channels: &[dxil::Value]) -> Vec<dxil::Value> {
        let halves: Vec<dxil::Value> = channels
            .iter()
            .map(|&channel| self.masked(channel, 0xFFFF))
            .collect();
        halves
            .chunks(2)
            .map(|pair| match *pair {
                [low, high] => {
                    let sixteen = self.int(16);
                    let shifted = self.binary(Binary::Shl, high, sixteen);
                    self.binary(Binary::Or, low, shifted)
                }
                [low] => low,
                _ => self.int(0),
            })
            .collect()
    }
}
