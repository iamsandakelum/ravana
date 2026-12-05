//! Lane shuffles of a compute program: a DPP read of source 0 from another
//! lane of its row of 16 or group of 8, and `v_permlane16_b32` and
//! `v_permlanex16_b32`, which read the lane of the same row or of the other
//! row of its 32 their selector words pick. Each stays within 32 lanes, so
//! a console wave of 64 run as two host waves reads its own host wave; its
//! row masks pick rows by the console lane. A read of a lane the console
//! holds inactive is invalid unless the instruction fetches inactive
//! lanes, which it may only where every lane of the console wave runs the
//! block: a host lane on another path cannot be read, though in the last
//! resort a DPP read takes what the host holds there, named inexact. An
//! invalid read gives 0 with bound control; else the lane keeps its value.

use super::attempt::{Attempt, Form};
use super::scalar::field;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::Op;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{Dpp, Field};

/// Why a lane pattern a GPU of 32-lane waves lacks is refused.
const PATTERN: &str = "a DPP lane pattern";

/// Why a read of inactive lanes some host lanes cannot give is refused.
pub(super) const OUTSIDE_BRANCH: &str = "a permlane fetch from lanes outside the host branch";

/// What a DPP read of inactive lanes, where not every lane runs the block,
/// gives in the last resort: each lane read as the host holds it, which
/// for a lane on another path need not be what the console holds there.
pub(super) const FETCH_ELSEWHERE: &str =
    "a DPP read of inactive lanes on other paths, as the host holds them";

/// Why a compare reading another lane is refused.
const SHUFFLED_COMPARE: &str = "a DPP compare";

/// Why a DPP read of anything but a VGPR, or past the spare one, is
/// refused.
const SHUFFLED_SOURCE: &str = "a DPP source";

/// Why a permlane with source modifiers or more than its two flags is
/// refused.
const PERMLANE_MODIFIERS: &str = "a permlane with modifiers";

/// The `op_sel` bits a permlane takes: fetch-inactive, bound control and
/// the destination's half select, which its 32-bit result ignores.
const PERMLANE_OPSEL: u8 = 0b1011;

/// The VGPR the copy of a shuffled instruction reads its source 0 from.
const SPARE: u8 = 255;

/// The lanes of a row, less one.
const ROW: u32 = 15;

/// The lanes of a DPP8 group, less one.
const GROUP: u32 = 7;

/// The lanes of a quad, less one.
const QUAD: u32 = 3;

/// The lanes of a dword of a ballot.
const DWORD: u32 = 32;

/// The row and bank masks that let every lane write.
const EVERY: u8 = 0xF;

/// What a shuffle reads: the lane, whether that lane is in bounds where
/// it may not be, whether an inactive lane is read, and whether an invalid
/// read gives 0 rather than leaving the lane unwritten.
#[derive(Debug, Clone, Copy)]
pub(super) struct Read {
    /// The lane read.
    pub(super) source: dxil::Value,
    /// Whether that lane is in bounds; none where it always is.
    pub(super) bounded: Option<dxil::Value>,
    /// Whether a lane the console holds inactive is read.
    pub(super) fetch_inactive: bool,
    /// Whether an invalid read gives 0.
    pub(super) zero: bool,
    /// Whether inactive lanes fetched where not every lane runs the block
    /// are read as the host holds them, named inexact, rather than
    /// refused: a DPP read in the last resort.
    pub(super) held: bool,
}

