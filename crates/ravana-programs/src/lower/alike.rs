//! Values alike in every lane of a console wave. The compiler keeps
//! wave-uniform data in VGPRs and takes it back with
//! `v_readfirstlane_b32`: a value made of scalars, constants, loads from
//! addresses made of them and joins of such values over edges every lane
//! takes is the same in every lane present, so a first-lane read of it
//! reads the lane's own value. The lowering asks it of each first-lane
//! read, and the form decision, with the switch, of every one, so that a
//! program whose only reads of other lanes read such values keeps its
//! host lanes.

use super::cross::keeps_old;
use crate::front::ir::{Def, Op, Program, Site, Value};
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::effects::{Register, effects};
use crate::isa::fields::Field;
use crate::lanes::bdd::{Atom, Meet, Node};
use crate::lanes::form::LaneForm;
use crate::stage_io::{Io, Meaning};

/// How many values a test of a value alike in every lane follows.
pub(super) const ALIKE_VALUES: usize = 4096;

/// How many pairs of a lane boolean and what holds a test of whether the
/// boolean is alike among those lanes weighs before taking it as not.
pub(super) const ALIKE_PAIRS: usize = 1 << 14;

/// The splits a test of whether a guard holds in every lane present may
/// make.
pub(super) const GUARD_SPLITS: u32 = 1 << 12;

/// The registers of `EXEC`, which every vector operation reads.
pub(super) const EXEC_DWORDS: [Register; 2] = [Register::scalar(126), Register::scalar(127)];

/// The loads whose result is alike in every lane where their address is.
pub(super) const ALIKE_LOADS: [&str; 3] = ["buffer_load", "tbuffer_load", "global_load"];

/// The image loads whose texel is alike in every lane where their address
/// is: no sampler, so a texel the same coordinates name.
pub(super) const ALIKE_IMAGE_LOADS: [&str; 2] = ["image_load", "image_load_mip"];

/// What the test of values alike in every lane reads of a program.
pub(super) struct Alike<'a> {
    /// Its program form.
    pub(super) ir: &'a Program,
    /// Its lane form.
    pub(super) lanes: &'a LaneForm,
    /// Its stage I/O.
    pub(super) io: &'a Io,
    /// What defines each value.
    pub(super) defs: &'a [Def],
    /// Each block's place in reverse postorder; `usize::MAX` for one not
    /// reached.
    pub(super) place: &'a [usize],
}

