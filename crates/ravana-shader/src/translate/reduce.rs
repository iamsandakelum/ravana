//! The compiler's wave reductions in programs whose PC waves may run partly
//! filled.
//!
//! After `s_or_saveexec -1`, the console's compiler seeds a register with
//! `v_cndmask_b32` of the operation's identity in lanes outside the saved
//! mask, then combines lanes in groups of 2, 4, 8, 16 and 32 by DPP8, a row
//! mirror, `v_permlanex16_b32` and `v_readlane_b32`. A lane the console
//! never started still takes part, holding the identity. The PC does not run
//! such a lane, so its value cannot be read; but after each step every lane
//! of an aligned group holds the same value, the operations being
//! commutative, so a read of a lane that does not run takes it from a lane of
//! its group that does, or the identity where none does, and every step
//! comes out as the console's.

use std::collections::HashMap;

use super::Translator;
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Predicate, Value};
use crate::isa::{Encoding, Instruction, Operand, bits, byte, half};

/// The source field value of the DPP8 form that does not fetch inactive
/// lanes.
const DPP8: u16 = 233;

/// The source field value of the DPP16 form.
const DPP16: u16 = 250;

/// The source field value of the inline integer 0.
const ZERO: u16 = 128;

/// The source field value of the inline integer 32.
const THIRTY_TWO: u16 = 160;

/// The source field value of the inline integer -1.
const MINUS_ONE: u16 = 193;

/// The scalar register field of `EXEC`'s low half.
const EXEC_LO: u8 = 126;

/// The DPP8 lane selects of the first three steps, each lane's three bits
/// from the first lane's up.
const STEPS: [u32; 3] = [0x00DE_54C1, 0x0093_6012, 0x0000_0924];

/// The DPP16 control of the row mirror.
const ROW_MIRROR: u32 = 0x140;

/// What a lane read in a reduction finds: the lanes holding one value, and
/// the value of a group no lane of which runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GroupRead {
    /// The lanes, aligned, that hold the same value.
    pub(super) group: u32,
    /// The operation's identity, as bits.
    pub(super) identity: u32,
}

/// The bits of the constant source field `field`, `None` for registers.
fn constant_bits(field: u16, literal: u32) -> Option<u32> {
    match Operand::source(field, literal) {
        Operand::Int(value) => Some(i32::from(value).cast_unsigned()),
        Operand::Float(value) => Some(value.value().to_bits()),
        Operand::Literal(value) => Some(value),
        _ => None,
    }
}

/// Whether two-source operation `name` with identity `identity` makes the
/// identity of two identities, so a group no lane of which ran holds it,
/// and gives the same bits whichever operand comes first. Float minimum and
/// maximum are left out: of equal zeros of different signs they keep the
/// second.
fn keeps_identity(name: &str, identity: u32) -> bool {
    match name {
        "v_or_b32" | "v_and_b32" | "v_min_u32" | "v_max_u32" | "v_min_i32" | "v_max_i32" => true,
        "v_add_nc_u32" => identity == 0,
        "v_add_f32" => {
            let value = f32::from_bits(identity);
            (value + value).to_bits() == identity
        }
        _ => false,
    }
}

/// The instructions of `sequence` after the first, skipping waits and
/// no-ops.
fn steps(sequence: &[Instruction]) -> impl Iterator<Item = &Instruction> {
    sequence.iter().skip(1).filter(|instruction| {
        !matches!(instruction.name(), "s_nop" | "v_nop")
            && !instruction.name().starts_with("s_waitcnt")
    })
}

/// Whether `instruction` combines register `register` with the register or
/// scalar in source field `other` by `name`, in the short form without
/// extra dwords, into `register`.
fn combines(instruction: &Instruction, name: &str, register: u8, other: u16) -> bool {
    let word = instruction.words[0];
    instruction.encoding == Encoding::Vop2
        && instruction.name() == name
        && half(word, 0, 9) == other
        && byte(word, 9, 8) == register
        && byte(word, 17, 8) == register
}

/// Whether `instruction` combines register `register` with itself as moved
/// by DPP8 `selects`.
fn moves_eight(instruction: &Instruction, name: &str, register: u8, selects: u32) -> bool {
    let [_, extra, ..] = instruction.words;
    combines(instruction, name, register, DPP8)
        && byte(extra, 0, 8) == register
        && bits(extra, 8, 24) == selects
}

