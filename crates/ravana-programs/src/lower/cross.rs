//! Cross-lane operations of a compute program in waves of 32 lanes, each
//! console wave one host wave: a read of one lane's value, a read of the
//! first lane under the guard, a write to one lane, the count of a mask's
//! bits below the lane, and the shuffles of rows. The console lane is the
//! host lane; such a program's thread ids are relabelled so the two agree.
//! A vertex or pixel program counts the bits of a mask, which is the host
//! wave's ballot, below the host lane, and reads the host lane `s_ff1`
//! found in one or its host wave's first lane; a mesh program counts below its
//! console lane, its flat id's place in its console wave. A program in
//! waves of 64 lanes waits for the halves' exchange; on an AMD card whose
//! waves have 64 lanes, one whose lanes are not lowered as the console's
//! asks for waves of 64 where it reads a first lane, so that lane is the
//! console wave's.

use super::alike::Alike;
use super::attempt::{Attempt, Form};
use super::halves::{HALF_FIRST_LANE, LOCAL_WRITE, WIDE};
use super::options::AmdForms;
use super::scalar::field;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::{Def, Op};
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::native::{Stage, StageIo};

/// Why a cross-lane operation of a program other than compute is refused.
const OUTSIDE_COMPUTE: &str = "a cross-lane operation outside compute";

/// The lanes of a host wave that runs a console wave of 64 whole.
const WHOLE_WAVE: u32 = 64;

/// Why a cross-lane operation of a program in waves of 64 is refused.
const WIDE_WAVE: &str = "a cross-lane operation in a wave of 64";

/// Why a vertex or pixel program's count below the lane of a number laid
/// out as the console's lanes is refused.
const NO_BALLOT: &str = "v_mbcnt of a mask that is no ballot (console lane layout)";

/// The inline constant -1.
const MINUS_ONE: u16 = 193;

/// The lanes of a dword of a mask.
const DWORD_LANES: u32 = 32;

/// The cross-lane operations lowered.
const CROSS_LANE: [&str; 7] = [
    "v_readlane_b32",
    "v_readfirstlane_b32",
    "v_writelane_b32",
    "v_mbcnt_lo_u32_b32",
    "v_mbcnt_hi_u32_b32",
    "v_permlane16_b32",
    "v_permlanex16_b32",
];

/// The vector instructions that add into their destination's old value.
const ACCUMULATING: [&str; 6] = [
    "v_fmac",
    "v_mac",
    "v_pk_fmac",
    "v_dot2c",
    "v_dot4c",
    "v_dot8c",
];

/// The lanes of a ballot's dword.
const BALLOT_LANES: u32 = 32;

/// The instructions that find a mask's first lane.
const FIRST_LANE_FOUND: &str = "s_ff1_i32_";

/// Whether `op` reads or writes other lanes: a cross-lane operation, a
/// lane swizzle or permute through the data share, or a DPP read of
/// source 0.
pub(super) fn reads_lanes(op: &Op) -> bool {
    let name = op.machine.name();
    CROSS_LANE.contains(&name)
        || matches!(name, "ds_swizzle_b32" | "ds_bpermute_b32")
        || op.fields.modifiers.dpp.is_some()
}

/// Whether `op` makes a compute program in waves of 64 lanes read other
/// lanes as the console lays them out: a lane swizzle or permute through
/// the data share, a permlane, a count of a mask's lanes below the lane, a
/// lane read or write, or a DPP read of source 0. A first-lane read does
/// not.
pub(super) fn reads_console_lanes(op: &Op) -> bool {
    let name = op.machine.name();
    name.starts_with("ds_swizzle")
        || name.contains("permute")
        || name.starts_with("v_permlane")
        || name.starts_with("v_mbcnt")
        || matches!(name, "v_readlane_b32" | "v_writelane_b32")
        || op.fields.modifiers.dpp.is_some()
}