impl Alike<'_> {
    /// Whether source 0 of `op`, in `block`, is a value alike in every
    /// lane of the console wave present at it, a VGPR's or not: every lane
    /// entering the block holds what the block's reach says.
    pub(super) fn source(&self, op: &Op, block: usize) -> bool {
        let known = self.lanes.reach.get(block).copied().unwrap_or(Node::TRUE);
        match op.fields.sources[0] {
            Some(Field::Vector { register, .. }) => op
                .read(Register::vector(u16::from(register)))
                .is_some_and(|value| self.value(value, known)),
            Some(_) => true,
            None => false,
        }
    }

    /// Whether `value` is alike in every lane of the console wave where
    /// `known` holds: every value its VGPR sources reach, at most a bound of
    /// them, is alike there by its input, join or write. The compiler
    /// keeps wave-uniform data in VGPRs so and takes it back with
    /// `v_readfirstlane_b32`.
    fn value(&self, value: Value, known: Node) -> bool {
        let mut seen = FastSet::default();
        let mut weighed = FastMap::default();
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            if !seen.insert(value) {
                continue;
            }
            if seen.len() > ALIKE_VALUES {
                return false;
            }
            let alike = match self.defs.get(value.0 as usize) {
                Some(&Def::Input(register)) => self.input(register, value),
                Some(&Def::Phi { block, index }) => {
                    self.join((block, index), known, &mut pending, &mut weighed)
                }
                Some(&Def::Op { site, .. }) => self.write(site, known, &mut pending, &mut weighed),
                _ => false,
            };
            if !alike {
                return false;
            }
        }
        true
    }

    /// Whether the input register `register`, entering as `value`, holds
    /// the same in every lane: an SGPR other than SCC, a VGPR the stage
    /// loads nothing into, which starts at 0, or the mesh group's.
    fn input(&self, register: Register, value: Value) -> bool {
        if !register.is_vector() {
            return register != Register::SCC;
        }
        matches!(self.io.inputs.get(&value), None | Some(Meaning::MeshGroup))
    }

    /// Whether the VGPR join `index` of `block` is alike where `known` holds
    /// and its arguments are, which go to `pending`, `weighed` keeping the
    /// lane booleans weighed: every predecessor reached is one every lane
    /// of the console wave where `known` holds runs or none does, by SCCs
    /// alone, and none closes a loop, so those lanes all enter the join
    /// from one of them.
    fn join(
        &self,
        (block, index): (usize, usize),
        known: Node,
        pending: &mut Vec<Value>,
        weighed: &mut FastMap<(Node, Node), bool>,
    ) -> bool {
        let ir = self.ir;
        let Some(join) = ir.blocks.get(block) else {
            return false;
        };
        let Some(phi) = join.phis.get(index) else {
            return false;
        };
        let here = self.place.get(block).copied().unwrap_or(usize::MAX);
        for (&predecessor, &argument) in join.predecessors.iter().zip(&phi.arguments) {
            let place = self.place.get(predecessor).copied().unwrap_or(usize::MAX);
            if place == usize::MAX {
                continue;
            }
            let every = self
                .lanes
                .reach
                .get(predecessor)
                .is_some_and(|&reach| !self.varies_within(reach, known, weighed));
            if place >= here || !every {
                return false;
            }
            pending.push(argument);
        }
        true
    }

    /// Whether the write at `site` is alike where `known` holds and the VGPR
    /// values it reads are, which go to `pending`, `weighed` keeping the
    /// lane booleans weighed: a scalar instruction's; or one whose guard
    /// holds wherever `known` does, of a vector operation with no lane
    /// shuffle, part-dword selection or lane operation, of a load from an
    /// address or of an image load at coordinates, whose masks read are
    /// alike there. Such a write reaches
    /// every lane present, so its destination's old value counts only where
    /// an operand names it, or the instruction accumulates into it or keeps
    /// a half of it.
    fn write(
        &self,
        site: Site,
        known: Node,
        pending: &mut Vec<Value>,
        weighed: &mut FastMap<(Node, Node), bool>,
    ) -> bool {
        let ir = self.ir;
        let Some(op) = ir
            .blocks
            .get(site.block)
            .and_then(|block| block.ops.get(site.op))
        else {
            return false;
        };
        let name = op.machine.name();
        let plain = match op.machine.encoding {
            Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk | Encoding::Smem => {
                return true;
            }
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 | Encoding::Vop3p => {
                op.fields.modifiers.dpp.is_none()
                    && op.fields.modifiers.sdwa.is_none()
                    && !name.starts_with("v_mbcnt")
                    && !name.starts_with("v_cmpx")
                    && !name.contains("lane")
            }
            Encoding::Mubuf | Encoding::Mtbuf | Encoding::Global => {
                ALIKE_LOADS.iter().any(|load| name.starts_with(load))
            }
            Encoding::Mimg => ALIKE_IMAGE_LOADS.contains(&name),
            _ => false,
        };
        let guarded = self
            .lanes
            .guards
            .get(site.block)
            .and_then(|guards| guards.get(site.op))
            .copied()
            .flatten()
            .is_some_and(|node| node != Node::TRUE && !self.holds_within(node, known));
        if !plain || guarded {
            return false;
        }
        let Ok(Some(access)) = effects(&op.machine, &op.fields, ir.wave64, ir.vgprs) else {
            return false;
        };
        let keeps = keeps_old(name);
        for &(register, read) in &op.reads {
            if register.is_vector() {
                if keeps || access.reads.contains(&register) {
                    pending.push(read);
                }
            } else if !EXEC_DWORDS.contains(&register)
                && self.followed_mask(read)
                && !self.mask(read, known, weighed)
            {
                return false;
            }
        }
        true
    }

    /// Whether the mask dword `value` has the same bit in every lane where
    /// `known` holds: its lane boolean tests only SCCs there, `weighed`
    /// keeping the lane booleans weighed.
    fn mask(&self, value: Value, known: Node, weighed: &mut FastMap<(Node, Node), bool>) -> bool {
        let lanes = self.lanes;
        let low = lanes.highs.get(&value).copied().unwrap_or(value);
        lanes
            .masks
            .get(&low)
            .is_some_and(|&node| !self.varies_within(node, known, weighed))
    }

    /// Whether the lane boolean `node` may differ between two lanes where
    /// `known` holds, of one console wave: it tests a fact of the lane other
    /// than an SCC that `known` leaves open. `weighed` keeps the pairs
    /// weighed; past a bound of them it may.
    fn varies_within(
        &self,
        node: Node,
        known: Node,
        weighed: &mut FastMap<(Node, Node), bool>,
    ) -> bool {
        if known == Node::FALSE || node.is_constant() {
            return false;
        }
        if let Some(&found) = weighed.get(&(node, known)) {
            return found;
        }
        if weighed.len() > ALIKE_PAIRS {
            return true;
        }
        let store = &self.lanes.store;
        let variable = store.variable(node).min(store.variable(known));
        let (low, high) = store.cofactors(node, variable);
        let (outside, inside) = store.cofactors(known, variable);
        let scc = matches!(store.atom_of(variable), Some((Atom::Uniform(_), _)));
        let varies = if scc || low == high {
            self.varies_within(low, outside, weighed) || self.varies_within(high, inside, weighed)
        } else if outside == Node::FALSE {
            self.varies_within(high, inside, weighed)
        } else if inside == Node::FALSE {
            self.varies_within(low, outside, weighed)
        } else {
            true
        };
        weighed.insert((node, known), varies);
        varies
    }

    /// Whether the guard `guard` holds in every lane where `known` does: no
    /// lane meets `known` without it, within a bound of splits.
    fn holds_within(&self, guard: Node, known: Node) -> bool {
        self.lanes
            .store
            .meet_inside(&[(known, true), (guard, false)], GUARD_SPLITS, None)
            .0
            == Meet::Never
    }

    /// Whether `value` is a lane mask's dword the lane form follows.
    fn followed_mask(&self, value: Value) -> bool {
        self.lanes.masks.contains_key(&value) || self.lanes.highs.contains_key(&value)
    }
}
