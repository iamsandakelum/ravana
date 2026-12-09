//! The vector ALU's integer operations: what each gives a lane from its
//! sources read as integers, as the ISA defines it. Products of 24-bit
//! parts, sums of absolute differences, byte permutes and dot products
//! included; a carry in and a select's mask are the lane booleans of the
//! masks the operation reads.

use super::attempt::Attempt;
use super::operand::UNREAD;
use super::scalar::field;
use super::vector::{INTEGER_MODIFIERS, Produced};
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::front::ir::Op;
use crate::isa::fields::Modifiers;

/// The bits of a 24-bit factor.
const LOW_24: u32 = 0xFF_FFFF;

/// The bits of a byte.
const BYTE: u32 = 0xFF;

/// The bits each byte of a dword starts at.
const BYTE_PLACES: [i32; 4] = [0, 8, 16, 24];

/// An integer operation of two dwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Two {
    /// `a op b`.
    Plain(Binary),
    /// `!(a ^ b)`.
    Xnor,
    /// `b - a`.
    Reversed,
    /// `b` shifted by `a & 31`.
    Shift(Binary),
    /// The product of the low 24 bits of each, extended by their signs
    /// when signed: its low dword, or with `high` its high one.
    Product24 {
        /// Whether the parts are signed.
        signed: bool,
        /// Whether the high dword is meant.
        high: bool,
    },
    /// The high dword of the 64-bit product, signed or not.
    High {
        /// Whether the factors are signed.
        signed: bool,
    },
    /// `a` where `a predicate b` holds, else `b`: a minimum or maximum.
    Pick(Predicate),
    /// The set bits of `a`, plus `b`.
    Count,
    /// A field of `a & 31` set bits from bit `b & 31`.
    Mask,
}

impl Two {
    /// The operation `name` makes of two dwords, if it is one.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "v_and_b32" => Self::Plain(Binary::And),
            "v_or_b32" => Self::Plain(Binary::Or),
            "v_xor_b32" => Self::Plain(Binary::Xor),
            "v_add_nc_u32" => Self::Plain(Binary::Add),
            "v_sub_nc_u32" => Self::Plain(Binary::Sub),
            "v_mul_lo_u32" => Self::Plain(Binary::Mul),
            "v_xnor_b32" => Self::Xnor,
            "v_subrev_nc_u32" => Self::Reversed,
            "v_lshlrev_b32" => Self::Shift(Binary::Shl),
            "v_lshrrev_b32" => Self::Shift(Binary::LShr),
            "v_ashrrev_i32" => Self::Shift(Binary::AShr),
            "v_mul_u32_u24" | "v_mul_i32_i24" | "v_mul_hi_u32_u24" | "v_mul_hi_i32_i24" => {
                Self::Product24 {
                    signed: name.ends_with("_i24"),
                    high: name.starts_with("v_mul_hi"),
                }
            }
            "v_mul_hi_u32" => Self::High { signed: false },
            "v_mul_hi_i32" => Self::High { signed: true },
            "v_min_u32" => Self::Pick(Predicate::ULt),
            "v_min_i32" => Self::Pick(Predicate::SLt),
            "v_max_u32" => Self::Pick(Predicate::UGt),
            "v_max_i32" => Self::Pick(Predicate::SGt),
            "v_bcnt_u32_b32" => Self::Count,
            "v_bfm_b32" => Self::Mask,
            _ => return None,
        })
    }
}