/// Whether `instruction` combines register `register` with itself mirrored
/// in rows, reading zero for no lane and writing every lane.
fn mirrors(instruction: &Instruction, name: &str, register: u8) -> bool {
    let [_, extra, ..] = instruction.words;
    combines(instruction, name, register, DPP16)
        && byte(extra, 0, 8) == register
        && bits(extra, 8, 9) == ROW_MIRROR
        && bits(extra, 18, 2) == 0b10
        && bits(extra, 20, 4) == 0
        && bits(extra, 24, 8) == 0xFF
}

/// Whether `instruction` is `v_permlanex16_b32` of register `register`
/// from the first lane of the other row, without modifiers; its
/// destination if so.
fn crosses_rows(instruction: &Instruction, register: u8) -> Option<u8> {
    let [first, second, ..] = instruction.words;
    let plain = instruction.encoding == Encoding::Vop3
        && instruction.name() == "v_permlanex16_b32"
        && bits(first, 8, 8) == 0
        && bits(second, 27, 5) == 0
        && half(second, 0, 9) == 256 + u16::from(register)
        && half(second, 9, 9) == ZERO
        && half(second, 18, 9) == ZERO;
    plain.then(|| byte(first, 0, 8))
}

/// Whether `instruction` is `v_readlane_b32` of register `register` at the
/// lane source field `lane`; its scalar destination if so.
fn reads_lane(instruction: &Instruction, register: u8, lane: u16) -> Option<u8> {
    let [first, second, ..] = instruction.words;
    let plain = instruction.encoding == Encoding::Vop3
        && instruction.name() == "v_readlane_b32"
        && half(second, 0, 9) == 256 + u16::from(register)
        && half(second, 9, 9) == lane;
    plain.then(|| byte(first, 0, 7))
}

/// The lane reads of the reduction `sequence` begins with its
/// `s_or_saveexec -1`, by instruction offset; `None` when it is not the
/// compiler's template.
fn reduction(sequence: &[Instruction], wave64: bool) -> Option<Vec<(u32, GroupRead)>> {
    let first = sequence.first()?;
    let saving = if wave64 {
        "s_or_saveexec_b64"
    } else {
        "s_or_saveexec_b32"
    };
    if first.name() != saving || half(first.words[0], 0, 8) != MINUS_ONE {
        return None;
    }
    let saved = byte(first.words[0], 16, 7);
    let and = if wave64 { "s_and_b64" } else { "s_and_b32" };
    let mut rest = steps(sequence).peekable();
    let mut masks = vec![saved];
    while let Some(next) = rest.next_if(|next| next.name() == and) {
        let word = next.words[0];
        let sources = [byte(word, 0, 8), byte(word, 8, 8)];
        if !sources.iter().any(|source| masks.contains(source)) {
            return None;
        }
        masks.push(byte(word, 16, 7));
    }
    let seed = rest.next()?;
    let [word, second, ..] = seed.words;
    let mask = half(second, 18, 9);
    if seed.encoding != Encoding::Vop3
        || seed.name() != "v_cndmask_b32"
        || bits(word, 8, 8) != 0
        || bits(second, 27, 5) != 0
        || !masks.iter().any(|&register| u16::from(register) == mask)
    {
        return None;
    }
    let register = byte(word, 0, 8);
    let identity = constant_bits(half(second, 0, 9), seed.literal())?;
    let operation = rest.peek()?.name();
    if !keeps_identity(operation, identity) {
        return None;
    }
    let mut reads = Vec::new();
    for (step, selects) in (0..).zip(STEPS) {
        let next = rest.next()?;
        if !moves_eight(next, operation, register, selects) {
            return None;
        }
        reads.push((next.offset, 1 << step));
    }
    let next = rest.next()?;
    if !mirrors(next, operation, register) {
        return None;
    }
    reads.push((next.offset, 8));
    let next = rest.next()?;
    let other = crosses_rows(next, register)?;
    reads.push((next.offset, 16));
    if !combines(rest.next()?, operation, register, 256 + u16::from(other)) {
        return None;
    }
    if wave64 {
        let next = rest.next()?;
        let upper = reads_lane(next, register, THIRTY_TWO)?;
        reads.push((next.offset, 32));
        if !combines(rest.next()?, operation, register, u16::from(upper)) {
            return None;
        }
    }
    let next = rest.next()?;
    reads_lane(next, register, ZERO)?;
    reads.push((next.offset, 32));
    let restore = rest.next()?;
    let moving = if wave64 { "s_mov_b64" } else { "s_mov_b32" };
    let word = restore.words[0];
    if restore.name() != moving || byte(word, 16, 7) != EXEC_LO || byte(word, 0, 8) != saved {
        return None;
    }
    Some(
        reads
            .into_iter()
            .map(|(offset, group)| (offset, GroupRead { group, identity }))
            .collect(),
    )
}

