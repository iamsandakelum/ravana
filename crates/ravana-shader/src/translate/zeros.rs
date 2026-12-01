//! The scalar registers known to hold zero where each basic block starts.
//!
//! A wave of 64 whose second half has no lanes, as in a pixel or vertex
//! program, keeps zero in the high words of its lane masks wherever only
//! masks feed them. The translation sees those zeros as it goes, except
//! where a loop starts: there a register's value is a phi whose incoming
//! values are not known yet, and the second half's work in the loop would
//! stay. Writing the zeros this analysis finds at each block's start keeps
//! them known.

use super::cfg::BasicBlock;
use crate::isa::{Encoding, Instruction, Operand, Ty, bits, byte, half};

/// A set of scalar register fields, 0 to 127, a bit each.
pub(super) type Zeros = u128;

/// The register field of `VCC`'s low word.
const VCC_LO: u8 = 106;

/// The register field of `EXEC`'s low word.
const EXEC_LO: u8 = 126;

/// The first source field that names an SDWA dword.
const SDWA: u32 = 249;

/// Whether register `register` is in `zeros`.
const fn has(zeros: Zeros, register: u8) -> bool {
    register < 128 && zeros >> register & 1 != 0
}

/// `zeros` with register `register` in it when `zero`, else out of it.
const fn with(zeros: Zeros, register: u8, zero: bool) -> Zeros {
    if register >= 128 {
        return zeros;
    }
    let bit = 1_u128 << register;
    if zero { zeros | bit } else { zeros & !bit }
}

/// `zeros` with the pair from `register` set as `pair` says, low word first.
const fn with_pair(zeros: Zeros, register: u8, pair: [bool; 2]) -> Zeros {
    with(
        with(zeros, register, pair[0]),
        register.wrapping_add(1),
        pair[1],
    )
}

/// `zeros` without the `count` registers from `register`, which an
/// instruction sets to values not known.
fn forgotten(zeros: Zeros, register: u8, count: u8) -> Zeros {
    (0..count).fold(zeros, |known, offset| {
        with(known, register.wrapping_add(offset), false)
    })
}

/// The registers `instruction`'s first named destination spans in a wave
/// of 64 when `wave64`, else of 32; two where its opcode does not say.
fn written(instruction: &Instruction, wave64: bool) -> u8 {
    instruction
        .op()
        .and_then(|op| op.defs.iter().find(|ty| ty.encoded()))
        .map_or(2, |ty| ty.dwords(wave64))
}

/// Whether the 32-bit source field `field` reads zero.
fn single(field: u16, literal: u32, zeros: Zeros) -> bool {
    match Operand::source(field, literal) {
        Operand::Int(value) => value == 0,
        Operand::Literal(value) => value == 0,
        Operand::Null => true,
        _ => field < 128 && has(zeros, u8::try_from(field).unwrap_or(128)),
    }
}

/// Whether each word of the 64-bit source field `field` reads zero.
fn pair(field: u16, literal: u32, zeros: Zeros) -> [bool; 2] {
    match Operand::source(field, literal) {
        Operand::Int(value) => [value == 0, value >= 0],
        Operand::Null => [true; 2],
        _ if field < 127 => {
            let register = u8::try_from(field).unwrap_or(0);
            [has(zeros, register), has(zeros, register + 1)]
        }
        _ => [false; 2],
    }
}

/// What is known to be zero at a point: scalar registers, and lanes of
/// vector registers that scalar registers were parked in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct State {
    /// The scalar registers.
    pub(super) scalars: Zeros,
    /// The vector registers and lanes, written from zeros by
    /// `v_writelane_b32` and not written since, in order.
    lanes: Vec<(u8, u8)>,
}

impl State {
    /// What is known where only the scalar registers `scalars` are.
    pub(super) const fn scalars(scalars: Zeros) -> Self {
        Self {
            scalars,
            lanes: Vec::new(),
        }
    }

    /// What both `self` and `other` know.
    pub(super) fn meet(&self, other: &Self) -> Self {
        Self {
            scalars: self.scalars & other.scalars,
            lanes: self
                .lanes
                .iter()
                .copied()
                .filter(|lane| other.lanes.contains(lane))
                .collect(),
        }
    }