/// An integer operation of three dwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Three {
    /// `(a first b) second c`.
    Chain(Binary, Binary),
    /// `(a << (b & 31)) then c`.
    Shifted(Binary),
    /// `(a + b) << (c & 31)`.
    AddShift,
    /// The low dword of the product of the low 24 bits of `a` and `b`,
    /// extended by their signs when signed, plus `c`.
    Mad24 {
        /// Whether the parts are signed.
        signed: bool,
    },
    /// The field of `a` from bit `b & 31`, `c & 31` bits wide, extended by
    /// its top bit when signed.
    Extract {
        /// Whether the field is signed.
        signed: bool,
    },
    /// `(a & b) | (!a & c)`.
    Insert,
    /// The first of the three that `predicate` holds for over each later
    /// one: a minimum or maximum.
    Pick(Predicate),
    /// The middle of the three, signed or not.
    Median {
        /// Whether they are signed.
        signed: bool,
    },
    /// The 64 bits of `a` above `b` shifted right by `c & 31` bits, or by
    /// whole bytes, `c & 3` of them, when `bytes`, low dword kept.
    Align {
        /// Whether the shift counts bytes.
        bytes: bool,
    },
}

impl Three {
    /// The operation `name` makes of three dwords, if it is one.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "v_and_or_b32" => Self::Chain(Binary::And, Binary::Or),
            "v_or3_b32" => Self::Chain(Binary::Or, Binary::Or),
            "v_xad_u32" => Self::Chain(Binary::Xor, Binary::Add),
            "v_add3_u32" => Self::Chain(Binary::Add, Binary::Add),
            "v_xor3_b32" => Self::Chain(Binary::Xor, Binary::Xor),
            "v_lshl_add_u32" => Self::Shifted(Binary::Add),
            "v_lshl_or_b32" => Self::Shifted(Binary::Or),
            "v_add_lshl_u32" => Self::AddShift,
            "v_mad_u32_u24" => Self::Mad24 { signed: false },
            "v_mad_i32_i24" => Self::Mad24 { signed: true },
            "v_bfe_u32" => Self::Extract { signed: false },
            "v_bfe_i32" => Self::Extract { signed: true },
            "v_bfi_b32" => Self::Insert,
            "v_min3_u32" => Self::Pick(Predicate::ULt),
            "v_min3_i32" => Self::Pick(Predicate::SLt),
            "v_max3_u32" => Self::Pick(Predicate::UGt),
            "v_max3_i32" => Self::Pick(Predicate::SGt),
            "v_med3_u32" => Self::Median { signed: false },
            "v_med3_i32" => Self::Median { signed: true },
            "v_alignbit_b32" => Self::Align { bytes: false },
            "v_alignbyte_b32" => Self::Align { bytes: true },
            _ => return None,
        })
    }
}

/// The bit operation `name` makes of one dword, if it is one.
fn bit_operation(name: &str) -> Option<Operation> {
    Some(match name {
        "v_bfrev_b32" => Operation::Bfrev,
        "v_ffbl_b32" => Operation::FirstbitLo,
        "v_ffbh_u32" => Operation::FirstbitHi,
        "v_ffbh_i32" => Operation::FirstbitSHi,
        _ => return None,
    })
}

