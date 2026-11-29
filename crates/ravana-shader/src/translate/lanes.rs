//! Values moved between lanes: the DPP forms of vector instructions,
//! `v_permlane16_b32`, `v_permlanex16_b32`, `ds_swizzle_b32` and
//! `ds_bpermute_b32`. Every move stays within a half of 32 console lanes,
//! which one PC wave holds, so a lane reads another PC lane: by a quad
//! operation when the move stays in a pixel program's quad, and otherwise
//! by a wave read. Pixel programs take their helper lanes into wave
//! operations, so helper lanes are read as the console reads them. The
//! reads stay out of branches, so every PC lane takes part in each. A mesh
//! group runs as whole PC waves, each lane carrying two console lanes, so
//! its moves are those of a compute program. A PC vertex wave may run with
//! fewer vertices than lanes, and lanes that do not run have no values to
//! read, where the console's lanes enabled past the vertices compute theirs;
//! vertex programs' moves are refused.

use super::vector::{Form, is_float, takes_extra_dword};
use super::{EXEC_HI, EXEC_LO, HOST_LANES, Refusal, Translator, vgpr_variable};
use crate::dxil::container::Kind;
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Predicate, Value};
use crate::isa::{Encoding, Instruction, Op, Ty, bits, byte, half};

/// The first source field of the DPP16 form.
const DPP16: u16 = 250;

/// The first source field of the DPP8 form that fetches inactive lanes.
const DPP8_FETCH: u16 = 234;

/// Why a move is refused that may read an inactive lane inside its row
/// without bound control or fetching inactive lanes: AMD's documents differ
/// on whether the lane then reads zero or keeps its destination.
const INACTIVE_READS: Refusal = Refusal::Feature("reads of inactive lanes without bound control");

/// Why a move in a vertex program is refused: a PC vertex wave may run
/// fewer lanes than it has, and a lane that does not run has no value.
const VERTEX_READS: Refusal = Refusal::Feature(
    "reads of other lanes in vertex programs, whose PC waves may run partly filled",
);

/// Why a move in a pixel program is refused that reads another lane while
/// every lane is enabled, outside the compiler's reductions: a lane the PC
/// does not run has no value, where the console's computes one.
pub(super) const ENABLED_READS: Refusal = Refusal::Feature(
    "reads of other lanes with every lane enabled, outside reductions, in pixel programs",
);

/// Which lane each lane `n` of a half, from 0 to 31, reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pattern {
    /// Lane `((n & and) | or) ^ xor`.
    Bitmask {
        /// The bits of `n` kept.
        and: u32,
        /// The bits then set.
        or: u32,
        /// The bits then flipped.
        xor: u32,
    },
    /// Lane `selects >> 2 * (n & 3) & 3` of `n`'s group of four.
    Quad(u32),
    /// Lane `selects >> 3 * (n & 7) & 7` of `n`'s group of eight.
    Eight(u32),
    /// Lane `selects >> 4 * (n & 15) & 15` of `n`'s row of 16, or of the
    /// half's other row.
    Rows {
        /// Four bits for each lane of a row.
        selects: u64,
        /// Whether lanes read the other row.
        across: bool,
    },
    /// Lane `n + k`, none past the end of `n`'s row of 16.
    ShiftLeft(u32),
    /// Lane `n - k`, none before the start of `n`'s row of 16.
    ShiftRight(u32),
    /// Lane `n - k` of `n`'s row of 16, wrapping round it.
    Rotate(u32),
}

/// The pattern in which every lane reads itself.
const IDENTITY: Pattern = Pattern::Bitmask {
    and: 31,
    or: 0,
    xor: 0,
};

/// How quad operations make a pattern that stays within each quad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuadPlan {
    /// Every lane reads lane `k` of its quad.
    Broadcast(u32),
    /// Each lane reads the lane of its quad whose index differs from its own
    /// by an exclusive or of two bits, given for lanes 0 to 7 in turn and
    /// repeating.
    Swaps(u32),
}

impl Pattern {
    /// The lane lane `lane` reads, `None` when that lies outside its row.
    fn source(self, lane: u32) -> Option<u32> {
        let position = lane & 15;
        match self {
            Self::Bitmask { and, or, xor } => Some(((lane & and) | or) ^ xor),
            Self::Quad(selects) => Some((lane & !3) | ((selects >> (2 * (lane & 3))) & 3)),
            Self::Eight(selects) => Some((lane & !7) | ((selects >> (3 * (lane & 7))) & 7)),
            Self::Rows { selects, across } => {
                let row = (lane & 16) ^ if across { 16 } else { 0 };
                let select = (selects >> (4 * position)) & 15;
                Some(row | u32::try_from(select).unwrap_or(0))
            }
            Self::ShiftLeft(count) => (position + count < 16).then(|| lane + count),
            Self::ShiftRight(count) => (position >= count).then(|| lane - count),
            Self::Rotate(count) => Some((lane & !15) | (position.wrapping_sub(count) & 15)),
        }
    }

    /// The pattern as a bitmask when each bit of the lane read depends on
    /// the same bit of the reading lane alone, which is cheaper to compute;
    /// otherwise itself.
    fn simplified(self) -> Self {
        let (mut and, mut or, mut xor) = (0, 0, 0);
        for bit in 0..5 {
            let (mut clear, mut set) = (None, None);
            for lane in 0..HOST_LANES {
                let Some(source) = self.source(lane) else {
                    return self;
                };
                let read = (source >> bit) & 1;
                let seen = if (lane >> bit) & 1 == 0 {
                    &mut clear
                } else {
                    &mut set
                };
                if seen.is_some_and(|earlier| earlier != read) {
                    return self;
                }
                *seen = Some(read);
            }
            let flag = 1 << bit;
            match (clear, set) {
                (Some(0), Some(1)) => and |= flag,
                (Some(1), Some(0)) => {
                    and |= flag;
                    xor |= flag;
                }
                (Some(1), Some(1)) => or |= flag,
                _ => {}
            }
        }
        Self::Bitmask { and, or, xor }
    }

    /// Whether some lane's source lies outside its row.
    fn leaves_rows(self) -> bool {
        (0..HOST_LANES).any(|lane| self.source(lane).is_none())
    }

    /// How quad operations make the pattern, `None` when it leaves a quad.
    fn quad_plan(self) -> Option<QuadPlan> {
        let within = |lane: u32| self.source(lane).filter(|source| source >> 2 == lane >> 2);
        let sources: Vec<u32> = (0..HOST_LANES).map(within).collect::<Option<_>>()?;
        let first = sources.first().map(|source| source & 3)?;
        if sources.iter().all(|source| source & 3 == first) {
            return Some(QuadPlan::Broadcast(first));
        }
        let distance = |lane: u32| within(lane).map_or(0, |source| (lane ^ source) & 3);
        if (0..HOST_LANES).any(|lane| distance(lane) != distance(lane & 7)) {
            return None;
        }
        Some(QuadPlan::Swaps((0..8).fold(0, |table, lane| {
            table | (distance(lane) << (2 * lane))
        })))
    }
}

/// How the first source of a DPP form reads another lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Lanes {
    /// The vector register read.
    register: u8,
    /// The lane each lane reads.
    pattern: Pattern,
    /// Whether inactive lanes are read as they hold, rather than as zero.
    fetch_inactive: bool,
    /// Whether a lane whose source lies outside its row or is inactive
    /// reads zero, rather than leaving its destination as it was.
    bound_zero: bool,
    /// The rows of 16 lanes written, a bit each from the wave's first.
    rows: u32,
    /// The lanes written by their position in a row over four, a bit each.
    banks: u32,
}

