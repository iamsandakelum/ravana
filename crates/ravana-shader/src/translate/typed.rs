//! Typed buffer memory: loads and stores converting each element between
//! its format in memory and register values, by the format the typed
//! encoding names or, for the untyped encoding's format opcodes, the one
//! the buffer's descriptor holds.
//!
//! Game memory is reached as raw dwords, so conversion is program code. A
//! load fetches an element's bytes, cuts out its channels, converts each
//! exactly as the console does and routes them to the result channels by
//! the descriptor's selects; a store routes, encodes, rounds and clamps
//! each channel and writes the element's bytes and no others. A whole
//! element is in or out of the buffer's range: out of it, a load reads
//! zero and a store writes nothing.
//!
//! A format is packed into one entry: the width of each channel from X in
//! six bits each, the channels lying one after another from bit 0, then
//! the numeric type in three bits and the element's bytes in five. A
//! format the instruction names makes the entry a constant and the code
//! folds to the one conversion it needs; a descriptor's format is looked up
//! in a table, and the costly conversions are branched to.

use std::ops::RangeInclusive;

use super::memory::BufferPlace;
use super::{Refusal, Translator};
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Cast, Predicate, Value};
use crate::isa::{Encoding, Instruction, bits, byte};

/// Unsigned normalized: codes scaled to zero to one.
const UNORM: u32 = 1;

/// Signed normalized: codes scaled to minus one to one.
const SNORM: u32 = 2;

/// Unsigned integers as floats.
const USCALED: u32 = 3;

/// Signed integers as floats.
const SSCALED: u32 = 4;

/// Unsigned integers.
const UINT: u32 = 5;

/// Signed integers.
const SINT: u32 = 6;

/// Floats.
const FLOAT: u32 = 7;

/// The numeric types of the families with six, in format order.
const SIX: &[u32] = &[UNORM, SNORM, USCALED, SSCALED, UINT, SINT];

/// The numeric types of the families with seven, floats last.
const SEVEN: &[u32] = &[UNORM, SNORM, USCALED, SSCALED, UINT, SINT, FLOAT];

/// The numeric types of the 32-bit families.
const THREE: &[u32] = &[UINT, SINT, FLOAT];

/// The formats by family: the first format, the channels' widths from X,
/// and the numeric types in format order.
const FAMILIES: [(u32, [u32; 4], &[u32]); 14] = [
    (1, [8, 0, 0, 0], SIX),
    (7, [16, 0, 0, 0], SEVEN),
    (14, [8, 8, 0, 0], SIX),
    (20, [32, 0, 0, 0], THREE),
    (23, [16, 16, 0, 0], SEVEN),
    (30, [11, 11, 10, 0], SEVEN),
    (37, [10, 11, 11, 0], SEVEN),
    (44, [2, 10, 10, 10], SIX),
    (50, [10, 10, 10, 2], SIX),
    (56, [8, 8, 8, 8], SIX),
    (62, [32, 32, 0, 0], THREE),
    (65, [16, 16, 16, 16], SEVEN),
    (72, [32, 32, 32, 0], THREE),
    (75, [32, 32, 32, 32], THREE),
];

/// Formats the console's typed encoding may not have, which no known
/// program names.
const DOUBTFUL: [RangeInclusive<u32>; 3] = [30..=35, 37..=42, 46..=47];

/// How many formats a descriptor can name.
const FORMATS: u32 = 128;

/// The name of the format table in a translated program.
const TABLE: &str = "ravana.formats";

/// The bits of one channel's width in an entry.
const WIDTH_BITS: u32 = 6;

/// Where an entry's numeric type starts.
const NUMERIC_SHIFT: u32 = 24;

/// Where an entry's element bytes start.
const BYTES_SHIFT: u32 = 27;

/// The bits of a float's sign.
const SIGN: u32 = 0x8000_0000;

/// The bits of the float one.
const ONE: u32 = 0x3F80_0000;

/// The bits of the 16-bit float one.
const HALF_ONE: u32 = 0x3C00;

/// The bits of the float minus one.
const MINUS_ONE: u32 = 0xBF80_0000;

/// The bits of a float's infinity.
const INFINITY: u32 = 0x7F80_0000;

/// The packed entry of format `id`, or 0 for ids no format has.
fn entry(id: u32) -> u32 {
    FAMILIES
        .iter()
        .find_map(|&(first, widths, numerics)| {
            let kind = usize::try_from(id.checked_sub(first)?).ok()?;
            let numeric = numerics.get(kind)?;
            let bits: u32 = widths.iter().sum();
            let packed = widths.iter().zip(0..).fold(0, |packed, (&width, channel)| {
                packed | width << (WIDTH_BITS * channel)
            });
            Some(packed | numeric << NUMERIC_SHIFT | (bits / 8) << BYTES_SHIFT)
        })
        .unwrap_or(0)
}

/// The width of channel `channel` in the entry `entry`.
const fn width_in(entry: u32, channel: u32) -> u32 {
    (entry >> (WIDTH_BITS * channel)) & ((1 << WIDTH_BITS) - 1)
}

/// `u32::MAX` over `2^width - 1`, whose product with a `width`-bit code
/// repeats the code's bits down a dword.
const fn repeat32(width: u32) -> u32 {
    u32::MAX / ((1 << width) - 1)
}

/// `u64::MAX` over `2^width - 1`, whose product with a `width`-bit code
/// repeats the code's bits down 64 bits.
const fn repeat64(width: u32) -> u64 {
    u64::MAX / ((1 << width) - 1)
}

/// A typed buffer opcode, by what its name says.
#[derive(Debug, Clone, Copy)]
struct Access {
    /// Whether it loads, rather than stores.
    load: bool,
    /// The channels it moves, one to four.
    channels: u8,
    /// Whether registers hold 16-bit values, two to a register.
    short: bool,
    /// Whether its one 16-bit value is a register's high half.
    high: bool,
}

impl Access {
    /// The access opcode `name` makes, if it names one.
    fn of(name: &str) -> Option<Self> {
        let channels = match name.rsplit('_').next()? {
            "x" => 1,
            "xy" => 2,
            "xyz" => 3,
            "xyzw" => 4,
            _ => return None,
        };
        Some(Self {
            load: name.contains("_load_"),
            channels,
            short: name.contains("_d16"),
            high: name.contains("_d16_hi"),
        })
    }

    /// Refuses what a typed instruction naming format `id` would leave to
    /// the console's unverified behavior: formats it may lack, 16-bit loads
    /// that round or narrow, and stores of scaled values or narrowing
    /// integers.
    fn check_named(self, id: u32) -> Result<(), Refusal> {
        let entry = entry(id);
        if entry == 0 || DOUBTFUL.iter().any(|range| range.contains(&id)) {
            return Err(Refusal::Feature(
                "typed buffer formats the console may lack",
            ));
        }
        let numeric = (entry >> NUMERIC_SHIFT) & 7;
        let widths = (0..4).map(|channel| width_in(entry, channel));
        let widest = widths.clone().max().unwrap_or(0);
        let narrowest = widths.filter(|&width| width != 0).min().unwrap_or(0);
        let rounded = if self.load {
            self.short
                && match numeric {
                    FLOAT => widest == 32,
                    UINT | SINT => widest > 16,
                    _ => true,
                }
        } else {
            match numeric {
                USCALED | SSCALED => true,
                UINT | SINT => narrowest < if self.short { 16 } else { 32 },
                _ => false,
            }
        };
        if rounded {
            return Err(Refusal::Feature(
                "typed buffer conversions the console may round otherwise",
            ));
        }
        Ok(())
    }
}

/// The format of a typed access, as values: constants when the instruction
/// names it.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// The source of each result channel, three bits each from X: 0 or 1
    /// for those constants, 4 to 7 for the format's channels X to W.
    selects: Value,
    /// The numeric type.
    numeric: Value,
    /// The element's bytes; 0 for no format.
    bytes: Value,
    /// Each channel's width; 0 for those the format lacks.
    widths: [Value; 4],
    /// Each channel's first bit in the element.
    offsets: [Value; 4],
}

/// Where a result channel's value lies in an element.
#[derive(Debug, Clone, Copy)]
struct Source {
    /// The result channel's select.
    select: Value,
    /// The width of the channel it selects; 0 for none.
    width: Value,
    /// The first bit of the channel it selects.
    offset: Value,
}

/// One channel of a loaded element, as a result channel selects it.
#[derive(Debug, Clone, Copy)]
struct Field {
    /// Its bits, at the bottom.
    bits: Value,
    /// Its width.
    width: Value,
}