impl Attempt<'_> {
    /// Lowers the vector instruction `op`, whose source 0 the DPP shuffle
    /// `dpp` reads from another lane: the operation done on the value read,
    /// in the lanes the row and bank masks let write and whose read is
    /// valid, or on 0 where an invalid read gives 0. A quad permutation
    /// every lane writes, in a program whose quads are the host's, reads
    /// the quad.
    ///
    /// # Errors
    ///
    /// Refuses one outside compute or in waves of 64 lanes but such a quad
    /// permutation, a compare, a source other than a VGPR, a pattern a
    /// 32-lane GPU lacks, and a fetch of inactive lanes where not every
    /// lane runs the block; and returns why the operation cannot be
    /// lowered.
    pub(super) fn shuffled(&mut self, op: &Op, dpp: Dpp) -> Result<(), &'static str> {
        let quad = match dpp {
            Dpp::Rows {
                ctrl: ctrl @ 0..=0xFF,
                fetch_inactive,
                bound_ctrl,
                bank_mask: EVERY,
                row_mask: EVERY,
            } if self.host_quads() => Some((ctrl, [fetch_inactive, bound_ctrl])),
            _ => None,
        };
        if quad.is_none() {
            self.lanes_allowed()?;
        }
        if op.machine.encoding == Encoding::Vopc || op.machine.name().starts_with("v_cmp") {
            return Err(SHUFFLED_COMPARE);
        }
        let Some(Field::Vector { register, .. }) = op.fields.sources[0] else {
            return Err(SHUFFLED_SOURCE);
        };
        let spare = Register::vector(u16::from(SPARE));
        if register == SPARE || op.read(spare).is_some() {
            return Err(SHUFFLED_SOURCE);
        }
        if let Some((ctrl, flags)) = quad {
            let (shuffled, enable) = self.quad_permuted(op, ctrl, flags)?;
            return self.on_shuffled(op, shuffled, enable);
        }
        let value = self.dword(op, field(op, 0)?, 0)?;
        let lane = self.lane_index();
        let (read, masks) = match dpp {
            Dpp::Rows {
                ctrl,
                fetch_inactive,
                bound_ctrl,
                bank_mask,
                row_mask,
            } => {
                let (source, bounded) = self.row_source(lane, ctrl)?;
                let read = Read {
                    source,
                    bounded,
                    fetch_inactive,
                    zero: bound_ctrl,
                    held: self.modes.last_resort,
                };
                (read, [row_mask, bank_mask])
            }
            Dpp::Eights {
                selects,
                fetch_inactive,
            } => {
                let source = self.selected_lane(lane, [!GROUP, GROUP], selects, 3);
                let read = Read {
                    source,
                    bounded: None,
                    fetch_inactive,
                    zero: true,
                    held: self.modes.last_resort,
                };
                (read, [EVERY; 2])
            }
        };
        let (shuffled, readable) = self.read_valid(value, lane, read)?;
        let console = self.console_lane();
        let masked = self.masked_lanes(console, masks);
        let enable = match (readable, masked) {
            (Some(readable), Some(masked)) => Some(self.binary(Binary::And, readable, masked)),
            (readable, masked) => readable.or(masked),
        };
        self.on_shuffled(op, shuffled, enable)
    }

    /// Lowers `op` on `shuffled`, the value its DPP read of source 0
    /// gives, in the lanes `enable` lets write, every lane where none: a
    /// copy of the instruction without DPP reading a spare register that
    /// holds it.
    ///
    /// # Errors
    ///
    /// Returns why the operation cannot be lowered.
    fn on_shuffled(
        &mut self,
        op: &Op,
        shuffled: dxil::Value,
        enable: Option<dxil::Value>,
    ) -> Result<(), &'static str> {
        let spare = Register::vector(u16::from(SPARE));
        let mut copy = op.clone();
        copy.fields.modifiers.dpp = None;
        copy.fields.sources[0] = Some(Field::Vector {
            register: SPARE,
            dwords: 1,
        });
        copy.reads.push((spare, self.spare));
        self.set(self.spare, Form::Number(shuffled));
        self.enable = enable;
        let done = self.vector(&copy);
        self.enable = None;
        done
    }

    /// Lowers `v_permlane16_b32`, or `v_permlanex16_b32` where `crossed`:
    /// source 0 of the lane of the row, or of the other row of the 32, that
    /// nibble (lane mod 16) of the selector in sources 1 and 2 names,
    /// written under the guard.
    ///
    /// # Errors
    ///
    /// Refuses source modifiers and flags past fetch-inactive, bound
    /// control and the destination's half select, and a fetch of inactive
    /// lanes where not every lane runs the block; returns why a source, the
    /// old value or the guard is missing.
    pub(super) fn permlane(&mut self, op: &Op, crossed: bool) -> Result<(), &'static str> {
        let modifiers = op.fields.modifiers;
        if modifiers.abs != 0 || modifiers.neg != 0 || modifiers.opsel & !PERMLANE_OPSEL != 0 {
            return Err(PERMLANE_MODIFIERS);
        }
        let value = self.dword(op, field(op, 0)?, 0)?;
        let low = self.dword(op, field(op, 1)?, 0)?;
        let high = self.dword(op, field(op, 2)?, 0)?;
        let lane = self.lane_index();
        let position = self.masked(lane, ROW);
        let eight = self.int(8);
        let upper = self.compare(Predicate::UGe, position, eight);
        let selector = self.select(upper, high, low);
        let within = self.masked(position, GROUP);
        let two = self.int(2);
        let shift = self.binary(Binary::Shl, within, two);
        let picked = self.binary(Binary::LShr, selector, shift);
        let picked = self.masked(picked, ROW);
        let row = self.masked(lane, !ROW);
        let row = if crossed {
            let other = self.int(ROW + 1);
            self.binary(Binary::Xor, row, other)
        } else {
            row
        };
        let source = self.binary(Binary::Or, row, picked);
        let read = Read {
            source,
            bounded: None,
            fetch_inactive: modifiers.opsel & 1 != 0,
            zero: modifiers.opsel & 2 != 0,
            held: false,
        };
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let register = Register::vector(u16::from(register));
        let (shuffled, readable) = self.read_valid(value, lane, read)?;
        let made = match readable {
            Some(readable) => {
                let old = self.kept(op, register);
                self.select(readable, shuffled, old)
            }
            None => shuffled,
        };
        let guard = self.guard()?;
        self.write_vgpr(op, register, made, guard);
        Ok(())
    }

    /// What `value` holds in the lane `read` names, read in the current
    /// block, and whether the read is valid, none where it always is: the
    /// lane must be in bounds, and active on the console unless inactive
    /// lanes are fetched. An invalid read reads the lane `lane` itself and
    /// gives 0 where `read` says so. A fetch of inactive lanes where not
    /// every lane of the wave runs the block reads them as the host holds
    /// them, named inexact, where `read` says so.
    ///
    /// # Errors
    ///
    /// Refuses any other fetch of inactive lanes where not every lane of
    /// the wave runs the block, the block then needing every lane, and
    /// returns why the guard is missing.
    pub(super) fn read_valid(
        &mut self,
        value: dxil::Value,
        lane: dxil::Value,
        read: Read,
    ) -> Result<(dxil::Value, Option<dxil::Value>), &'static str> {
        let active = if read.fetch_inactive {
            let block = self.site.block;
            if !self.every_lane(block) {
                if !read.held {
                    return Err(self.need(block, OUTSIDE_BRANCH));
                }
                self.out.inexact.insert(FETCH_ELSEWHERE);
            }
            None
        } else {
            let guard = self.guard()?;
            let running = guard.unwrap_or_else(|| self.out.module.bool(true));
            let [low, high] = self.ballot_words(running);
            let at = self.masked(read.source, 2 * DWORD - 1);
            let past = self.int(DWORD);
            let upper = self.compare(Predicate::UGe, at, past);
            let word = self.select(upper, high, low);
            let within = self.masked(at, DWORD - 1);
            let shifted = self.binary(Binary::LShr, word, within);
            let bit = self.masked(shifted, 1);
            let none = self.int(0);
            Some(self.compare(Predicate::Ne, bit, none))
        };
        let readable = match (read.bounded, active) {
            (Some(bounded), Some(active)) => Some(self.binary(Binary::And, bounded, active)),
            (bounded, active) => bounded.or(active),
        };
        let Some(readable) = readable else {
            return Ok((self.lane_read(value, read.source), None));
        };
        let at = self.select(readable, read.source, lane);
        let shuffled = self.lane_read(value, at);
        if read.zero {
            let zero = self.int(0);
            return Ok((self.select(readable, shuffled, zero), None));
        }
        Ok((shuffled, Some(readable)))
    }

    /// The lane a DPP shuffle of 16-lane rows with control `ctrl` makes
    /// `lane` read, and whether that lane is in bounds where it may not
    /// be: a quad permutation, a shift within the row, a rotation, a
    /// mirror of the row or of its halves, a lane shared by the row, or
    /// the lane's index masked.
    ///
    /// # Errors
    ///
    /// Refuses the controls a GPU of 32-lane waves lacks.
    fn row_source(
        &mut self,
        lane: dxil::Value,
        ctrl: u16,
    ) -> Result<(dxil::Value, Option<dxil::Value>), &'static str> {
        let control = u32::from(ctrl);
        let count = control & ROW;
        let position = self.masked(lane, ROW);
        Ok(match control {
            0x000..=0x0FF => (self.selected_lane(lane, [!QUAD, QUAD], control, 2), None),
            0x101..=0x10F => {
                let shift = self.int(count);
                let source = self.binary(Binary::Add, lane, shift);
                let limit = self.int(ROW + 1 - count);
                let bounded = self.compare(Predicate::ULt, position, limit);
                (source, Some(bounded))
            }
            0x111..=0x11F => {
                let shift = self.int(count);
                let source = self.binary(Binary::Sub, lane, shift);
                let bounded = self.compare(Predicate::UGe, position, shift);
                (source, Some(bounded))
            }
            0x121..=0x12F => {
                let shift = self.int(count);
                let turned = self.binary(Binary::Sub, position, shift);
                let turned = self.masked(turned, ROW);
                let row = self.masked(lane, !ROW);
                (self.binary(Binary::Or, row, turned), None)
            }
            0x140 | 0x141 => {
                let mirror = self.int(if control == 0x140 { ROW } else { GROUP });
                (self.binary(Binary::Xor, lane, mirror), None)
            }
            0x150..=0x15F => {
                let row = self.masked(lane, !ROW);
                let shared = self.int(count);
                (self.binary(Binary::Or, row, shared), None)
            }
            0x160..=0x16F => {
                let mask = self.int(count);
                (self.binary(Binary::Xor, lane, mask), None)
            }
            _ => return Err(PATTERN),
        })
    }

    /// The lane `lane` reads of its group, the bits `[group, within]` of a
    /// lane index cut it into: field (lane & within) of `selects`, each
    /// `bits` wide, within its group.
    fn selected_lane(
        &mut self,
        lane: dxil::Value,
        [group, within]: [u32; 2],
        selects: u32,
        bits: u32,
    ) -> dxil::Value {
        let base = self.masked(lane, group);
        let position = self.masked(lane, within);
        let width = self.int(bits);
        let shift = self.binary(Binary::Mul, position, width);
        let selects = self.int(selects);
        let shifted = self.binary(Binary::LShr, selects, shift);
        let pick = self.masked(shifted, within);
        self.binary(Binary::Or, base, pick)
    }

    /// Whether the row and bank masks `[rows, banks]` let `lane` write: bit
    /// (lane / 16) of the row mask and bit (lane / 4 mod 4) of the bank
    /// mask; none where both let every lane.
    fn masked_lanes(&mut self, lane: dxil::Value, [rows, banks]: [u8; 2]) -> Option<dxil::Value> {
        if rows == EVERY && banks == EVERY {
            return None;
        }
        let [row, bank] = [(rows, 4), (banks, 2)].map(|(mask, shift)| {
            let shift = self.int(shift);
            let index = self.binary(Binary::LShr, lane, shift);
            let index = self.masked(index, 3);
            let mask = self.int(u32::from(mask));
            let bit = self.binary(Binary::LShr, mask, index);
            let bit = self.masked(bit, 1);
            let none = self.int(0);
            self.compare(Predicate::Ne, bit, none)
        });
        Some(self.binary(Binary::And, row, bank))
    }

    /// The value `value` holds in lane `lane`, read in the current block.
    fn lane_read(&mut self, value: dxil::Value, lane: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let function = self
            .out
            .module
            .operation(Operation::WaveReadLaneAt, int, int, &[int, int]);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveReadLaneAt,
            &[value, lane],
        )
    }
}
