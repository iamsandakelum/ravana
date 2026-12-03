//! Reads within a quad of pixel and mesh programs. A pixel program's quad
//! is a 2×2 block of pixels on the console and on the host alike, and a
//! mesh program's is four threads of consecutive flat ids, so a read
//! whose lanes stay in the quad needs neither the console's lane layout
//! nor the other host wave: `QuadReadLaneAt` where every position reads
//! one lane, and the reads across, by the distance between a position and
//! the lane it reads, where they differ. Quad operations reach a pixel
//! program's helper lanes, which wave operations leave out; a lane the
//! console holds inactive within the block is told by a quad read of the
//! guard.

use super::attempt::Attempt;
use super::scalar::field;
use crate::dxil::op::Operation;
use crate::dxil::{self, Predicate};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::native::Stage;

/// The lanes of a quad, less one.
const QUAD: u32 = 3;

/// Each position reading its own lane.
const OWN: [u32; 4] = [0, 1, 2, 3];

/// The `ds_swizzle_b32` offset bit of the quad mode.
const QUAD_MODE: u32 = 0x8000;

/// The and-mask bits of a bitmask swizzle that keep a lane's quad.
const QUAD_AND: u32 = 0x1C;

/// The or-mask bits of a bitmask swizzle that would leave the quad.
const QUAD_OR: u32 = 0x380;

/// The highest xor-mask of a bitmask swizzle that stays in the quad.
const QUAD_XOR: u32 = 3;

/// The lane each quad position reads for the `ds_swizzle_b32` offset
/// `offset`, where the swizzle stays in the quad: by the quad mode's four
/// selects, or by a bitmask whose and-mask keeps the quad, whose or-mask
/// sets none of its bits and whose xor-mask flips none.
pub(super) fn swizzle_lanes(offset: u32) -> Option<[u32; 4]> {
    if offset & QUAD_MODE != 0 {
        return Some(std::array::from_fn(|position| {
            (offset >> (2 * position)) & QUAD
        }));
    }
    let xor = (offset >> 10) & 0x1F;
    let local = offset & QUAD_AND == QUAD_AND && offset & QUAD_OR == 0 && xor <= QUAD_XOR;
    local.then(|| {
        std::array::from_fn(|position| {
            let position = u32::try_from(position).unwrap_or(0);
            ((position & offset) | ((offset >> 5) & QUAD)) ^ xor
        })
    })
}

/// The lane each quad position reads for the DPP quad permutation `ctrl`.
pub(super) fn permuted_lanes(ctrl: u16) -> [u32; 4] {
    std::array::from_fn(|position| (u32::from(ctrl) >> (2 * position)) & QUAD)
}

impl Attempt<'_> {
    /// Whether the program's quads are the host's: a pixel or mesh
    /// program's.
    pub(super) fn host_quads(&self) -> bool {
        matches!(self.native.stage, Stage::Ps | Stage::Ms)
    }

    /// What `value` holds in the lane of the quad each position reads,
    /// `lanes[position]`, in the current block: the value itself where
    /// each reads its own; a quad read of the lane all read; else the
    /// value read across each distance in use, chosen by the lane's
    /// position.
    pub(super) fn quad_pick(&mut self, value: dxil::Value, lanes: [u32; 4]) -> dxil::Value {
        if lanes == OWN {
            return value;
        }
        if lanes.iter().all(|&lane| lane == lanes[0]) {
            let lane = self.int(lanes[0]);
            return self.quad_operation(Operation::QuadReadLaneAt, value, lane);
        }
        let distances: [u32; 4] =
            std::array::from_fn(|position| u32::try_from(position).unwrap_or(0) ^ lanes[position]);
        let mut across = [None; 4];
        for &distance in &distances {
            let slot = &mut across[distance as usize];
            if slot.is_none() {
                *slot = Some(if distance == 0 {
                    value
                } else {
                    let kind = self.out.module.i8(u8::try_from(distance - 1).unwrap_or(0));
                    self.quad_operation(Operation::QuadOp, value, kind)
                });
            }
        }
        let read = |distance: u32| across[distance as usize].unwrap_or(value);
        if distances.iter().all(|&distance| distance == distances[0]) {
            return read(distances[0]);
        }
        let lane = self.lane_index();
        let position = self.masked(lane, QUAD);
        let mut made = read(distances[3]);
        for (place, &distance) in (0..3).zip(&distances).rev() {
            let at = self.int(place);
            let here = self.compare(Predicate::Eq, position, at);
            made = self.select(here, read(distance), made);
        }
        made
    }

    /// Whether the lane of the quad each position reads, `lanes[position]`,
    /// is one the guard `guard` holds in, in the current block.
    pub(super) fn quad_active(&mut self, guard: dxil::Value, lanes: [u32; 4]) -> dxil::Value {
        let held = self.widen(guard);
        let read = self.quad_pick(held, lanes);
        let none = self.int(0);
        self.compare(Predicate::Ne, read, none)
    }

    /// Lowers a quad-local `ds_swizzle_b32` `op` of a program whose quads
    /// are the host's: what its address VGPR holds in the lane of the
    /// quad each position reads, `lanes[position]`, 0 from a lane the
    /// console holds inactive, written under the guard.
    ///
    /// # Errors
    ///
    /// Returns why the source or the guard is missing, and refuses a
    /// destination other than a VGPR by the instruction's name.
    pub(super) fn quad_swizzle(
        &mut self,
        op: &Op,
        address: Field,
        lanes: [u32; 4],
    ) -> Result<(), &'static str> {
        let value = self.dword(op, address, 0)?;
        let read = self.quad_pick(value, lanes);
        let guard = self.guard()?;
        let made = match guard {
            Some(guard) => {
                let active = self.quad_active(guard, lanes);
                let zero = self.int(0);
                self.select(active, read, zero)
            }
            None => read,
        };
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        self.write_vgpr(op, Register::vector(u16::from(register)), made, guard);
        Ok(())
    }

    /// The value a DPP quad permutation `ctrl` of a program whose quads
    /// are the host's reads of source 0 of `op`, and where it is valid,
    /// none where it always is: a lane the console holds inactive is read
    /// where the instruction fetches inactive lanes, else the read is
    /// invalid, giving 0 with bound control.
    ///
    /// # Errors
    ///
    /// Returns why the source or the guard is missing.
    pub(super) fn quad_permuted(
        &mut self,
        op: &Op,
        ctrl: u16,
        [fetch_inactive, bound_ctrl]: [bool; 2],
    ) -> Result<(dxil::Value, Option<dxil::Value>), &'static str> {
        let lanes = permuted_lanes(ctrl);
        let value = self.dword(op, field(op, 0)?, 0)?;
        let read = self.quad_pick(value, lanes);
        if fetch_inactive {
            return Ok((read, None));
        }
        let Some(guard) = self.guard()? else {
            return Ok((read, None));
        };
        let active = self.quad_active(guard, lanes);
        if bound_ctrl {
            let zero = self.int(0);
            return Ok((self.select(active, read, zero), None));
        }
        Ok((read, Some(active)))
    }

    /// The quad operation `operation` of `value` and its second operand
    /// `operand`, a lane or a direction, in the current block.
    fn quad_operation(
        &mut self,
        operation: Operation,
        value: dxil::Value,
        operand: dxil::Value,
    ) -> dxil::Value {
        let int = self.out.types.int;
        let second = self.out.module.type_of(operand);
        let function = self
            .out
            .module
            .operation(operation, int, int, &[int, second]);
        self.out
            .module
            .call_operation(self.current, function, operation, &[value, operand])
    }
}