    /// Forgets the lanes of vector registers `first` to `first + count`.
    fn forget(&mut self, first: u8, count: u8) {
        let end = u16::from(first) + u16::from(count);
        self.lanes
            .retain(|&(register, _)| !(u16::from(first)..end).contains(&u16::from(register)));
    }
}

/// What the analysis finds of a program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Known {
    /// The scalar registers known to be zero where each block starts.
    pub(super) entries: Vec<Zeros>,
    /// The offsets of the `v_readlane_b32` instructions that take back a
    /// zero parked in a lane, in order.
    pub(super) parked: Vec<u32>,
}

/// The registers known to be zero where each of `blocks` starts, `entry`
/// at the first, in waves of 64 when `wave64`, else of 32: those zero on
/// every path there; and the lane reads that take back parked zeros.
pub(super) fn known_zeros(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    entry: Zeros,
    wave64: bool,
) -> Known {
    let mut entries: Vec<Option<State>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(State {
            scalars: entry,
            lanes: Vec::new(),
        });
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let (Some(block), Some(Some(mut state))) = (blocks.get(at), entries.get(at).cloned())
        else {
            continue;
        };
        for instruction in instructions.get(block.start..block.end).unwrap_or(&[]) {
            state = after(instruction, state, wave64);
        }
        for next in block.successors() {
            let merged = entries[next]
                .as_ref()
                .map_or_else(|| state.clone(), |known| known.meet(&state));
            if entries[next].as_ref() != Some(&merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    let mut parked = Vec::new();
    for (block, state) in blocks.iter().zip(&entries) {
        let Some(mut state) = state.clone() else {
            continue;
        };
        for instruction in instructions.get(block.start..block.end).unwrap_or(&[]) {
            state = after(instruction, state, wave64);
            if instruction.name() == "v_readlane_b32"
                && has(state.scalars, byte(instruction.words[0], 0, 8))
            {
                parked.push(instruction.offset);
            }
        }
    }
    parked.sort_unstable();
    Known {
        entries: entries
            .into_iter()
            .map(|state| state.map_or(0, |state| state.scalars))
            .collect(),
        parked,
    }
}

/// The lane of a wave of 64 that lane-select source field `field` names,
/// when it is a constant.
fn constant_lane(field: u16, literal: u32) -> Option<u8> {
    let lane = match Operand::source(field, literal) {
        Operand::Int(value) => u32::from_le_bytes(i32::from(value).to_le_bytes()),
        Operand::Literal(value) => value,
        _ => return None,
    };
    u8::try_from(lane & 63).ok()
}

/// What is known after `instruction`, `state` before it, in a wave of 64
/// when `wave64`, else of 32: lanes of vector registers it writes are
/// forgotten, `v_writelane_b32` parks what it knows of a scalar in a lane,
/// and `v_readlane_b32` takes it back.
pub(super) fn after(instruction: &Instruction, mut state: State, wave64: bool) -> State {
    let [word, second, ..] = instruction.words;
    let literal = instruction.literal();
    match instruction.name() {
        "v_writelane_b32" => {
            let register = byte(word, 0, 8);
            let Some(lane) = constant_lane(half(second, 9, 9), literal) else {
                state.forget(register, 1);
                return state;
            };
            state.lanes.retain(|&entry| entry != (register, lane));
            if single(half(second, 0, 9), literal, state.scalars) {
                state.lanes.push((register, lane));
            }
            return state;
        }
        "v_readlane_b32" => {
            let destination = byte(word, 0, 8);
            let source = half(second, 0, 9);
            let parked = source >= 256
                && constant_lane(half(second, 9, 9), literal).is_some_and(|lane| {
                    let register = u8::try_from(source - 256).unwrap_or(0);
                    state.lanes.contains(&(register, lane))
                });
            state.scalars = with(state.scalars, destination, parked);
            return state;
        }
        _ => {}
    }
    if !state.lanes.is_empty() {
        let (first, count) = vector_writes(instruction);
        state.forget(first, count);
    }
    state.scalars = scalars_after(instruction, state.scalars, wave64);
    state
}

/// The vector registers `instruction` may write, the first and a count
/// enough for its widest form.
pub(super) fn vector_writes(instruction: &Instruction) -> (u8, u8) {
    let [word, second, ..] = instruction.words;
    match instruction.encoding {
        Encoding::Sop1
        | Encoding::Sop2
        | Encoding::Sopk
        | Encoding::Sopc
        | Encoding::Sopp
        | Encoding::Smem
        | Encoding::Vopc
        | Encoding::Exp => (0, 0),
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 if scalar_result(instruction) => (0, 0),
        Encoding::Vop1 | Encoding::Vop2 => (byte(word, 17, 8), 2),
        Encoding::Vop3 | Encoding::Vop3p => (byte(word, 0, 8), 2),
        Encoding::Vintrp => (byte(word, 18, 8), 1),
        Encoding::Ds => {
            let name = instruction.name();
            let returns = name.starts_with("ds_read")
                || name.contains("_rtn")
                || matches!(
                    name,
                    "ds_swizzle_b32"
                        | "ds_permute_b32"
                        | "ds_bpermute_b32"
                        | "ds_append"
                        | "ds_consume"
                        | "ds_ordered_count"
                );
            if returns {
                (byte(second, 24, 8), 4)
            } else {
                (0, 0)
            }
        }
        Encoding::Global | Encoding::Flat | Encoding::Scratch => {
            let returns = bits(word, 16, 1) != 0;
            (
                byte(second, 24, 8),
                returned(instruction.name(), returns, false),
            )
        }
        Encoding::Mubuf | Encoding::Mtbuf => {
            let returns = bits(word, 14, 1) != 0;
            let status = bits(second, 23, 1) != 0;
            (
                byte(second, 8, 8),
                returned(instruction.name(), returns, status),
            )
        }
        Encoding::Mimg => (byte(second, 8, 8), image_returned(instruction)),
    }
}

/// Whether `instruction` writes no vector register: a comparison writing a
/// lane mask or `EXEC`, or a read of lanes into a scalar register.
fn scalar_result(instruction: &Instruction) -> bool {
    instruction.op().is_some_and(|op| {
        matches!(op.defs.first(), Some(Ty::Mask | Ty::Exec))
            || matches!(op.name, "v_readlane_b32" | "v_readfirstlane_b32")
    })
}

/// The vector registers a memory instruction `name` returns to: what a
/// load fills, or an atomic's old value where `returns`, and one more for
/// the status `status` asks for; enough for a 16-bit form.
fn returned(name: &str, returns: bool, status: bool) -> u8 {
    let atomic = name.contains("atomic");
    if name.contains("store") || (atomic && !returns) {
        return 0;
    }
    let count = if atomic {
        2
    } else if ["x4", "xyzw", "b128"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        4
    } else if ["x3", "xyz", "b96"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        3
    } else if ["x2", "xy", "b64"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        2
    } else {
        1
    };
    count + u8::from(status)
}

/// The vector registers an image instruction returns to: a component for
/// each bit of its mask, four for a gather, an atomic's old value where it
/// returns one, and one more for the status it may ask for.
fn image_returned(instruction: &Instruction) -> u8 {
    let name = instruction.name();
    let word = instruction.words[0];
    let atomic = name.starts_with("image_atomic");
    if name.starts_with("image_store") || (atomic && bits(word, 13, 1) == 0) {
        return 0;
    }
    let components = if atomic {
        2
    } else if name.starts_with("image_gather") {
        4
    } else {
        u8::try_from(bits(word, 8, 4).count_ones()).unwrap_or(4)
    };
    components + u8::from(bits(word, 16, 2) != 0)
}

/// The scalar registers known to be zero after `instruction`, `zeros`
/// before it, in a wave of 64 when `wave64`, else of 32.
pub(super) fn scalars_after(instruction: &Instruction, zeros: Zeros, wave64: bool) -> Zeros {
    let word = instruction.words[0];
    let name = instruction.name();
    let destination = byte(word, 16, 7);
    match instruction.encoding {
        Encoding::Sop1 => single_source(
            name,
            (destination, written(instruction, wave64)),
            half(word, 0, 8),
            instruction.literal(),
            zeros,
        ),
        Encoding::Sop2 => {
            let literal = instruction.literal();
            let (a, b) = (half(word, 0, 8), half(word, 8, 8));
            two_sources(
                name,
                (destination, written(instruction, wave64)),
                [a, b],
                literal,
                zeros,
            )
        }
        Encoding::Sopk => match name {
            "s_movk_i32" => with(zeros, destination, bits(word, 0, 16) == 0),
            "s_setreg_b32" | "s_setreg_imm32_b32" | "s_version" | "s_waitcnt_vscnt"
            | "s_waitcnt_vmcnt" | "s_waitcnt_expcnt" | "s_waitcnt_lgkmcnt" => zeros,
            _ if name.starts_with("s_cmpk_") => zeros,
            _ => forgotten(zeros, destination, written(instruction, wave64)),
        },
        Encoding::Smem => {
            if name.contains("store") || name.contains("inv") || name.contains("_wb") {
                return zeros;
            }
            let first = byte(word, 6, 7);
            let count = [("x16", 16), ("x8", 8), ("x4", 4), ("x2", 2), ("time", 2)]
                .iter()
                .find(|(part, _)| name.contains(part))
                .map_or(1, |&(_, count)| count);
            (0..count).fold(zeros, |known, offset| {
                with(known, first.wrapping_add(offset), false)
            })
        }
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc | Encoding::Vop3 => {
            vector(instruction, name, zeros, wave64)
        }
        _ => zeros,
    }
}

/// The registers known to be zero after the SOP1 instruction `name`
/// writing `destination`, `count` registers, from source field `source`.
fn single_source(
    name: &str,
    (destination, count): (u8, u8),
    source: u16,
    literal: u32,
    zeros: Zeros,
) -> Zeros {
    let exec = [has(zeros, EXEC_LO), has(zeros, EXEC_LO + 1)];
    let operand = pair(source, literal, zeros);
    let either = |a: [bool; 2], b: [bool; 2]| [a[0] || b[0], a[1] || b[1]];
    let both = |a: [bool; 2], b: [bool; 2]| [a[0] && b[0], a[1] && b[1]];
    let unknown = [false; 2];
    if name.ends_with("exec_b32") {
        return with(with(zeros, destination, false), EXEC_LO, false);
    }
    let new_exec = match name {
        "s_and_saveexec_b64" => Some(either(operand, exec)),
        "s_or_saveexec_b64" | "s_xor_saveexec_b64" => Some(both(operand, exec)),
        "s_andn2_saveexec_b64" | "s_andn2_wrexec_b64" => Some(operand),
        "s_andn1_saveexec_b64" | "s_andn1_wrexec_b64" => Some(exec),
        _ if name.ends_with("exec_b64") => Some(unknown),
        _ => None,
    };
    if let Some(new_exec) = new_exec {
        let saved = if name.ends_with("wrexec_b64") {
            new_exec
        } else {
            exec
        };
        let zeros = with_pair(zeros, destination, saved);
        return with_pair(zeros, EXEC_LO, new_exec);
    }
    match name {
        "s_mov_b32" | "s_wqm_b32" => with(zeros, destination, single(source, literal, zeros)),
        "s_mov_b64" | "s_wqm_b64" => with_pair(zeros, destination, operand),
        "s_cmov_b32" => {
            let kept = has(zeros, destination) && single(source, literal, zeros);
            with(zeros, destination, kept)
        }
        "s_cmov_b64" => {
            let old = [
                has(zeros, destination),
                has(zeros, destination.wrapping_add(1)),
            ];
            with_pair(zeros, destination, both(old, operand))
        }
        "s_movreld_b32" | "s_movreld_b64" => 0,
        _ => forgotten(zeros, destination, count),
    }
}

/// The registers known to be zero after the SOP2 instruction `name`
/// writing `destination`, `count` registers, from source fields `sources`.
fn two_sources(
    name: &str,
    (destination, count): (u8, u8),
    [first, second]: [u16; 2],
    literal: u32,
    zeros: Zeros,
) -> Zeros {
    let wide = name.ends_with("_b64");
    let words = |field: u16| {
        if wide {
            pair(field, literal, zeros)
        } else {
            [single(field, literal, zeros), true]
        }
    };
    let (a, b) = (words(first), words(second));
    let result = match name {
        "s_and_b32" | "s_and_b64" => [a[0] || b[0], a[1] || b[1]],
        "s_or_b32" | "s_or_b64" | "s_xor_b32" | "s_xor_b64" | "s_cselect_b32" | "s_cselect_b64" => {
            [a[0] && b[0], a[1] && b[1]]
        }
        "s_andn2_b32" | "s_andn2_b64" => a,
        _ => [false; 2],
    };
    if wide {
        with_pair(zeros, destination, result)
    } else if matches!(
        name,
        "s_and_b32" | "s_or_b32" | "s_xor_b32" | "s_cselect_b32" | "s_andn2_b32"
    ) {
        with(zeros, destination, result[0])
    } else {
        forgotten(zeros, destination, count)
    }
}

/// The registers known to be zero after the vector instruction `name` in a
/// wave of 64 when `wave64`, else of 32: a lane mask it writes has zero
/// words where `EXEC` has, as only active lanes set their bits, and
/// scalars read from lanes are not known. A wave of 32 writes one word of
/// a mask and leaves the register after it as it was.
fn vector(instruction: &Instruction, name: &str, zeros: Zeros, wave64: bool) -> Zeros {
    let word = instruction.words[0];
    let exec = [has(zeros, EXEC_LO), has(zeros, EXEC_LO + 1)];
    let Some(op) = instruction.op() else {
        return 0;
    };
    if op.defs.first() == Some(&Ty::Exec) {
        return zeros;
    }
    if matches!(name, "v_readlane_b32" | "v_readfirstlane_b32") {
        let destination = if instruction.encoding == Encoding::Vop1 {
            byte(word, 17, 8)
        } else {
            byte(word, 0, 8)
        };
        return with(zeros, destination, false);
    }
    let mask = op.defs.iter().position(|&ty| ty == Ty::Mask);
    let Some(position) = mask else {
        return zeros;
    };
    let destination = match instruction.encoding {
        Encoding::Vop3 if position == 0 => byte(word, 0, 8),
        Encoding::Vop3 => byte(word, 8, 7),
        Encoding::Vopc if bits(word, 0, 9) == SDWA && bits(instruction.words[1], 15, 1) != 0 => {
            byte(instruction.words[1], 8, 7)
        }
        _ => VCC_LO,
    };
    if wave64 {
        with_pair(zeros, destination, exec)
    } else {
        with(zeros, destination, exec[0])
    }
}

#[cfg(test)]
mod tests {
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, LITERAL, compute, global, inline, run, sop1, sop2, sopc, sopp, v, vop1, vop2, vop3,
        vopc,
    };
    use crate::translate::translate;

    /// The register field of `VCC`'s low word.
    const VCC: u32 = 106;

    /// The register field of `EXEC`'s low word.
    const EXEC: u32 = 126;

    /// The source field of the inline float 1.0.
    const ONE: u32 = 242;

    /// The branch back to word `top` from the instruction about to be
    /// added at the end of `words`.
    fn back(words: &[u32], top: usize) -> u32 {
        let distance = i32::try_from(top).unwrap() - i32::try_from(words.len()).unwrap() - 1;
        sopp(
            "s_cbranch_scc1",
            u16::from_le_bytes([distance.to_le_bytes()[0], distance.to_le_bytes()[1]]),
        )
    }

    /// Eight rounds of a branch on some lanes under a saved mask, each
    /// adding to `v1`, then a store of it.
    fn saving() -> Vec<u32> {
        let mut words = vec![
            vop2("v_lshlrev_b32", 6, inline(2), v(0)),
            vop1("v_mov_b32", 1, inline(0)),
            sop1("s_mov_b32", 4, inline(8)),
        ];
        let top = words.len();
        words.extend([
            vopc("v_cmp_gt_u32", inline(5), 0),
            sop1("s_and_saveexec_b64", 6, VCC),
            vop2("v_add_nc_u32", 1, v(0), 1),
            sop1("s_mov_b64", EXEC, 6),
            vop2("v_add_nc_u32", 1, inline(1), 1),
            sop2("s_sub_u32", 4, 4, inline(1)),
            sopc("s_cmp_lg_u32", 4, inline(0)),
        ]);
        words.push(back(&words, top));
        words.extend(global("global_store_dword", 6, 1, 0, 0, 0, false));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// Eight rounds of a comparison choosing what each lane adds to `v2`,
    /// with no change of the mask in the loop, then a store of it.
    fn choosing() -> Vec<u32> {
        let mut words = vec![
            vop2("v_lshlrev_b32", 6, inline(2), v(0)),
            vop1("v_cvt_f32_u32", 1, v(0)),
            vop1("v_mov_b32", 2, inline(0)),
            vop1("v_mov_b32", 4, ONE),
            vop1("v_mov_b32", 5, LITERAL),
            2.0_f32.to_bits(),
            sop1("s_mov_b32", 4, inline(8)),
        ];
        let top = words.len();
        words.extend([
            vopc("v_cmp_gt_f32", LITERAL, 1),
            4.0_f32.to_bits(),
            vop2("v_cndmask_b32", 3, v(4), 5),
            vop2("v_add_f32", 2, v(2), 3),
            vop2("v_add_f32", 1, ONE, 1),
            sop2("s_sub_u32", 4, 4, inline(1)),
            sopc("s_cmp_lg_u32", 4, inline(0)),
        ]);
        words.push(back(&words, top));
        words.extend([vop1("v_cvt_u32_f32", 2, v(2))]);
        words.extend(global("global_store_dword", 6, 2, 0, 0, 0, false));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// `choosing` with `EXEC` parked in two lanes of `v10` before the loop
    /// and taken back after it, as a compiler parks scalars in lanes.
    fn parking() -> Vec<u32> {
        let mut words = vec![sop1("s_mov_b64", 2, EXEC)];
        words.extend(vop3("v_writelane_b32", 10, [2, inline(0), 0], 0));
        words.extend(vop3("v_writelane_b32", 10, [3, inline(1), 0], 0));
        let body = choosing();
        let (head, tail) = body.split_at(body.len() - 4);
        words.extend_from_slice(head);
        words.extend(vop3("v_readlane_b32", 2, [v(10), inline(0), 0], 0));
        words.extend(vop3("v_readlane_b32", 3, [v(10), inline(1), 0], 0));
        words.push(sop1("s_mov_b64", EXEC, 2));
        words.extend_from_slice(head.get(6..).unwrap_or(&[]));
        words.extend_from_slice(tail);
        words
    }

    /// A wave of 64 with no lanes in its second half leaves none of that
    /// half's work in its loops: the program is about as small as its wave
    /// of 32 form, and gives the same results.
    #[test]
    fn drops_empty_halves_in_loops() {
        let saved: Vec<u32> = (0..32)
            .map(|lane| if lane < 5 { 8 + 8 * lane } else { 8 })
            .collect();
        let chosen: Vec<u32> = (0..32_u32)
            .map(|lane| {
                (0..8)
                    .map(|round| if 4.0 > f64::from(lane + round) { 2 } else { 1 })
                    .sum()
            })
            .collect();
        let twice: Vec<u32> = (0..32_u32)
            .map(|lane| {
                (0..8)
                    .map(|round| {
                        if 4.0 > f64::from(lane + 8 + round) {
                            2
                        } else {
                            1
                        }
                    })
                    .sum::<u32>()
                    + chosen[usize::try_from(lane).unwrap()]
            })
            .collect();
        for (words, expected) in [(saving(), saved), (choosing(), chosen), (parking(), twice)] {
            let folded = translate(&compute(&words, true, 32, 0), &Signatures::default()).unwrap();
            let single = translate(&compute(&words, false, 32, 0), &Signatures::default()).unwrap();
            assert!(
                folded.container.len() <= single.container.len() + 256,
                "{} against {}",
                folded.container.len(),
                single.container.len()
            );
            for wave64 in [true, false] {
                let Some(memory) = run(&compute(&words, wave64, 32, 0), 1, &[BASE, 0], &[0; 32])
                else {
                    return;
                };
                assert_eq!(memory, expected, "wave of {}", if wave64 { 64 } else { 32 });
            }
        }
    }

    /// The analysis keeps `EXEC`'s high word known through the loops and
    /// the lanes it is parked in, and finds the lane reads that take it back.
    #[test]
    fn follows_parked_masks() {
        let words = parking();
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instructions = crate::isa::decode(&code).unwrap();
        let blocks = crate::translate::cfg::blocks(&instructions);
        let high = 1_u128 << (EXEC + 1);
        let known = super::known_zeros(&instructions, &blocks, high, true);
        assert!(known.entries.iter().all(|&entry| entry & high != 0));
        let reads: Vec<u32> = instructions
            .iter()
            .filter(|instruction| instruction.name() == "v_readlane_b32")
            .map(|instruction| instruction.offset)
            .collect();
        assert_eq!(
            &known.parked,
            &reads[1..],
            "only the high word's lane is known zero"
        );
    }

    /// A 32-bit operation forgets only the register it writes, and a 64-bit
    /// one, whatever its name ends in, the pair it writes.
    #[test]
    fn forgets_only_what_is_written() {
        let first = |words: [u32; 2]| {
            let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            crate::isa::decode(&code).unwrap().remove(0)
        };
        let known = 0b111_u128 << 10;
        let narrow = first([sop2("s_lshr_b32", 10, 10, inline(26)), sopp("s_endpgm", 0)]);
        assert_eq!(super::scalars_after(&narrow, known, true), 0b110 << 10);
        let wide = first([sop2("s_ashr_i64", 10, 10, inline(3)), sopp("s_endpgm", 0)]);
        assert_eq!(super::scalars_after(&wide, known, true), 0b100 << 10);
        let count = first([sop1("s_bcnt1_i32_b64", 10, 12), sopp("s_endpgm", 0)]);
        assert_eq!(super::scalars_after(&count, known, true), 0b110 << 10);
    }

    /// A comparison writing a lane mask to `s2` takes `s3` along in a wave
    /// of 64, where it is the mask's high word, and leaves it alone in a
    /// wave of 32.
    #[test]
    fn masks_of_32_write_one_register() {
        let mut words = vop3("v_cmp_gt_u32", 2, [inline(5), v(0), 0], 0).to_vec();
        words.push(sopp("s_endpgm", 0));
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let compare = crate::isa::decode(&code).unwrap().remove(0);
        let high = 1_u128 << (EXEC + 1);
        assert_eq!(super::scalars_after(&compare, high, false), high);
        assert_eq!(super::scalars_after(&compare, high, true), high | 1 << 3);
    }

    /// A wave of 32 that saves `EXEC` in `s3`, compares into `s2` and puts
    /// `EXEC` back after a branch has all its lanes again: the analysis once
    /// took `s3` for the comparison's high word, pinned it to zero where the
    /// branch joins, and no lane stored.
    #[test]
    fn keeps_a_saved_mask_beside_a_comparison_of_32() {
        let mut words = vec![
            vop2("v_lshlrev_b32", 6, inline(2), v(0)),
            vop1("v_mov_b32", 1, inline(0)),
            sop1("s_mov_b32", 3, EXEC),
        ];
        words.extend(vop3("v_cmp_gt_u32", 2, [inline(5), v(0), 0], 0));
        words.extend([
            sop1("s_mov_b32", EXEC, 2),
            sopp("s_cbranch_execz", 1),
            vop1("v_mov_b32", 1, inline(7)),
            sop1("s_mov_b32", EXEC, 3),
            vop2("v_add_nc_u32", 1, inline(1), 1),
        ]);
        words.extend(global("global_store_dword", 6, 1, 0, 0, 0, false));
        words.push(sopp("s_endpgm", 0));
        let expected: Vec<u32> = (0..32).map(|lane| if lane < 5 { 8 } else { 1 }).collect();
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &[0; 32]) else {
            return;
        };
        assert_eq!(memory, expected);
    }
}
