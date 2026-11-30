//! Global and buffer accesses of bytes and 16-bit values.
//!
//! A load reads the dword holding the value, and the next one where a
//! 16-bit value straddles two, then puts the value in its register zero or
//! sign extended, or for the `d16` forms in one half of it, extended to 16
//! bits, the other half kept. A store merges the value into its dwords by
//! compare-and-swap, so bytes other lanes write in the same dwords stay as
//! they write them. A buffer access its buffer's range check drops loads
//! zero and stores nothing.

use super::{Refusal, Translator};
use crate::dxil::{Binary, Cast, Predicate, Value};
use crate::isa::{Instruction, byte};

/// Where the value of an access sits in its register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The whole register, extended to 32 bits.
    Whole,
    /// The low 16 bits.
    Low,
    /// The high 16 bits.
    High,
}

/// An access of a byte or a 16-bit value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Narrow {
    /// The bits moved: 8 or 16.
    width: u32,
    /// Whether a load sign extends the value.
    signed: bool,
    /// Whether it stores rather than loads.
    store: bool,
    /// Where the value sits in the register.
    part: Part,
}

impl Narrow {
    /// The access the global or buffer opcode `name` makes; `None` for
    /// others.
    fn of(name: &str) -> Option<Self> {
        let access = |width, signed, store, part| Self {
            width,
            signed,
            store,
            part,
        };
        let stem = name
            .strip_prefix("global_")
            .or_else(|| name.strip_prefix("buffer_"))?;
        Some(match stem {
            "load_ubyte" => access(8, false, false, Part::Whole),
            "load_sbyte" => access(8, true, false, Part::Whole),
            "load_ushort" => access(16, false, false, Part::Whole),
            "load_sshort" => access(16, true, false, Part::Whole),
            "load_ubyte_d16" => access(8, false, false, Part::Low),
            "load_ubyte_d16_hi" => access(8, false, false, Part::High),
            "load_sbyte_d16" => access(8, true, false, Part::Low),
            "load_sbyte_d16_hi" => access(8, true, false, Part::High),
            "load_short_d16" => access(16, false, false, Part::Low),
            "load_short_d16_hi" => access(16, false, false, Part::High),
            "store_byte" => access(8, false, true, Part::Low),
            "store_byte_d16_hi" => access(8, false, true, Part::High),
            "store_short" => access(16, false, true, Part::Low),
            "store_short_d16_hi" => access(16, false, true, Part::High),
            _ => return None,
        })
    }

    /// The mask of the bits moved.
    const fn mask(self) -> u32 {
        (1 << self.width) - 1
    }
}

