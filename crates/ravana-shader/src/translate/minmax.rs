//! Float minimum and maximum atomics on buffers and global memory, which
//! the PC has no atomic for: the dword is compare-and-swapped for what the
//! console's memory writes over it, as raw bits.
//!
//! What the console writes, as its memory atomics pick: a signalling NaN in
//! the data, else one in memory, quietened; else a NaN loses to a number,
//! and two NaNs give the data; numbers compare as floats with -0 below +0.
//! Denormals are kept and compare as they are: the memory does the atomic,
//! away from the program's float mode.

use super::Translator;
use crate::dxil::{Binary, Predicate, Value};

/// The bits of a float but its sign.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// Positive infinity, the largest magnitude that is not a NaN.
const INFINITY: u32 = 0x7F80_0000;

/// The bit that makes a NaN quiet.
const QUIET: u32 = 0x0040_0000;

impl Translator<'_> {
    /// What a float minimum or, with `max`, maximum writes over the float
    /// bits `memory` with the float bits `data`.
    pub(super) fn float_pick(&mut self, memory: Value, data: Value, max: bool) -> Value {
        let [magnitude, infinity, quiet, zero, sign] =
            [MAGNITUDE, INFINITY, QUIET, 0, 31].map(|value| self.int(value));
        let nan = |translator: &mut Self, value: Value| {
            let bits = translator.binary(Binary::And, value, magnitude);
            translator.compare(Predicate::UGt, bits, infinity)
        };
        let signalling = |translator: &mut Self, value: Value, nan: Value| {
            let bit = translator.binary(Binary::And, value, quiet);
            let clear = translator.compare(Predicate::Eq, bit, zero);
            translator.binary(Binary::And, nan, clear)
        };
        let key = |translator: &mut Self, value: Value| {
            let negative = translator.binary(Binary::AShr, value, sign);
            let flip = translator.binary(Binary::And, negative, magnitude);
            translator.binary(Binary::Xor, value, flip)
        };
        let (data_key, memory_key) = (key(self, data), key(self, memory));
        let order = if max { Predicate::SGt } else { Predicate::SLt };
        let take = self.compare(order, data_key, memory_key);
        let picked = self.select(take, data, memory);
        let (data_nan, memory_nan) = (nan(self, data), nan(self, memory));
        let picked = self.select(memory_nan, data, picked);
        let yes = self.module.bool(true);
        let memory_number = self.binary(Binary::Xor, memory_nan, yes);
        let only_data = self.binary(Binary::And, data_nan, memory_number);
        let picked = self.select(only_data, memory, picked);
        let memory_signals = signalling(self, memory, memory_nan);
        let quiet_memory = self.binary(Binary::Or, memory, quiet);
        let picked = self.select(memory_signals, quiet_memory, picked);
        let data_signals = signalling(self, data, data_nan);
        let quiet_data = self.binary(Binary::Or, data, quiet);
        self.select(data_signals, quiet_data, picked)
    }
}

#[cfg(test)]
mod tests {
    use crate::translate::run::{
        BASE, SLOT, compute, global, inline, mubuf, run, sopp, store, stored, v, vop1, vop2,
    };

    /// A quiet NaN.
    const QUIET_NAN: u32 = 0x7FC0_0001;

    /// A signalling NaN.
    const SIGNALLING_NAN: u32 = 0x7F80_0005;

    /// Another signalling NaN, negative.
    const SIGNALLING_NEGATIVE: u32 = 0xFF80_0003;

    /// Negative zero.
    const NEGATIVE_ZERO: u32 = 0x8000_0000;

    /// The smallest positive denormal.
    const DENORMAL: u32 = 1;

    /// The pairs of memory and data each lane tests, as float bits.
    const PAIRS: [(u32, u32); 16] = [
        (0x3F80_0000, 0x4000_0000),
        (0x4000_0000, 0x3F80_0000),
        (0xBF80_0000, 0x3F80_0000),
        (0, NEGATIVE_ZERO),
        (NEGATIVE_ZERO, 0),
        (QUIET_NAN, 0x3F80_0000),
        (0x3F80_0000, QUIET_NAN),
        (QUIET_NAN, 0xFFC0_0002),
        (SIGNALLING_NAN, 0x3F80_0000),
        (0x3F80_0000, SIGNALLING_NAN),
        (SIGNALLING_NAN, SIGNALLING_NEGATIVE),
        (QUIET_NAN, SIGNALLING_NEGATIVE),
        (DENORMAL, 0),
        (0, DENORMAL),
        (0x8000_0001, NEGATIVE_ZERO),
        (0x7F80_0000, 0xFF80_0000),
    ];

    /// The float bits `bits` as a float, NaNs and signed zeros ordered as
    /// the console's memory orders them: the key of a total order.
    fn key(bits: u32) -> i32 {
        let flip = if bits >> 31 == 1 { 0x7FFF_FFFF } else { 0 };
        (bits ^ flip).cast_signed()
    }