/// The lane reads of every reduction in `instructions`, by instruction
/// offset.
pub(super) fn group_reads(instructions: &[Instruction], wave64: bool) -> HashMap<u32, GroupRead> {
    (0..instructions.len())
        .filter_map(|at| {
            instructions
                .get(at..)
                .and_then(|sequence| reduction(sequence, wave64))
        })
        .flatten()
        .collect()
}

#[cfg(test)]
thread_local! {
    /// The context dword a test gives the lanes the PC runs in, to try
    /// reductions over waves the PC runs partly filled.
    pub(super) static PRESENT_SLOT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

impl Translator<'_> {
    /// Takes the lanes the PC runs from the context dword a test names,
    /// when it names one.
    #[cfg(test)]
    pub(super) fn absent_lanes_for_tests(&mut self) {
        if let Some(slot) = PRESENT_SLOT.with(std::cell::Cell::get) {
            self.present = Some(self.context_dword(slot));
        }
    }

    /// `value`, one half's register, as lane `lane` of a reduction holds
    /// it: the lane's own when it runs, else that of the first lane of its
    /// group that runs, else the identity.
    pub(super) fn group_read(&mut self, value: Value, lane: Value, read: GroupRead) -> Value {
        let Some(present) = self.present else {
            return self.read_lane_at(value, lane);
        };
        let int = self.types.int;
        let span = read.group.min(32);
        let base_mask = self.int(!(span - 1) & 31);
        let base = self.binary(Binary::And, lane, base_mask);
        let group_bits = self.int(if span >= 32 {
            u32::MAX
        } else {
            (1 << span) - 1
        });
        let group_mask = self.binary(Binary::Shl, group_bits, base);
        let running = self.binary(Binary::And, present, group_mask);
        let zero = self.int(0);
        let any = self.compare(Predicate::Ne, running, zero);
        let shifted = self.binary(Binary::LShr, present, lane);
        let one = self.int(1);
        let own_bit = self.binary(Binary::And, shifted, one);
        let own = self.compare(Predicate::Ne, own_bit, zero);
        let first = self.call(Operation::FirstbitLo, int, int, &[int], &[running]);
        let chosen = self.select(own, lane, first);
        let index = self.select(any, chosen, zero);
        let found = self.read_lane_at(value, index);
        let identity = self.int(read.identity);
        self.select(any, found, identity)
    }
}

#[cfg(test)]
mod tests {
    use super::{GroupRead, PRESENT_SLOT, STEPS, group_reads};
    use crate::isa::decode;
    use crate::translate::run::{
        DPP8, DPP16, LITERAL, addresses, dpp8, dpp16, inline, results, sop1, sop2, sopp, store,
        stored, v, vop1, vop2, vop3, vopc,
    };

    /// The DPP8 lane selects of the three first steps.
    const SELECTS: [[usize; 8]; 3] = [
        [1, 0, 3, 2, 5, 4, 7, 6],
        [2, 2, 0, 0, 6, 6, 4, 4],
        [4, 4, 4, 4, 0, 0, 0, 0],
    ];

    /// The value lane `lane` starts with.
    fn start(lane: usize) -> u32 {
        u32::try_from(lane).unwrap().wrapping_mul(0x0001_0307) ^ 0xA5C3_0000
    }

    /// Whether lane `lane` is live under the scattered mask the test sets.
    fn live(lane: usize) -> bool {
        (lane * 0x9E) & 8 != 0
    }

    /// The registers of every console lane after the compiler's reduction
    /// by `combine` over `seeds`, as the console computes them: the
    /// reduced register and the scalar the last lane read gives.
    fn console(seeds: &[u32], combine: fn(u32, u32) -> u32) -> (Vec<u32>, u32) {
        let lanes = seeds.len();
        let mut value = seeds.to_vec();
        for selects in SELECTS {
            value = (0..lanes)
                .map(|lane| combine(value[(lane & !7) | selects[lane & 7]], value[lane]))
                .collect();
        }
        value = (0..lanes)
            .map(|lane| combine(value[(lane & !15) | (15 - (lane & 15))], value[lane]))
            .collect();
        value = (0..lanes)
            .map(|lane| combine(value[(lane & 32) | ((lane & 16) ^ 16)], value[lane]))
            .collect();
        if lanes == 64 {
            let upper = value[32];
            value = value.iter().map(|&own| combine(upper, own)).collect();
        }
        let result = value[0];
        (value, result)
    }