impl Translator<'_> {
    /// Lowers a global access of a byte or a 16-bit value; whether `name`
    /// is one.
    pub(super) fn narrow_global(&mut self, instruction: &Instruction, name: &str) -> bool {
        let Some(access) = Narrow::of(name) else {
            return false;
        };
        let second = instruction.words[1];
        for half in 0..self.halves {
            let address = self.global_address(instruction, half);
            if access.store {
                let value = self.vgpr(byte(second, 8, 8), half);
                let active = self.active(half);
                self.write_narrow(address, value, access, active);
            } else {
                let value = self.read_narrow(address, access);
                self.put_narrow(byte(second, 24, 8), half, access, value);
            }
        }
        true
    }

    /// Lowers a buffer access of a byte or a 16-bit value; whether `name`
    /// is one. Its data register is the one it loads into or stores.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a buffer access Ravana does not carry out.
    pub(super) fn narrow_buffer(
        &mut self,
        instruction: &Instruction,
        name: &str,
    ) -> Result<bool, Refusal> {
        let Some(access) = Narrow::of(name) else {
            return Ok(false);
        };
        let data = byte(instruction.words[1], 8, 8);
        for half in 0..self.halves {
            let place = self.buffer_place(instruction, half)?;
            let size = self.int(access.width / 8);
            let beyond = self.out_of_range(&place, size);
            let unbound = self.unbound(&place.descriptor);
            let outside = self.binary(Binary::Or, beyond, unbound);
            if access.store {
                let value = self.vgpr(data, half);
                let active = self.active(half);
                let yes = self.module.bool(true);
                let inside = self.binary(Binary::Xor, outside, yes);
                let condition = self.binary(Binary::And, active, inside);
                self.write_narrow(place.address, value, access, condition);
            } else {
                let value = self.read_narrow(place.address, access);
                let zero = self.int(0);
                let value = self.select(outside, zero, value);
                self.put_narrow(data, half, access, value);
            }
        }
        Ok(true)
    }

    /// The view holding the dword of game address `address`, that dword's
    /// byte offset in it, and the bit shift of the address's byte in it.
    fn dword_of(&mut self, address: Value) -> (Value, Value, Value) {
        let mask = self.long(!3);
        let aligned = self.binary(Binary::And, address, mask);
        let (handle, start) = self.locate(aligned, true);
        let int = self.types.int;
        let low = self.cast(Cast::Trunc, address, int);
        let three = self.int(3);
        let within = self.binary(Binary::And, low, three);
        (handle, start, self.binary(Binary::Shl, within, three))
    }

    /// Whether a 16-bit value at bit shift `shift` of its dword runs into
    /// the next one.
    fn straddles(&mut self, shift: Value) -> Value {
        let last = self.int(24);
        self.compare(Predicate::Eq, shift, last)
    }

    /// The byte or 16-bit value `access` reads at game address `address`,
    /// zero or sign extended to 32 bits.
    fn read_narrow(&mut self, address: Value, access: Narrow) -> Value {
        let (handle, start, shift) = self.dword_of(address);
        let low = self.load_dword(handle, start);
        let mut value = self.binary(Binary::LShr, low, shift);
        if access.width == 16 {
            let four = self.int(4);
            let next = self.binary(Binary::Add, start, four);
            let high = self.load_dword(handle, next);
            let eight = self.int(8);
            let carried = self.binary(Binary::Shl, high, eight);
            let straddles = self.straddles(shift);
            let zero = self.int(0);
            let carried = self.select(straddles, carried, zero);
            value = self.binary(Binary::Or, value, carried);
        }
        let mask = self.int(access.mask());
        value = self.binary(Binary::And, value, mask);
        if access.signed {
            let unused = self.int(32 - access.width);
            let raised = self.binary(Binary::Shl, value, unused);
            value = self.binary(Binary::AShr, raised, unused);
        }
        value
    }

    /// Puts the loaded value `value` in register `destination` of `half`:
    /// whole, or extended to 16 bits in the half `access` names, the other
    /// half kept.
    fn put_narrow(&mut self, destination: u8, half: u8, access: Narrow, value: Value) {
        let result = if access.part == Part::Whole {
            value
        } else {
            let low_mask = self.int(0xFFFF);
            let short = self.binary(Binary::And, value, low_mask);
            let old = self.vgpr(destination, half);
            if access.part == Part::High {
                let sixteen = self.int(16);
                let moved = self.binary(Binary::Shl, short, sixteen);
                let kept = self.binary(Binary::And, old, low_mask);
                self.binary(Binary::Or, moved, kept)
            } else {
                let high_mask = self.int(0xFFFF_0000);
                let kept = self.binary(Binary::And, old, high_mask);
                self.binary(Binary::Or, short, kept)
            }
        };
        self.set_vgpr(destination, half, result);
    }

    /// The dword at byte offset `offset` of view `handle`.
    fn load_dword(&mut self, handle: Value, offset: Value) -> Value {
        let loaded = self.load_dwords(handle, offset, 1);
        loaded.first().copied().unwrap_or_else(|| self.int(0))
    }

    /// Stores the byte or 16-bit value `access` takes from the register
    /// value `value` at game address `address`, in lanes where `condition`
    /// holds.
    fn write_narrow(&mut self, address: Value, value: Value, access: Narrow, condition: Value) {
        let mut value = value;
        if access.part == Part::High {
            let sixteen = self.int(16);
            value = self.binary(Binary::LShr, value, sixteen);
        }
        let ones = self.int(access.mask());
        let value = self.binary(Binary::And, value, ones);
        let (handle, start, shift) = self.dword_of(address);
        let mask = self.binary(Binary::Shl, ones, shift);
        let every = self.int(u32::MAX);
        let keep = self.binary(Binary::Xor, mask, every);
        let bits = self.binary(Binary::Shl, value, shift);
        self.guarded(condition, |translator| {
            translator.merge_dword(handle, start, keep, bits);
        });
        if access.width == 16 {
            let straddles = self.straddles(shift);
            let condition = self.binary(Binary::And, condition, straddles);
            let four = self.int(4);
            let next = self.binary(Binary::Add, start, four);
            let eight = self.int(8);
            let rest = self.binary(Binary::LShr, value, eight);
            let keep = self.int(0xFFFF_FF00);
            self.guarded(condition, |translator| {
                translator.merge_dword(handle, next, keep, rest);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::translate::run::{
        BASE, LITERAL, addresses, compute, global, inline, mubuf, run, sopp, store, stored, v,
        vop1, vop2,
    };

    /// The byte offset of the bytes the loads read.
    const SOURCE: u32 = 4096;

    /// The bytes of the buffers the buffer accesses go through: lanes from
    /// 20 on reach past them.
    const RECORDS: u32 = 61;

    /// The byte offset of the bytes the stores write.
    const TARGET: u32 = 6144;

    /// The value the registers loaded into start with.
    const PRESET: u32 = 0xAAAA_BBBB;

    /// The loads tested, in result slots from 0.
    const LOADS: [&str; 10] = [
        "global_load_ubyte",
        "global_load_sbyte",
        "global_load_ushort",
        "global_load_sshort",
        "global_load_ubyte_d16",
        "global_load_ubyte_d16_hi",
        "global_load_sbyte_d16",
        "global_load_sbyte_d16_hi",
        "global_load_short_d16",
        "global_load_short_d16_hi",
    ];

    /// The stores tested, each into its own 256 bytes of the target.
    const STORES: [&str; 4] = [
        "global_store_byte",
        "global_store_short",
        "global_store_byte_d16_hi",
        "global_store_short_d16_hi",
    ];

    /// Source byte `at`.
    fn source(at: usize) -> u8 {
        u8::try_from((at * 37 + 11) & 0xFF).unwrap()
    }

    /// The value lane `lane` stores: its index times `0x0103_0507` by a
    /// 24-bit multiply, plus `0x89AB_CDEF`.
    fn stored_value(lane: usize) -> u32 {
        u32::try_from(lane)
            .unwrap()
            .wrapping_mul(0x03_0507)
            .wrapping_add(0x89AB_CDEF)
    }

    /// The 16-bit value at source byte `at`, little-endian.
    fn short(at: usize) -> u32 {
        u32::from(source(at)) | u32::from(source(at + 1)) << 8
    }

    /// What load `name` leaves in a register preset to [`PRESET`] when
    /// lane `lane` reads at byte `3 * lane`.
    fn loaded(name: &str, lane: usize) -> u32 {
        let at = 3 * lane;
        let byte = u32::from(source(at));
        let signed_byte = u32::from(source(at)).wrapping_sub(u32::from(source(at) >> 7) << 8);
        let signed_short = short(at).wrapping_sub((short(at) >> 15) << 16);
        let low = |value: u32| PRESET & 0xFFFF_0000 | value & 0xFFFF;
        let high = |value: u32| PRESET & 0xFFFF | value << 16;
        match name {
            "global_load_ubyte" => byte,
            "global_load_sbyte" => signed_byte,
            "global_load_ushort" => short(at),
            "global_load_sshort" => signed_short,
            "global_load_ubyte_d16" => low(byte),
            "global_load_ubyte_d16_hi" => high(byte),
            "global_load_sbyte_d16" => low(signed_byte),
            "global_load_sbyte_d16_hi" => high(signed_byte & 0xFFFF),
            "global_load_short_d16" => low(short(at)),
            _ => high(short(at)),
        }
    }

    /// Loads of bytes and 16-bit values at every alignment, straddling
    /// dwords too, extend or fill a register half as the console does;
    /// stores change only their own bytes, though lanes share dwords.
    #[test]
    fn moves_bytes_and_shorts() {
        for wave64 in [false, true] {
            let lanes: usize = if wave64 { 64 } else { 32 };
            let mut words = addresses().to_vec();
            words.extend([
                vop2("v_mul_u32_u24", 5, inline(3), v(0)),
                vop2("v_mul_u32_u24", 20, LITERAL, v(0)),
                0x0103_0507,
                vop2("v_add_nc_u32", 20, LITERAL, v(20)),
                0x89AB_CDEF,
            ]);
            for (register, name) in (10..).zip(LOADS) {
                words.extend([vop1("v_mov_b32", register, LITERAL), PRESET]);
                words.extend(global(name, 5, 0, 2, register, 0, false));
            }
            words.push(sopp("s_waitcnt", 0));
            for (slot, register) in (0..).zip(10..20) {
                words.extend(store(register, slot));
            }
            for (offset, name) in (0..).zip(STORES) {
                words.extend(global(name, 5, 20, 4, 0, 256 * offset, false));
            }
            words.push(sopp("s_endpgm", 0));
            let mut memory = vec![0_u32; 2048];
            for (at, word) in memory.iter_mut().enumerate().skip(1024).take(64) {
                let first = 4 * (at - 1024);
                *word = u32::from_le_bytes([0, 1, 2, 3].map(|byte| source(first + byte)));
            }
            for word in memory.iter_mut().skip(1536).take(256) {
                *word = u32::MAX;
            }
            let user = [BASE, 0, BASE + SOURCE, 0, BASE + TARGET, 0];
            let threads = u32::try_from(lanes).unwrap();
            let Some(result) = run(&compute(&words, wave64, threads, 0), 1, &user, &memory) else {
                return;
            };
            for (slot, name) in LOADS.into_iter().enumerate() {
                let expected: Vec<u32> = (0..lanes).map(|lane| loaded(name, lane)).collect();
                assert_eq!(
                    stored(&result, slot, lanes),
                    &expected[..],
                    "{name}, wave of {lanes}"
                );
            }
            let bytes: Vec<u8> = result[1536..1792]
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect();
            for (region, name) in STORES.into_iter().enumerate() {
                let mut expected = vec![0xFF_u8; 256];
                for lane in 0..lanes {
                    let value = stored_value(lane).to_le_bytes();
                    let written: &[u8] = match name {
                        "global_store_byte" => &value[..1],
                        "global_store_short" => &value[..2],
                        "global_store_byte_d16_hi" => &value[2..3],
                        _ => &value[2..4],
                    };
                    expected[3 * lane..3 * lane + written.len()].copy_from_slice(written);
                }
                assert_eq!(
                    &bytes[256 * region..256 * (region + 1)],
                    &expected[..],
                    "{name}, wave of {lanes}"
                );
            }
        }
    }

    /// The descriptor of a raw buffer of [`RECORDS`] bytes at byte `offset`
    /// of the test memory.
    const fn descriptor(offset: u32) -> [u32; 4] {
        [BASE + offset, 0, RECORDS, 3 << 28 | 20 << 12]
    }

    /// The bytes access `name` moves.
    fn size(name: &str) -> usize {
        if name.contains("short") { 2 } else { 1 }
    }

    /// What load `name` leaves in a register preset to [`PRESET`] when its
    /// buffer's range check drops it: zero, in the register's half for the
    /// `d16` forms.
    fn dropped(name: &str) -> u32 {
        if name.ends_with("_d16_hi") {
            PRESET & 0xFFFF
        } else if name.ends_with("_d16") {
            PRESET & 0xFFFF_0000
        } else {
            0
        }
    }

    /// Buffer loads and stores of bytes and 16-bit values move what the
    /// global ones do, at every alignment, while they fit in their buffer;
    /// past its end loads give zero and stores leave memory alone.
    #[test]
    fn moves_bytes_and_shorts_through_buffers() {
        let lanes: usize = 32;
        let mut words = addresses().to_vec();
        words.extend([
            vop2("v_mul_u32_u24", 5, inline(3), v(0)),
            vop2("v_mul_u32_u24", 20, LITERAL, v(0)),
            0x0103_0507,
            vop2("v_add_nc_u32", 20, LITERAL, v(20)),
            0x89AB_CDEF,
        ]);
        for (register, name) in (10..).zip(LOADS) {
            words.extend([vop1("v_mov_b32", register, LITERAL), PRESET]);
            let buffer = name.replace("global_", "buffer_");
            words.extend(mubuf(&buffer, 5, register, 4, false));
        }
        words.push(sopp("s_waitcnt", 0));
        for (slot, register) in (0..).zip(10..20) {
            words.extend(store(register, slot));
        }
        for (first, name) in (8..).step_by(4).zip(STORES) {
            let buffer = name.replace("global_", "buffer_");
            words.extend(mubuf(&buffer, 5, 20, first, false));
        }
        words.push(sopp("s_endpgm", 0));
        let mut memory = vec![0_u32; 2048];
        for (at, word) in memory.iter_mut().enumerate().skip(1024).take(64) {
            let first = 4 * (at - 1024);
            *word = u32::from_le_bytes([0, 1, 2, 3].map(|byte| source(first + byte)));
        }
        for word in memory.iter_mut().skip(1536).take(256) {
            *word = u32::MAX;
        }
        let mut user = vec![BASE, 0, 0, 0];
        user.extend(descriptor(SOURCE));
        for region in 0..4 {
            user.extend(descriptor(TARGET + 256 * region));
        }
        let Some(result) = run(&compute(&words, false, 32, 0), 1, &user, &memory) else {
            return;
        };
        let fits = |name: &str, lane: usize| 3 * lane + size(name) <= RECORDS as usize;
        for (slot, name) in LOADS.into_iter().enumerate() {
            let expected: Vec<u32> = (0..lanes)
                .map(|lane| {
                    if fits(name, lane) {
                        loaded(name, lane)
                    } else {
                        dropped(name)
                    }
                })
                .collect();
            assert_eq!(stored(&result, slot, lanes), &expected[..], "{name}");
        }
        let bytes: Vec<u8> = result[1536..1792]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        for (region, name) in STORES.into_iter().enumerate() {
            let mut expected = vec![0xFF_u8; 256];
            for lane in (0..lanes).filter(|&lane| fits(name, lane)) {
                let value = stored_value(lane).to_le_bytes();
                let written: &[u8] = match name {
                    "global_store_byte" => &value[..1],
                    "global_store_short" => &value[..2],
                    "global_store_byte_d16_hi" => &value[2..3],
                    _ => &value[2..4],
                };
                expected[3 * lane..3 * lane + written.len()].copy_from_slice(written);
            }
            let written = &bytes[256 * region..256 * (region + 1)];
            assert_eq!(written, &expected[..], "{name} through a buffer");
        }
    }
}