    /// Whether `bits` is a NaN.
    const fn nan(bits: u32) -> bool {
        bits & 0x7FFF_FFFF > 0x7F80_0000
    }

    /// Whether `bits` is a signalling NaN.
    const fn signalling(bits: u32) -> bool {
        nan(bits) && bits & 0x0040_0000 == 0
    }

    /// What the console's float minimum or, with `max`, maximum writes
    /// over `memory` with `data`.
    fn picked(memory: u32, data: u32, max: bool) -> u32 {
        if signalling(data) {
            return data | 0x0040_0000;
        }
        if signalling(memory) {
            return memory | 0x0040_0000;
        }
        match (nan(memory), nan(data)) {
            (true, _) => data,
            (false, true) => memory,
            _ => {
                let take = if max {
                    key(data) > key(memory)
                } else {
                    key(data) < key(memory)
                };
                if take { data } else { memory }
            }
        }
    }

    /// The pair lane `lane` tests.
    fn pair(lane: usize) -> (u32, u32) {
        PAIRS[lane % PAIRS.len()]
    }

    /// Global and buffer float minimum and maximum atomics leave what the
    /// console's memory writes, NaNs, signed zeros and denormals included,
    /// and give back the old bits when asked; a buffer's range check drops
    /// lanes outside it.
    #[test]
    fn picks_floats_as_the_console() {
        let wait = sopp("s_waitcnt", 0);
        for (name, max) in [("global_atomic_fmin", false), ("global_atomic_fmax", true)] {
            let buffer = name.replace("global_", "buffer_");
            let mut words = vec![vop2("v_lshlrev_b32", 3, inline(2), v(0))];
            words.extend(global("global_load_dword", 3, 0, 0, 1, 512, false));
            words.push(wait);
            words.extend(global(name, 3, 1, 0, 2, 0, true));
            words.extend(global(name, 3, 1, 0, 0, 256, false));
            words.extend(mubuf(&buffer, 3, 1, 4, true));
            words.push(wait);
            words.extend(store(2, 3));
            words.extend(store(1, 6));
            words.push(sopp("s_endpgm", 0));
            let mut memory = vec![0_u32; 16 * SLOT];
            for lane in 0..32 {
                let (old, data) = pair(lane);
                memory[lane] = old;
                memory[SLOT + lane] = old;
                memory[2 * SLOT + lane] = data;
                memory[5 * SLOT + lane] = old;
            }
            let descriptor = [BASE + 5 * 256, 0, 64, 3 << 28 | 20 << 12];
            let user = [
                BASE,
                0,
                0,
                0,
                descriptor[0],
                descriptor[1],
                descriptor[2],
                descriptor[3],
            ];
            let Some(result) = run(&compute(&words, false, 32, 0), 1, &user, &memory) else {
                return;
            };
            for lane in 0..32 {
                let (old, data) = pair(lane);
                let new = picked(old, data, max);
                let inside = lane < 16;
                let buffered = if inside { new } else { old };
                let returned = if inside { old } else { 0 };
                let what = format!("{name}, lane {lane}: {old:#x} with {data:#x}");
                assert_eq!(result[lane], new, "{what}");
                assert_eq!(result[SLOT + lane], new, "{what}, not returning");
                assert_eq!(stored(&result, 3, 32)[lane], old, "{what}, returned");
                assert_eq!(result[5 * SLOT + lane], buffered, "{what}, buffer");
                assert_eq!(
                    stored(&result, 6, 32)[lane],
                    returned,
                    "{what}, buffer returned"
                );
            }
        }
    }

    /// Every lane of a wave of 64 racing on one dword lands: the maximum of
    /// their data stays, exactly one lane saw the dword as it started, and
    /// every other saw a value some lane wrote.
    #[test]
    fn races_on_one_dword() {
        let mut words = vec![
            vop2("v_lshlrev_b32", 3, inline(2), v(0)),
            vop1("v_cvt_f32_u32", 1, v(0)),
            vop1("v_mov_b32", 5, inline(0)),
        ];
        words.extend(global("global_atomic_fmax", 5, 1, 0, 2, 0, true));
        words.push(sopp("s_waitcnt", 0));
        words.extend(store(2, 2));
        words.push(sopp("s_endpgm", 0));
        let lowest = 0xFF80_0000_u32;
        let memory = vec![lowest; 4 * SLOT];
        let Some(result) = run(&compute(&words, true, 64, 0), 1, &[BASE, 0], &memory) else {
            return;
        };
        assert_eq!(result[0], 63.0_f32.to_bits());
        let returned = stored(&result, 2, 64);
        let firsts = returned.iter().filter(|&&old| old == lowest).count();
        assert_eq!(firsts, 1, "{returned:x?}");
        let written: Vec<u32> = (0..64_u16).map(|lane| f32::from(lane).to_bits()).collect();
        assert!(
            returned
                .iter()
                .all(|old| *old == lowest || written.contains(old)),
            "{returned:x?}"
        );
    }
}