impl Attempt<'_> {
    /// What the integer operation `name` of `op` gives a lane.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing or why the lane boolean of a mask
    /// it reads cannot be had, refuses modifiers it cannot take, and
    /// refuses any other operation by its name.
    pub(super) fn integer(
        &mut self,
        op: &Op,
        name: &'static str,
    ) -> Result<Produced, &'static str> {
        if let Some(operation) = bit_operation(name) {
            let a = self.integer_source(op, 0)?;
            return Ok(Produced::one(self.unary(operation, a)));
        }
        if let Some(two) = Two::of(name) {
            let a = self.integer_source(op, 0)?;
            let b = self.integer_source(op, 1)?;
            return Ok(Produced::one(self.two(two, a, b)));
        }
        if let Some(three) = Three::of(name) {
            let a = self.integer_source(op, 0)?;
            let b = self.integer_source(op, 1)?;
            let c = self.integer_source(op, 2)?;
            return Ok(Produced::one(self.three(three, [a, b, c])));
        }
        match name {
            "v_mov_b32" => Ok(Produced::one(self.integer_source(op, 0)?)),
            "v_not_b32" => {
                let a = self.integer_source(op, 0)?;
                Ok(Produced::one(self.invert(a)))
            }
            "v_cndmask_b32" => self.chosen(op),
            "v_add_co_u32" | "v_sub_co_u32" | "v_subrev_co_u32" | "v_add_co_ci_u32"
            | "v_sub_co_ci_u32" | "v_subrev_co_ci_u32" => self.carried(op, name),
            "v_mad_u64_u32" | "v_lshlrev_b64" | "v_lshrrev_b64" | "v_ashrrev_i64" => {
                self.wide(op, name)
            }
            "v_sad_u8" | "v_sad_hi_u8" | "v_sad_u16" | "v_sad_u32" | "v_msad_u8" => {
                self.absolute(op, name)
            }
            "v_perm_b32" => self.permute(op),
            "v_dot4c_i32_i8" | "v_dot4_i32_i8" => self.dot(op, name),
            _ => Err(name),
        }
    }

    /// What `two` makes of the dwords `a` and `b`.
    fn two(&mut self, two: Two, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        match two {
            Two::Plain(operation) => self.binary(operation, a, b),
            Two::Xnor => {
                let differ = self.binary(Binary::Xor, a, b);
                self.invert(differ)
            }
            Two::Reversed => self.binary(Binary::Sub, b, a),
            Two::Shift(shift) => {
                let amount = self.masked(a, 31);
                self.binary(shift, b, amount)
            }
            Two::Product24 { signed, high } => {
                let a = self.low_24(a, signed);
                let b = self.low_24(b, signed);
                if high {
                    self.high_product(a, b, signed)
                } else {
                    self.binary(Binary::Mul, a, b)
                }
            }
            Two::High { signed } => self.high_product(a, b, signed),
            Two::Pick(predicate) => self.pick(predicate, a, b),
            Two::Count => {
                let count = self.unary(Operation::Countbits, a);
                self.binary(Binary::Add, count, b)
            }
            Two::Mask => self.bit_mask(a, b),
        }
    }

    /// What `three` makes of the dwords `a`, `b` and `c`.
    fn three(&mut self, three: Three, [a, b, c]: [dxil::Value; 3]) -> dxil::Value {
        match three {
            Three::Chain(first, second) => {
                let made = self.binary(first, a, b);
                self.binary(second, made, c)
            }
            Three::Shifted(then) => {
                let amount = self.masked(b, 31);
                let shifted = self.binary(Binary::Shl, a, amount);
                self.binary(then, shifted, c)
            }
            Three::AddShift => {
                let sum = self.binary(Binary::Add, a, b);
                let amount = self.masked(c, 31);
                self.binary(Binary::Shl, sum, amount)
            }
            Three::Mad24 { signed } => {
                let a = self.low_24(a, signed);
                let b = self.low_24(b, signed);
                let product = self.binary(Binary::Mul, a, b);
                self.binary(Binary::Add, product, c)
            }
            Three::Extract { signed } => {
                let offset = self.masked(b, 31);
                let width = self.masked(c, 31);
                self.extract(a, offset, width, signed)
            }
            Three::Insert => {
                let kept = self.binary(Binary::And, a, b);
                let outside = self.invert(a);
                let inserted = self.binary(Binary::And, outside, c);
                self.binary(Binary::Or, kept, inserted)
            }
            Three::Pick(predicate) => {
                let first = self.pick(predicate, a, b);
                self.pick(predicate, first, c)
            }
            Three::Median { signed } => {
                let (less, greater) = if signed {
                    (Predicate::SLt, Predicate::SGt)
                } else {
                    (Predicate::ULt, Predicate::UGt)
                };
                let low = self.pick(less, a, b);
                let high = self.pick(greater, a, b);
                let capped = self.pick(less, high, c);
                self.pick(greater, low, capped)
            }
            Three::Align { bytes } => self.aligned([a, b, c], bytes),
        }
    }

    /// `a` where `a predicate b` holds, else `b`.
    fn pick(&mut self, predicate: Predicate, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        let first = self.compare(predicate, a, b);
        self.select(first, a, b)
    }

    /// The low 24 bits of `x`, extended by bit 23 when `signed`.
    fn low_24(&mut self, x: dxil::Value, signed: bool) -> dxil::Value {
        if !signed {
            return self.masked(x, LOW_24);
        }
        let eight = self.int(8);
        let up = self.binary(Binary::Shl, x, eight);
        self.binary(Binary::AShr, up, eight)
    }

    /// The low dword of `a` above `b` shifted right by `c & 31` bits, or
    /// by `c & 3` bytes when `bytes`: `b`'s bits shifted down and `a`'s
    /// low ones above them, none of `a`'s for no shift.
    fn aligned(&mut self, [a, b, c]: [dxil::Value; 3], bytes: bool) -> dxil::Value {
        let shift = if bytes {
            let count = self.masked(c, 3);
            let three = self.int(3);
            self.binary(Binary::Shl, count, three)
        } else {
            self.masked(c, 31)
        };
        let lower = self.binary(Binary::LShr, b, shift);
        let thirty_two = self.int(32);
        let back = self.binary(Binary::Sub, thirty_two, shift);
        let back = self.masked(back, 31);
        let raised = self.binary(Binary::Shl, a, back);
        let zero = self.int(0);
        let none = self.compare(Predicate::Eq, shift, zero);
        let upper = self.select(none, zero, raised);
        self.binary(Binary::Or, lower, upper)
    }

    /// `v_cndmask_b32`: source 1 where the lane boolean of the mask in
    /// source 2 holds, else source 0.
    ///
    /// # Errors
    ///
    /// Returns why a source or the mask's lane boolean is missing.
    fn chosen(&mut self, op: &Op) -> Result<Produced, &'static str> {
        let a = self.integer_source(op, 0)?;
        let b = self.integer_source(op, 1)?;
        let set = self.mask_lane(op, field(op, 2)?)?;
        Ok(Produced::one(self.select(set, b, a)))
    }

    /// A sum or difference of sources 0 and 1, swapped for `subrev`, with
    /// the lane boolean of the mask in source 2 carried or borrowed in for
    /// the `_co_ci_` forms, and the carry or borrow out.
    ///
    /// # Errors
    ///
    /// Returns why a source or the mask's lane boolean is missing.
    fn carried(&mut self, op: &Op, name: &'static str) -> Result<Produced, &'static str> {
        let a = self.integer_source(op, 0)?;
        let b = self.integer_source(op, 1)?;
        let carry = if name.ends_with("_co_ci_u32") {
            Some(self.mask_lane(op, field(op, 2)?)?)
        } else {
            None
        };
        let (made, out) = match name.split('_').nth(1) {
            Some("add") => self.add_carrying(a, b, carry),
            Some("sub") => self.subtract_borrowing(a, b, carry),
            _ => self.subtract_borrowing(b, a, carry),
        };
        Ok(Produced::one(made).with(out))
    }

    /// A 64-bit result: source 0 times source 1 plus the 64-bit source 2,
    /// with the carry out of the sum, for `v_mad_u64_u32`; else the 64-bit
    /// source 1 shifted by source 0 & 63, left, right or right with its
    /// sign.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing, and refuses modifiers it cannot
    /// take.
    fn wide(&mut self, op: &Op, name: &'static str) -> Result<Produced, &'static str> {
        if name != "v_mad_u64_u32" {
            let shift = match name {
                "v_lshlrev_b64" => Binary::Shl,
                "v_lshrrev_b64" => Binary::LShr,
                _ => Binary::AShr,
            };
            let amount = self.integer_source(op, 0)?;
            let pair = self.integer_pair(op, 1, name.ends_with("_i64"))?;
            return Ok(Produced::two(self.shift_pair(pair, amount, shift)));
        }
        let a = self.integer_source(op, 0)?;
        let b = self.integer_source(op, 1)?;
        let [low, high] = self.integer_pair(op, 2, false)?;
        let long = self.out.module.int(64);
        let a = self.out.module.cast(self.current, Cast::ZExt, a, long);
        let b = self.out.module.cast(self.current, Cast::ZExt, b, long);
        let product = self.binary(Binary::Mul, a, b);
        let addend = self.join(low, high);
        let sum = self.binary(Binary::Add, product, addend);
        let carry = self.compare(Predicate::ULt, sum, addend);
        Ok(Produced::two(self.split(sum)).with(carry))
    }

    /// A sum of the absolute differences of source 0's and source 1's
    /// bytes, words or dwords, plus source 2: `v_msad_u8` counting none
    /// for a byte where source 1's is 0, `v_sad_hi_u8` shifting the sum up
    /// 16 bits.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing.
    fn absolute(&mut self, op: &Op, name: &'static str) -> Result<Produced, &'static str> {
        let width: u32 = match name {
            "v_sad_u16" => 16,
            "v_sad_u32" => 32,
            _ => 8,
        };
        let a = self.integer_source(op, 0)?;
        let b = self.integer_source(op, 1)?;
        let c = self.integer_source(op, 2)?;
        let mut sum = self.int(0);
        for at in (0..32 / width).map(|index| index * width) {
            let (left, right) = if width == 32 {
                (a, b)
            } else {
                (self.bits_at(a, at, width), self.bits_at(b, at, width))
            };
            let greater = self.compare(Predicate::UGt, left, right);
            let down = self.binary(Binary::Sub, left, right);
            let up = self.binary(Binary::Sub, right, left);
            let mut difference = self.select(greater, down, up);
            if name == "v_msad_u8" {
                let zero = self.int(0);
                let empty = self.compare(Predicate::Eq, right, zero);
                difference = self.select(empty, zero, difference);
            }
            sum = self.binary(Binary::Add, sum, difference);
        }
        if name == "v_sad_hi_u8" {
            let sixteen = self.int(16);
            sum = self.binary(Binary::Shl, sum, sixteen);
        }
        Ok(Produced::one(self.binary(Binary::Add, sum, c)))
    }

    /// The `width` bits of `x` from bit `at`.
    fn bits_at(&mut self, x: dxil::Value, at: u32, width: u32) -> dxil::Value {
        let place = self.int(at);
        let shifted = self.binary(Binary::LShr, x, place);
        self.masked(shifted, (1 << width) - 1)
    }

    /// `v_perm_b32`: each result byte a byte of source 0 or source 1, the
    /// sign of one of their halves, 0 or 0xFF, as source 2's byte in its
    /// place says; picked per byte when source 2 is a constant.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing.
    fn permute(&mut self, op: &Op) -> Result<Produced, &'static str> {
        let a = self.integer_source(op, 0)?;
        let b = self.integer_source(op, 1)?;
        let c = self.integer_source(op, 2)?;
        let selectors = self
            .out
            .module
            .int_value(c)
            .and_then(|bits| u32::try_from(bits.cast_unsigned() & u64::from(u32::MAX)).ok());
        if self.switches.byte_moves
            && let Some(selectors) = selectors
        {
            return Ok(Produced::one(self.bytes_moved(a, b, selectors)));
        }
        let mut made = self.int(0);
        for at in [0, 8, 16, 24] {
            let byte = match selectors {
                Some(selectors) => self.byte_picked(a, b, (selectors >> at) & BYTE),
                None => self.byte_chosen([a, b, c], at),
            };
            let place = self.int(at);
            let placed = self.binary(Binary::Shl, byte, place);
            made = self.binary(Binary::Or, made, placed);
        }
        Ok(Produced::one(made))
    }

    /// `v_perm_b32` of the constant selector bytes `selectors`, its parts
    /// joined by or: the bytes one source gives moved by one distance, a
    /// shift and a mask, the mask left out where the shift clears every
    /// other bit; the sign bytes of one half, its sign spread across the
    /// dword and masked; the 0xFF bytes, one constant.
    fn bytes_moved(&mut self, a: dxil::Value, b: dxil::Value, selectors: u32) -> dxil::Value {
        let mut shifts: Vec<(bool, i32, u32)> = Vec::new();
        let mut signs: Vec<(bool, bool, u32)> = Vec::new();
        let mut ones = 0;
        for place in BYTE_PLACES {
            let mask = BYTE << place;
            let selector = (selectors >> place) & BYTE;
            match selector {
                0..=7 => {
                    let from = BYTE_PLACES[usize::try_from(selector % 4).unwrap_or(0)];
                    let key = (selector >= 4, place - from);
                    match shifts.iter_mut().find(|made| (made.0, made.1) == key) {
                        Some(made) => made.2 |= mask,
                        None => shifts.push((key.0, key.1, mask)),
                    }
                }
                8..=11 => {
                    let key = (selector >= 10, selector % 2 == 1);
                    match signs.iter_mut().find(|made| (made.0, made.1) == key) {
                        Some(made) => made.2 |= mask,
                        None => signs.push((key.0, key.1, mask)),
                    }
                }
                12 => {}
                _ => ones |= mask,
            }
        }
        let mut parts = Vec::with_capacity(shifts.len() + signs.len() + 1);
        for (from_a, distance, mask) in shifts {
            let source = if from_a { a } else { b };
            let by = self.int(distance.unsigned_abs());
            let (placed, kept) = match distance {
                0 => (source, u32::MAX),
                up if up > 0 => (self.binary(Binary::Shl, source, by), u32::MAX << up),
                down => (
                    self.binary(Binary::LShr, source, by),
                    u32::MAX >> down.unsigned_abs(),
                ),
            };
            parts.push(if kept & !mask == 0 {
                placed
            } else {
                self.masked(placed, mask)
            });
        }
        for (from_a, top, mask) in signs {
            let source = if from_a { a } else { b };
            let raised = if top {
                source
            } else {
                let sixteen = self.int(16);
                self.binary(Binary::Shl, source, sixteen)
            };
            let thirty_one = self.int(31);
            let spread = self.binary(Binary::AShr, raised, thirty_one);
            parts.push(if mask == u32::MAX {
                spread
            } else {
                self.masked(spread, mask)
            });
        }
        if ones != 0 || parts.is_empty() {
            parts.push(self.int(ones));
        }
        let mut made = parts[0];
        for &part in &parts[1..] {
            made = self.binary(Binary::Or, made, part);
        }
        made
    }

    /// The byte the constant selector `selector` picks: 0 to 3 a byte of
    /// `b`, 4 to 7 one of `a`; 8 and 9 0xFF where bit 15 or 31 of `b` is
    /// set, 10 and 11 the same of `a`, else 0; 12 0, and above it 0xFF.
    fn byte_picked(&mut self, a: dxil::Value, b: dxil::Value, selector: u32) -> dxil::Value {
        match selector {
            0..=3 => self.bits_at(b, 8 * selector, 8),
            4..=7 => self.bits_at(a, 8 * (selector - 4), 8),
            8..=11 => {
                let word = if selector >= 10 { a } else { b };
                let bit = if selector % 2 == 1 { 31 } else { 15 };
                let set = self.bit_set(word, 1 << bit);
                let ones = self.int(BYTE);
                let zero = self.int(0);
                self.select(set, ones, zero)
            }
            12 => self.int(0),
            _ => self.int(BYTE),
        }
    }

    /// The byte the selector at bit `at` of `c` picks from `a` and `b`,
    /// as [`Attempt::byte_picked`] says, chosen in the lane.
    fn byte_chosen(&mut self, [a, b, c]: [dxil::Value; 3], at: u32) -> dxil::Value {
        let selector = self.bits_at(c, at, 8);
        let index = self.masked(selector, 3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, index, three);
        let of_b = self.binary(Binary::LShr, b, shift);
        let of_b = self.masked(of_b, BYTE);
        let of_a = self.binary(Binary::LShr, a, shift);
        let of_a = self.masked(of_a, BYTE);
        let in_a = self.bit_set(selector, 4);
        let data = self.select(in_a, of_a, of_b);
        let upper = self.bit_set(selector, 2);
        let word = self.select(upper, a, b);
        let top = self.bit_set(selector, 1);
        let thirty_one = self.int(31);
        let fifteen = self.int(15);
        let place = self.select(top, thirty_one, fifteen);
        let shifted = self.binary(Binary::LShr, word, place);
        let negative = self.bit_set(shifted, 1);
        let ones = self.int(BYTE);
        let zero = self.int(0);
        let sign = self.select(negative, ones, zero);
        let twelve = self.int(12);
        let empty = self.compare(Predicate::Eq, selector, twelve);
        let fixed = self.select(empty, zero, ones);
        let in_signs = self.compare(Predicate::ULt, selector, twelve);
        let beyond = self.select(in_signs, sign, fixed);
        let eight = self.int(8);
        let in_data = self.compare(Predicate::ULt, selector, eight);
        self.select(in_data, data, beyond)
    }

    /// A dot product of the signed bytes of sources 0 and 1 plus the
    /// destination's old value for `v_dot4c_i32_i8`, or plus source 2 for
    /// `v_dot4_i32_i8`, whose sources 0 and 1 first take their halves as
    /// `op_sel` and `op_sel_hi` say.
    ///
    /// # Errors
    ///
    /// Refuses a negation of a high half, and returns why a source is
    /// missing.
    fn dot(&mut self, op: &Op, name: &'static str) -> Result<Produced, &'static str> {
        let modifiers = op.fields.modifiers;
        let packed = name == "v_dot4_i32_i8";
        if packed && modifiers.neg_hi != 0 {
            return Err(INTEGER_MODIFIERS);
        }
        let mut a = self.integer_source(op, 0)?;
        let mut b = self.integer_source(op, 1)?;
        let accumulator = if packed {
            a = self.halves(a, modifiers, 0);
            b = self.halves(b, modifiers, 1);
            self.integer_source(op, 2)?
        } else {
            let destination = op.fields.destination.ok_or(UNREAD)?;
            self.dword(op, destination, 0)?
        };
        let int = self.out.types.int;
        let function =
            self.out
                .module
                .operation(Operation::Dot4AddI8Packed, int, int, &[int, int, int]);
        Ok(Produced::one(self.out.module.call_operation(
            self.current,
            function,
            Operation::Dot4AddI8Packed,
            &[accumulator, a, b],
        )))
    }

    /// `x` with its halves as source `index`'s bits of `op_sel` and
    /// `op_sel_hi` in `modifiers` say: the low half from its high half
    /// where `op_sel` is set, the high half from its low half where
    /// `op_sel_hi` is clear.
    fn halves(&mut self, x: dxil::Value, modifiers: Modifiers, index: usize) -> dxil::Value {
        let low_high = modifiers.opsel & (1 << index) != 0;
        let high_high = modifiers.opsel_hi & (1 << index) != 0;
        if !low_high && high_high {
            return x;
        }
        let half = |attempt: &mut Self, high: bool| {
            if high {
                let sixteen = attempt.int(16);
                attempt.binary(Binary::LShr, x, sixteen)
            } else {
                attempt.masked(x, 0xFFFF)
            }
        };
        let low = half(self, low_high);
        let high = half(self, high_high);
        let sixteen = self.int(16);
        let raised = self.binary(Binary::Shl, high, sixteen);
        self.binary(Binary::Or, raised, low)
    }
}
