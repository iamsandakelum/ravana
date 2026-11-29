//! Vector registers named at run time, and swapped.
//!
//! `v_movrels_b32` reads the vector register `M0` past its source and
//! `v_movreld_b32` writes the one `M0` past its destination; the index is a
//! wrapping 32-bit sum, and an index at or past the wave's registers reads
//! `v0` and writes nothing. A wave holds its program's registers rounded up
//! to the allocation's step, 8 registers in a wave of 64 and 16 in one of
//! 32 on RDNA2. `M0` is a scalar, alike in every lane, so a read branches on
//! it once to the register it names, and a write sets each register the
//! index may name where it does.

use super::{Refusal, Translator};
use crate::dxil::{Binary, Block, Predicate, Value};
use crate::isa::{Encoding, Instruction, Op, Ty, bits, byte, half};

/// The scalar register field of `M0`.
const M0: u8 = 124;

/// The most vector registers a wave may have.
const MOST_REGISTERS: u32 = 256;

/// The first source field values of the DPP and SDWA forms.
const EXTRA_FORMS: [u16; 4] = [233, 234, 249, 250];

/// The destination and source fields of a one-source move, in either
/// encoding.
///
/// # Errors
///
/// Returns a [`Refusal`] for the DPP and SDWA forms and for modifiers, which
/// the moves cannot take.
fn move_fields(instruction: &Instruction) -> Result<(u8, u16), Refusal> {
    let [first, second, ..] = instruction.words;
    let (destination, source) = if instruction.encoding == Encoding::Vop3 {
        if bits(first, 8, 8) != 0 || bits(second, 27, 5) != 0 {
            return Err(Refusal::Feature("modifiers on register moves"));
        }
        (byte(first, 0, 8), half(second, 0, 9))
    } else {
        (byte(first, 17, 8), half(first, 0, 9))
    };
    if instruction.encoding != Encoding::Vop3 && EXTRA_FORMS.contains(&source) {
        return Err(Refusal::Feature("register moves in DPP or SDWA form"));
    }
    Ok((destination, source))
}