impl Translator<'_> {
    /// Lowers a typed buffer load or store, whose format the typed encoding
    /// names and the untyped encoding's descriptor holds.
    pub(super) fn lower_typed(
        &mut self,
        instruction: &Instruction,
        name: &'static str,
    ) -> Result<(), Refusal> {
        let access = Access::of(name).ok_or(Refusal::Opcode(name))?;
        let named =
            (instruction.encoding == Encoding::Mtbuf).then(|| bits(instruction.words[0], 19, 7));
        if let Some(id) = named {
            access.check_named(id)?;
        }
        let data = byte(instruction.words[1], 8, 8);
        for half in 0..self.halves {
            let place = self.buffer_place(instruction, half)?;
            let layout = self.layout(&place, named.map(entry));
            if access.load {
                self.typed_load(access, &place, &layout, data, half);
            } else {
                self.typed_store(access, &place, &layout, data, half);
            }
        }
        Ok(())
    }

    /// `count` bits of `value` from bit `low`.
    fn bit_field(&mut self, value: Value, low: u32, count: u32) -> Value {
        let low = self.int(low);
        let shifted = self.binary(Binary::LShr, value, low);
        let mask = self.int((1 << count) - 1);
        self.binary(Binary::And, shifted, mask)
    }

    /// The low `width` bits set, for widths up to 32.
    fn low_mask(&mut self, width: Value) -> Value {
        let [ones, thirty_two, thirty_one] = [u32::MAX, 32, 31].map(|value| self.int(value));
        let spare = self.binary(Binary::Sub, thirty_two, width);
        let spare = self.binary(Binary::And, spare, thirty_one);
        self.binary(Binary::LShr, ones, spare)
    }

    /// The `i32` DXIL operation `operation` of `a` and `b`.
    pub(super) fn int_operation(&mut self, operation: Operation, a: Value, b: Value) -> Value {
        let int = self.types.int;
        self.call(operation, int, int, &[int, int], &[a, b])
    }

    /// Which of `values` `index` picks, the last for indexes past them.
    fn pick(&mut self, index: Value, values: &[Value]) -> Value {
        let Some((&last, rest)) = values.split_last() else {
            return self.int(0);
        };
        rest.iter().zip(0..).fold(last, |chosen, (&value, at)| {
            let at = self.int(at);
            let here = self.compare(Predicate::Eq, index, at);
            self.select(here, value, chosen)
        })
    }

    /// Values `then` gives where `condition` holds and `otherwise` gives
    /// elsewhere, each run in a block of its own, or only the one a known
    /// condition picks. Neither may write registers.
    fn either(
        &mut self,
        condition: Value,
        then: impl FnOnce(&mut Self) -> Vec<Value>,
        otherwise: impl FnOnce(&mut Self) -> Vec<Value>,
    ) -> Vec<Value> {
        match self.module.int_value(condition) {
            Some(0) => return otherwise(self),
            Some(_) => return then(self),
            None => {}
        }
        let start = self.block;
        let [yes, no, rest] = [(); 3].map(|()| self.module.block());
        self.module.branch(start, condition, yes, no);
        for side in [yes, no] {
            self.ssa.connect(start, side);
            self.ssa.seal(&mut self.module, side);
        }
        self.block = yes;
        let first = then(self);
        let first_end = self.block;
        self.module.jump(first_end, rest);
        self.ssa.connect(first_end, rest);
        self.block = no;
        let second = otherwise(self);
        let second_end = self.block;
        self.module.jump(second_end, rest);
        self.ssa.connect(second_end, rest);
        self.ssa.seal(&mut self.module, rest);
        self.block = rest;
        first
            .into_iter()
            .zip(second)
            .map(|(a, b)| {
                if a == b {
                    return a;
                }
                let ty = self.module.type_of(a);
                let phi = self.module.phi(rest, ty);
                self.module.incoming(phi, a, first_end);
                self.module.incoming(phi, b, second_end);
                phi
            })
            .collect()
    }

    /// The packed entry of the descriptor format `format`, from a table of
    /// every format's, made the first time.
    fn format_entry(&mut self, format: Value) -> Value {
        let int = self.types.int;
        let ty = self.module.array(u64::from(FORMATS), int);
        let found = self
            .module
            .globals
            .iter()
            .position(|global| global.name == TABLE)
            .and_then(|at| u32::try_from(at).ok());
        let table = if let Some(at) = found {
            Value::Global(at)
        } else {
            let entries: Vec<u64> = (0..FORMATS).map(|id| u64::from(entry(id))).collect();
            let data = self.module.data(ty, &entries);
            self.module.global(TABLE, ty, 0, Some(data))
        };
        let zero = self.int(0);
        let element = self.module.element(self.block, table, &[zero, format]);
        self.module.load(self.block, element, false)
    }

    /// The format of a typed access at `place`: the named format `named`,
    /// each result channel taking the format's own, or else the
    /// descriptor's format and selects.
    fn layout(&mut self, place: &BufferPlace, named: Option<u32>) -> Layout {
        let (entry, selects) = if let Some(entry) = named {
            let selects = (0..4)
                .filter(|&channel| width_in(entry, channel) != 0)
                .fold(0, |selects, channel| {
                    selects | (4 + channel) << (3 * channel)
                });
            (self.int(entry), self.int(selects))
        } else {
            let entry = self.format_entry(place.descriptor.format);
            (entry, place.descriptor.selects)
        };
        let widths =
            [0, 1, 2, 3].map(|channel| self.bit_field(entry, WIDTH_BITS * channel, WIDTH_BITS));
        let [x, y, z, _] = widths;
        let zero = self.int(0);
        let to_z = self.binary(Binary::Add, x, y);
        let to_w = self.binary(Binary::Add, to_z, z);
        Layout {
            selects,
            numeric: self.bit_field(entry, NUMERIC_SHIFT, 3),
            bytes: self.bit_field(entry, BYTES_SHIFT, 5),
            widths,
            offsets: [zero, x, to_z, to_w],
        }
    }

    /// Whether `numeric` is a normalized type, converted by the costly path.
    fn normalized(&mut self, numeric: Value) -> Value {
        let snorm = self.int(SNORM);
        self.compare(Predicate::ULe, numeric, snorm)
    }

    /// Whether `numeric` is an integer type.
    fn integral(&mut self, numeric: Value) -> Value {
        let uint = self.int(UINT);
        let above = self.binary(Binary::Sub, numeric, uint);
        let two = self.int(2);
        self.compare(Predicate::ULt, above, two)
    }

    /// Whether an access at `place` of an element of `layout` misses: out
    /// of range, or of no format.
    fn element_outside(&mut self, place: &BufferPlace, layout: &Layout) -> Value {
        let beyond = self.out_of_range(place, layout.bytes);
        let zero = self.int(0);
        let formless = self.compare(Predicate::Eq, layout.bytes, zero);
        self.binary(Binary::Or, beyond, formless)
    }

    /// The four dwords of the `bytes`-byte element at `start` of `handle`;
    /// an element smaller than a dword comes down to the low bits of the
    /// first, and dwords past the element are zero.
    fn fetch(&mut self, handle: Value, start: Value, bytes: Value) -> Vec<Value> {
        let mask = self.int(!3);
        let aligned = self.binary(Binary::And, start, mask);
        let dwords = |translator: &mut Self, count: u32| {
            let mut words = translator.load_dwords(handle, aligned, count);
            let zero = translator.int(0);
            words.resize(4, zero);
            words
        };
        let single = |translator: &mut Self| {
            let mut words = dwords(translator, 1);
            let four = translator.int(4);
            let smaller = translator.compare(Predicate::ULt, bytes, four);
            let [three, eight] = [3, 8].map(|value| translator.int(value));
            let within = translator.binary(Binary::And, start, three);
            let shift = translator.binary(Binary::Mul, within, eight);
            let zero = translator.int(0);
            let shift = translator.select(smaller, shift, zero);
            if let Some(first) = words.first_mut() {
                *first = translator.binary(Binary::LShr, *first, shift);
            }
            words
        };
        let [four, eight, twelve] = [4, 8, 12].map(|value| self.int(value));
        let wide = self.compare(Predicate::UGt, bytes, four);
        self.either(
            wide,
            |translator| {
                let past_two = translator.compare(Predicate::UGt, bytes, eight);
                translator.either(
                    past_two,
                    |translator| {
                        let past_three = translator.compare(Predicate::UGt, bytes, twelve);
                        translator.either(
                            past_three,
                            |translator| dwords(translator, 4),
                            |translator| dwords(translator, 3),
                        )
                    },
                    |translator| dwords(translator, 2),
                )
            },
            single,
        )
    }

    /// Where result channel `channel` of an element of `layout` comes from.
    fn channel_source(&mut self, layout: &Layout, channel: u32) -> Source {
        let select = self.bit_field(layout.selects, 3 * channel, 3);
        let three = self.int(3);
        let selected = self.binary(Binary::And, select, three);
        Source {
            select,
            width: self.pick(selected, &layout.widths),
            offset: self.pick(selected, &layout.offsets),
        }
    }

    /// The dword of the element `words` holding the channel `source`
    /// selects.
    fn word_of(&mut self, source: Source, words: &[Value]) -> Value {
        let five = self.int(5);
        let dword = self.binary(Binary::LShr, source.offset, five);
        self.pick(dword, words)
    }

    /// The field `source` selects from the element `words`.
    fn field(&mut self, source: Source, words: &[Value]) -> Field {
        let word = self.word_of(source, words);
        let thirty_one = self.int(31);
        let shift = self.binary(Binary::And, source.offset, thirty_one);
        let shifted = self.binary(Binary::LShr, word, shift);
        let mask = self.low_mask(source.width);
        Field {
            bits: self.binary(Binary::And, shifted, mask),
            width: source.width,
        }
    }

    /// The values a load gives for the channels `sources` select from the
    /// element `words` of numeric type `numeric`, 16-bit for `short` loads:
    /// normalized values by their own costly path.
    fn converted(
        &mut self,
        numeric: Value,
        sources: &[Source],
        words: &[Value],
        short: bool,
    ) -> Vec<Value> {
        let fields: Vec<Field> = sources
            .iter()
            .map(|&source| self.field(source, words))
            .collect();
        let normalized = self.normalized(numeric);
        let values = self.either(
            normalized,
            |translator| {
                fields
                    .iter()
                    .map(|&field| translator.normalized_value(numeric, field))
                    .collect()
            },
            |translator| {
                fields
                    .iter()
                    .map(|&field| translator.plain_value(numeric, field))
                    .collect()
            },
        );
        if !short {
            return values;
        }
        fields
            .iter()
            .zip(values)
            .map(|(&field, value)| self.shorten(numeric, field, value))
            .collect()
    }

    /// The `width`-bit `bits` sign-extended.
    fn sign_extend(&mut self, bits: Value, width: Value) -> Value {
        let [thirty_two, thirty_one] = [32, 31].map(|value| self.int(value));
        let spare = self.binary(Binary::Sub, thirty_two, width);
        let spare = self.binary(Binary::And, spare, thirty_one);
        let raised = self.binary(Binary::Shl, bits, spare);
        self.binary(Binary::AShr, raised, spare)
    }

    /// The bits of the 32-bit float the 16-bit float in the low bits of
    /// `half` stands for, exactly.
    fn widen_half(&mut self, half: Value) -> Value {
        let (int, float) = (self.types.int, self.types.float);
        let wide = self.call(Operation::LegacyF16ToF32, int, float, &[int], &[half]);
        self.float_bits(wide)
    }

    /// The 32-bit value a load gives for `field` of an integer, scaled or
    /// float format of numeric type `numeric`: integers as they are, the
    /// others as float bits. Floats of 16 bits or fewer widen exactly.
    fn plain_value(&mut self, numeric: Value, field: Field) -> Value {
        let one = self.int(1);
        let zero = self.int(0);
        let odd = self.binary(Binary::And, numeric, one);
        let signed = self.compare(Predicate::Eq, odd, zero);
        let extended = self.sign_extend(field.bits, field.width);
        let integer = self.select(signed, extended, field.bits);
        let float = self.types.float;
        let scaled = {
            let from_signed = self.cast(Cast::SiToFp, integer, float);
            let from_unsigned = self.cast(Cast::UiToFp, integer, float);
            let chosen = self.select(signed, from_signed, from_unsigned);
            self.float_bits(chosen)
        };
        let [sixteen, fifteen, thirty_one, thirty_two] =
            [16, 15, 31, 32].map(|value| self.int(value));
        let is_half = self.compare(Predicate::Eq, field.width, sixteen);
        let raise = self.binary(Binary::Sub, fifteen, field.width);
        let raise = self.binary(Binary::And, raise, thirty_one);
        let raise = self.select(is_half, zero, raise);
        let half = self.binary(Binary::Shl, field.bits, raise);
        let small = self.widen_half(half);
        let full = self.compare(Predicate::Eq, field.width, thirty_two);
        let floating = self.select(full, field.bits, small);
        let float_type = self.int(FLOAT);
        let is_float = self.compare(Predicate::Eq, numeric, float_type);
        let is_integer = self.integral(numeric);
        let not_float = self.select(is_integer, integer, scaled);
        self.select(is_float, floating, not_float)
    }

    /// The bits of the float nearest `code / (2^width - 1)`, for codes of
    /// up to 16 bits: the code's bits repeated down a wide product are the
    /// quotient's, and no quotient lies halfway between two floats.
    fn unorm_value(&mut self, code: Value, width: Value) -> Value {
        let int = self.types.int;
        let normal = match self.module.int_value(width) {
            Some(known @ 1..=16) if known != 11 && known != 12 => {
                let known = u32::try_from(known).unwrap_or(16);
                let factor = self.int(repeat32(known));
                let product = self.binary(Binary::Mul, code, factor);
                let leading = self.call(Operation::FirstbitHi, int, int, &[int], &[product]);
                let thirty_one = self.int(31);
                let shift = self.binary(Binary::And, leading, thirty_one);
                let raised = self.binary(Binary::Shl, product, shift);
                let seven = self.int(7);
                (self.binary(Binary::LShr, raised, seven), leading)
            }
            _ => self.unorm_wide(code, width),
        };
        let (top, leading) = normal;
        let one = self.int(1);
        let rounded = self.binary(Binary::Add, top, one);
        let rounded = self.binary(Binary::LShr, rounded, one);
        let base = self.int(125);
        let exponent = self.binary(Binary::Sub, base, leading);
        let twenty_three = self.int(23);
        let exponent = self.binary(Binary::Shl, exponent, twenty_three);
        let bits = self.binary(Binary::Add, rounded, exponent);
        let zero = self.int(0);
        let nothing = self.compare(Predicate::Eq, code, zero);
        self.select(nothing, zero, bits)
    }

    /// The top 25 bits of the 64-bit repeated product of `code` of `width`
    /// bits, and its leading zeros; the widths normalized channels have.
    fn unorm_wide(&mut self, code: Value, width: Value) -> (Value, Value) {
        let (int, long) = (self.types.int, self.types.long);
        let mut factor = self.long(repeat64(16));
        for known in [1, 2, 7, 8, 9, 10, 11, 15] {
            let at = self.int(known);
            let here = self.compare(Predicate::Eq, width, at);
            let constant = self.long(repeat64(known));
            factor = self.select(here, constant, factor);
        }
        let wide = self.cast(Cast::ZExt, code, long);
        let product = self.binary(Binary::Mul, wide, factor);
        let thirty_two = self.long(32);
        let upper = self.binary(Binary::LShr, product, thirty_two);
        let upper = self.cast(Cast::Trunc, upper, int);
        let leading = self.call(Operation::FirstbitHi, int, int, &[int], &[upper]);
        let sixty_three = self.int(63);
        let shift = self.binary(Binary::And, leading, sixty_three);
        let shift = self.cast(Cast::ZExt, shift, long);
        let raised = self.binary(Binary::Shl, product, shift);
        let thirty_nine = self.long(39);
        let top = self.binary(Binary::LShr, raised, thirty_nine);
        (self.cast(Cast::Trunc, top, int), leading)
    }

    /// The 32-bit value a load gives for `field` of a normalized format of
    /// numeric type `numeric`: the float nearest the code's fraction of its
    /// largest, signed codes at or below minus the largest giving minus one.
    fn normalized_value(&mut self, numeric: Value, field: Field) -> Value {
        let snorm = self.int(SNORM);
        let signed = self.compare(Predicate::Eq, numeric, snorm);
        let extended = self.sign_extend(field.bits, field.width);
        let zero = self.int(0);
        let below = self.compare(Predicate::SLt, extended, zero);
        let negative = self.binary(Binary::And, signed, below);
        let flipped = self.binary(Binary::Sub, zero, extended);
        let magnitude = self.select(negative, flipped, field.bits);
        let one = self.int(1);
        let shorter = self.binary(Binary::Sub, field.width, one);
        let width = self.select(signed, shorter, field.width);
        let largest = self.low_mask(width);
        let least = self.binary(Binary::Sub, zero, largest);
        let lowest = self.compare(Predicate::SLe, extended, least);
        let clamped = self.binary(Binary::And, signed, lowest);
        let value = self.unorm_value(magnitude, width);
        let sign = self.int(SIGN);
        let with_sign = self.binary(Binary::Or, value, sign);
        let value = self.select(negative, with_sign, value);
        let minus_one = self.int(MINUS_ONE);
        self.select(clamped, minus_one, value)
    }

    /// `value`, float bits, as a float of a 5-bit exponent and `mantissa`
    /// bits of mantissa, rounded toward zero; with a sign bit when `signed`
    /// holds, else negatives give zero. Values too large give its largest
    /// finite value, infinities its infinity and NaNs a quiet NaN keeping
    /// the top of the payload.
    fn small_float(&mut self, value: Value, mantissa: Value, signed: Value) -> Value {
        let constant = |translator: &mut Self, value: u32| translator.int(value);
        let [one, five, thirty_one] = [1, 5, 31].map(|value| constant(self, value));
        let magnitude_mask = constant(self, !SIGN);
        let magnitude = self.binary(Binary::And, value, magnitude_mask);
        let infinity = constant(self, INFINITY);
        let is_nan = self.compare(Predicate::UGt, magnitude, infinity);
        let is_infinite = self.compare(Predicate::Eq, magnitude, infinity);
        let twenty_three = constant(self, 23);
        let exponent = self.binary(Binary::LShr, magnitude, twenty_three);
        let fraction_mask = constant(self, 0x7F_FFFF);
        let fraction = self.binary(Binary::And, value, fraction_mask);
        let drop = self.binary(Binary::Sub, twenty_three, mantissa);
        let drop = self.binary(Binary::And, drop, thirty_one);
        let kept = self.binary(Binary::LShr, fraction, drop);
        let all_ones = self.binary(Binary::Shl, thirty_one, mantissa);
        let quiet = self.binary(Binary::Sub, mantissa, one);
        let quiet = self.binary(Binary::Shl, one, quiet);
        let nan = self.binary(Binary::Or, all_ones, quiet);
        let nan = self.binary(Binary::Or, nan, kept);
        let rebias = constant(self, 112);
        let rebased = self.binary(Binary::Sub, exponent, rebias);
        let rebased = self.binary(Binary::Shl, rebased, mantissa);
        let normal_bits = self.binary(Binary::Or, rebased, kept);
        let full = constant(self, 0x80_0000);
        let full = self.binary(Binary::Or, fraction, full);
        let base = constant(self, 136);
        let shift = self.binary(Binary::Sub, base, mantissa);
        let shift = self.binary(Binary::Sub, shift, exponent);
        let thirty_two = constant(self, 32);
        let vanishes = self.compare(Predicate::UGe, shift, thirty_two);
        let shift = self.binary(Binary::And, shift, thirty_one);
        let tiny_bits = self.binary(Binary::LShr, full, shift);
        let zero = constant(self, 0);
        let tiny_bits = self.select(vanishes, zero, tiny_bits);
        let thirty = constant(self, 30);
        let largest = self.binary(Binary::Shl, thirty, mantissa);
        let ones = self.low_mask(mantissa);
        let largest = self.binary(Binary::Or, largest, ones);
        let [normal_limit, overflow_limit] = [113, 143].map(|value| constant(self, value));
        let is_normal = self.compare(Predicate::UGe, exponent, normal_limit);
        let overflows = self.compare(Predicate::UGe, exponent, overflow_limit);
        let finite = self.select(is_normal, normal_bits, tiny_bits);
        let finite = self.select(overflows, largest, finite);
        let finite = self.select(is_infinite, all_ones, finite);
        let bits = self.select(is_nan, nan, finite);
        let sign = self.binary(Binary::LShr, value, thirty_one);
        let sign_at = self.binary(Binary::Add, mantissa, five);
        let sign_bit = self.binary(Binary::Shl, sign, sign_at);
        let with_sign = self.binary(Binary::Or, bits, sign_bit);
        let negative = self.compare(Predicate::Ne, sign, zero);
        let yes = self.module.bool(true);
        let not_nan = self.binary(Binary::Xor, is_nan, yes);
        let dropped = self.binary(Binary::And, negative, not_nan);
        let unsigned = self.select(dropped, zero, bits);
        self.select(signed, with_sign, unsigned)
    }

    /// The 16-bit value a 16-bit load gives for `field` whose 32-bit value
    /// is `value`: floats of 16 bits or fewer as they are, wider floats and
    /// normalized or scaled values rounded toward zero, integers clamped.
    fn shorten(&mut self, numeric: Value, field: Field, value: Value) -> Value {
        let [zero, fifteen, sixteen, thirty_one, thirty_two, ten] =
            [0, 15, 16, 31, 32, 10].map(|constant| self.int(constant));
        let is_half = self.compare(Predicate::Eq, field.width, sixteen);
        let raise = self.binary(Binary::Sub, fifteen, field.width);
        let raise = self.binary(Binary::And, raise, thirty_one);
        let raise = self.select(is_half, zero, raise);
        let passed = self.binary(Binary::Shl, field.bits, raise);
        let yes = self.module.bool(true);
        let rounded = self.small_float(value, ten, yes);
        let short_max = self.int(0xFFFF);
        let unsigned = self.int_operation(Operation::UMin, value, short_max);
        let low = self.int(0xFFFF_8000);
        let high = self.int(0x7FFF);
        let signed = self.int_operation(Operation::IMax, value, low);
        let signed = self.int_operation(Operation::IMin, signed, high);
        let signed = self.binary(Binary::And, signed, short_max);
        let float_type = self.int(FLOAT);
        let is_float = self.compare(Predicate::Eq, numeric, float_type);
        let narrow = self.compare(Predicate::Ne, field.width, thirty_two);
        let narrow_float = self.binary(Binary::And, is_float, narrow);
        let [uint, sint] = [UINT, SINT].map(|constant| self.int(constant));
        let unsigned_kind = self.compare(Predicate::Eq, numeric, uint);
        let signed_kind = self.compare(Predicate::Eq, numeric, sint);
        let integer = self.select(signed_kind, signed, rounded);
        let integer = self.select(unsigned_kind, unsigned, integer);
        self.select(narrow_float, passed, integer)
    }

    /// One half's typed load into registers from `data`. Channels of 32
    /// bits need no conversion, so formats of only those take their values
    /// straight from the element's dwords.
    fn typed_load(
        &mut self,
        access: Access,
        place: &BufferPlace,
        layout: &Layout,
        data: u8,
        half: u8,
    ) {
        let outside = self.element_outside(place, layout);
        let words = self.fetch(place.handle, place.start, layout.bytes);
        let count = if access.high {
            1
        } else {
            u32::from(access.channels)
        };
        let sources: Vec<Source> = (0..count)
            .map(|channel| self.channel_source(layout, channel))
            .collect();
        let numeric = layout.numeric;
        let short = access.short;
        let thirty_two = self.int(32);
        let [first_width, ..] = layout.widths;
        let whole = self.compare(Predicate::Eq, first_width, thirty_two);
        let direct = if short {
            self.module.bool(false)
        } else {
            whole
        };
        let values = self.either(
            direct,
            |translator| {
                sources
                    .iter()
                    .map(|&source| translator.word_of(source, &words))
                    .collect()
            },
            |translator| translator.converted(numeric, &sources, &words, short),
        );
        let integral = self.integral(numeric);
        let [one, half_one, zero] = [1, HALF_ONE, 0].map(|value| self.int(value));
        let float_one = self.int(ONE);
        let one = self.select(integral, one, if short { half_one } else { float_one });
        let yes = self.module.bool(true);
        let inside = self.binary(Binary::Xor, outside, yes);
        let results: Vec<Value> = sources
            .iter()
            .zip(values)
            .map(|(&source, value)| {
                let [constant_one, four] = [1, 4].map(|select| self.int(select));
                let is_one = self.compare(Predicate::Eq, source.select, constant_one);
                let from_format = self.compare(Predicate::UGe, source.select, four);
                let present = self.compare(Predicate::Ne, source.width, zero);
                let present = self.binary(Binary::And, present, from_format);
                let present = self.binary(Binary::And, present, inside);
                let value = self.select(present, value, zero);
                self.select(is_one, one, value)
            })
            .collect();
        self.write_loaded(access, &results, data, half);
    }

    /// Writes a load's `results` to registers from `data`: one to each
    /// register, or for 16-bit loads two to each, low half first, keeping
    /// the half of a register no result goes to.
    fn write_loaded(&mut self, access: Access, results: &[Value], data: u8, half: u8) {
        if !access.short {
            for (step, &value) in (0_u8..).zip(results) {
                self.set_vgpr(data.wrapping_add(step), half, value);
            }
            return;
        }
        let [sixteen, low_mask, high_mask] = [16, 0xFFFF, 0xFFFF_0000].map(|value| self.int(value));
        if access.high {
            let old = self.vgpr(data, half);
            let kept = self.binary(Binary::And, old, low_mask);
            let first = results.first().copied().unwrap_or(kept);
            let raised = self.binary(Binary::Shl, first, sixteen);
            let value = self.binary(Binary::Or, raised, kept);
            self.set_vgpr(data, half, value);
            return;
        }
        for (step, pair) in (0_u8..).zip(results.chunks(2)) {
            let register = data.wrapping_add(step);
            let (low, upper) = match *pair {
                [low, high] => (low, self.binary(Binary::Shl, high, sixteen)),
                [low] => {
                    let old = self.vgpr(register, half);
                    (low, self.binary(Binary::And, old, high_mask))
                }
                _ => continue,
            };
            let value = self.binary(Binary::Or, low, upper);
            self.set_vgpr(register, half, value);
        }
    }

    /// The `width`-bit unsigned normalized code of the float bits `value`:
    /// NaNs and negatives give 0, one and above all ones, and others the
    /// nearest code, halves rounding up.
    fn unorm_code(&mut self, value: Value, width: Value) -> Value {
        let long = self.types.long;
        let int = self.types.int;
        let largest = self.low_mask(width);
        let one = self.int(ONE);
        let whole = self.compare(Predicate::UGe, value, one);
        let infinity = self.int(INFINITY);
        let nan_or_negative = self.compare(Predicate::UGt, value, infinity);
        let [twenty_three, mask, implicit, top] =
            [23, 0x7F_FFFF, 0x80_0000, 150].map(|constant| self.int(constant));
        let exponent = self.binary(Binary::LShr, value, twenty_three);
        let fraction = self.binary(Binary::And, value, mask);
        let fraction = self.binary(Binary::Or, fraction, implicit);
        let shift = self.binary(Binary::Sub, top, exponent);
        let limit = self.int(41);
        let vanishes = self.compare(Predicate::UGe, shift, limit);
        let wide_fraction = self.cast(Cast::ZExt, fraction, long);
        let wide_largest = self.cast(Cast::ZExt, largest, long);
        let product = self.binary(Binary::Mul, wide_fraction, wide_largest);
        let [one_bit, sixty_three] = [1, 63].map(|constant| self.int(constant));
        let below = self.binary(Binary::Sub, shift, one_bit);
        let below = self.binary(Binary::And, below, sixty_three);
        let below = self.cast(Cast::ZExt, below, long);
        let unit = self.long(1);
        let half = self.binary(Binary::Shl, unit, below);
        let biased = self.binary(Binary::Add, product, half);
        let shift = self.binary(Binary::And, shift, sixty_three);
        let shift = self.cast(Cast::ZExt, shift, long);
        let code = self.binary(Binary::LShr, biased, shift);
        let code = self.cast(Cast::Trunc, code, int);
        let zero = self.int(0);
        let code = self.select(vanishes, zero, code);
        let code = self.select(whole, largest, code);
        self.select(nan_or_negative, zero, code)
    }

    /// The `width`-bit signed normalized code of the float bits `value`:
    /// NaNs give 0, values past one either way the largest magnitude, and
    /// others the nearest code, halves rounding away from zero.
    fn snorm_code(&mut self, value: Value, width: Value) -> Value {
        let magnitude_mask = self.int(!SIGN);
        let magnitude = self.binary(Binary::And, value, magnitude_mask);
        let infinity = self.int(INFINITY);
        let is_nan = self.compare(Predicate::UGt, magnitude, infinity);
        let one = self.int(1);
        let shorter = self.binary(Binary::Sub, width, one);
        let code = self.unorm_code(magnitude, shorter);
        let zero = self.int(0);
        let flipped = self.binary(Binary::Sub, zero, code);
        let sign = self.int(SIGN);
        let negative = self.compare(Predicate::UGe, value, sign);
        let code = self.select(negative, flipped, code);
        let code = self.select(is_nan, zero, code);
        let mask = self.low_mask(width);
        self.binary(Binary::And, code, mask)
    }

    /// The `width`-bit integer code of the float bits `value` for scaled
    /// formats: rounded to nearest even, then clamped to the code's range,
    /// signed or not; NaNs give 0.
    fn scaled_code(&mut self, value: Value, width: Value, signed: Value) -> Value {
        let float = self.types.float;
        let number = self.float_of(value);
        let rounded = self.call(Operation::RoundNe, float, float, &[float], &[number]);
        let largest = self.low_mask(width);
        let one = self.int(1);
        let positive_max = self.binary(Binary::LShr, largest, one);
        let ones = self.int(u32::MAX);
        let negative_min = self.binary(Binary::Xor, positive_max, ones);
        let signed_high = self.cast(Cast::SiToFp, positive_max, float);
        let signed_low = self.cast(Cast::SiToFp, negative_min, float);
        let unsigned_high = self.cast(Cast::UiToFp, largest, float);
        let zero_float = self.module.f32(0);
        let high = self.select(signed, signed_high, unsigned_high);
        let low = self.select(signed, signed_low, zero_float);
        let is_nan = self.compare(Predicate::Uno, rounded, rounded);
        let below = self.compare(Predicate::Olt, rounded, low);
        let above = self.compare(Predicate::Ogt, rounded, high);
        let clamped = self.select(above, high, rounded);
        let clamped = self.select(below, low, clamped);
        let clamped = self.select(is_nan, zero_float, clamped);
        let int = self.types.int;
        let as_signed = self.cast(Cast::FpToSi, clamped, int);
        let as_unsigned = self.cast(Cast::FpToUi, clamped, int);
        let code = self.select(signed, as_signed, as_unsigned);
        self.binary(Binary::And, code, largest)
    }

    /// The code a store writes to a channel `width` bits wide of an
    /// integer, scaled or float format of numeric type `numeric`, from the
    /// register value `value`, or from the 16-bit `value` for 16-bit
    /// stores: integers clamped, scaled values rounded and clamped, floats
    /// narrowed toward zero.
    fn plain_code(&mut self, numeric: Value, width: Value, value: Value, short: bool) -> Value {
        let [zero, one, five, ten, sixteen, thirty_two] =
            [0, 1, 5, 10, 16, 32].map(|constant| self.int(constant));
        let sint = self.int(SINT);
        let signed_kind = self.compare(Predicate::Eq, numeric, sint);
        let (wide, integer) = if short {
            let wide = self.widen_half(value);
            let extended = self.sign_extend(value, sixteen);
            (wide, self.select(signed_kind, extended, value))
        } else {
            (value, value)
        };
        let largest = self.low_mask(width);
        let unsigned = self.int_operation(Operation::UMin, integer, largest);
        let positive_max = self.binary(Binary::LShr, largest, one);
        let ones = self.int(u32::MAX);
        let negative_min = self.binary(Binary::Xor, positive_max, ones);
        let signed = self.int_operation(Operation::IMax, integer, negative_min);
        let signed = self.int_operation(Operation::IMin, signed, positive_max);
        let signed = self.binary(Binary::And, signed, largest);
        let odd = self.binary(Binary::And, numeric, one);
        let signed_type = self.compare(Predicate::Eq, odd, zero);
        let scaled = self.scaled_code(wide, width, signed_type);
        let is_half = self.compare(Predicate::Eq, width, sixteen);
        let small_mantissa = self.binary(Binary::Sub, width, five);
        let mantissa = self.select(is_half, ten, small_mantissa);
        let narrowed = self.small_float(wide, mantissa, is_half);
        let narrowed = if short {
            self.select(is_half, value, narrowed)
        } else {
            narrowed
        };
        let full = self.compare(Predicate::Eq, width, thirty_two);
        let floating = self.select(full, wide, narrowed);
        let float_type = self.int(FLOAT);
        let is_float = self.compare(Predicate::Eq, numeric, float_type);
        let uint = self.int(UINT);
        let unsigned_kind = self.compare(Predicate::Eq, numeric, uint);
        let code = self.select(signed_kind, signed, scaled);
        let code = self.select(unsigned_kind, unsigned, code);
        self.select(is_float, floating, code)
    }

    /// The code a store writes to a channel `width` bits wide of a
    /// normalized format of numeric type `numeric`, from the register value
    /// `value`, or the 16-bit float `value` for 16-bit stores.
    fn normalized_code(
        &mut self,
        numeric: Value,
        width: Value,
        value: Value,
        short: bool,
    ) -> Value {
        let wide = if short { self.widen_half(value) } else { value };
        let snorm = self.int(SNORM);
        let signed = self.compare(Predicate::Eq, numeric, snorm);
        let unsigned_code = self.unorm_code(wide, width);
        let signed_code = self.snorm_code(wide, width);
        self.select(signed, signed_code, unsigned_code)
    }

    /// The data a store writes, per result channel: the registers from
    /// `data`, or their halves for 16-bit stores; zero past the opcode's
    /// channels.
    fn store_data(&mut self, access: Access, data: u8, half: u8) -> [Value; 4] {
        let zero = self.int(0);
        let mut values = [zero; 4];
        let [sixteen, low_mask] = [16, 0xFFFF].map(|value| self.int(value));
        for (channel, slot) in (0..access.channels).zip(values.iter_mut()) {
            *slot = if access.high {
                let register = self.vgpr(data, half);
                self.binary(Binary::LShr, register, sixteen)
            } else if access.short {
                let register = self.vgpr(data.wrapping_add(channel / 2), half);
                let shift = self.int(16 * u32::from(channel % 2));
                let shifted = self.binary(Binary::LShr, register, shift);
                self.binary(Binary::And, shifted, low_mask)
            } else {
                self.vgpr(data.wrapping_add(channel), half)
            };
        }
        values
    }

    /// One half's typed store from registers from `data`.
    fn typed_store(
        &mut self,
        access: Access,
        place: &BufferPlace,
        layout: &Layout,
        data: u8,
        half: u8,
    ) {
        let values = self.store_data(access, data, half);
        let selects: Vec<Value> = (0..4)
            .map(|result| self.bit_field(layout.selects, 3 * result, 3))
            .collect();
        let sources: Vec<Value> = (0..4)
            .map(|channel| {
                let zero = self.int(0);
                let wanted = self.int(4 + channel);
                values
                    .iter()
                    .zip(&selects)
                    .rev()
                    .fold(zero, |chosen, (&value, &select)| {
                        let here = self.compare(Predicate::Eq, select, wanted);
                        self.select(here, value, chosen)
                    })
            })
            .collect();
        let normalized = self.normalized(layout.numeric);
        let (numeric, widths, short) = (layout.numeric, layout.widths, access.short);
        let codes = self.either(
            normalized,
            |translator| {
                sources
                    .iter()
                    .zip(widths)
                    .map(|(&value, width)| translator.normalized_code(numeric, width, value, short))
                    .collect()
            },
            |translator| {
                sources
                    .iter()
                    .zip(widths)
                    .map(|(&value, width)| translator.plain_code(numeric, width, value, short))
                    .collect()
            },
        );
        let words = self.assemble(layout, &codes);
        let outside = self.element_outside(place, layout);
        let yes = self.module.bool(true);
        let inside = self.binary(Binary::Xor, outside, yes);
        let active = self.active(half);
        let condition = self.binary(Binary::And, active, inside);
        let (handle, start, bytes) = (place.handle, place.start, layout.bytes);
        self.guarded(condition, |translator| {
            translator.put(handle, start, bytes, &words);
        });
    }

    /// The four dwords of an element of `layout` whose channels hold
    /// `codes`.
    fn assemble(&mut self, layout: &Layout, codes: &[Value]) -> [Value; 4] {
        let zero = self.int(0);
        let mut words = [zero; 4];
        let [five, thirty_one] = [5, 31].map(|value| self.int(value));
        for ((&code, &width), &offset) in codes.iter().zip(&layout.widths).zip(&layout.offsets) {
            let mask = self.low_mask(width);
            let code = self.binary(Binary::And, code, mask);
            let present = self.compare(Predicate::Ne, width, zero);
            let code = self.select(present, code, zero);
            let shift = self.binary(Binary::And, offset, thirty_one);
            let placed = self.binary(Binary::Shl, code, shift);
            let dword = self.binary(Binary::LShr, offset, five);
            for (word, at) in words.iter_mut().zip(0..) {
                let at = self.int(at);
                let here = self.compare(Predicate::Eq, dword, at);
                let part = self.select(here, placed, zero);
                *word = self.binary(Binary::Or, *word, part);
            }
        }
        words
    }

    /// Writes the `bytes`-byte element `words` at `start` of `handle`:
    /// whole dwords as they are, a smaller element into its bytes of the
    /// dword holding it.
    fn put(&mut self, handle: Value, start: Value, bytes: Value, words: &[Value; 4]) {
        let mask = self.int(!3);
        let aligned = self.binary(Binary::And, start, mask);
        let whole = |translator: &mut Self, count: usize| {
            let stored = words.get(..count).unwrap_or(words.as_slice());
            translator.store_dwords(handle, aligned, stored);
            Vec::new()
        };
        let [first, ..] = *words;
        let [four, eight, twelve] = [4, 8, 12].map(|value| self.int(value));
        let smaller = self.compare(Predicate::ULt, bytes, four);
        self.either(
            smaller,
            |translator| {
                translator.put_bytes(handle, start, bytes, first);
                Vec::new()
            },
            |translator| {
                let past_one = translator.compare(Predicate::UGt, bytes, four);
                translator.either(
                    past_one,
                    |translator| {
                        let past_two = translator.compare(Predicate::UGt, bytes, eight);
                        translator.either(
                            past_two,
                            |translator| {
                                let past_three = translator.compare(Predicate::UGt, bytes, twelve);
                                translator.either(
                                    past_three,
                                    |translator| whole(translator, 4),
                                    |translator| whole(translator, 3),
                                )
                            },
                            |translator| whole(translator, 2),
                        )
                    },
                    |translator| whole(translator, 1),
                )
            },
        );
    }

    /// Writes the `bytes`-byte element in the low bits of `word` into its
    /// bytes of the dword at `start` of `handle`, leaving the dword's other
    /// bytes as other lanes write them.
    fn put_bytes(&mut self, handle: Value, start: Value, bytes: Value, word: Value) {
        let [three, eight, ones, dword_mask] = [3, 8, u32::MAX, !3].map(|value| self.int(value));
        let within = self.binary(Binary::And, start, three);
        let shift = self.binary(Binary::Mul, within, eight);
        let width = self.binary(Binary::Mul, bytes, eight);
        let field = self.low_mask(width);
        let mask = self.binary(Binary::Shl, field, shift);
        let raised = self.binary(Binary::Shl, word, shift);
        let bits = self.binary(Binary::And, raised, mask);
        let keep = self.binary(Binary::Xor, mask, ones);
        let aligned = self.binary(Binary::And, start, dword_mask);
        self.merge_dword(handle, aligned, keep, bits);
    }

    /// Replaces the bits of the dword at `offset` of `handle` that `keep`
    /// clears by `bits`, compare-and-exchanging until no other lane wrote
    /// the dword in between.
    pub(super) fn merge_dword(&mut self, handle: Value, offset: Value, keep: Value, bits: Value) {
        let types = self.types;
        let guess = self
            .load_dwords(handle, offset, 1)
            .into_iter()
            .next()
            .unwrap_or(bits);
        let start = self.block;
        let header = self.module.block();
        let done = self.module.block();
        self.module.jump(start, header);
        self.ssa.connect(start, header);
        self.block = header;
        let old = self.module.phi(header, types.int);
        let kept = self.binary(Binary::And, old, keep);
        let new = self.binary(Binary::Or, kept, bits);
        let undef = self.module.undef(types.int);
        let parameters = [
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
        ];
        let seen = self.call(
            Operation::AtomicCompareExchange,
            types.int,
            types.int,
            &parameters,
            &[handle, offset, undef, undef, old, new],
        );
        let stored = self.compare(Predicate::Eq, seen, old);
        self.module.branch(header, stored, done, header);
        self.module.incoming(old, guess, start);
        self.module.incoming(old, seen, header);
        self.ssa.connect(header, header);
        self.ssa.connect(header, done);
        self.ssa.seal(&mut self.module, header);
        self.ssa.seal(&mut self.module, done);
        self.block = done;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BYTES_SHIFT, FLOAT, NUMERIC_SHIFT, SINT, SNORM, SSCALED, UINT, UNORM, USCALED, entry,
        width_in,
    };
    use crate::isa::listing;
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, IDXEN, LITERAL, OFFEN, compute, global, inline, mubuf, run, smem, sop1, sop2, sopc,
        sopp, typed_buffer, v, vop1, vop2,
    };
    use crate::translate::{Refusal, translate};

    /// Where the descriptor table starts in test memory.
    const DESCRIPTORS: u32 = 0;

    /// Where the elements start, a KiB per descriptor.
    const DATA: u32 = 0x1000;

    /// Where results and store inputs start.
    const OUT: u32 = 0x2_2000;

    /// The bytes of test memory.
    const SIZE: u32 = 0x4_2000;

    /// The lanes of a test wave.
    const LANES: u32 = 64;

    /// The selects of each result channel taking its own channel.
    const XYZW: u32 = 0xFAC;

    /// What test programs put in registers a load may keep halves of.
    const KEPT: u32 = 0x9ABC_DEF0;

    /// The user registers of descriptor table programs: the table, then
    /// where results go.
    const TABLE_USER: [u32; 4] = [BASE + DESCRIPTORS, 0, BASE + OUT, 0];

    /// A pseudo-random sequence.
    struct Noise(u32);

    impl Noise {
        /// The next value.
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
    }

    /// A descriptor of a test: its format, selects, records, range check and
    /// stride.
    #[derive(Debug, Clone, Copy)]
    struct Case {
        /// The format.
        format: u32,
        /// The result channels' selects.
        selects: u32,
        /// The records, or bytes for raw checks.
        records: u32,
        /// The range check mode.
        check: u32,
        /// The record stride.
        stride: u32,
    }

    impl Case {
        /// Format `id` with each channel its own and every record in range,
        /// packed.
        fn plain(id: u32) -> Self {
            Self {
                format: id,
                selects: XYZW,
                records: LANES,
                check: 1,
                stride: format(id).2.max(1),
            }
        }

        /// The case with `selects`.
        const fn selecting(self, selects: u32) -> Self {
            Self { selects, ..self }
        }

        /// The case with range check `check` over `records`, of `stride`.
        const fn ranged(self, check: u32, records: u32, stride: u32) -> Self {
            Self {
                records,
                check,
                stride,
                ..self
            }
        }

        /// Its descriptor for a buffer at `address`.
        const fn descriptor(self, address: u32) -> [u32; 4] {
            [
                address,
                self.stride << 16,
                self.records,
                self.selects | self.format << 12 | 1 << 24 | self.check << 28,
            ]
        }

        /// Whether the `bytes`-byte element of record `index` is in range.
        fn inside(self, index: u32, bytes: u32) -> bool {
            bytes != 0
                && match self.check {
                    0 => index < self.records && self.stride > 0,
                    1 => index < self.records,
                    2 => self.records != 0,
                    _ => {
                        u64::from(index * self.stride) + u64::from(bytes) <= u64::from(self.records)
                    }
                }
        }
    }

    /// Format `id`'s channel widths, numeric type and element bytes.
    fn format(id: u32) -> ([u32; 4], u32, u32) {
        let packed = entry(id);
        (
            [0, 1, 2, 3].map(|channel| width_in(packed, channel)),
            (packed >> NUMERIC_SHIFT) & 7,
            packed >> BYTES_SHIFT,
        )
    }

    /// The low `width` bits set.
    fn ones(width: u32) -> u32 {
        u32::MAX.checked_shr(32 - width).unwrap_or(0)
    }

    /// The `width`-bit `code` sign-extended.
    fn extend(code: u32, width: u32) -> i32 {
        let spare = 32 - width;
        (code << spare).cast_signed() >> spare
    }

    /// Whether the float bits `bits` are a NaN.
    fn is_nan(bits: u32) -> bool {
        bits & 0x7FFF_FFFF > 0x7F80_0000
    }

    /// Whether `code` is a NaN of a float channel `width` bits wide: 32,
    /// or 11 and 10 for floats with a 5-bit exponent and no sign.
    fn is_any_nan(code: u32, width: u32) -> bool {
        if width == 32 {
            return is_nan(code);
        }
        let mantissa = width - 5;
        code >> mantissa == 31 && code & ones(mantissa) != 0
    }

    /// The bits of the float nearest `numerator / denominator`, at most one,
    /// by long division.
    fn quotient(numerator: u64, denominator: u64) -> u32 {
        if numerator == 0 {
            return 0;
        }
        let denominator = u128::from(denominator);
        let mut scaled = u128::from(numerator);
        let mut exponent = 127;
        while scaled < denominator {
            scaled <<= 1;
            exponent -= 1;
        }
        let wide = scaled << 23;
        let mut mantissa = wide / denominator;
        let rest = wide % denominator;
        if 2 * rest > denominator || (2 * rest == denominator && mantissa & 1 == 1) {
            mantissa += 1;
        }
        if mantissa == 1 << 24 {
            mantissa = 1 << 23;
            exponent += 1;
        }
        exponent << 23 | (u32::try_from(mantissa).unwrap() - (1 << 23))
    }

    /// The bits of the 32-bit float the 16-bit float `half` stands for.
    fn widen(half: u32) -> u32 {
        let sign = (half & 0x8000) << 16;
        let exponent = (half >> 10) & 31;
        let mantissa = half & 0x3FF;
        let magnitude = match (exponent, mantissa) {
            (0, 0) => 0,
            (0, _) => {
                let shift = mantissa.leading_zeros() - 21;
                (113 - shift) << 23 | ((mantissa << shift) & 0x3FF) << 13
            }
            (31, _) => 0x7F80_0000 | mantissa << 13,
            _ => (exponent + 112) << 23 | mantissa << 13,
        };
        sign | magnitude
    }

    /// The value of the code `code` of an unsigned float of a 5-bit
    /// exponent and `mantissa` bits of mantissa.
    fn small_value(code: u32, mantissa: u32) -> f64 {
        let exponent = i32::try_from(code >> mantissa).unwrap();
        let fraction = code & ones(mantissa);
        let bits = i32::try_from(mantissa).unwrap();
        if exponent == 0 {
            f64::from(fraction) * 2_f64.powi(-14 - bits)
        } else {
            f64::from(fraction | 1 << mantissa) * 2_f64.powi(exponent - 15 - bits)
        }
    }

    /// The float bits `bits` as a float of a 5-bit exponent and `mantissa`
    /// bits of mantissa, rounded toward zero; with a sign bit when `signed`,
    /// else negatives give zero.
    fn narrowed(bits: u32, mantissa: u32, signed: bool) -> u32 {
        let sign = bits >> 31;
        let infinity = 31 << mantissa;
        let sign_bit = if signed { sign << (mantissa + 5) } else { 0 };
        if is_nan(bits) {
            let payload = (bits & 0x7F_FFFF) >> (23 - mantissa);
            return sign_bit | infinity | 1 << (mantissa - 1) | payload;
        }
        if sign == 1 && !signed {
            return 0;
        }
        let magnitude = f64::from(f32::from_bits(bits & 0x7FFF_FFFF));
        let largest = 30 << mantissa | ones(mantissa);
        let code = if magnitude.is_infinite() {
            infinity
        } else if small_value(largest, mantissa) <= magnitude {
            largest
        } else {
            let (mut low, mut high) = (0, largest);
            while high - low > 1 {
                let middle = u32::midpoint(low, high);
                if small_value(middle, mantissa) <= magnitude {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            low
        };
        sign_bit | code
    }

    /// The largest integer at most `value`, for values within 2^31.
    fn floor(value: f64) -> i64 {
        let (mut low, mut high) = (-(1_i64 << 31), 1_i64 << 31);
        while high - low > 1 {
            let middle = i64::midpoint(low, high);
            if f64::from(i32::try_from(middle).unwrap()) <= value {
                low = middle;
            } else {
                high = middle;
            }
        }
        low
    }

    /// The 32-bit value a load gives for `code`, a channel `width` bits wide
    /// of numeric type `numeric`.
    fn decoded(code: u32, width: u32, numeric: u32) -> u32 {
        match numeric {
            UNORM => quotient(u64::from(code), u64::from(ones(width))),
            SNORM => {
                let largest = ones(width - 1);
                let value = extend(code, width);
                let magnitude = value.unsigned_abs().min(largest);
                let sign = if value < 0 { 0x8000_0000 } else { 0 };
                sign | quotient(u64::from(magnitude), u64::from(largest))
            }
            USCALED => f32::from(u16::try_from(code).unwrap()).to_bits(),
            SSCALED => f32::from(i16::try_from(extend(code, width)).unwrap()).to_bits(),
            UINT => code,
            SINT => extend(code, width).cast_unsigned(),
            _ => match width {
                32 => code,
                16 => widen(code),
                11 => widen(code << 4),
                _ => widen(code << 5),
            },
        }
    }

    /// The 16-bit value a 16-bit load gives for `code`, a channel `width`
    /// bits wide of numeric type `numeric`.
    fn shortened(code: u32, width: u32, numeric: u32) -> u32 {
        let wide = decoded(code, width, numeric);
        match numeric {
            FLOAT if width < 32 => code << if width == 16 { 0 } else { 15 - width },
            UINT => wide.min(0xFFFF),
            SINT => wide.cast_signed().clamp(-0x8000, 0x7FFF).cast_unsigned() & 0xFFFF,
            _ => narrowed(wide, 10, true),
        }
    }

    /// The code a store writes for `value`, a register or for `short`
    /// stores a 16-bit value, to a channel `width` bits wide of numeric type
    /// `numeric`.
    fn encoded(value: u32, width: u32, numeric: u32, short: bool) -> u32 {
        let wide = if short { widen(value) } else { value };
        let integer = if short && numeric == SINT {
            extend(value, 16).cast_unsigned()
        } else {
            value
        };
        let number = if is_nan(wide) {
            0.0
        } else {
            f64::from(f32::from_bits(wide))
        };
        let signed_largest = i64::from(ones(width - 1));
        let code = match numeric {
            UNORM => floor(number.clamp(0.0, 1.0) * f64::from(ones(width)) + 0.5),
            SNORM => {
                let scaled = number.clamp(-1.0, 1.0).abs() * f64::from(ones(width - 1)) + 0.5;
                floor(scaled) * if number < 0.0 { -1 } else { 1 }
            }
            USCALED => floor(number.round_ties_even().clamp(0.0, f64::from(ones(width)))),
            SSCALED => {
                let limit = f64::from(ones(width - 1));
                floor(number.round_ties_even().clamp(-limit - 1.0, limit))
            }
            UINT => i64::from(integer.min(ones(width))),
            SINT => i64::from(integer.cast_signed()).clamp(-signed_largest - 1, signed_largest),
            _ => i64::from(match width {
                32 => wide,
                16 if short => value,
                16 => narrowed(wide, 10, true),
                _ => narrowed(wide, width - 5, false),
            }),
        };
        u32::try_from(code & i64::from(ones(width))).unwrap()
    }

    /// Byte `at` of `memory`.
    fn byte_at(memory: &[u32], at: u32) -> u8 {
        memory[(at / 4) as usize].to_le_bytes()[(at % 4) as usize]
    }

    /// The `bytes`-byte element at byte `at` of `memory`.
    fn element_at(memory: &[u32], at: u32, bytes: u32) -> u128 {
        (0..bytes).rev().fold(0, |element, byte| {
            element << 8 | u128::from(byte_at(memory, at + byte))
        })
    }

    /// Channel `channel` of `element` of a format of `widths`.
    fn channel_of(element: u128, widths: [u32; 4], channel: usize) -> u32 {
        let offset: u32 = widths[..channel].iter().sum();
        u32::try_from((element >> offset) & u128::from(ones(widths[channel]))).unwrap()
    }

    /// What a load of `element` of format `id` gives in the result channel
    /// `select` picks, in range or not; 16-bit when `short`.
    fn loaded(id: u32, element: u128, select: u32, inside: bool, short: bool) -> u32 {
        let (widths, numeric, _) = format(id);
        let integer = numeric == UINT || numeric == SINT;
        let channel = select.wrapping_sub(4) as usize;
        match select {
            1 if integer => 1,
            1 if short => 0x3C00,
            1 => 0x3F80_0000,
            4..=7 if inside && widths[channel] != 0 => {
                let code = channel_of(element, widths, channel);
                if short {
                    shortened(code, widths[channel], numeric)
                } else {
                    decoded(code, widths[channel], numeric)
                }
            }
            _ => 0,
        }
    }

    /// Whether `actual` is the `expected` value of a result channel
    /// selecting `select` of format `id`: exactly, or any NaN where a
    /// narrower float widens to a NaN.
    fn matches(actual: u32, expected: u32, id: u32, select: u32) -> bool {
        let (widths, numeric, _) = format(id);
        let narrow = (4..=7).contains(&select) && widths[select as usize - 4] < 32;
        actual == expected || (numeric == FLOAT && narrow && is_nan(expected) && is_nan(actual))
    }

    /// A conditional branch back to the start of the `dwords` dwords before
    /// it.
    fn branch_back(dwords: usize) -> u32 {
        let delta = i16::try_from(dwords + 1).unwrap();
        sopp("s_cbranch_scc1", (-delta).cast_unsigned())
    }

    /// The words of a program that runs `prologue`, then `body` once for
    /// each of `count` descriptors in a table at `s[0:1]`, each in
    /// `s[8:11]` in turn, with `s13` stepping by `step` from 0.
    fn over_descriptors(prologue: &[u32], body: &[u32], count: usize, step: u32) -> Vec<u32> {
        let mut words = prologue.to_vec();
        words.extend([
            sop1("s_mov_b32", 12, inline(0)),
            sop1("s_mov_b32", 13, inline(0)),
        ]);
        let start = words.len();
        words.extend(smem("s_load_dwordx4", 8, 0, 12, 0));
        words.push(sopp("s_waitcnt", 0));
        words.extend_from_slice(body);
        words.push(sop2("s_add_u32", 12, 12, inline(16)));
        words.extend([sop2("s_add_u32", 13, 13, LITERAL), step]);
        let bytes = u32::try_from(count * 16).unwrap();
        words.extend([sopc("s_cmp_lt_u32", 12, LITERAL), bytes]);
        words.push(branch_back(words.len() - start));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// Stores of `count` registers from `first` at `s[2:3]` plus `v3`, 256
    /// bytes apart.
    fn store_results(first: u32, count: u32) -> Vec<u32> {
        (0..count)
            .flat_map(|at| global("global_store_dword", 3, first + at, 2, 0, at * 256, false))
            .collect()
    }

    /// Test memory of noise, with a descriptor for each of `cases`.
    fn memory_for(cases: &[Case], noise: &mut Noise) -> Vec<u32> {
        let mut memory: Vec<u32> = (0..SIZE / 4).map(|_| noise.next()).collect();
        for (at, case) in (0..).zip(cases) {
            let descriptor = case.descriptor(BASE + DATA + at * 1024);
            let slot = ((DESCRIPTORS + at * 16) / 4) as usize;
            memory[slot..slot + 4].copy_from_slice(&descriptor);
        }
        memory
    }

    /// Runs `words` as one group of a wave of 64 over `memory` with user
    /// registers `user`, once the validator takes the translation; the
    /// memory after, or `None` on a PC without a graphics card.
    fn execute(words: &[u32], user: &[u32], memory: &[u32]) -> Option<Vec<u32>> {
        let program = compute(words, true, LANES, 0);
        let translation = translate(&program, &Signatures::default()).unwrap();
        if let Some(Err(messages)) = ravana_d3d::validate_dxil(&translation.container) {
            panic!("the validator refuses the translation: {messages}");
        }
        run(&program, 1, user, memory)
    }

    /// Loads of each of `cases` through its descriptor, by record index,
    /// give each lane its element as the console converts it.
    fn check_loads(cases: &[Case], seed: u32) {
        let mut noise = Noise(seed);
        let memory = memory_for(cases, &mut noise);
        let body = [
            &typed_buffer("buffer_load_format_xyzw", 0, IDXEN, 0, 4, 8, 0)[..],
            &[sopp("s_waitcnt", 0), vop2("v_add_nc_u32", 3, 13, v(1))],
            &store_results(4, 4),
        ]
        .concat();
        let prologue = [vop2("v_lshlrev_b32", 1, inline(2), v(0))];
        let words = over_descriptors(&prologue, &body, cases.len(), 1024);
        let Some(after) = execute(&words, &TABLE_USER, &memory) else {
            return;
        };
        for (at, case) in (0..).zip(cases) {
            let bytes = format(case.format).2;
            for lane in 0..LANES {
                let element = element_at(&memory, DATA + at * 1024 + lane * case.stride, bytes);
                let inside = case.inside(lane, bytes);
                for channel in 0..4 {
                    let select = (case.selects >> (3 * channel)) & 7;
                    let expected = loaded(case.format, element, select, inside, false);
                    let actual = after[((OUT + at * 1024 + channel * 256 + lane * 4) / 4) as usize];
                    assert!(
                        matches(actual, expected, case.format, select),
                        "{case:?} lane {lane} channel {channel} of {element:#x}: \
                         {actual:#010x}, not {expected:#010x}"
                    );
                }
            }
        }
    }

    /// The packed formats follow the console's list: widths from X, the
    /// numeric type and the element's size.
    #[test]
    fn packs_formats() {
        assert_eq!(format(0), ([0; 4], 0, 0));
        assert_eq!(format(6), ([8, 0, 0, 0], SINT, 1));
        assert_eq!(format(13), ([16, 0, 0, 0], FLOAT, 2));
        assert_eq!(format(20), ([32, 0, 0, 0], UINT, 4));
        assert_eq!(format(24), ([16, 16, 0, 0], SNORM, 4));
        assert_eq!(format(36), ([11, 11, 10, 0], FLOAT, 4));
        assert_eq!(format(43), ([10, 11, 11, 0], FLOAT, 4));
        assert_eq!(format(44), ([2, 10, 10, 10], UNORM, 4));
        assert_eq!(format(50), ([10, 10, 10, 2], UNORM, 4));
        assert_eq!(format(56), ([8, 8, 8, 8], UNORM, 4));
        assert_eq!(format(60), ([8, 8, 8, 8], UINT, 4));
        assert_eq!(format(69), ([16; 4], UINT, 8));
        assert_eq!(format(74), ([32, 32, 32, 0], FLOAT, 12));
        assert_eq!(format(77), ([32; 4], FLOAT, 16));
        assert_eq!(format(78), ([0; 4], 0, 0));
        assert_eq!((0..128).filter(|&id| entry(id) != 0).count(), 77);
    }

    /// The test encoder makes the words the game's programs hold, and they
    /// read back as written.
    #[test]
    fn encodes_like_the_game() {
        assert_eq!(
            typed_buffer("tbuffer_load_format_xy", 24, OFFEN, 29, 30, 0, 0),
            [0xE8C1_1000, 0x8000_1E1D]
        );
        assert_eq!(
            typed_buffer("buffer_load_format_d16_xyzw", 0, IDXEN, 2, 2, 16, 0),
            [0xE20C_2000, 0x8004_0202]
        );
        let words = [
            &typed_buffer("tbuffer_store_format_d16_xyzw", 71, OFFEN, 1, 4, 4, 12)[..],
            &typed_buffer("buffer_store_format_d16_hi_x", 0, IDXEN | OFFEN, 2, 6, 8, 0),
            &[sopp("s_endpgm", 0)],
        ]
        .concat();
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let text = listing(&code, false).unwrap();
        assert!(
            text.contains(
                "tbuffer_store_format_d16_xyzw v[4:5], v1, s[4:7], 0 format:71 offen offset:12"
            ),
            "{text}"
        );
        assert!(
            text.contains("buffer_store_format_d16_hi_x v6, v[2:3], s[8:11], 0 idxen offen"),
            "{text}"
        );
    }

    /// Every format loads through a descriptor as the console converts it;
    /// formats that are none read zero.
    #[test]
    fn loads_every_format() {
        let cases: Vec<Case> = (0..80).chain([127]).map(Case::plain).collect();
        check_loads(&cases, 0x1234_5678);
    }

    /// The selects route channels, constants and nothing to each result
    /// channel, and each range check keeps whole elements in or out.
    #[test]
    fn loads_through_selects_and_ranges() {
        let selects = [0x204, 0x22C, 0x3AC, 0xF2E, 0x32E, 0x800, 0xAD7, 0x249, 0];
        let mut cases: Vec<Case> = [56, 60, 61, 71, 77, 22, 13, 36, 50, 11]
            .into_iter()
            .flat_map(|id| selects.map(|select| Case::plain(id).selecting(select)))
            .collect();
        cases.extend([
            Case::plain(56).ranged(0, 40, 4),
            Case::plain(56).ranged(0, 40, 0),
            Case::plain(1).ranged(1, 37, 1),
            Case::plain(74).ranged(3, 100, 12),
            Case::plain(64).ranged(3, 100, 8),
            Case::plain(13).ranged(3, 37, 2),
            Case::plain(13).ranged(2, 0, 2),
            Case::plain(13).ranged(2, 5, 2),
            Case::plain(60).ranged(1, 0, 4),
        ]);
        check_loads(&cases, 0x9E37_79B9);
    }

    /// One typed load or store of a test: its opcode, the format it names,
    /// its first register and its byte offset.
    type Named = (&'static str, u32, u32, u32);

    /// The channels opcode `name` moves.
    fn channels_of(name: &str) -> u32 {
        match name.rsplit('_').next() {
            Some("xyzw") => 4,
            Some("xyz") => 3,
            Some("xy") => 2,
            _ => 1,
        }
    }

    /// The registers opcode `name` moves.
    fn registers_of(name: &str) -> u32 {
        let channels = channels_of(name);
        if name.contains("d16") {
            channels.div_ceil(2)
        } else {
            channels
        }
    }

    /// What `load` writes to its registers when its element's record starts
    /// at byte `at` of `memory` and its registers hold [`KEPT`] before; with
    /// whether any NaN will do for each.
    fn named_results(load: Named, memory: &[u32], at: u32) -> Vec<(u32, bool)> {
        let (name, id, _, offset) = load;
        let (widths, numeric, bytes) = format(id);
        let element = element_at(memory, at + offset, bytes);
        let short = name.contains("d16");
        let results: Vec<(u32, bool)> = (0..channels_of(name))
            .map(|channel| {
                let present = widths[channel as usize] != 0;
                let select = if present { 4 + channel } else { 0 };
                let value = loaded(id, element, select, true, short);
                let lenient = present && !short && numeric == FLOAT && widths[0] < 32;
                (value, lenient && is_nan(value))
            })
            .collect();
        if !short {
            return results;
        }
        results
            .chunks(2)
            .map(|pair| match *pair {
                [(low, _), (high, _)] => (low | high << 16, false),
                [(low, _)] => (low | (KEPT & 0xFFFF_0000), false),
                _ => (0, false),
            })
            .collect()
    }

    /// The typed encoding loads by the format it names, as the game does: by
    /// byte offset through a descriptor it builds, the result channels
    /// taking the format's channels and zero past them.
    #[test]
    fn loads_named_formats() {
        let loads: [Named; 16] = [
            ("tbuffer_load_format_xy", 24, 10, 0),
            ("tbuffer_load_format_xyzw", 56, 12, 4),
            ("tbuffer_load_format_xyzw", 60, 16, 8),
            ("tbuffer_load_format_xyz", 50, 20, 12),
            ("tbuffer_load_format_xyzw", 50, 23, 0),
            ("tbuffer_load_format_xyzw", 69, 27, 4),
            ("tbuffer_load_format_x", 56, 31, 0),
            ("tbuffer_load_format_xyzw", 24, 32, 8),
            ("tbuffer_load_format_xyz", 36, 36, 4),
            ("tbuffer_load_format_x", 1, 39, 3),
            ("tbuffer_load_format_xy", 7, 40, 2),
            ("tbuffer_load_format_xyzw", 77, 42, 0),
            ("tbuffer_load_format_xyzw", 51, 46, 0),
            ("tbuffer_load_format_d16_xyzw", 71, 50, 0),
            ("tbuffer_load_format_d16_xyz", 69, 52, 0),
            ("tbuffer_load_format_d16_x", 13, 54, 6),
        ];
        let mut noise = Noise(0x0BAD_CAFE);
        let memory: Vec<u32> = (0..SIZE / 4).map(|_| noise.next()).collect();
        let mut words = vec![
            vop2("v_lshlrev_b32", 1, inline(4), v(0)),
            vop2("v_lshlrev_b32", 2, inline(2), v(0)),
        ];
        for register in 50..55 {
            words.extend([vop1("v_mov_b32", register, LITERAL), KEPT]);
        }
        for &(name, id, register, offset) in &loads {
            words.extend(typed_buffer(name, id, OFFEN, 1, register, 4, offset));
        }
        words.push(sopp("s_waitcnt", 0));
        let registers: Vec<u32> = loads
            .iter()
            .flat_map(|&(name, _, first, _)| first..first + registers_of(name))
            .collect();
        for (at, &register) in (0..).zip(&registers) {
            words.extend([vop2("v_add_nc_u32", 3, LITERAL, v(2)), at * 256]);
            words.extend(global("global_store_dword", 3, register, 0, 0, 0, false));
        }
        words.push(sopp("s_endpgm", 0));
        let user = [
            BASE + OUT,
            0,
            0,
            0,
            BASE + DATA,
            1 << 16,
            u32::MAX,
            0x1101_4FAC,
        ];
        let Some(after) = execute(&words, &user, &memory) else {
            return;
        };
        for lane in 0..LANES {
            let expected: Vec<(u32, bool)> = loads
                .iter()
                .flat_map(|&load| named_results(load, &memory, DATA + lane * 16))
                .collect();
            for ((at, &register), &(value, lenient)) in (0..).zip(&registers).zip(&expected) {
                let actual = after[((OUT + at * 256 + lane * 4) / 4) as usize];
                assert!(
                    actual == value || (lenient && is_nan(actual)),
                    "v{register} lane {lane}: {actual:#010x}, not {value:#010x}"
                );
            }
        }
    }

    /// Writes the `bytes`-byte `element` at byte `at` of `memory`.
    fn put_element(memory: &mut [u32], at: u32, bytes: u32, element: u128) {
        for byte in 0..bytes {
            let place = at + byte;
            let word = &mut memory[(place / 4) as usize];
            let mut parts = word.to_le_bytes();
            parts[(place % 4) as usize] = u8::try_from((element >> (8 * byte)) & 0xFF).unwrap();
            *word = u32::from_le_bytes(parts);
        }
    }

    /// Every code of each normalized width loads through a descriptor as
    /// the float nearest its fraction, by the widths known only as the
    /// program runs.
    #[test]
    fn normalizes_every_code_by_descriptor() {
        let ids = [7, 8, 1, 2, 50, 51, 44, 45, 30, 31, 37, 38];
        let (data, out): (u32, u32) = (0x1000, 0x20_0000);
        let mut noise = Noise(0xC0DE_D00D);
        let mut memory = vec![0; ((out + 0x4_0000 * 12) / 4) as usize];
        let mut expected = Vec::new();
        for (at, &id) in (0..).zip(&ids) {
            let (widths, numeric, bytes) = format(id);
            let codes = 1 << widths[0];
            let records = codes.max(LANES);
            let base = data + at * 0x2_0000;
            let selects = 4;
            let descriptor = [
                BASE + base,
                bytes << 16,
                records,
                selects | id << 12 | 1 << 28,
            ];
            let slot = (at * 4) as usize;
            memory[slot..slot + 4].copy_from_slice(&descriptor);
            for index in 0..records {
                let code = index % codes;
                let element = u128::from(noise.next() & !ones(widths[0]) | code);
                put_element(&mut memory, base + index * bytes, bytes, element);
                expected.push((at, index, decoded(code, widths[0], numeric)));
            }
        }
        let mut words = vec![
            sop1("s_mov_b32", 12, inline(0)),
            sop1("s_mov_b32", 13, inline(0)),
        ];
        let outer = words.len();
        words.extend(smem("s_load_dwordx4", 8, 0, 12, 0));
        words.extend([sopp("s_waitcnt", 0), sop1("s_mov_b32", 14, inline(0))]);
        let inner = words.len();
        words.push(vop2("v_add_nc_u32", 2, 14, v(0)));
        words.extend(typed_buffer("buffer_load_format_x", 0, IDXEN, 2, 4, 8, 0));
        words.extend([
            sopp("s_waitcnt", 0),
            vop2("v_lshlrev_b32", 3, inline(2), v(2)),
            vop2("v_add_nc_u32", 3, 13, v(3)),
        ]);
        words.extend(global("global_store_dword", 3, 4, 2, 0, 0, false));
        words.extend([
            sop2("s_add_u32", 14, 14, inline(64)),
            sopc("s_cmp_lt_u32", 14, 10),
        ]);
        words.push(branch_back(words.len() - inner));
        words.push(sop2("s_add_u32", 12, 12, inline(16)));
        words.extend([sop2("s_add_u32", 13, 13, LITERAL), 0x4_0000]);
        words.extend([sopc("s_cmp_lt_u32", 12, LITERAL), 16 * 12]);
        words.push(branch_back(words.len() - outer));
        words.push(sopp("s_endpgm", 0));
        let Some(after) = execute(&words, &[BASE, 0, BASE + out, 0], &memory) else {
            return;
        };
        for (at, index, value) in expected {
            let actual = after[((out + at * 0x4_0000 + index * 4) / 4) as usize];
            assert_eq!(actual, value, "format {} code {index}", ids[at as usize]);
        }
    }

    /// Every code of each normalized width loads through the formats the
    /// game names as the float nearest its fraction, by widths known as the
    /// program is translated.
    #[test]
    fn normalizes_every_code_named() {
        let cases: [(u32, &str, u32); 5] = [
            (24, "tbuffer_load_format_xy", 0x1_0000),
            (50, "tbuffer_load_format_xyzw", 1024),
            (51, "tbuffer_load_format_xyzw", 1024),
            (56, "tbuffer_load_format_xyzw", 256),
            (57, "tbuffer_load_format_xyzw", 256),
        ];
        let (data, out): (u32, u32) = (0x1000, 0x10_0000);
        for (id, name, count) in cases {
            let (widths, numeric, _) = format(id);
            let mut memory = vec![0; ((out + 0x10_0000) / 4) as usize];
            let codes: Vec<[u32; 4]> = (0..count)
                .map(|index| {
                    [index, index * 7 + 3, !index, index * 3]
                        .iter()
                        .zip(widths)
                        .map(|(&code, width)| code & ones(width))
                        .collect::<Vec<u32>>()
                        .try_into()
                        .unwrap()
                })
                .collect();
            for (index, channels) in (0..).zip(&codes) {
                let element = (0..4).fold(0_u128, |element, channel| {
                    let offset: u32 = widths[..channel].iter().sum();
                    element | u128::from(channels[channel]) << offset
                });
                put_element(&mut memory, data + index * 4, 4, element);
            }
            let mut words = vec![sop1("s_mov_b32", 14, inline(0))];
            let start = words.len();
            words.extend([
                vop2("v_add_nc_u32", 2, 14, v(0)),
                vop2("v_lshlrev_b32", 3, inline(2), v(2)),
            ]);
            words.extend(typed_buffer(name, id, OFFEN, 3, 4, 4, 0));
            words.push(sopp("s_waitcnt", 0));
            for channel in 0..4 {
                words.extend([vop2("v_add_nc_u32", 8, LITERAL, v(3)), channel * 0x4_0000]);
                words.extend(global("global_store_dword", 8, 4 + channel, 0, 0, 0, false));
            }
            words.extend([sop2("s_add_u32", 14, 14, inline(64))]);
            words.extend([sopc("s_cmp_lt_u32", 14, LITERAL), count]);
            words.push(branch_back(words.len() - start));
            words.push(sopp("s_endpgm", 0));
            let user = [
                BASE + out,
                0,
                0,
                0,
                BASE + data,
                1 << 16,
                u32::MAX,
                0x1101_4FAC,
            ];
            let Some(after) = execute(&words, &user, &memory) else {
                return;
            };
            for (index, channels) in (0..).zip(&codes) {
                for channel in 0..channels_of(name) {
                    let width = widths[channel as usize];
                    let value = decoded(channels[channel as usize], width, numeric);
                    let actual = after[((out + channel * 0x4_0000 + index * 4) / 4) as usize];
                    assert_eq!(actual, value, "format {id} code {index} channel {channel}");
                }
            }
        }
    }

    /// The 16-bit loads give 16-bit floats and clamped integers, two to a
    /// register, keeping the half of a register no channel goes to.
    #[test]
    fn loads_halves() {
        let ids = [
            13, 11, 12, 71, 69, 70, 65, 66, 56, 60, 61, 57, 58, 59, 22, 20, 21, 77, 75, 76, 36, 50,
            51, 7, 8, 1,
        ];
        let mut cases: Vec<Case> = ids.into_iter().map(Case::plain).collect();
        cases.extend([
            Case::plain(13).selecting(0x204),
            Case::plain(11).selecting(0x204),
            Case::plain(0).selecting(0x249),
            Case::plain(56).ranged(1, 30, 4),
        ]);
        let mut noise = Noise(0xFACE_FEED);
        let memory = memory_for(&cases, &mut noise);
        let mut body = Vec::new();
        for register in 4..11 {
            body.extend([vop1("v_mov_b32", register, LITERAL), KEPT]);
        }
        let opcodes = [
            ("buffer_load_format_d16_xyzw", 4),
            ("buffer_load_format_d16_xyz", 6),
            ("buffer_load_format_d16_xy", 8),
            ("buffer_load_format_d16_x", 9),
            ("buffer_load_format_d16_hi_x", 10),
        ];
        for (name, register) in opcodes {
            body.extend(typed_buffer(name, 0, IDXEN, 0, register, 8, 0));
        }
        body.extend([sopp("s_waitcnt", 0), vop2("v_add_nc_u32", 3, 13, v(1))]);
        body.extend(store_results(4, 7));
        let prologue = [vop2("v_lshlrev_b32", 1, inline(2), v(0))];
        let words = over_descriptors(&prologue, &body, cases.len(), 2048);
        let Some(after) = execute(&words, &TABLE_USER, &memory) else {
            return;
        };
        for (at, case) in (0..).zip(&cases) {
            let bytes = format(case.format).2;
            for lane in 0..LANES {
                let element = element_at(&memory, DATA + at * 1024 + lane * case.stride, bytes);
                let inside = case.inside(lane, bytes);
                let [x, y, z, w] = [0, 1, 2, 3].map(|channel| {
                    let select = (case.selects >> (3 * channel)) & 7;
                    loaded(case.format, element, select, inside, true)
                });
                let high = KEPT & 0xFFFF_0000;
                let expected = [
                    x | y << 16,
                    z | w << 16,
                    x | y << 16,
                    z | high,
                    x | y << 16,
                    x | high,
                    x << 16 | (KEPT & 0xFFFF),
                ];
                for (register, value) in (0..).zip(expected) {
                    let actual =
                        after[((OUT + at * 2048 + register * 256 + lane * 4) / 4) as usize];
                    assert_eq!(actual, value, "{case:?} lane {lane} result {register}");
                }
            }
        }
    }

    /// The values store tests write, per lane: edge values, values by the
    /// rounding boundaries of normalized codes, and noise.
    fn store_inputs(noise: &mut Noise) -> Vec<[u32; 4]> {
        const PATTERNS: [u32; 48] = [
            0x0000_0000,
            0x8000_0000,
            0x3F80_0000,
            0xBF80_0000,
            0x3F00_0000,
            0xBF00_0000,
            0x4000_0000,
            0xC000_0000,
            0x3F7F_FFFF,
            0x3EFF_FFFF,
            0x477F_E000,
            0x477F_F000,
            0x4780_0000,
            0x4E6E_6B28,
            0xCE6E_6B28,
            0x3380_0000,
            0x3300_0000,
            0x387F_C000,
            0x3880_0000,
            0x0000_0001,
            0x007F_FFFF,
            0x7F80_0000,
            0xFF80_0000,
            0x7FC0_0000,
            0x7F80_0001,
            0xFFC0_0123,
            0x3B00_8081,
            0x3C00_8081,
            1,
            255,
            256,
            0xFFFF,
            0x1_0000,
            0x7FFF,
            0x8000,
            0xFFFF_8000,
            0xFFFF_7FFF,
            0xFFFF_FFFF,
            0x7FFF_FFFF,
            127,
            128,
            0xFFFF_FF80,
            0xFFFF_FF7F,
            1023,
            1024,
            0xFFFF_FE00,
            3,
            0xFFFF_FFFE,
        ];
        let mut boundaries = Vec::new();
        for largest in [255, 1023, 65535, 127] {
            for code in [0, 1, largest / 2, largest - 1] {
                let middle = quotient(2 * code + 1, 2 * largest);
                boundaries.extend([middle - 1, middle, middle + 1]);
            }
        }
        let negated: Vec<u32> = boundaries[..16]
            .iter()
            .map(|bits| bits | 0x8000_0000)
            .collect();
        boundaries.extend(negated);
        (0..LANES as usize)
            .map(|lane| {
                [0, 1, 2, 3].map(|register| match lane {
                    0..32 => PATTERNS[(lane * 4 + register * 5) % PATTERNS.len()],
                    32..48 => boundaries[(lane - 32) * 4 + register],
                    _ if (lane + register) % 2 == 0 => {
                        let bits = noise.next();
                        bits & 0x807F_FFFF | (118 + bits % 12) << 23
                    }
                    _ => noise.next(),
                })
            })
            .collect()
    }

    /// The data a store `name` takes from registers `registers`, per result
    /// channel.
    fn store_data(name: &str, registers: [u32; 4]) -> [u32; 4] {
        let channels = channels_of(name);
        [0, 1, 2, 3].map(|channel| {
            if channel >= channels {
                0
            } else if name.contains("d16_hi") {
                registers[0] >> 16
            } else if name.contains("d16") {
                (registers[(channel / 2) as usize] >> (16 * (channel % 2))) & 0xFFFF
            } else {
                registers[channel as usize]
            }
        })
    }

    /// The element a store `name` of data `data` writes through `case`, and
    /// which of its channels may hold any NaN.
    fn stored(name: &str, case: &Case, data: [u32; 4]) -> (u128, [bool; 4]) {
        let (widths, numeric, _) = format(case.format);
        let short = name.contains("d16");
        let mut lenient = [false; 4];
        let mut element = 0;
        let mut offset = 0;
        for (channel, &width) in (0_u32..).zip(&widths) {
            if width == 0 {
                continue;
            }
            let source = (0_u32..4)
                .zip(data)
                .find(|&(result, _)| (case.selects >> (3 * result)) & 7 == 4 + channel)
                .map_or(0, |(_, value)| value);
            let code = encoded(source, width, numeric, short);
            let widened = short && numeric == FLOAT && width != 16;
            lenient[channel as usize] = widened && is_any_nan(code, width);
            element |= u128::from(code) << offset;
            offset += width;
        }
        (element, lenient)
    }

    /// Stores `name` of each of `cases` write each lane's element as the
    /// console encodes it, and nothing else.
    fn check_stores(name: &str, cases: &[Case], seed: u32) {
        let mut noise = Noise(seed);
        let mut memory = memory_for(cases, &mut noise);
        let inputs = store_inputs(&mut noise);
        for (lane, registers) in (0..).zip(&inputs) {
            let slot = ((OUT + lane * 16) / 4) as usize;
            memory[slot..slot + 4].copy_from_slice(registers);
        }
        let prologue = [
            &[vop2("v_lshlrev_b32", 1, inline(4), v(0))][..],
            &global("global_load_dword", 1, 0, 2, 4, 0, false),
            &global("global_load_dword", 1, 0, 2, 5, 4, false),
            &global("global_load_dword", 1, 0, 2, 6, 8, false),
            &global("global_load_dword", 1, 0, 2, 7, 12, false),
            &[sopp("s_waitcnt", 0)],
        ]
        .concat();
        let body = typed_buffer(name, 0, IDXEN, 0, 4, 8, 0);
        let words = over_descriptors(&prologue, &body, cases.len(), 1024);
        let Some(after) = execute(&words, &TABLE_USER, &memory) else {
            return;
        };
        let mut expected = memory.clone();
        for (at, case) in (0..).zip(cases) {
            let (widths, _, bytes) = format(case.format);
            for (lane, &registers) in (0..).zip(&inputs) {
                if !case.inside(lane, bytes) {
                    continue;
                }
                let (mut element, lenient) = stored(name, case, store_data(name, registers));
                let place = DATA + at * 1024 + lane * case.stride;
                let written = element_at(&after, place, bytes);
                for (channel, &loose) in lenient.iter().enumerate() {
                    let offset: u32 = widths[..channel].iter().sum();
                    let mask = u128::from(ones(widths[channel])) << offset;
                    let code = u32::try_from((written & mask) >> offset).unwrap();
                    if loose && is_any_nan(code, widths[channel]) {
                        element = element & !mask | written & mask;
                    }
                }
                put_element(&mut expected, place, bytes, element);
            }
        }
        for (at, case) in (0..).zip(cases) {
            let start = ((DATA + at * 1024) / 4) as usize;
            for word in start..start + 256 {
                assert_eq!(
                    after[word],
                    expected[word],
                    "{name} {case:?} at byte {:#x}",
                    word * 4 - start * 4
                );
            }
        }
    }

    /// Every format stores as the console encodes it: rounded, clamped and
    /// narrowed, the element's bytes and no others; formats that are none
    /// write nothing.
    #[test]
    fn stores_every_format() {
        let cases: Vec<Case> = (0..80).map(Case::plain).collect();
        check_stores("buffer_store_format_xyzw", &cases, 0x5EED_0001);
    }

    /// Stores route the data to the format's channels by the selects, the
    /// lowest result channel winning, zero where none goes; elements out of
    /// range are not written.
    #[test]
    fn stores_through_selects_and_ranges() {
        let selects = [0x204, 0x22C, 0xF2E, 0x800, 0xAD7, 0x924, 0x249, 0];
        let mut cases: Vec<Case> = [56, 60, 71, 77, 1, 36]
            .into_iter()
            .flat_map(|id| selects.map(|select| Case::plain(id).selecting(select)))
            .collect();
        cases.extend([
            Case::plain(56).ranged(0, 40, 4),
            Case::plain(1).ranged(1, 37, 1),
            Case::plain(74).ranged(3, 100, 12),
            Case::plain(13).ranged(3, 37, 2),
            Case::plain(13).ranged(2, 0, 2),
            Case::plain(60).ranged(2, 5, 4),
        ]);
        check_stores("buffer_store_format_xyzw", &cases, 0x5EED_0002);
    }

    /// The 16-bit stores take two values from each register, or the high
    /// half of one, as 16-bit floats or integers.
    #[test]
    fn stores_halves() {
        let cases: Vec<Case> = [
            13, 11, 12, 71, 69, 70, 65, 66, 56, 60, 61, 57, 58, 22, 20, 21, 77, 75, 76, 36, 50, 51,
            7, 8, 1, 2, 5, 6, 23, 24, 27, 28, 29,
        ]
        .into_iter()
        .map(Case::plain)
        .collect();
        for (seed, name) in (3..).zip([
            "buffer_store_format_d16_xyzw",
            "buffer_store_format_d16_xyz",
            "buffer_store_format_d16_x",
            "buffer_store_format_d16_hi_x",
        ]) {
            check_stores(name, &cases, 0x5EED_0000 | seed);
        }
    }

    /// Stores of fewer channels write zero to the rest.
    #[test]
    fn stores_fewer_channels() {
        let cases: Vec<Case> = [56, 71, 77, 22, 36, 13, 60, 50]
            .into_iter()
            .map(Case::plain)
            .collect();
        for (seed, name) in (7..).zip([
            "buffer_store_format_x",
            "buffer_store_format_xy",
            "buffer_store_format_xyz",
        ]) {
            check_stores(name, &cases, 0x5EED_0000 | seed);
        }
    }

    /// The typed encoding stores by the format it names, at byte offsets,
    /// lanes sharing dwords for elements smaller than one.
    #[test]
    fn stores_named_formats() {
        let stores: [Named; 11] = [
            ("tbuffer_store_format_xyzw", 56, 4, 0),
            ("tbuffer_store_format_xyzw", 50, 4, 0),
            ("tbuffer_store_format_xyzw", 77, 4, 0),
            ("tbuffer_store_format_xyzw", 71, 4, 0),
            ("tbuffer_store_format_xyz", 36, 4, 0),
            ("tbuffer_store_format_xy", 24, 4, 0),
            ("tbuffer_store_format_x", 13, 4, 0),
            ("tbuffer_store_format_x", 1, 4, 0),
            ("tbuffer_store_format_xyzw", 75, 4, 0),
            ("tbuffer_store_format_d16_xyzw", 71, 4, 0),
            ("tbuffer_store_format_d16_x", 13, 4, 0),
        ];
        let mut noise = Noise(0x5EED_0010);
        let mut memory: Vec<u32> = (0..SIZE / 4).map(|_| noise.next()).collect();
        let inputs = store_inputs(&mut noise);
        for (lane, registers) in (0..).zip(&inputs) {
            let slot = ((OUT + lane * 16) / 4) as usize;
            memory[slot..slot + 4].copy_from_slice(registers);
        }
        let mut words = [
            &[vop2("v_lshlrev_b32", 1, inline(4), v(0))][..],
            &global("global_load_dword", 1, 0, 0, 4, 0, false),
            &global("global_load_dword", 1, 0, 0, 5, 4, false),
            &global("global_load_dword", 1, 0, 0, 6, 8, false),
            &global("global_load_dword", 1, 0, 0, 7, 12, false),
            &[sopp("s_waitcnt", 0)],
        ]
        .concat();
        for (at, &(name, id, register, _)) in (0..).zip(&stores) {
            let bytes = format(id).2;
            words.extend([vop2("v_mul_u32_u24", 1, LITERAL, v(0)), bytes]);
            words.extend([vop2("v_add_nc_u32", 2, LITERAL, v(1)), at * 1024]);
            words.extend(typed_buffer(name, id, OFFEN, 2, register, 4, 0));
        }
        words.push(sopp("s_endpgm", 0));
        let user = [
            BASE + OUT,
            0,
            0,
            0,
            BASE + DATA,
            1 << 16,
            u32::MAX,
            0x1101_4FAC,
        ];
        let Some(after) = execute(&words, &user, &memory) else {
            return;
        };
        let mut expected = memory.clone();
        for (at, &(name, id, _, _)) in (0..).zip(&stores) {
            let case = Case::plain(id);
            let bytes = format(id).2;
            for (lane, &registers) in (0..).zip(&inputs) {
                let (element, _) = stored(name, &case, store_data(name, registers));
                put_element(
                    &mut expected,
                    DATA + at * 1024 + lane * bytes,
                    bytes,
                    element,
                );
            }
        }
        let (start, end) = (DATA / 4, (DATA + 11 * 1024) / 4);
        for word in start..end {
            assert_eq!(
                after[word as usize],
                expected[word as usize],
                "byte {:#x}",
                word * 4 - DATA
            );
        }
    }

    /// The typed encoding's formats and conversions the console leaves
    /// unverified are refused, and its odd opcodes are not taken for loads
    /// to the data share; untyped loads to the data share and loads with
    /// feedback are refused.
    #[test]
    fn refuses_what_the_console_leaves_open() {
        let refusal = |words: &[u32]| {
            let words = [words, &[sopp("s_endpgm", 0)]].concat();
            translate(&compute(&words, false, 32, 0), &Signatures::default()).err()
        };
        let named = |name, id| typed_buffer(name, id, OFFEN, 1, 4, 4, 0);
        for (name, id) in [
            ("tbuffer_load_format_x", 0),
            ("tbuffer_load_format_x", 30),
            ("tbuffer_load_format_x", 47),
            ("tbuffer_load_format_x", 78),
            ("tbuffer_store_format_x", 58),
            ("tbuffer_store_format_xyzw", 60),
            ("tbuffer_store_format_d16_x", 5),
            ("tbuffer_load_format_d16_x", 56),
            ("tbuffer_load_format_d16_x", 22),
            ("tbuffer_load_format_d16_x", 20),
        ] {
            assert!(
                matches!(refusal(&named(name, id)), Some(Refusal::Feature(_))),
                "{name} format {id}"
            );
        }
        for (name, id) in [
            ("tbuffer_load_format_xy", 24),
            ("tbuffer_load_format_xyzw", 69),
            ("tbuffer_store_format_xyzw", 75),
            ("tbuffer_store_format_d16_xyzw", 69),
            ("tbuffer_load_format_d16_xyzw", 71),
            ("tbuffer_load_format_d16_x", 11),
            ("tbuffer_store_format_xyzw", 56),
        ] {
            assert_eq!(refusal(&named(name, id)), None, "{name} format {id}");
        }
        let mut to_share = typed_buffer("buffer_load_format_x", 0, IDXEN, 0, 4, 8, 0);
        to_share[0] |= 1 << 16;
        assert!(matches!(refusal(&to_share), Some(Refusal::Feature(_))));
        let mut feedback = named("tbuffer_load_format_xy", 24);
        feedback[1] |= 1 << 23;
        assert!(matches!(refusal(&feedback), Some(Refusal::Feature(_))));
    }

    /// Untyped accesses through a descriptor of no format neither read nor
    /// write; a buffer checked only for being empty is all in or all out;
    /// raw buffers count the scalar offset against their size.
    #[test]
    fn untyped_access_needs_a_format() {
        let cases = [
            (20, 3, 256),
            (20, 3, 1024),
            (0, 3, 1024),
            (20, 2, 0),
            (20, 2, 5),
            (20, 3, 100),
            (20, 1, 1),
            (0, 1, 1),
        ]
        .map(|(id, check, records)| Case::plain(id).ranged(check, records, 0));
        let mut noise = Noise(0x0F0F_0F0F);
        let memory = memory_for(&cases, &mut noise);
        let mut shifted = mubuf("buffer_load_dword", 2, 5, 8, false);
        shifted[1] = shifted[1] & 0x00FF_FFFF | 14 << 24;
        let mut store = mubuf("buffer_store_dword", 2, 6, 8, false);
        store[0] |= 512;
        let body = [
            &mubuf("buffer_load_dword", 2, 4, 8, false)[..],
            &shifted,
            &store,
            &[sopp("s_waitcnt", 0), vop2("v_add_nc_u32", 3, 13, v(2))],
            &store_results(4, 2),
        ]
        .concat();
        let prologue = [
            vop2("v_lshlrev_b32", 2, inline(2), v(0)),
            vop2("v_add_nc_u32", 6, LITERAL, v(0)),
            0x100,
            sop1("s_mov_b32", 14, inline(8)),
        ];
        let words = over_descriptors(&prologue, &body, cases.len(), 1024);
        let Some(after) = execute(&words, &TABLE_USER, &memory) else {
            return;
        };
        for (at, case) in (0..).zip(&cases) {
            let inside = |reach: u32| {
                case.format != 0
                    && match case.check {
                        1 => case.records > 0,
                        2 => case.records != 0,
                        _ => reach <= case.records,
                    }
            };
            let base = DATA + at * 1024;
            for lane in 0..LANES {
                let plain = if inside(lane * 4 + 4) {
                    memory[((base + lane * 4) / 4) as usize]
                } else {
                    0
                };
                let further = if inside(lane * 4 + 12) {
                    memory[((base + lane * 4 + 8) / 4) as usize]
                } else {
                    0
                };
                let results = [plain, further];
                for (result, value) in (0..).zip(results) {
                    let actual = after[((OUT + at * 1024 + result * 256 + lane * 4) / 4) as usize];
                    assert_eq!(actual, value, "{case:?} lane {lane} load {result}");
                }
                let slot = ((base + 512 + lane * 4) / 4) as usize;
                let value = if inside(512 + lane * 4 + 4) {
                    lane + 0x100
                } else {
                    memory[slot]
                };
                assert_eq!(after[slot], value, "{case:?} lane {lane} store");
            }
        }
    }
}