/// Whether `op` ties the two halves of a console wave of 64 lanes run as
/// two host waves: a count of a mask's lanes below the lane, a lane read
/// or write, or a forward permute through the data share. Swizzles,
/// back-permutes, permlanes and DPP reads stay within a half.
pub(super) fn crosses_halves(op: &Op) -> bool {
    let name = op.machine.name();
    name.starts_with("v_mbcnt")
        || matches!(name, "v_readlane_b32" | "v_writelane_b32")
        || name.starts_with("ds_permute")
}

/// What a mesh program's first-lane read takes where no exact form serves
/// it: the host wave's own first lane, which is the console wave's only
/// where both halves hold the same value.
pub(super) const MESH_FIRST_LANE: &str = "a mesh program's first-lane read of a value that may differ between the halves of a console wave";

impl Attempt<'_> {
    /// Lowers `op` if it is a cross-lane operation.
    ///
    /// # Errors
    ///
    /// Refuses one outside a compute program or in waves of 64 lanes, and
    /// returns why a source, the destination's old value or the guard is
    /// missing.
    pub(super) fn cross_lane(&mut self, op: &Op, name: &str) -> Option<Result<(), &'static str>> {
        if !CROSS_LANE.contains(&name) {
            return None;
        }
        if name == "v_readlane_b32"
            && let Some(&form) = self.section_reads.get(&self.site)
        {
            for &(_, written) in &op.writes {
                self.set(written, form);
            }
            return Some(Ok(()));
        }
        if name == "v_readfirstlane_b32"
            && (self.waterfall_read(op)
                || self.alike_source(op)
                || self.own_alike_read(op)
                || self.in_stepped_body(op.machine.offset))
        {
            return Some(self.own_lane(op));
        }
        if name == "v_readfirstlane_b32" && matches!(self.native.stage, Stage::Vs | Stage::Ps) {
            return Some(self.host_first_lane(op));
        }
        if matches!(name, "v_readfirstlane_b32" | "v_readlane_b32")
            && let Some(&first) = self.exchanges.get(&self.site)
        {
            return Some(self.exchanged_read(op, first));
        }
        if name == "v_readfirstlane_b32" && self.native.stage == Stage::Ms {
            if let Some(read) = self.mesh_first_lane(op) {
                return Some(read);
            }
            self.out.inexact.insert(MESH_FIRST_LANE);
            return Some(self.host_first_lane(op));
        }
        if name == "v_readlane_b32"
            && matches!(self.native.stage, Stage::Vs | Stage::Ps)
            && self.host_lane_source(op)
        {
            return Some(self.host_read_lane(op));
        }
        if name.starts_with("v_mbcnt") && matches!(self.native.stage, Stage::Vs | Stage::Ps) {
            return Some(self.host_count_below(op, name == "v_mbcnt_lo_u32_b32"));
        }
        if name.starts_with("v_mbcnt") && self.native.stage == Stage::Ms {
            return Some(self.console_count_below(op, name == "v_mbcnt_lo_u32_b32"));
        }
        if name == "v_readfirstlane_b32"
            && self.native.stage == Stage::Cs
            && self.ir.wave64
            && !self.console_lanes
        {
            if self.host.widest_wave == WHOLE_WAVE
                && self.host.takes(&self.switches, AmdForms::WHOLE_WAVES)
            {
                self.out.wave_size = Some(WHOLE_WAVE);
            } else {
                self.out.inexact.insert(HALF_FIRST_LANE);
            }
            return Some(self.read_first_lane(op));
        }
        if let Err(reason) = self.lanes_allowed() {
            return Some(Err(reason));
        }
        let halves = self.halves.is_some();
        Some(match name {
            "v_readlane_b32" if halves => self.halves_read_lane(op),
            "v_readlane_b32" => self.read_lane(op),
            "v_readfirstlane_b32" if halves => self.halves_first_lane(op),
            "v_readfirstlane_b32" => self.read_first_lane(op),
            "v_writelane_b32" => self.write_lane(op),
            "v_permlane16_b32" => self.permlane(op, false),
            "v_permlanex16_b32" => self.permlane(op, true),
            _ => self.count_below(op, name == "v_mbcnt_lo_u32_b32"),
        })
    }

    /// Whether the program may read other lanes: only a compute program,
    /// whose lanes are lowered as the console's, in waves of 32 lanes or
    /// of 64, whole or in halves.
    ///
    /// # Errors
    ///
    /// Refuses a program of another stage, and one in waves of 64 lanes
    /// not lowered with its console's lanes.
    pub(super) fn lanes_allowed(&self) -> Result<(), &'static str> {
        if self.native.stage != Stage::Cs {
            return Err(OUTSIDE_COMPUTE);
        }
        if self.ir.wave64 && !self.console_lanes {
            return Err(WIDE_WAVE);
        }
        Ok(())
    }

    /// Lowers `v_readlane_b32`: the value source 0 holds in the lane
    /// source 1 names, its index taken modulo the wave, into an SGPR
    /// without a guard.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing.
    fn read_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        let lane = self.dword(op, field(op, 1)?, 0)?;
        let lane = self.masked(lane, self.wave - 1);
        let read = self.read_lane_at(value, lane);
        self.write_scalars(op, read);
        Ok(())
    }

    /// Lowers `v_readfirstlane_b32`: a waterfall loop's read gives the
    /// lane's own value; else the value of the first lane the guard holds
    /// in, or of the wave's first lane without one, into an SGPR without a
    /// guard.
    ///
    /// # Errors
    ///
    /// Returns why the source or the guard is missing.
    fn read_first_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        let guard = self.guard()?;
        let (read, _) = self.first_under(value, guard);
        self.write_scalars(op, read);
        Ok(())
    }

    /// Lowers a vertex or pixel program's `v_readfirstlane_b32`, whose host
    /// wave stands for the console's: the value of the host wave's first
    /// lane under the guard, of either dword of its ballot, or of its first
    /// lane where the guard holds in none; a pixel program's helper lanes
    /// take their own value, as the console's whole-quad mode keeps them in
    /// the loops that read the first lane while the host's wave operations
    /// leave them out, unless on an AMD card `RAVANA_AMD_HELPER_LANES` is
    /// `0`; into an SGPR without a guard.
    ///
    /// # Errors
    ///
    /// Returns why the source or the guard is missing.
    fn host_first_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        if self.half_waves() {
            return self.half_first_lane(op, value);
        }
        let first = self.wave_operation(Operation::WaveReadLaneFirst, &[value]);
        let read = match self.guard()? {
            None => first,
            Some(guard) => {
                let [low, high] = self.ballot_words(guard);
                let none = self.int(0);
                let in_low = self.compare(Predicate::Ne, low, none);
                let words = self.binary(Binary::Or, low, high);
                let any = self.compare(Predicate::Ne, words, none);
                let lowest = self.unary(Operation::FirstbitLo, low);
                let highest = self.unary(Operation::FirstbitLo, high);
                let past = self.int(BALLOT_LANES);
                let highest = self.binary(Binary::Add, highest, past);
                let lowest = self.select(in_low, lowest, highest);
                let own = self.lane_index();
                let lane = self.select(any, lowest, own);
                let read = self.read_lane_at(value, lane);
                self.select(any, read, first)
            }
        };
        let read = if self.helpers_own() {
            let helper = self.helper_lane();
            self.select(helper, value, read)
        } else {
            read
        };
        self.write_scalars(op, read);
        Ok(())
    }

    /// Whether a first-lane read gives the helper lanes their own value: in
    /// a pixel program, unless on an AMD card `RAVANA_AMD_HELPER_LANES` is
    /// `0`.
    fn helpers_own(&self) -> bool {
        self.native.stage == Stage::Ps && (self.switches.helper_lanes || !self.host.amd)
    }

    /// Whether source 1 of the lane read `op` is a host lane: the first lane
    /// `s_ff1_i32_*` found in a mask, which a vertex or pixel program reads
    /// as its host wave's ballot.
    fn host_lane_source(&self, op: &Op) -> bool {
        let Some(Field::Scalar { code, .. }) = op.fields.sources[1] else {
            return false;
        };
        let Some(value) = op.read(Register::scalar(u16::from(code))) else {
            return false;
        };
        let ir = self.ir;
        match self.defs.get(value.0 as usize) {
            Some(&Def::Op { site, .. }) => ir
                .blocks
                .get(site.block)
                .and_then(|block| block.ops.get(site.op))
                .is_some_and(|found| found.machine.name().starts_with(FIRST_LANE_FOUND)),
            _ => false,
        }
    }

    /// Lowers a vertex or pixel program's `v_readlane_b32` of a host lane:
    /// the value source 0 holds in that lane of the host wave, its index
    /// taken modulo the host wave, into an SGPR without a guard.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing.
    fn host_read_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        let lane = self.dword(op, field(op, 1)?, 0)?;
        let lane = if self.half_waves() {
            let within = self.masked(lane, DWORD_LANES - 1);
            let base = self.half_base();
            self.binary(Binary::Add, within, base)
        } else {
            let count = self.wave_operation(Operation::WaveGetLaneCount, &[]);
            let one = self.int(1);
            let last = self.binary(Binary::Sub, count, one);
            self.binary(Binary::And, lane, last)
        };
        let read = self.read_lane_at(value, lane);
        self.write_scalars(op, read);
        Ok(())
    }

    /// Whether a vertex or pixel program in waves of 32 reads the lanes of
    /// its own half of a host wave of 64, each half standing for a console
    /// wave: on an AMD card, whose driver may run such programs in waves of
    /// 64, with the form kept.
    pub(super) fn half_waves(&self) -> bool {
        matches!(self.native.stage, Stage::Vs | Stage::Ps)
            && !self.ir.wave64
            && self.host.widest_wave > DWORD_LANES
            && self.host.takes(&self.switches, AmdForms::HALF_WAVES)
    }

    /// The first host lane of the half of the host wave the lane is in, 0
    /// or 32, in the current block.
    pub(super) fn half_base(&mut self) -> dxil::Value {
        let lane = self.lane_index();
        self.masked(lane, DWORD_LANES)
    }

    /// Of the host's ballot words `low` and `high`, the one of the half of
    /// the host wave the lane is in, in the current block.
    pub(super) fn half_word(&mut self, [low, high]: [dxil::Value; 2]) -> dxil::Value {
        let base = self.half_base();
        let none = self.int(0);
        let upper = self.compare(Predicate::Ne, base, none);
        self.select(upper, high, low)
    }

    /// [`Attempt::host_first_lane`] of a program reading its half of a host
    /// wave of 64, `value` read: the value of the half's first lane under
    /// the guard, else of the half's first lane; a pixel program's helper
    /// lanes their own value, unless `RAVANA_AMD_HELPER_LANES` is `0`.
    ///
    /// # Errors
    ///
    /// Returns why the guard is missing.
    fn half_first_lane(&mut self, op: &Op, value: dxil::Value) -> Result<(), &'static str> {
        let every = self.out.module.bool(true);
        let bit = self.guard()?.unwrap_or(every);
        let guarded = self.ballot_words(bit);
        let word = self.half_word(guarded);
        let running = self.ballot_words(every);
        let all = self.half_word(running);
        let none = self.int(0);
        let any = self.compare(Predicate::Ne, word, none);
        let word = self.select(any, word, all);
        let lowest = self.unary(Operation::FirstbitLo, word);
        let base = self.half_base();
        let lane = self.binary(Binary::Add, lowest, base);
        let read = self.read_lane_at(value, lane);
        let read = if self.helpers_own() {
            let helper = self.helper_lane();
            self.select(helper, value, read)
        } else {
            read
        };
        self.write_scalars(op, read);
        Ok(())
    }

    /// Whether the pixel is a helper lane, in the current block.
    fn helper_lane(&mut self) -> dxil::Value {
        let bit = self.out.types.bit;
        let function = self
            .out
            .module
            .operation(Operation::IsHelperLane, bit, bit, &[]);
        self.out
            .module
            .call_operation(self.current, function, Operation::IsHelperLane, &[])
    }

    /// Lowers `v_writelane_b32`: source 0 in the console lane source 1
    /// names, its index taken modulo the console wave, 64 lanes for a
    /// program in waves of 64 whether its lanes are laid out for 64 or
    /// run in halves, the destination's old value in the others, without
    /// a guard.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing, and refuses a destination other
    /// than a VGPR by the instruction's name, and a lane write in local
    /// waves that do not take every lane write per host wave.
    fn write_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        if self.modes.local && !self.modes.local_any {
            return Err(LOCAL_WRITE);
        }
        let value = self.dword(op, field(op, 0)?, 0)?;
        let lane = self.dword(op, field(op, 1)?, 0)?;
        let lanes = if self.ir.wave64 { WIDE } else { self.wave };
        let lane = self.masked(lane, lanes - 1);
        let own = self.console_lane();
        let here = self.compare(Predicate::Eq, own, lane);
        let register = Register::vector(u16::from(register));
        let old = self.kept(op, register);
        let made = self.select(here, value, old);
        self.write_vgpr(op, register, made, None);
        Ok(())
    }

    /// Lowers `v_mbcnt_lo_u32_b32` when `low`, else `_hi`, of a compute
    /// program: the bits of source 0 below the console lane, of the low
    /// dword's lanes or the high one's, counted and added to source 1,
    /// under the guard. In a wave of 32 no lane is below a high dword's
    /// lane.
    ///
    /// # Errors
    ///
    /// Returns why a source or the guard is missing.
    fn count_below(&mut self, op: &Op, low: bool) -> Result<(), &'static str> {
        let lane = self.console_lane();
        self.counted_below(op, low, lane)
    }

    /// Lowers a vertex or pixel program's `v_mbcnt_lo_u32_b32` when `low`,
    /// else `_hi`: the bits of source 0, -1 or a mask the host wave's
    /// ballot gives, below the host lane, of the low dword's lanes or the
    /// high one's, counted and added to source 1, under the guard; right on
    /// host waves of any size.
    ///
    /// # Errors
    ///
    /// Refuses a source 0 laid out as the console's lanes, and returns why
    /// a source or the guard is missing.
    fn host_count_below(&mut self, op: &Op, low: bool) -> Result<(), &'static str> {
        let source = field(op, 0)?;
        let ballot = match source {
            Field::Inline(MINUS_ONE) => true,
            Field::Scalar { code, .. } => op
                .read(Register::scalar(u16::from(code)))
                .is_some_and(|value| self.followed_mask(value)),
            _ => false,
        };
        if !ballot {
            return Err(NO_BALLOT);
        }
        let lane = self.lane_index();
        let lane = if self.half_waves() {
            self.masked(lane, DWORD_LANES - 1)
        } else {
            lane
        };
        self.counted_below(op, low, lane)
    }

    /// Lowers a mesh program's `v_mbcnt_lo_u32_b32` when `low`, else
    /// `_hi`, or a compute program's in waves of 64 lanes: the bits of
    /// source 0 below the console lane, which is the thread's flat id within
    /// its console wave, as the console's waves are runs of a group's flat
    /// ids; counted and added to source 1, under the guard.
    ///
    /// # Errors
    ///
    /// Returns why a source or the guard is missing.
    fn console_count_below(&mut self, op: &Op, low: bool) -> Result<(), &'static str> {
        let flat = self.flat_id();
        let wave = if self.ir.wave64 {
            2 * DWORD_LANES
        } else {
            DWORD_LANES
        };
        let lane = self.masked(flat, wave - 1);
        self.counted_below(op, low, lane)
    }

    /// Writes for `op`, `v_mbcnt_lo_u32_b32` when `low`, else `_hi`, the
    /// bits of source 0 below `lane`, of the low dword's lanes or the high
    /// one's, counted and added to source 1, under the guard: none below a
    /// lane before the dword, all past it.
    ///
    /// # Errors
    ///
    /// Returns why a source or the guard is missing.
    fn counted_below(&mut self, op: &Op, low: bool, lane: dxil::Value) -> Result<(), &'static str> {
        let mask = self.dword(op, field(op, 0)?, 0)?;
        let addend = self.dword(op, field(op, 1)?, 0)?;
        let first = self.int(if low { 0 } else { DWORD_LANES });
        let before = self.compare(Predicate::ULt, lane, first);
        let past = self.binary(Binary::Sub, lane, first);
        let lanes = self.int(DWORD_LANES);
        let beyond = self.compare(Predicate::UGe, past, lanes);
        let one = self.int(1);
        let bit = self.binary(Binary::Shl, one, past);
        let below = self.binary(Binary::Sub, bit, one);
        let every = self.int(u32::MAX);
        let none = self.int(0);
        let below = self.select(beyond, every, below);
        let below = self.select(before, none, below);
        let kept = self.binary(Binary::And, mask, below);
        let count = self.unary(Operation::Countbits, kept);
        let made = self.binary(Binary::Add, count, addend);
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let guard = self.guard()?;
        self.write_vgpr(op, Register::vector(u16::from(register)), made, guard);
        Ok(())
    }

    /// Whether `op` reads the first lane of a VGPR value every lane of a
    /// proven own-bit loop holds alike: the bits still to visit.
    fn own_alike_read(&self, op: &Op) -> bool {
        match op.fields.sources[0] {
            Some(Field::Vector { register, .. }) => op
                .read(Register::vector(u16::from(register)))
                .is_some_and(|value| self.own_alike.contains(&value)),
            _ => false,
        }
    }

    /// Whether `op` is a waterfall loop's first-lane read, which the loop
    /// run once with every lane's own value makes the lane's own value, or
    /// a first-lane read of descriptor words every lane keeps alike, whose
    /// own value is the first lane's.
    fn waterfall_read(&self, op: &Op) -> bool {
        op.writes.iter().any(|(_, written)| {
            self.trace.waterfall.reads.contains(written)
                || self.trace.kept_reads.binary_search(written).is_ok()
        })
    }

    /// Whether source 0 of `op` is a value alike in every lane of the
    /// console wave present at it, a VGPR's or not: every lane entering
    /// its block holds what the block's reach says.
    fn alike_source(&self, op: &Op) -> bool {
        Alike {
            ir: self.ir,
            lanes: self.lanes,
            io: self.io,
            defs: &self.defs,
            place: &self.place,
        }
        .source(op, self.site.block)
    }

    /// Lowers a first-lane read `op` of a value alike in every lane, or one
    /// in the body of a walk stepping through its triangles or of a capped
    /// walk of the 64-bit form ([`Attempt::in_stepped_body`]): the lane's
    /// own value, into the SGPRs without a guard.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    fn own_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        self.write_scalars(op, value);
        Ok(())
    }

    /// Records `value` as every dword `op` writes, without a guard.
    pub(super) fn write_scalars(&mut self, op: &Op, value: dxil::Value) {
        for &(_, written) in &op.writes {
            self.set(written, Form::Number(value));
        }
    }

    /// The value `value` holds in lane `lane`, read in the current block.
    fn read_lane_at(&mut self, value: dxil::Value, lane: dxil::Value) -> dxil::Value {
        self.wave_operation(Operation::WaveReadLaneAt, &[value, lane])
    }

    /// The host lane's index in its wave, read in the current block.
    pub(super) fn lane_index(&mut self) -> dxil::Value {
        self.wave_operation(Operation::WaveGetLaneIndex, &[])
    }

    /// The wave operation `operation` of the dwords `arguments`, in the
    /// current block.
    fn wave_operation(&mut self, operation: Operation, arguments: &[dxil::Value]) -> dxil::Value {
        let int = self.out.types.int;
        let parameters = vec![int; arguments.len()];
        let function = self.out.module.operation(operation, int, int, &parameters);
        self.out
            .module
            .call_operation(self.current, function, operation, arguments)
    }

    /// The lanes of the wave in which `bit` holds, the first two dwords of
    /// their ballot, in the current block.
    pub(super) fn ballot_words(&mut self, bit: dxil::Value) -> [dxil::Value; 2] {
        let types = self.out.types;
        let four = self.out.module.four_type();
        let function =
            self.out
                .module
                .operation(Operation::WaveActiveBallot, types.void, four, &[types.bit]);
        let ballot = self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveActiveBallot,
            &[bit],
        );
        [0, 1].map(|word| self.out.module.extract(self.current, ballot, word))
    }

    /// The lanes of the wave in which `bit` holds, the low dword of their
    /// ballot, in the current block.
    pub(super) fn ballot(&mut self, bit: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let four = self.out.module.four_type();
        let function =
            self.out
                .module
                .operation(Operation::WaveActiveBallot, types.void, four, &[types.bit]);
        let ballot = self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveActiveBallot,
            &[bit],
        );
        self.out.module.extract(self.current, ballot, 0)
    }

    /// Component `component` of the thread's id in its group for a program
    /// reading other lanes, from its console thread number; made in the
    /// entry block.
    pub(super) fn console_thread(&mut self, component: u8) -> dxil::Value {
        let entry = self.out.entry;
        let threads = match &self.native.io {
            StageIo::Compute(dispatch) => dispatch.threads,
            _ => [1, 1, 1],
        };
        let console = self.console_number();
        let [width, height, _] = threads.map(|count| count.max(1));
        let (divisor, modulus) = match component {
            0 => (1, Some(width)),
            1 => (width, Some(height)),
            _ => (width.saturating_mul(height), None),
        };
        let divisor = self.int(divisor);
        let scaled = self
            .out
            .module
            .binary(entry, Binary::UDiv, console, divisor);
        match modulus {
            Some(modulus) => {
                let modulus = self.int(modulus);
                self.out.module.binary(entry, Binary::URem, scaled, modulus)
            }
            None => scaled,
        }
    }

    /// The thread's console thread number for a program reading other
    /// lanes, made in the entry block: in halves, or in waves of 32 lanes
    /// in a group of more than 32 threads, the number its host wave claimed
    /// plus its host lane; else the wave's first flat id, rounded down to
    /// the console wave, plus the host lane, so the host lane is the
    /// console lane, which a group of one host wave keeps.
    pub(super) fn console_number(&mut self) -> dxil::Value {
        if let Some(numbers) = self.numbers() {
            return numbers.thread;
        }
        if let Some(thread) = self.claimed_thread() {
            return thread;
        }
        let entry = self.out.entry;
        let int = self.out.types.int;
        let flat = {
            let function =
                self.out
                    .module
                    .operation(Operation::FlattenedThreadIdInGroup, int, int, &[]);
            self.out.module.call_operation(
                entry,
                function,
                Operation::FlattenedThreadIdInGroup,
                &[],
            )
        };
        let first = {
            let function =
                self.out
                    .module
                    .operation(Operation::WaveReadLaneFirst, int, int, &[int]);
            self.out
                .module
                .call_operation(entry, function, Operation::WaveReadLaneFirst, &[flat])
        };
        let lane = {
            let function = self
                .out
                .module
                .operation(Operation::WaveGetLaneIndex, int, int, &[]);
            self.out
                .module
                .call_operation(entry, function, Operation::WaveGetLaneIndex, &[])
        };
        let base_mask = self.int(!(self.wave - 1));
        let base = self.out.module.binary(entry, Binary::And, first, base_mask);
        self.out.module.binary(entry, Binary::Add, base, lane)
    }
}

/// Whether the vector instruction `name` reads its destination's old
/// value: it adds into it, or writes a half of it, a 16-bit result not
/// packed or a 16-bit load, and keeps the other.
pub(super) fn keeps_old(name: &str) -> bool {
    if ACCUMULATING.iter().any(|prefix| name.starts_with(prefix)) || name.contains("_d16") {
        return true;
    }
    if name.starts_with("v_pk_") || name.contains("_pk") || name.starts_with("v_pack") {
        return false;
    }
    name.split('_')
        .skip(2)
        .find(|part| {
            let mut characters = part.chars();
            matches!(characters.next(), Some('f' | 'i' | 'u' | 'b'))
                && !characters.as_str().is_empty()
                && characters.all(|digit| digit.is_ascii_digit())
        })
        .is_some_and(|part| part.ends_with("16"))
}