impl Translator<'_> {
    /// Lowers `v_movrels_b32`, `v_movreld_b32` and `v_swap_b32`; `None` for
    /// other opcodes.
    pub(super) fn lower_relative(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Option<Result<(), Refusal>> {
        Some(match op.name {
            "v_movrels_b32" => self.move_relative_source(instruction),
            "v_movreld_b32" => self.move_relative_destination(instruction),
            "v_swap_b32" => self.swap(instruction),
            _ => return None,
        })
    }

    /// The vector registers a wave of the program holds: its own, rounded
    /// up to the allocation's step.
    fn wave_registers(&self) -> u32 {
        let step = if self.program.wave64 { 8 } else { 16 };
        u32::from(self.program.vgprs)
            .max(1)
            .next_multiple_of(step)
            .min(MOST_REGISTERS)
    }

    /// The register `M0` past register `base`, as a wrapping 32-bit sum.
    fn relative_index(&mut self, base: u8) -> Value {
        let offset = self.scalar(M0);
        let base = self.int(u32::from(base));
        self.binary(Binary::Add, base, offset)
    }

    /// Lowers `v_movrels_b32`: the destination gets the register `M0` past
    /// the source, or `v0` when that lies past the wave's registers. A known
    /// index reads its register; otherwise one branch on the index picks
    /// it, the same in every lane.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for sources other than vector registers, from
    /// which the console cannot index.
    fn move_relative_source(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let (destination, source) = move_fields(instruction)?;
        let base = source
            .checked_sub(256)
            .and_then(|register| u8::try_from(register).ok())
            .ok_or(Refusal::Feature(
                "relative moves from other than vector registers",
            ))?;
        let index = self.relative_index(base);
        let registers = self.wave_registers();
        let picked: Vec<Value> = if let Some(known) = self.module.int_value(index) {
            let register = u32::try_from(known & 0xFFFF_FFFF)
                .ok()
                .filter(|&register| register < registers)
                .and_then(|register| u8::try_from(register).ok())
                .unwrap_or(0);
            (0..self.halves)
                .map(|half| self.vgpr(register, half))
                .collect()
        } else {
            self.pick_register(index, registers)
        };
        for (half, value) in (0..self.halves).zip(picked) {
            self.set_vgpr(destination, half, value);
        }
        Ok(())
    }

    /// Each half's register `index` names among the first `registers`, or
    /// `v0` past them, by a branch on the index to one block for each
    /// register, which meet in phis.
    fn pick_register(&mut self, index: Value, registers: u32) -> Vec<Value> {
        let int = self.types.int;
        let start = self.block;
        let values: Vec<Vec<Value>> = (0..self.halves)
            .map(|half| {
                (0..registers)
                    .filter_map(|register| u8::try_from(register).ok())
                    .map(|register| self.vgpr(register, half))
                    .collect()
            })
            .collect();
        let join = self.module.block();
        let default = self.module.block();
        let mut cases: Vec<(Value, Block)> = Vec::new();
        for register in 0..registers {
            let block = self.module.block();
            let value = self.int(register);
            cases.push((value, block));
        }
        self.module.switch(start, index, default, &cases);
        let phis: Vec<Value> = (0..self.halves)
            .map(|_| self.module.phi(join, int))
            .collect();
        let arms = cases
            .iter()
            .map(|&(_, block)| block)
            .zip(0_usize..)
            .chain(std::iter::once((default, 0)));
        for (block, register) in arms {
            self.module.jump(block, join);
            self.ssa.connect(start, block);
            self.ssa.seal(&mut self.module, block);
            self.ssa.connect(block, join);
            for (&phi, half_values) in phis.iter().zip(&values) {
                if let Some(&value) = half_values.get(register) {
                    self.module.incoming(phi, value, block);
                }
            }
        }
        self.ssa.seal(&mut self.module, join);
        self.block = join;
        phis
    }

    /// Lowers `v_movreld_b32`: the register `M0` past the destination gets
    /// the source in active lanes, and none does when that lies past the
    /// wave's registers. Each register the index may name keeps its value
    /// unless the index names it.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for sources not translated yet.
    fn move_relative_destination(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let (base, source) = move_fields(instruction)?;
        let index = self.relative_index(base);
        let registers = self.wave_registers();
        let literal = instruction.literal();
        let values: Vec<Value> = (0..self.halves)
            .map(|half| self.source(source, Ty::U32, half, literal))
            .collect::<Result<_, _>>()?;
        if let Some(known) = self.module.int_value(index) {
            let register = u32::try_from(known & 0xFFFF_FFFF).unwrap_or(u32::MAX);
            if let Some(register) = u8::try_from(register)
                .ok()
                .filter(|&register| u32::from(register) < registers)
            {
                for (half, &value) in (0..self.halves).zip(&values) {
                    self.set_vgpr(register, half, value);
                }
            }
            return Ok(());
        }
        for register in (0..registers).filter_map(|register| u8::try_from(register).ok()) {
            let number = self.int(u32::from(register));
            let named = self.compare(Predicate::Eq, index, number);
            for (half, &value) in (0..self.halves).zip(&values) {
                let old = self.vgpr(register, half);
                let new = self.select(named, value, old);
                self.set_vgpr(register, half, new);
            }
        }
        Ok(())
    }

    /// Lowers `v_swap_b32`: active lanes exchange the destination and source
    /// registers.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for a source other than a vector register.
    fn swap(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let (destination, source) = move_fields(instruction)?;
        let source = source
            .checked_sub(256)
            .and_then(|register| u8::try_from(register).ok())
            .ok_or(Refusal::Feature("swaps with other than vector registers"))?;
        for half in 0..self.halves {
            let first = self.vgpr(destination, half);
            let second = self.vgpr(source, half);
            self.set_vgpr(destination, half, second);
            self.set_vgpr(source, half, first);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::translate::run::{
        LITERAL, addresses, inline, results, sop1, sopp, store, stored, v, vop1, vop2, vopc,
    };

    /// The scalar register field of `M0`.
    const M0: u32 = 124;

    /// The scalar register field of `EXEC`'s low half.
    const EXEC_LO: u32 = 126;

    /// The scalar register field of `EXEC`'s high half.
    const EXEC_HI: u32 = 127;

    /// The value lane `lane` starts with in `v1`.
    fn start(lane: usize) -> u32 {
        u32::try_from(lane).unwrap().wrapping_mul(0x0001_0307) ^ 0xA5C3_0000
    }

    /// Whether lane `lane` is active under the scattered mask `v7` makes.
    fn scattered(lane: usize) -> bool {
        (lane * 0x9E) & 8 != 0
    }

    /// Code setting the execution mask of a wave of 64 lanes or 32 to all
    /// lanes.
    fn every_lane(wave64: bool) -> Vec<u32> {
        let mut words = vec![sop1("s_mov_b32", EXEC_LO, LITERAL), u32::MAX];
        if wave64 {
            words.extend([sop1("s_mov_b32", EXEC_HI, LITERAL), u32::MAX]);
        }
        words
    }

    /// `v_movrels_b32` reads the register `M0` past its source, and `v0`
    /// past the wave's registers; `v_movreld_b32` writes the register `M0`
    /// past its destination in active lanes, and nothing past the wave's
    /// registers; the index wraps; `v_swap_b32` exchanges registers in
    /// active lanes.
    #[test]
    fn moves_registers_named_at_run_time() {
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let mut words = addresses().to_vec();
            words.extend([
                vop2("v_mul_u32_u24", 1, LITERAL, v(0)),
                0x0001_0307,
                vop2("v_xor_b32", 1, LITERAL, v(1)),
                0xA5C3_0000,
                vop2("v_mul_u32_u24", 7, LITERAL, v(0)),
                0x9E,
                vop2("v_and_b32", 7, inline(8), v(7)),
                vop1("v_mov_b32", 8, v(1)),
                vop2("v_xor_b32", 21, LITERAL, v(1)),
                0x5555_5555,
            ]);
            for register in 0..8 {
                let step = inline(i32::try_from(register).unwrap());
                words.push(vop2("v_add_nc_u32", 10 + register, step, v(1)));
            }
            words.extend([
                sop1("s_mov_b32", M0, 2),
                vop1("v_movrels_b32", 20, v(10)),
                vop1("v_movreld_b32", 10, v(21)),
            ]);
            words.extend(store(20, 0));
            words.extend(store(13, 1));
            words.extend(store(12, 2));
            words.extend([
                sop1("s_mov_b32", M0, 3),
                vop1("v_movrels_b32", 22, v(10)),
                vop1("v_movreld_b32", 10, v(1)),
            ]);
            words.extend(store(22, 3));
            words.extend(store(13, 4));
            words.extend([
                sop1("s_mov_b32", M0, 2),
                vopc("v_cmpx_ne_u32", inline(0), v(7)),
                vop1("v_movreld_b32", 10, v(0)),
                vop1("v_swap_b32", 12, v(14)),
            ]);
            words.extend(every_lane(wave64));
            words.extend(store(13, 5));
            words.extend(store(12, 6));
            words.extend(store(14, 7));
            words.extend([sop1("s_mov_b32", M0, 4), vop1("v_movrels_b32", 23, v(10))]);
            words.extend(store(23, 8));
            words.push(sopp("s_endpgm", 0));
            let Some(memory) = results(&words, wave64, &[3, 1000, 0xFFFF_FFFE]) else {
                return;
            };
            let expect = |value: &dyn Fn(usize) -> u32| (0..lanes).map(value).collect::<Vec<u32>>();
            let swapped = |lane: usize| start(lane) ^ 0x5555_5555;
            let cases: [(usize, Vec<u32>); 9] = [
                (0, expect(&|lane| start(lane) + 3)),
                (1, expect(&swapped)),
                (2, expect(&|lane| start(lane) + 2)),
                (3, expect(&|lane| u32::try_from(lane).unwrap())),
                (4, expect(&swapped)),
                (
                    5,
                    expect(&|lane| {
                        if scattered(lane) {
                            u32::try_from(lane).unwrap()
                        } else {
                            swapped(lane)
                        }
                    }),
                ),
                (
                    6,
                    expect(&|lane| start(lane) + if scattered(lane) { 4 } else { 2 }),
                ),
                (
                    7,
                    expect(&|lane| start(lane) + if scattered(lane) { 2 } else { 4 }),
                ),
                (8, expect(&start)),
            ];
            for (slot, expected) in cases {
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &expected[..],
                    "slot {slot}, wave of {lanes}"
                );
            }
        }
    }
}
