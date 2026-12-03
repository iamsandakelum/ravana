//! Waterfall proofs. A waterfall loop runs an access once for each
//! distinct descriptor its lanes hold: each pass reads the first remaining
//! lane's descriptor, compares it with every lane's own, runs the access in
//! the lanes that match and goes round again for the rest. The trace gives
//! every lane its own descriptor, so once the loop is shown to have that
//! form, one pass serves every lane.

use std::collections::{BTreeMap, BTreeSet};

use super::origin::written_to;
use super::{Origin, Pending, Reason, Site, Trace, Tracer, Waterfall, refusal};
use crate::front::FrontError;
use crate::front::ir::{Def, Exit, Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::bdd::Node;

/// A lane mask: its low dword, and its high one in a wave of 64 lanes.
type Mask = (Value, Option<Value>);

/// What a proven waterfall found: the compares picking a pass's lanes, and
/// the first-lane reads they compare.
type Proven = (Vec<Site>, Vec<Value>);

impl Tracer<'_> {
    /// Proves the waterfall of every block with first-lane descriptor
    /// words, then of every block whose descriptors are loaded at a
    /// first-lane offset, whose relative moves index by a first-lane M0 or
    /// whose descriptor words are first-lane reads of VGPRs every lane
    /// fills from loads of one address, the latter three only where they
    /// hold.
    ///
    /// # Errors
    ///
    /// Returns the refusal at the first access of a block whose first-lane
    /// words no waterfall serves.
    pub(super) fn prove(
        &mut self,
        trace: &mut Trace,
        pending: &BTreeMap<usize, Pending>,
    ) -> Result<(), FrontError> {
        let mut compares = BTreeSet::new();
        let mut reads = BTreeSet::new();
        let mut loads = BTreeSet::new();
        for (&block, work) in pending {
            let Some(&first) = work.accesses.first() else {
                continue;
            };
            let mut wanted = work.reads.clone();
            wanted.sort_unstable();
            wanted.dedup();
            let (found, used) = self
                .waterfall(block, &work.accesses, &wanted)
                .map_err(|reason| refusal(self.offset(first), reason))?;
            compares.extend(found);
            reads.extend(used);
        }
        for (&block, work) in pending {
            if work.offset_accesses.is_empty() {
                continue;
            }
            let mut wanted: Vec<Value> = work.offsets.iter().map(|&(offset, _)| offset).collect();
            wanted.sort_unstable();
            wanted.dedup();
            if let Ok((found, used)) = self.waterfall(block, &work.offset_accesses, &wanted) {
                compares.extend(found);
                reads.extend(used);
                loads.extend(work.offsets.iter().map(|&(_, load)| load));
            }
        }
        for (&block, work) in pending {
            for (accesses, firsts) in [
                (&work.relative_accesses, &work.relative_reads),
                (&work.kept_accesses, &work.kept_reads),
            ] {
                if accesses.is_empty() {
                    continue;
                }
                let mut wanted = firsts.clone();
                wanted.sort_unstable();
                wanted.dedup();
                if let Ok((found, used)) = self.waterfall(block, accesses, &wanted) {
                    compares.extend(found);
                    reads.extend(used);
                }
            }
        }
        trace.waterfall = Waterfall {
            compares: compares.into_iter().collect(),
            reads: reads.into_iter().collect(),
            loads: loads.into_iter().collect(),
        };
        Ok(())
    }

    /// Proves that `block` is a waterfall loop running `accesses` in the
    /// lanes whose own words equal the first-lane reads `reads`.
    fn waterfall(
        &mut self,
        block: usize,
        accesses: &[Site],
        reads: &[Value],
    ) -> Result<Proven, Reason> {
        let program = self.program;
        let lanes = self.lanes.ok_or(Reason::OutsideWaterfall)?;
        let body = program.blocks.get(block).ok_or(Reason::OutsideWaterfall)?;
        let closing = body.ops.last().ok_or(Reason::OutsideWaterfall)?;
        let Exit::Branch { taken, not_taken } = body.exit else {
            return Err(Reason::OutsideWaterfall);
        };
        if taken != block || not_taken == block || closing.machine.name() != "s_cbranch_execnz" {
            return Err(Reason::OutsideWaterfall);
        }
        let mut read_ops = Vec::with_capacity(reads.len());
        for &read in reads {
            match self.def(read) {
                Def::Op { site, .. } if site.block == block => read_ops.push(site.op),
                _ => return Err(Reason::NestedOrSplit),
            }
        }
        let Some(&first) = accesses.first() else {
            return Err(Reason::NotSelected);
        };
        let selected_mask = self.exec_mask(self.op(first)).ok_or(Reason::NotSelected)?;
        let selected = self.mask_node(selected_mask).ok_or(Reason::NotSelected)?;
        if accesses
            .iter()
            .any(|&access| self.exec_mask(self.op(access)) != Some(selected_mask))
        {
            return Err(Reason::NotSelected);
        }
        let retry = self
            .exec_mask(closing)
            .and_then(|mask| self.mask_node(mask))
            .ok_or(Reason::RetryLost)?;
        let earliest = read_ops.iter().copied().min().ok_or(Reason::NotSelected)?;
        let remaining_mask = self
            .exec_mask(self.op(Site {
                block,
                op: earliest,
            }))
            .ok_or(Reason::NotSelected)?;
        let remaining = self.mask_node(remaining_mask).ok_or(Reason::NotSelected)?;
        let access_at = accesses.iter().map(|site| site.op).min().unwrap_or(0);
        for &op in &read_ops {
            if op >= access_at
                || self.exec_mask(self.op(Site { block, op })) != Some(remaining_mask)
            {
                return Err(Reason::NotSelected);
            }
        }
        let reach = lanes.reach.get(block).copied().ok_or(Reason::NotSelected)?;
        let mut required: Vec<(Site, Node, Vec<Value>)> = Vec::new();
        for (index, op) in body.ops.iter().enumerate().take(access_at) {
            let Some(compared) = self.compared(block, index, op) else {
                continue;
            };
            let Some(matched) = self.compare_mask(op).and_then(|mask| self.mask_node(mask)) else {
                continue;
            };
            if self.possible(&[(reach, true), (selected, true), (matched, false)]) {
                continue;
            }
            required.push((Site { block, op: index }, matched, compared));
        }
        let covered: BTreeSet<Value> = required
            .iter()
            .flat_map(|(_, _, compared)| compared.iter().copied())
            .collect();
        if reads.iter().any(|read| !covered.contains(read))
            || self.possible(&[(reach, true), (selected, true), (remaining, false)])
        {
            return Err(Reason::NotSelected);
        }
        let mut matching = vec![(reach, true), (remaining, true), (selected, false)];
        matching.extend(required.iter().map(|&(_, matched, _)| (matched, true)));
        if self.possible(&matching) {
            return Err(Reason::NotSelected);
        }
        if self.possible(&[(reach, true), (retry, true), (remaining, false)])
            || self.possible(&[(reach, true), (retry, true), (selected, true)])
            || self.possible(&[
                (reach, true),
                (remaining, true),
                (selected, false),
                (retry, false),
            ])
        {
            return Err(Reason::RetryLost);
        }
        Ok((
            required.into_iter().map(|(site, _, _)| site).collect(),
            covered.into_iter().collect(),
        ))
    }

    /// The first-lane reads defined in `block` before it that the equality
    /// compare `op`, place `index`, holds against the VGPRs they read.
    fn compared(&self, block: usize, index: usize, op: &Op) -> Option<Vec<Value>> {
        let dwords: u16 = match op.machine.name() {
            "v_cmp_eq_u32" | "v_cmp_eq_i32" | "v_cmpx_eq_u32" | "v_cmpx_eq_i32" => 1,
            "v_cmp_eq_u64" | "v_cmp_eq_i64" | "v_cmpx_eq_u64" | "v_cmpx_eq_i64" => 2,
            _ => return None,
        };
        if op.fields.has_modifiers() {
            return None;
        }
        [(0, 1), (1, 0)].into_iter().find_map(|(scalar, vector)| {
            let Some(Field::Scalar { code, .. }) = op.fields.sources[scalar] else {
                return None;
            };
            let Some(Field::Vector { register, .. }) = op.fields.sources[vector] else {
                return None;
            };
            (0..dwords)
                .map(|dword| {
                    let held = op.read(Register::scalar(u16::from(code) + dword))?;
                    let first = self.first_lane_read(self.origin(held))?;
                    let site = self.site_of(first)?;
                    if site.block != block || site.op >= index {
                        return None;
                    }
                    let source = self.first_lane_source(first)?;
                    let lane = op.read(Register::vector(u16::from(register) + dword))?;
                    (self.through_copies(Origin::Value(source))
                        == self.through_copies(Origin::Value(lane)))
                    .then_some(first)
                })
                .collect()
        })
    }

    /// The mask the compare `op` writes: EXEC for `v_cmpx`, else its
    /// destination.
    fn compare_mask(&self, op: &Op) -> Option<Mask> {
        let code = if op.machine.name().starts_with("v_cmpx") {
            EXEC
        } else {
            match op.fields.destination? {
                Field::Scalar { code, .. } => code,
                _ => return None,
            }
        };
        let low = written_to(op, Register::scalar(u16::from(code)))?;
        let high = if self.program.wave64 {
            Some(written_to(op, Register::scalar(u16::from(code) + 1))?)
        } else {
            None
        };
        Some((low, high))
    }

    /// The EXEC `op` runs under.
    fn exec_mask(&self, op: &Op) -> Option<Mask> {
        let low = op.read(Register::scalar(u16::from(EXEC)))?;
        let high = if self.program.wave64 {
            Some(op.read(Register::scalar(u16::from(EXEC) + 1))?)
        } else {
            None
        };
        Some((low, high))
    }

    /// The lane boolean of `mask`: by both dwords in a wave of 64 lanes.
    fn mask_node(&self, mask: Mask) -> Option<Node> {
        let lanes = self.lanes?;
        match mask {
            (low, Some(high)) => lanes.pairs.get(&(low, high)).copied(),
            (low, None) => lanes.masks.get(&low).copied(),
        }
    }
}