    /// An operation the reduction test tries.
    #[derive(Debug, Clone, Copy)]
    struct Tried {
        /// Its opcode.
        name: &'static str,
        /// Its identity, as an inline integer.
        identity: i32,
        /// How it combines two values.
        combine: fn(u32, u32) -> u32,
        /// Whether its seeds are floats, the start values cut to finite
        /// ones of many sizes.
        float: bool,
    }

    /// The code reducing each lane's start value by `tried` in a wave of 64
    /// lanes or 32 over the lanes the scattered mask makes live, the reduced
    /// register stored to slot 0 and the scalar the last read gives to slot
    /// 1.
    fn reduction_program(tried: Tried, wave64: bool) -> Vec<u32> {
        let mut words = addresses().to_vec();
        words.extend([
            vop2("v_mul_u32_u24", 1, LITERAL, v(0)),
            0x0001_0307,
            vop2("v_xor_b32", 1, LITERAL, v(1)),
            0xA5C3_0000,
            vop2("v_mul_u32_u24", 7, LITERAL, v(0)),
            0x9E,
            vop2("v_and_b32", 7, inline(8), v(7)),
        ]);
        if tried.float {
            words.extend([vop2("v_and_b32", 1, LITERAL, v(1)), 0x3FFF_FFFF]);
        }
        let (saving, moving) = if wave64 {
            ("s_or_saveexec_b64", "s_mov_b64")
        } else {
            ("s_or_saveexec_b32", "s_mov_b32")
        };
        words.push(vopc("v_cmpx_ne_u32", inline(0), v(7)));
        words.push(sop1(saving, 10, inline(-1)));
        words.extend(vop3(
            "v_cndmask_b32",
            0,
            [inline(tried.identity), v(1), 10],
            0,
        ));
        for selects in SELECTS {
            let selects = selects.map(|lane| u32::try_from(lane).unwrap());
            words.extend([vop2(tried.name, 0, DPP8, v(0)), dpp8(0, selects)]);
        }
        words.extend([
            vop2(tried.name, 0, DPP16, v(0)),
            dpp16(0, 0x140, true, false, [0xF, 0xF]),
        ]);
        words.extend(vop3(
            "v_permlanex16_b32",
            8,
            [v(0), inline(0), inline(0)],
            0,
        ));
        words.push(vop2(tried.name, 0, v(8), v(0)));
        if wave64 {
            words.extend(vop3("v_readlane_b32", 12, [v(0), inline(32), 0], 0));
            words.push(vop2(tried.name, 0, 12, v(0)));
        }
        words.extend(vop3("v_readlane_b32", 13, [v(0), inline(0), 0], 0));
        words.push(sop1(moving, 126, 10));
        words.extend([sop1("s_mov_b32", 126, LITERAL), u32::MAX]);
        if wave64 {
            words.extend([sop1("s_mov_b32", 127, LITERAL), u32::MAX]);
        }
        words.extend(store(0, 0));
        words.push(vop1("v_mov_b32", 9, 13));
        words.extend(store(9, 1));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// The compiler's reductions come out as the console's in every lane the
    /// PC runs, whichever lanes it runs, lane 0 or whole groups missing,
    /// for integer and float operations alike, the latter adding in the
    /// console's order.
    #[test]
    fn reduces_over_lanes_that_run() {
        let tried = [
            Tried {
                name: "v_min_u32",
                identity: -1,
                combine: u32::min,
                float: false,
            },
            Tried {
                name: "v_add_nc_u32",
                identity: 0,
                combine: u32::wrapping_add,
                float: false,
            },
            Tried {
                name: "v_add_f32",
                identity: 0,
                combine: |a, b| (f32::from_bits(a) + f32::from_bits(b)).to_bits(),
                float: true,
            },
        ];
        let masks = [u32::MAX, 0xFFFF_FFFE, 0x0000_1FFF, 0x9C3F_0A51];
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            for tried in tried {
                let words = reduction_program(tried, wave64);
                for mask in masks {
                    PRESENT_SLOT.with(|slot| slot.set(Some(2)));
                    let memory = results(&words, wave64, &[mask]);
                    PRESENT_SLOT.with(|slot| slot.set(None));
                    let Some(memory) = memory else {
                        return;
                    };
                    let runs = |lane: usize| (mask >> (lane & 31)) & 1 != 0;
                    let seeds: Vec<u32> = (0..lanes)
                        .map(|lane| match (runs(lane) && live(lane), tried.float) {
                            (true, true) => start(lane) & 0x3FFF_FFFF,
                            (true, false) => start(lane),
                            (false, _) => tried.identity.cast_unsigned(),
                        })
                        .collect();
                    let (values, result) = console(&seeds, tried.combine);
                    for lane in (0..lanes).filter(|&lane| runs(lane)) {
                        let at = format!("{}, lane {lane}, lanes {mask:#x}", tried.name);
                        assert_eq!(stored(&memory, 0, lanes)[lane], values[lane], "{at}");
                        assert_eq!(stored(&memory, 1, lanes)[lane], result, "{at}");
                    }
                }
            }
        }
    }