impl Lanes {
    /// The DPP dword `extra` of the form whose first source field is
    /// `field`.
    fn decode(field: u16, extra: u32) -> Result<Self, Refusal> {
        let register = byte(extra, 0, 8);
        if field != DPP16 {
            return Ok(Self {
                register,
                pattern: Pattern::Eight(bits(extra, 8, 24)).simplified(),
                fetch_inactive: field == DPP8_FETCH,
                bound_zero: true,
                rows: 0xF,
                banks: 0xF,
            });
        }
        let control = bits(extra, 8, 9);
        let pattern = match control {
            0x000..=0x0FF => Pattern::Quad(control),
            0x101..=0x10F => Pattern::ShiftLeft(control & 15),
            0x111..=0x11F => Pattern::ShiftRight(control & 15),
            0x121..=0x12F => Pattern::Rotate(control & 15),
            0x140 => Pattern::Bitmask {
                and: 31,
                or: 0,
                xor: 15,
            },
            0x141 => Pattern::Bitmask {
                and: 31,
                or: 0,
                xor: 7,
            },
            _ => return Err(Refusal::Feature("DPP controls RDNA2 does not define")),
        };
        let lanes = Self {
            register,
            pattern: pattern.simplified(),
            fetch_inactive: bits(extra, 18, 1) != 0,
            bound_zero: bits(extra, 19, 1) != 0,
            rows: bits(extra, 28, 4),
            banks: bits(extra, 24, 4),
        };
        if lanes.fetch_inactive && lanes.pattern.leaves_rows() {
            return Err(Refusal::Feature("DPP row shifts that fetch inactive lanes"));
        }
        Ok(lanes)
    }

    /// Whether a lane may read zero in place of its source's value.
    fn may_read_zero(self) -> bool {
        self.bound_zero && (!self.fetch_inactive || self.pattern.leaves_rows())
    }

    /// Whether every active lane writes its result.
    fn writes_every_lane(self) -> bool {
        self.bound_zero && self.rows == 0xF && self.banks == 0xF
    }
}

impl Form {
    /// Takes the DPP dword after `instruction`, whose first source field
    /// `field` names DPP8, DPP8 fetching inactive lanes, or DPP16, for `op`
    /// reading `uses`.
    ///
    /// # Errors
    ///
    /// Refuses comparisons, opcodes that cannot take the dword, controls
    /// RDNA2 does not define, and modifiers whose effect on a zero read in
    /// place of a source AMD's documents leave open.
    pub(super) fn take_lanes(
        &mut self,
        instruction: &Instruction,
        op: &Op,
        uses: &[Ty],
        field: u16,
    ) -> Result<(), Refusal> {
        if instruction.encoding == Encoding::Vopc {
            return Err(Refusal::Feature("DPP comparisons"));
        }
        if !takes_extra_dword(op) {
            return Err(Refusal::Feature("DPP on opcodes that cannot take it"));
        }
        let [_, extra, ..] = instruction.words;
        let lanes = Lanes::decode(field, extra)?;
        if let Some(first) = self.sources.first_mut() {
            first.field = 256 + u16::from(lanes.register);
        }
        if field == DPP16 {
            for (index, source) in (0..).zip(self.sources.iter_mut().take(2)) {
                source.negate = bits(extra, 20 + 2 * index, 1) != 0;
                source.absolute = bits(extra, 21 + 2 * index, 1) != 0;
            }
        }
        let modified_integer = self
            .sources
            .iter()
            .zip(uses)
            .any(|(source, &ty)| (source.negate || source.absolute) && !is_float(ty));
        if modified_integer {
            return Err(Refusal::Feature("DPP float modifiers on integers"));
        }
        if self.sources.first().is_some_and(|first| first.negate) && lanes.may_read_zero() {
            return Err(Refusal::Feature("negated DPP sources that may read zero"));
        }
        if op.defs.get(1) == Some(&Ty::Mask) && !lanes.writes_every_lane() {
            return Err(Refusal::Feature("DPP carries that may leave lanes"));
        }
        self.lanes = Some(lanes);
        Ok(())
    }
}

impl Translator<'_> {
    /// `value` as lane `lane` of the PC wave holds it.
    pub(super) fn read_lane_at(&mut self, value: Value, lane: Value) -> Value {
        let int = self.types.int;
        self.call(
            Operation::WaveReadLaneAt,
            int,
            int,
            &[int, int],
            &[value, lane],
        )
    }

    /// `value` as lane `lane` of a wave the PC may run partly filled holds
    /// it: in the compiler's reductions, by way of the lanes the PC runs;
    /// elsewhere as the lane holds it, refused while every lane is enabled.
    ///
    /// # Errors
    ///
    /// Returns [`ENABLED_READS`] for a read outside the reductions while
    /// every lane is enabled.
    pub(super) fn present_read(&mut self, value: Value, lane: Value) -> Result<Value, Refusal> {
        if let Some(read) = self.group_reads.get(&self.at).copied() {
            return Ok(self.group_read(value, lane, read));
        }
        if self.known_exec(0) == Some(u32::MAX) {
            return Err(ENABLED_READS);
        }
        Ok(self.read_lane_at(value, lane))
    }

    /// The execution mask of `half` when it is known while translating.
    pub(super) fn known_exec(&mut self, half: u8) -> Option<u32> {
        if self.exec_full {
            return Some(u32::MAX);
        }
        let exec = self.scalar(if half == 0 { EXEC_LO } else { EXEC_HI });
        self.module
            .int_value(exec)
            .and_then(|value| u32::try_from(value & 0xFFFF_FFFF).ok())
    }

    /// Whether lane `lane`, from 0 to 31, of `half` is active.
    pub(super) fn exec_bit(&mut self, half: u8, lane: Value) -> Value {
        match self.known_exec(half) {
            Some(u32::MAX) => self.module.bool(true),
            Some(0) => self.module.bool(false),
            _ => {
                let exec = self.scalar(if half == 0 { EXEC_LO } else { EXEC_HI });
                let shifted = self.binary(Binary::LShr, exec, lane);
                let one = self.int(1);
                let bit = self.binary(Binary::And, shifted, one);
                let zero = self.int(0);
                self.compare(Predicate::Ne, bit, zero)
            }
        }
    }

    /// Whether this lane's `half` is active, folded where the mask is
    /// known.
    pub(super) fn lane_active(&mut self, half: u8) -> Value {
        match self.known_exec(half) {
            Some(u32::MAX) => self.module.bool(true),
            Some(0) => self.module.bool(false),
            _ => self.active(half),
        }
    }

    /// Sets vector register `register` of `half` to `value` where `enable`
    /// holds, `enable` including that the lane is active.
    pub(super) fn set_vgpr_where(&mut self, register: u8, half: u8, value: Value, enable: Value) {
        let old = self.vgpr(register, half);
        let new = self.select(enable, value, old);
        self.write(vgpr_variable(register, half), new);
        self.forget_slots(register);
    }

    /// The bit of `mask` this lane's `index` names.
    fn mask_has(&mut self, mask: u32, index: Value) -> Value {
        let mask = self.int(mask);
        let shifted = self.binary(Binary::LShr, mask, index);
        let one = self.int(1);
        let bit = self.binary(Binary::And, shifted, one);
        let zero = self.int(0);
        self.compare(Predicate::Ne, bit, zero)
    }

    /// The lane this lane reads of its group of `group` lanes, `width` bits
    /// of `selects` naming it for each lane of a group in turn.
    fn group_lane(&mut self, selects: Value, width: u32, group: u32) -> Value {
        let lane = self.lane;
        let low = self.int(group - 1);
        let within = self.binary(Binary::And, lane, low);
        let size = self.int(width);
        let shift = self.binary(Binary::Mul, within, size);
        let shifted = self.binary(Binary::LShr, selects, shift);
        let picked = self.binary(Binary::And, shifted, low);
        let base_mask = self.int((HOST_LANES - 1) & !(group - 1));
        let base = self.binary(Binary::And, lane, base_mask);
        self.binary(Binary::Or, base, picked)
    }

    /// The lane this lane reads under `v_permlane16_b32`, or
    /// `v_permlanex16_b32` when `across`, from the lane selects `low` and
    /// `high`.
    fn row_lane(&mut self, low: Value, high: Value, across: bool) -> Value {
        let lane = self.lane;
        let eight = self.int(8);
        let upper = self.binary(Binary::And, lane, eight);
        let zero = self.int(0);
        let in_upper = self.compare(Predicate::Ne, upper, zero);
        let word = self.select(in_upper, high, low);
        let seven = self.int(7);
        let within = self.binary(Binary::And, lane, seven);
        let two = self.int(2);
        let shift = self.binary(Binary::Shl, within, two);
        let shifted = self.binary(Binary::LShr, word, shift);
        let fifteen = self.int(15);
        let select = self.binary(Binary::And, shifted, fifteen);
        let sixteen = self.int(16);
        let row = self.binary(Binary::And, lane, sixteen);
        let row = if across {
            self.binary(Binary::Xor, row, sixteen)
        } else {
            row
        };
        self.binary(Binary::Or, row, select)
    }

    /// The lane this lane reads under `pattern`, kept within the half, and
    /// whether it lies inside the lane's row.
    fn source_lane(&mut self, pattern: Pattern) -> (Value, Value) {
        let lane = self.lane;
        let inside = self.module.bool(true);
        match pattern {
            Pattern::Bitmask { and, or, xor } => {
                let kept = if and == HOST_LANES - 1 {
                    lane
                } else {
                    let and = self.int(and);
                    self.binary(Binary::And, lane, and)
                };
                let or = self.int(or);
                let set = self.binary(Binary::Or, kept, or);
                let xor = self.int(xor);
                (self.binary(Binary::Xor, set, xor), inside)
            }
            Pattern::Quad(selects) => {
                let selects = self.int(selects);
                (self.group_lane(selects, 2, 4), inside)
            }
            Pattern::Eight(selects) => {
                let selects = self.int(selects);
                (self.group_lane(selects, 3, 8), inside)
            }
            Pattern::Rows { selects, across } => {
                let low = self.int(u32::try_from(selects & 0xFFFF_FFFF).unwrap_or(0));
                let high = self.int(u32::try_from(selects >> 32).unwrap_or(0));
                (self.row_lane(low, high, across), inside)
            }
            Pattern::ShiftLeft(count) | Pattern::ShiftRight(count) => {
                let fifteen = self.int(15);
                let position = self.binary(Binary::And, lane, fifteen);
                let amount = self.int(count);
                let (inside, source) = if matches!(pattern, Pattern::ShiftLeft(_)) {
                    let room = self.int(16 - count);
                    (
                        self.compare(Predicate::ULt, position, room),
                        self.binary(Binary::Add, lane, amount),
                    )
                } else {
                    (
                        self.compare(Predicate::UGe, position, amount),
                        self.binary(Binary::Sub, lane, amount),
                    )
                };
                (self.select(inside, source, lane), inside)
            }
            Pattern::Rotate(count) => {
                let amount = self.int(count);
                let back = self.binary(Binary::Sub, lane, amount);
                let fifteen = self.int(15);
                let position = self.binary(Binary::And, back, fifteen);
                let sixteen = self.int(16);
                let row = self.binary(Binary::And, lane, sixteen);
                (self.binary(Binary::Or, row, position), inside)
            }
        }
    }

    /// `value`, one half's register, as lane `lane` holds it, `pattern`
    /// naming that lane.
    ///
    /// # Errors
    ///
    /// Refuses moves in vertex programs.
    fn read_pattern(
        &mut self,
        value: Value,
        pattern: Pattern,
        lane: Value,
    ) -> Result<Value, Refusal> {
        if pattern == IDENTITY {
            return Ok(value);
        }
        match (self.kind, pattern.quad_plan()) {
            (Kind::Pixel, Some(plan)) => Ok(self.read_quad(value, plan)),
            (Kind::Vertex, _) => Err(VERTEX_READS),
            _ if self.present.is_some() => self.present_read(value, lane),
            _ => Ok(self.read_lane_at(value, lane)),
        }
    }

    /// `value` as the lane of its quad `plan` names holds it.
    fn read_quad(&mut self, value: Value, plan: QuadPlan) -> Value {
        let int = self.types.int;
        let byte = self.types.byte;
        match plan {
            QuadPlan::Broadcast(quad_lane) => {
                let quad_lane = self.int(quad_lane);
                self.call(
                    Operation::QuadReadLaneAt,
                    int,
                    int,
                    &[int, int],
                    &[value, quad_lane],
                )
            }
            QuadPlan::Swaps(table) => {
                let distances: Vec<u32> = (0..8).map(|lane| (table >> (2 * lane)) & 3).collect();
                let keeps = distances.contains(&0);
                let used: Vec<u32> = (1..4)
                    .filter(|distance| distances.contains(distance))
                    .collect();
                let swap = |translator: &mut Self, distance: u32| {
                    let kind = translator
                        .module
                        .i8(u8::try_from(distance - 1).unwrap_or(0));
                    translator.call(Operation::QuadOp, int, int, &[int, byte], &[value, kind])
                };
                if let [distance] = used.as_slice()
                    && !keeps
                {
                    return swap(self, *distance);
                }
                let table = self.int(table);
                let seven = self.int(7);
                let within = self.binary(Binary::And, self.lane, seven);
                let one = self.int(1);
                let shift = self.binary(Binary::Shl, within, one);
                let shifted = self.binary(Binary::LShr, table, shift);
                let three = self.int(3);
                let distance_here = self.binary(Binary::And, shifted, three);
                let mut result = value;
                for distance in used {
                    let swapped = swap(self, distance);
                    let wanted = self.int(distance);
                    let chosen = self.compare(Predicate::Eq, distance_here, wanted);
                    result = self.select(chosen, swapped, result);
                }
                result
            }
        }
    }

    /// Refuses a move without bound control or fetching inactive lanes that
    /// may read an inactive source inside its row into a lane it writes;
    /// `writes` gives the lanes the write masks let through.
    fn check_inactive_reads(
        &mut self,
        pattern: Pattern,
        half: u8,
        writes: impl Fn(u32) -> bool,
    ) -> Result<(), Refusal> {
        let exec = self.known_exec(half).ok_or(INACTIVE_READS)?;
        let active = |lane: u32| (exec >> lane) & 1 != 0;
        let unclear = (0..HOST_LANES).any(|lane| {
            active(lane)
                && writes(lane)
                && pattern.source(lane).is_some_and(|source| !active(source))
        });
        if unclear { Err(INACTIVE_READS) } else { Ok(()) }
    }

    /// The first source of a DPP form in `half`, read from another lane, and
    /// whether this lane writes its result.
    ///
    /// # Errors
    ///
    /// Refuses reads of inactive lanes AMD's documents leave open, and reads
    /// of other lanes in vertex programs.
    pub(super) fn moved_source(
        &mut self,
        lanes: Lanes,
        half: u8,
    ) -> Result<(Value, Value), Refusal> {
        let rows = (lanes.rows >> (2 * u32::from(half))) & 3;
        if !lanes.bound_zero && !lanes.fetch_inactive {
            self.check_inactive_reads(lanes.pattern, half, |lane| {
                (rows >> (lane >> 4)) & 1 != 0 && (lanes.banks >> ((lane >> 2) & 3)) & 1 != 0
            })?;
        }
        let value = self.vgpr(lanes.register, half);
        let (lane, inside) = self.source_lane(lanes.pattern);
        let read = self.read_pattern(value, lanes.pattern, lane)?;
        let valid = if lanes.fetch_inactive {
            inside
        } else {
            let active = self.exec_bit(half, lane);
            self.binary(Binary::And, inside, active)
        };
        let source = if lanes.bound_zero {
            let zero = self.int(0);
            self.select(valid, read, zero)
        } else {
            read
        };
        let mut enable = self.lane_active(half);
        if rows != 3 {
            let four = self.int(4);
            let row = self.binary(Binary::LShr, self.lane, four);
            let written = self.mask_has(rows, row);
            enable = self.binary(Binary::And, enable, written);
        }
        if lanes.banks != 0xF {
            let two = self.int(2);
            let quarter = self.binary(Binary::LShr, self.lane, two);
            let three = self.int(3);
            let bank = self.binary(Binary::And, quarter, three);
            let written = self.mask_has(lanes.banks, bank);
            enable = self.binary(Binary::And, enable, written);
        }
        if !lanes.bound_zero {
            enable = self.binary(Binary::And, enable, valid);
        }
        Ok((source, enable))
    }

    /// Lowers `v_permlane16_b32` and `v_permlanex16_b32`: each lane reads
    /// the lane of its row, or of the other row of its half, that the lane
    /// selects in two scalar sources name. Fetching inactive lanes and bound
    /// control sit in the first two `op_sel` bits.
    pub(super) fn permute_lanes(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let [first, second, ..] = instruction.words;
        if bits(first, 8, 3) != 0 || bits(first, 15, 1) != 0 || bits(second, 27, 5) != 0 {
            return Err(Refusal::Feature("modifiers on lane permutes"));
        }
        let (source, low, high) = (half(second, 0, 9), half(second, 9, 9), half(second, 18, 9));
        if source < 256 || low >= 256 || high >= 256 {
            return Err(Refusal::Feature(
                "lane permutes other than of a vector register by scalars",
            ));
        }
        let register = u8::try_from(source - 256).unwrap_or(0);
        let destination = byte(first, 0, 8);
        let fetch_inactive = bits(first, 11, 1) != 0;
        let bound_zero = bits(first, 12, 1) != 0;
        let across = op.name == "v_permlanex16_b32";
        let literal = instruction.literal();
        let low = self.source(low, Ty::U32, 0, literal)?;
        let high = self.source(high, Ty::U32, 0, literal)?;
        let pattern = match (self.module.int_value(low), self.module.int_value(high)) {
            (Some(low), Some(high)) => {
                let low = low.cast_unsigned() & 0xFFFF_FFFF;
                let selects = low | (high.cast_unsigned() << 32);
                Some(Pattern::Rows { selects, across }.simplified())
            }
            _ => None,
        };
        for half in 0..self.halves {
            let value = self.vgpr(register, half);
            let (read, lane) = if let Some(pattern) = pattern {
                if !bound_zero && !fetch_inactive {
                    self.check_inactive_reads(pattern, half, |_| true)?;
                }
                let (lane, _) = self.source_lane(pattern);
                (self.read_pattern(value, pattern, lane)?, lane)
            } else {
                if self.kind == Kind::Vertex {
                    return Err(VERTEX_READS);
                }
                if !bound_zero && !fetch_inactive && self.known_exec(half) != Some(u32::MAX) {
                    return Err(INACTIVE_READS);
                }
                let lane = self.row_lane(low, high, across);
                let read = if self.present.is_some() {
                    self.present_read(value, lane)?
                } else {
                    self.read_lane_at(value, lane)
                };
                (read, lane)
            };
            let fetched = if fetch_inactive {
                self.module.bool(true)
            } else {
                self.exec_bit(half, lane)
            };
            let zero = self.int(0);
            let moved = self.select(fetched, read, zero);
            let mut enable = self.lane_active(half);
            if !bound_zero {
                enable = self.binary(Binary::And, enable, fetched);
            }
            self.set_vgpr_where(destination, half, moved, enable);
        }
        Ok(())
    }

    /// Lowers `ds_swizzle_b32`: each lane reads the address register of the
    /// lane its offset names, in groups of four or by masks over the half,
    /// and zero from an inactive lane. It touches no data share memory.
    pub(super) fn swizzle(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let [first, second, ..] = instruction.words;
        let offset = bits(first, 0, 16);
        if offset >= 0xC000 {
            return Err(Refusal::Feature("swizzle rotate and FFT modes"));
        }
        let pattern = if offset & 0x8000 != 0 {
            Pattern::Quad(offset & 0xFF)
        } else {
            Pattern::Bitmask {
                and: offset & 31,
                or: (offset >> 5) & 31,
                xor: (offset >> 10) & 31,
            }
        }
        .simplified();
        let (source, destination) = (byte(second, 0, 8), byte(second, 24, 8));
        let (lane, _) = self.source_lane(pattern);
        for half in 0..self.halves {
            let value = self.vgpr(source, half);
            let read = self.read_pattern(value, pattern, lane)?;
            let valid = self.exec_bit(half, lane);
            let zero = self.int(0);
            let moved = self.select(valid, read, zero);
            self.set_vgpr(destination, half, moved);
        }
        Ok(())
    }

    /// Lowers `ds_bpermute_b32`: each lane reads the data register of the
    /// lane its address names in dwords, within its half, and zero from an
    /// inactive lane.
    pub(super) fn backward_permute(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        if self.halves == 2 {
            return Err(Refusal::Feature("ds_bpermute_b32 in waves of 64"));
        }
        if self.kind == Kind::Vertex {
            return Err(VERTEX_READS);
        }
        let [first, second, ..] = instruction.words;
        let offset = self.int(bits(first, 0, 16));
        let address = self.vgpr(byte(second, 0, 8), 0);
        let data = self.vgpr(byte(second, 8, 8), 0);
        let destination = byte(second, 24, 8);
        let byte_address = self.binary(Binary::Add, address, offset);
        let two = self.int(2);
        let index = self.binary(Binary::LShr, byte_address, two);
        let last = self.int(HOST_LANES - 1);
        let lane = self.binary(Binary::And, index, last);
        let read = if self.present.is_some() {
            self.present_read(data, lane)?
        } else {
            self.read_lane_at(data, lane)
        };
        let valid = self.exec_bit(0, lane);
        let zero = self.int(0);
        let moved = self.select(valid, read, zero);
        self.set_vgpr(destination, 0, moved);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Pattern, QuadPlan};
    use crate::isa::listing;
    use crate::signature::Signatures;
    use crate::translate::run::{
        DPP8, DPP8_FETCH, DPP16, LITERAL, SLOT, addresses, compute, dpp8, dpp16, ds, inline,
        results, sop1, sopc, sopp, store, stored, v, vop1, vop2, vop3, vopc,
    };
    use crate::translate::{Refusal, translate};

    /// The register field of `EXEC`'s low half.
    const EXEC_LO: u32 = 126;

    /// The register field of `EXEC`'s high half.
    const EXEC_HI: u32 = 127;

    /// The mark of a value lanes not written keep, with the lane in the low
    /// bits.
    const KEPT: u32 = 0xEEEE_0000;

    /// The selects of the three DPP8 steps of the compiler's reductions.
    const REDUCTION: [[u32; 8]; 3] = [
        [1, 0, 3, 2, 5, 4, 7, 6],
        [2, 2, 0, 0, 6, 6, 4, 4],
        [4, 4, 4, 4, 0, 0, 0, 0],
    ];

    /// `value` as an index.
    fn index(value: u32) -> usize {
        usize::try_from(value).unwrap()
    }

    /// The value lane `lane` starts with in `v1`.
    fn start(lane: usize) -> u32 {
        u32::try_from(lane).unwrap().wrapping_mul(0x0001_0307) ^ 0xA5C3_0000
    }

    /// The value a register preset to [`KEPT`] holds in lane `lane`.
    fn kept(lane: usize) -> u32 {
        KEPT | u32::try_from(lane).unwrap()
    }

    /// Whether lane `lane` is active under the scattered mask `v7` makes.
    fn scattered(lane: usize) -> bool {
        (lane * 0x9E) & 8 != 0
    }

    /// The code every test starts with: `v3` and `v4` the addresses of a
    /// lane's results, `v1` its starting value, and `v7` its bit of a
    /// scattered mask.
    fn prologue() -> Vec<u32> {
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
        words
    }

    /// Code presetting vector register `register` to [`KEPT`] and the lane.
    fn preset(register: u32) -> [u32; 2] {
        [vop2("v_or_b32", register, LITERAL, v(0)), KEPT]
    }

    /// Code setting the execution mask of a wave of 64 lanes or 32 to `low`
    /// and `high`.
    fn set_exec(low: u32, high: u32, wave64: bool) -> Vec<u32> {
        let mut words = vec![sop1("s_mov_b32", EXEC_LO, LITERAL), low];
        if wave64 {
            words.extend([sop1("s_mov_b32", EXEC_HI, LITERAL), high]);
        }
        words
    }

    /// The lane lane `lane` reads under DPP16 `control`, from AMD's table;
    /// `None` outside its row.
    fn dpp16_source(control: u32, lane: usize) -> Option<usize> {
        let position = lane & 15;
        let count = index(control & 15);
        match control {
            0..=0xFF => Some((lane & !3) | index((control >> (2 * (lane & 3))) & 3)),
            0x101..=0x10F => (position + count < 16).then(|| lane + count),
            0x111..=0x11F => (position >= count).then(|| lane - count),
            0x121..=0x12F => Some((lane & !15) | ((position + 16 - count) & 15)),
            0x140 => Some((lane & !15) | (15 - position)),
            0x141 => Some((lane & !7) | (7 - (lane & 7))),
            _ => None,
        }
    }

    /// The lane lane `lane` reads under DPP8 `selects`.
    fn dpp8_source(selects: [u32; 8], lane: usize) -> usize {
        (lane & !7) | index(selects[lane & 7])
    }

    /// The lane lane `lane` reads under `v_permlane16_b32`, or
    /// `v_permlanex16_b32` when `across`, with the lane selects `selects`.
    fn permute_source(selects: u64, across: bool, lane: usize) -> usize {
        let row = (lane & 16) ^ if across { 16 } else { 0 };
        let select = usize::try_from((selects >> (4 * (lane & 15))) & 15).unwrap();
        (lane & 32) | row | select
    }

    /// What a lane gets from a move under the scattered mask: its old value
    /// when inactive, else `value` of `source`, or zero when that is
    /// inactive and inactive lanes are not fetched.
    fn under_mask(values: &[u32], lane: usize, source: usize, fetch: bool) -> u32 {
        match (scattered(lane), fetch || scattered(source)) {
            (false, _) => kept(lane),
            (true, false) => 0,
            (true, true) => values[source],
        }
    }

    /// The compiler's wave reduction: three DPP8 steps, a row mirror with
    /// bound control, a permute across rows and lane reads leave each lane
    /// the sum of all lanes, in waves of 32 and 64.
    #[test]
    fn reduces_a_wave() {
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let saveexec = if wave64 {
                "s_or_saveexec_b64"
            } else {
                "s_or_saveexec_b32"
            };
            let mut words = prologue();
            words.push(sop1(saveexec, 10, inline(-1)));
            for (slot, selects) in (0..).zip(REDUCTION) {
                words.extend([vop2("v_add_nc_u32", 1, DPP8, v(1)), dpp8(1, selects)]);
                words.extend(store(1, slot));
            }
            words.extend([
                vop2("v_add_nc_u32", 1, DPP16, v(1)),
                dpp16(1, 0x140, true, false, [0xF, 0xF]),
            ]);
            words.extend(store(1, 3));
            words.extend(vop3(
                "v_permlanex16_b32",
                2,
                [v(1), inline(0), inline(0)],
                0,
            ));
            words.push(vop2("v_add_nc_u32", 1, v(2), v(1)));
            words.extend(store(1, 4));
            if wave64 {
                words.extend(vop3("v_readlane_b32", 12, [v(1), inline(32), 0], 0));
                words.push(vop2("v_add_nc_u32", 1, 12, v(1)));
            }
            words.extend(vop3("v_readlane_b32", 12, [v(1), inline(0), 0], 0));
            words.push(vop1("v_mov_b32", 5, 12));
            words.extend(store(5, 5));
            words.push(sopp("s_endpgm", 0));
            let Some(memory) = results(&words, wave64, &[]) else {
                return;
            };
            let mut values: Vec<u32> = (0..lanes).map(start).collect();
            let mut expected = Vec::new();
            for selects in REDUCTION {
                values = (0..lanes)
                    .map(|lane| values[dpp8_source(selects, lane)].wrapping_add(values[lane]))
                    .collect();
                expected.push(values.clone());
            }
            values = (0..lanes)
                .map(|lane| values[dpp16_source(0x140, lane).unwrap()].wrapping_add(values[lane]))
                .collect();
            expected.push(values.clone());
            values = (0..lanes)
                .map(|lane| values[permute_source(0, true, lane)].wrapping_add(values[lane]))
                .collect();
            expected.push(values.clone());
            if wave64 {
                let upper = values[32];
                values = values
                    .iter()
                    .map(|value| value.wrapping_add(upper))
                    .collect();
            }
            expected.push(vec![values[0]; lanes]);
            for (step, want) in expected.iter().enumerate() {
                assert_eq!(
                    stored(&memory, step, lanes),
                    &want[..],
                    "step {step}, wave of {lanes}"
                );
            }
        }
    }

    /// The compiler's prefix sum: row shifts with and without bound control,
    /// a permute across rows fetching inactive lanes under a partial mask,
    /// and a lane read leave each lane the sum of the lanes before it.
    #[test]
    fn sums_the_lanes_before() {
        let mut words = prologue();
        words.push(sop1("s_or_saveexec_b64", 10, inline(-1)));
        words.push(vop1("v_mov_b32", 2, v(1)));
        for (shift, bound) in [(1, true), (2, false), (4, false), (8, false)] {
            words.extend([
                vop2("v_add_nc_u32", 2, DPP16, v(2)),
                dpp16(2, 0x110 | shift, bound, false, [0xF, 0xF]),
            ]);
        }
        words.extend(store(2, 0));
        words.extend(set_exec(0xFFFF_0000, 0xFFFF_0000, true));
        words.extend(vop3(
            "v_permlanex16_b32",
            5,
            [v(2), inline(-1), inline(-1)],
            0b1001,
        ));
        words.push(vop2("v_add_nc_u32", 2, v(5), v(2)));
        words.extend(vop3("v_readlane_b32", 12, [v(2), inline(31), 0], 0));
        words.extend(set_exec(0, u32::MAX, true));
        words.push(vop2("v_add_nc_u32", 2, 12, v(2)));
        words.extend(set_exec(u32::MAX, u32::MAX, true));
        words.push(vop2("v_sub_nc_u32", 2, v(2), v(1)));
        words.extend(store(2, 1));
        words.push(sopp("s_endpgm", 0));
        let Some(memory) = results(&words, true, &[]) else {
            return;
        };
        let values: Vec<u32> = (0..SLOT).map(start).collect();
        let total = |lanes: &[u32]| {
            lanes
                .iter()
                .fold(0_u32, |sum, &value| sum.wrapping_add(value))
        };
        let rows: Vec<u32> = (0..SLOT)
            .map(|lane| total(&values[lane & !15..=lane]))
            .collect();
        let before: Vec<u32> = (0..SLOT).map(|lane| total(&values[..lane])).collect();
        assert_eq!(stored(&memory, 0, SLOT), &rows[..]);
        assert_eq!(stored(&memory, 1, SLOT), &before[..]);
    }

    /// Each DPP16 control moves values as AMD's table says, a missing source
    /// reading zero with bound control and leaving the lane without it, and
    /// float modifiers apply to the lane's operands.
    #[test]
    fn moves_through_each_dpp16_control() {
        let controls = [
            (0xB1, true, true),
            (0x4E, true, true),
            (0x1B, true, true),
            (0x60, true, false),
            (0x103, true, false),
            (0x10F, false, false),
            (0x112, false, false),
            (0x125, false, true),
            (0x140, false, false),
            (0x141, true, false),
        ];
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let saveexec = if wave64 {
                "s_or_saveexec_b64"
            } else {
                "s_or_saveexec_b32"
            };
            let mut words = prologue();
            words.push(sop1(saveexec, 10, inline(-1)));
            for (slot, (control, bound, fetch)) in (0..).zip(controls) {
                words.extend(preset(2));
                words.extend([
                    vop1("v_mov_b32", 2, DPP16),
                    dpp16(1, control, bound, fetch, [0xF, 0xF]),
                ]);
                words.extend(store(2, slot));
            }
            words.extend([
                vop1("v_cvt_f32_u32", 5, v(0)),
                vop2("v_mul_u32_u24", 6, inline(3), v(0)),
                vop2("v_add_nc_u32", 6, inline(1), v(6)),
                vop1("v_cvt_f32_u32", 6, v(6)),
                vop2("v_add_f32", 8, DPP16, v(5)),
                dpp16(6, 0xB1, true, true, [0xF, 0xF]) | 1 << 20 | 1 << 21 | 1 << 23,
            ]);
            words.extend(store(8, 10));
            words.push(sopp("s_endpgm", 0));
            let Some(memory) = results(&words, wave64, &[]) else {
                return;
            };
            let values: Vec<u32> = (0..lanes).map(start).collect();
            for (slot, (control, bound, _)) in controls.into_iter().enumerate() {
                let expected: Vec<u32> = (0..lanes)
                    .map(|lane| match dpp16_source(control, lane) {
                        Some(source) => values[source],
                        None if bound => 0,
                        None => kept(lane),
                    })
                    .collect();
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &expected[..],
                    "control {control:#x}, wave of {lanes}"
                );
            }
            let sums: Vec<u32> = (0_u16..)
                .take(lanes)
                .map(|lane| (f32::from(lane) - f32::from(3 * (lane ^ 1) + 1)).to_bits())
                .collect();
            assert_eq!(stored(&memory, 10, lanes), &sums[..], "wave of {lanes}");
        }
    }

    /// Under a partial mask, inactive sources read zero unless inactive
    /// lanes are fetched, masked rows and banks and inactive lanes keep
    /// their values, and a lane whose source lies outside its row keeps its
    /// value without bound control.
    #[test]
    fn reads_inactive_lanes_as_the_controls_say() {
        let (low_selects, high_selects) = (0x7F3A_9C15_u32, 0x0BD2_64E8_u32);
        let reversed = [7, 6, 5, 4, 3, 2, 1, 0];
        let shuffled = [3, 0, 6, 2, 7, 1, 5, 4];
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let mut words = prologue();
            for register in 10..=18 {
                words.extend(preset(register));
            }
            words.push(vopc("v_cmpx_ne_u32", inline(0), v(7)));
            words.extend([
                vop1("v_mov_b32", 10, DPP16),
                dpp16(1, 0x140, true, false, [0xF, 0xF]),
                vop1("v_mov_b32", 11, DPP16),
                dpp16(1, 0x140, true, true, [0xF, 0xF]),
                vop1("v_mov_b32", 12, DPP16),
                dpp16(1, 0x1F, false, true, [0xF, 0xF]),
                vop1("v_mov_b32", 13, DPP8),
                dpp8(1, reversed),
                vop1("v_mov_b32", 14, DPP8_FETCH),
                dpp8(1, shuffled),
                vop1("v_mov_b32", 15, DPP16),
                dpp16(1, 0x140, true, true, [0b1010, 0b0110]),
            ]);
            words.extend(vop3("v_permlanex16_b32", 16, [v(1), 4, 5], 0b10));
            words.extend(vop3(
                "v_permlane16_b32",
                17,
                [v(1), inline(5), inline(-3)],
                0b01,
            ));
            words.extend(set_exec(u32::MAX, u32::MAX, wave64));
            for (slot, register) in (0..).zip(10..=17) {
                words.extend(store(register, slot));
            }
            words.extend(set_exec(0xFFFF_0000, 0xFFFF_0000, wave64));
            words.extend([
                vop1("v_mov_b32", 18, DPP16),
                dpp16(1, 0x111, false, false, [0xF, 0xF]),
            ]);
            words.extend(set_exec(u32::MAX, u32::MAX, wave64));
            words.extend(store(18, 8));
            words.push(sopp("s_endpgm", 0));
            let user = [0, 0, low_selects, high_selects];
            let Some(memory) = results(&words, wave64, &user) else {
                return;
            };
            let values: Vec<u32> = (0..lanes).map(start).collect();
            let selects = u64::from(low_selects) | u64::from(high_selects) << 32;
            let constant_selects = 5 | u64::from(u32::MAX - 2) << 32;
            let banked = |lane: usize| {
                (0b1010 >> (lane >> 4)) & 1 != 0 && (0b0110 >> ((lane >> 2) & 3)) & 1 != 0
            };
            let cases: [&dyn Fn(usize) -> u32; 9] = [
                &|lane| under_mask(&values, lane, lane ^ 15, false),
                &|lane| under_mask(&values, lane, lane ^ 15, true),
                &|lane| under_mask(&values, lane, dpp16_source(0x1F, lane).unwrap(), true),
                &|lane| under_mask(&values, lane, dpp8_source(reversed, lane), false),
                &|lane| under_mask(&values, lane, dpp8_source(shuffled, lane), true),
                &|lane| {
                    if banked(lane) {
                        under_mask(&values, lane, lane ^ 15, true)
                    } else {
                        kept(lane)
                    }
                },
                &|lane| under_mask(&values, lane, permute_source(selects, true, lane), false),
                &|lane| {
                    under_mask(
                        &values,
                        lane,
                        permute_source(constant_selects, false, lane),
                        true,
                    )
                },
                &|lane| {
                    if lane & 16 != 0 && lane & 15 != 0 {
                        values[lane - 1]
                    } else {
                        kept(lane)
                    }
                },
            ];
            for (slot, case) in cases.iter().enumerate() {
                let expected: Vec<u32> = (0..lanes).map(case).collect();
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &expected[..],
                    "case {slot}, wave of {lanes}"
                );
            }
        }
    }

    /// `ds_swizzle_b32` moves values within groups of four and by masks
    /// over each half, inactive sources reading zero, without a data share.
    #[test]
    fn swizzles_within_quads_and_by_masks() {
        let offsets: [u16; 5] = [0x80EE, 0x8000, 0x401F, 0x5C, 0x481F];
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let mut words = prologue();
            for register in 20..25 {
                words.extend(preset(register));
            }
            words.push(vopc("v_cmpx_ne_u32", inline(0), v(7)));
            for (register, offset) in (20..).zip(offsets) {
                words.extend(ds("ds_swizzle_b32", 1, [0, 0], register, offset));
            }
            words.extend(set_exec(u32::MAX, u32::MAX, wave64));
            for (slot, register) in (0..).zip(20..25) {
                words.extend(store(register, slot));
            }
            words.push(sopp("s_endpgm", 0));
            let Some(memory) = results(&words, wave64, &[]) else {
                return;
            };
            let values: Vec<u32> = (0..lanes).map(start).collect();
            for (slot, offset) in offsets.into_iter().enumerate() {
                let offset = usize::from(offset);
                let expected: Vec<u32> = (0..lanes)
                    .map(|lane| {
                        let source = if offset & 0x8000 == 0 {
                            let within = (lane & 31 & offset & 31 | (offset >> 5) & 31)
                                ^ ((offset >> 10) & 31);
                            within | (lane & 32)
                        } else {
                            (lane & !3) | ((offset >> (2 * (lane & 3))) & 3)
                        };
                        under_mask(&values, lane, source, false)
                    })
                    .collect();
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &expected[..],
                    "offset {offset:#x}, wave of {lanes}"
                );
            }
        }
    }

    /// `ds_bpermute_b32` gives each lane the value of the lane its address
    /// names in dwords, ignoring higher bits, and zero from inactive lanes.
    #[test]
    fn permutes_backwards_by_address() {
        let mut words = prologue();
        words.extend([
            vop2("v_mul_u32_u24", 25, inline(13), v(0)),
            vop2("v_add_nc_u32", 25, inline(5), v(25)),
            vop2("v_lshlrev_b32", 25, inline(2), v(25)),
        ]);
        words.extend(preset(26));
        words.extend(preset(27));
        words.push(vopc("v_cmpx_ne_u32", inline(0), v(7)));
        words.extend(ds("ds_bpermute_b32", 25, [1, 0], 26, 0));
        words.extend(ds("ds_bpermute_b32", 25, [1, 0], 27, 8));
        words.extend(set_exec(u32::MAX, 0, false));
        words.extend(store(26, 0));
        words.extend(store(27, 1));
        words.push(sopp("s_endpgm", 0));
        let Some(memory) = results(&words, false, &[]) else {
            return;
        };
        let values: Vec<u32> = (0..32).map(start).collect();
        for (slot, offset) in [0, 8].into_iter().enumerate() {
            let expected: Vec<u32> = (0..32)
                .map(|lane| {
                    let source = ((4 * (13 * lane + 5) + offset) >> 2) & 31;
                    under_mask(&values, lane, source, false)
                })
                .collect();
            assert_eq!(stored(&memory, slot, 32), &expected[..], "offset {offset}");
        }
    }

    /// `v_readlane_b32` reads the lane its selector names modulo the wave,
    /// and `v_readfirstlane_b32` the first active lane, or lane 0 when none
    /// is, from either half.
    #[test]
    fn reads_one_lane_of_either_half() {
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let restore = set_exec(u32::MAX, u32::MAX, wave64);
            let mut words = prologue();
            words.extend(vop3("v_readlane_b32", 12, [v(1), inline(37), 0], 0));
            words.extend(vop3("v_readlane_b32", 13, [v(1), 2, 0], 0));
            words.extend(vop3("v_readlane_b32", 14, [v(1), 3, 0], 0));
            words.push(vopc("v_cmpx_lt_u32", inline(41), v(0)));
            words.push(vop1("v_readfirstlane_b32", 15, v(1)));
            words.extend(&restore);
            words.push(vopc("v_cmpx_gt_u32", inline(0), v(0)));
            words.push(vop1("v_readfirstlane_b32", 16, v(1)));
            words.extend(&restore);
            words.push(vopc("v_cmpx_lt_u32", inline(2), v(0)));
            words.push(vop1("v_readfirstlane_b32", 17, v(1)));
            words.extend(set_exec(0, 0x00F0_0000, wave64));
            words.push(vop1("v_readfirstlane_b32", 18, v(1)));
            words.extend(&restore);
            for (slot, register) in (0..).zip(12..19) {
                words.push(vop1("v_mov_b32", 30, register));
                words.extend(store(30, slot));
            }
            words.push(sopp("s_endpgm", 0));
            let Some(memory) = results(&words, wave64, &[77, 5]) else {
                return;
            };
            let values: Vec<u32> = (0..lanes).map(start).collect();
            let read = [
                37 % lanes,
                77 % lanes,
                5,
                if wave64 { 42 } else { 0 },
                0,
                3,
                if wave64 { 52 } else { 0 },
            ];
            for (slot, lane) in read.into_iter().enumerate() {
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &vec![values[lane]; lanes][..],
                    "read {slot}, wave of {lanes}"
                );
            }
        }
    }

    /// Lanes `v_writelane_b32` fills read back what it wrote, in either
    /// half, after another write to the lane, and where only one way of a
    /// branch wrote it; a register written otherwise since reads its lane.
    #[test]
    fn reads_back_lanes_written() {
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let far = if wave64 { 40 } else { 9 };
            let mut words = prologue();
            words.extend(vop3("v_writelane_b32", 20, [2, inline(3), 0], 0));
            words.extend(vop3("v_writelane_b32", 20, [3, inline(far), 0], 0));
            words.extend(vop3("v_writelane_b32", 20, [4, inline(3), 0], 0));
            words.extend(vop3("v_readlane_b32", 12, [v(20), inline(3), 0], 0));
            words.extend(vop3("v_readlane_b32", 13, [v(20), inline(far), 0], 0));
            words.extend([
                sopc("s_cmp_eq_u32", 2, inline(0)),
                sopp("s_cbranch_scc1", 2),
            ]);
            words.extend(vop3("v_writelane_b32", 21, [5, inline(7), 0], 0));
            words.extend(vop3("v_readlane_b32", 14, [v(21), inline(7), 0], 0));
            words.push(vop2("v_add_nc_u32", 20, inline(1), v(20)));
            words.extend(vop3("v_readlane_b32", 15, [v(20), inline(3), 0], 0));
            for (slot, register) in (0..).zip(12..16) {
                words.push(vop1("v_mov_b32", 30, register));
                words.extend(store(30, slot));
            }
            words.push(sopp("s_endpgm", 0));
            let user = [0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD];
            let Some(memory) = results(&words, wave64, &user) else {
                return;
            };
            for (slot, value) in [0xCCCC, 0xBBBB, 0xDDDD, 0xCCCD].into_iter().enumerate() {
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &vec![value; lanes][..],
                    "slot {slot}, wave of {lanes}"
                );
            }
        }
    }

    /// Why `words`, ended, as a program of one wave of 64 lanes or 32, is
    /// refused, if it is.
    fn refusal(mut words: Vec<u32>, wave64: bool) -> Option<Refusal> {
        words.push(sopp("s_endpgm", 0));
        let program = compute(&words, wave64, if wave64 { 64 } else { 32 }, 0);
        translate(&program, &Signatures::default()).err()
    }

    /// DPP forms RDNA2 lacks or AMD's documents leave open are refused.
    #[test]
    fn refuses_unclear_dpp_forms() {
        let unknown_exec = vopc("v_cmpx_ne_u32", inline(0), v(0));
        let full = [0xF, 0xF];
        let cases = [
            (
                vec![
                    unknown_exec,
                    vop1("v_mov_b32", 2, DPP16),
                    dpp16(1, 0x111, false, false, full),
                ],
                "reads of inactive lanes without bound control",
            ),
            (
                vec![
                    vop1("v_mov_b32", 2, DPP16),
                    dpp16(1, 0x150, true, false, full),
                ],
                "DPP controls RDNA2 does not define",
            ),
            (
                vec![
                    vop1("v_mov_b32", 2, DPP16),
                    dpp16(1, 0x101, true, true, full),
                ],
                "DPP row shifts that fetch inactive lanes",
            ),
            (
                vec![
                    vopc("v_cmp_eq_u32", DPP16, v(1)),
                    dpp16(1, 0xB1, true, true, full),
                ],
                "DPP comparisons",
            ),
            (
                vec![
                    vop2("v_add_nc_u32", 2, DPP16, v(1)),
                    dpp16(1, 0xB1, true, true, full) | 1 << 22,
                ],
                "DPP float modifiers on integers",
            ),
            (
                vec![
                    vop2("v_add_f32", 2, DPP16, v(1)),
                    dpp16(1, 0x140, true, false, full) | 1 << 20,
                ],
                "negated DPP sources that may read zero",
            ),
        ];
        for (words, why) in cases {
            assert_eq!(refusal(words, false), Some(Refusal::Feature(why)), "{why}");
        }
    }

    /// Lane permutes and data share moves RDNA2 lacks or AMD's documents
    /// leave open are refused.
    #[test]
    fn refuses_unclear_permutes() {
        let unknown_exec = vopc("v_cmpx_ne_u32", inline(0), v(0));
        let inactive = Refusal::Feature("reads of inactive lanes without bound control");
        let cases = [
            (
                ds("ds_swizzle_b32", 1, [0, 0], 2, 0xC000).to_vec(),
                false,
                Refusal::Feature("swizzle rotate and FFT modes"),
            ),
            (
                ds("ds_permute_b32", 1, [2, 0], 3, 0).to_vec(),
                false,
                Refusal::Opcode("ds_permute_b32"),
            ),
            (
                ds("ds_bpermute_b32", 1, [2, 0], 3, 0).to_vec(),
                true,
                Refusal::Feature("ds_bpermute_b32 in waves of 64"),
            ),
            (
                [
                    vec![unknown_exec],
                    vop3("v_permlanex16_b32", 2, [v(1), 0, 0], 0).to_vec(),
                ]
                .concat(),
                false,
                inactive.clone(),
            ),
            (
                [
                    vec![unknown_exec],
                    vop3("v_permlane16_b32", 2, [v(1), inline(1), inline(1)], 0).to_vec(),
                ]
                .concat(),
                false,
                inactive,
            ),
            (
                vop3("v_permlane16_b32", 2, [v(1), 0, 0], 0b10)
                    .map(|word| word | 1 << 31)
                    .to_vec(),
                false,
                Refusal::Feature("modifiers on lane permutes"),
            ),
        ];
        for (number, (words, wave64, why)) in cases.into_iter().enumerate() {
            assert_eq!(refusal(words, wave64), Some(why), "case {number}");
        }
    }

    /// The test encoders make the instructions the tests mean.
    #[test]
    fn assembles_what_the_tests_mean() {
        let words = [
            &[vop2("v_add_nc_u32", 1, DPP8, v(1)), dpp8(1, REDUCTION[0])][..],
            &[
                vop2("v_add_nc_u32", 2, DPP16, v(2)),
                dpp16(2, 0x111, true, false, [0xF, 0xF]),
            ],
            &[
                vop1("v_mov_b32", 15, DPP16),
                dpp16(1, 0x140, true, true, [0b1010, 0b0110]),
            ],
            &vop3(
                "v_permlanex16_b32",
                5,
                [v(2), inline(-1), inline(-1)],
                0b1001,
            ),
            &vop3("v_readlane_b32", 12, [v(1), inline(32), 0], 0),
            &ds("ds_swizzle_b32", 1, [0, 0], 20, 0x80EE),
            &ds("ds_bpermute_b32", 25, [1, 0], 27, 8),
            &[vopc("v_cmpx_ne_u32", inline(0), v(7))],
            &[sop1("s_or_saveexec_b64", 10, inline(-1))],
            &[sopp("s_endpgm", 0)],
        ]
        .concat();
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let text = listing(&code, true).unwrap();
        for line in [
            "v_add_nc_u32 v1, v1, v1 dpp8:[1,0,3,2,5,4,7,6]",
            "v_add_nc_u32 v2, v2, v2 row_shr:1 row_mask:0xf bank_mask:0xf bound_ctrl:1",
            "v_mov_b32 v15, v1 row_mirror row_mask:0xa bank_mask:0x6 bound_ctrl:1 fi:1",
            "v_permlanex16_b32 v5, v2, -1, -1 op_sel:[1,0,0,1]",
            "v_readlane_b32 s12, v1, 32",
            "ds_swizzle_b32 v20, v1 offset:33006",
            "ds_bpermute_b32 v27, v25, v1 offset:8",
            "v_cmpx_ne_u32 0, v7",
            "s_or_saveexec_b64 s[10:11], -1",
        ] {
            assert!(text.contains(line), "{line} not in\n{text}");
        }
    }

    /// Patterns within quads become a broadcast or swaps that read the lanes
    /// they name, patterns leaving a quad have no plan, and patterns whose
    /// bits move alone become bitmasks.
    #[test]
    fn plans_quad_reads() {
        let eight = |selects: [u32; 8]| {
            Pattern::Eight(
                (0..)
                    .zip(selects)
                    .fold(0, |word, (lane, select)| word | select << (3 * lane)),
            )
        };
        let bitmask = |and, or, xor| Pattern::Bitmask { and, or, xor };
        assert_eq!(Pattern::Quad(0xB1).simplified(), bitmask(31, 0, 1));
        assert_eq!(eight(REDUCTION[1]).simplified(), bitmask(0x1E, 0, 2));
        assert_eq!(eight(REDUCTION[2]).simplified(), bitmask(0x1C, 0, 4));
        assert_eq!(eight(REDUCTION[2]).quad_plan(), None);
        assert_eq!(Pattern::ShiftRight(1).quad_plan(), None);
        assert_eq!(
            Pattern::Quad(0xAA).quad_plan(),
            Some(QuadPlan::Broadcast(2))
        );
        let quad_local = [
            Pattern::Quad(0xEE),
            Pattern::Quad(0x44),
            Pattern::Quad(0xF5),
            Pattern::Quad(0xA0),
            Pattern::Quad(0x1B).simplified(),
            Pattern::Quad(0x4E).simplified(),
            Pattern::Quad(0x60),
            eight(REDUCTION[0]).simplified(),
            eight(REDUCTION[1]).simplified(),
            eight([3, 0, 1, 2, 4, 4, 6, 7]),
            bitmask(0x1C, 1, 0),
        ];
        for pattern in quad_local {
            let plan = pattern.quad_plan().unwrap();
            for lane in 0..32 {
                let read = match plan {
                    QuadPlan::Broadcast(quad_lane) => (lane & !3) | quad_lane,
                    QuadPlan::Swaps(table) => lane ^ ((table >> (2 * (lane & 7))) & 3),
                };
                assert_eq!(Some(read), pattern.source(lane), "{pattern:?} lane {lane}");
            }
        }
    }
}