    /// The DPP8 selects of each step, from the compiler's reductions.
    #[test]
    fn encodes_the_steps() {
        let selects = [
            [1, 0, 3, 2, 5, 4, 7, 6],
            [2, 2, 0, 0, 6, 6, 4, 4],
            [4, 4, 4, 4, 0, 0, 0, 0],
        ];
        for (step, lanes) in STEPS.into_iter().zip(selects) {
            assert_eq!(dpp8(0, lanes) >> 8, step);
        }
    }

    /// The compiler's reduction of a wave of 32 or 64 is found, its lane
    /// reads with the groups that hold one value, and a change to the
    /// template is not.
    #[test]
    fn finds_reductions() {
        for wave64 in [false, true] {
            let (saving, and, moving) = if wave64 {
                ("s_or_saveexec_b64", "s_and_b64", "s_mov_b64")
            } else {
                ("s_or_saveexec_b32", "s_and_b32", "s_mov_b32")
            };
            let mut words = vec![
                sop1(saving, 2, inline(-1)),
                sop2(and, 4, 2, 6),
                sopp("s_waitcnt", 0),
            ];
            words.extend(vop3("v_cndmask_b32", 0, [inline(-1), v(9), 4], 0));
            for selects in [
                [1, 0, 3, 2, 5, 4, 7, 6],
                [2, 2, 0, 0, 6, 6, 4, 4],
                [4, 4, 4, 4, 0, 0, 0, 0],
            ] {
                words.extend([vop2("v_min_u32", 0, DPP8, v(0)), dpp8(0, selects)]);
            }
            words.extend([
                vop2("v_min_u32", 0, DPP16, v(0)),
                dpp16(0, 0x140, true, false, [0xF, 0xF]),
            ]);
            words.extend(vop3(
                "v_permlanex16_b32",
                1,
                [v(0), inline(0), inline(0)],
                0,
            ));
            words.push(vop2("v_min_u32", 0, v(1), v(0)));
            if wave64 {
                words.extend(vop3("v_readlane_b32", 8, [v(0), inline(32), 0], 0));
                words.push(vop2("v_min_u32", 0, 8, v(0)));
            }
            words.extend(vop3("v_readlane_b32", 3, [v(0), inline(0), 0], 0));
            words.push(sop1(moving, 126, 2));
            words.push(sopp("s_endpgm", 0));
            let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            let instructions = decode(&code).unwrap();
            let found = group_reads(&instructions, wave64);
            let mut groups: Vec<u32> = found.values().map(|read| read.group).collect();
            groups.sort_unstable();
            let mut expected = vec![1, 2, 4, 8, 16, 32];
            if wave64 {
                expected.push(32);
            }
            assert_eq!(groups, expected);
            assert!(found.values().all(|read| *read
                == GroupRead {
                    group: read.group,
                    identity: u32::MAX
                }));
            let mut broken = code.clone();
            let mirror = instructions
                .iter()
                .find(|instruction| instruction.words[0] & 0x1FF == 250)
                .unwrap()
                .offset as usize;
            broken[mirror + 5] ^= 0x01;
            let instructions = decode(&broken).unwrap();
            assert!(group_reads(&instructions, wave64).is_empty());
        }
    }
}
