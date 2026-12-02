//! Descriptors each lane holds its own of: those VGPRs keep for each lane
//! after a per-lane join, and those each lane fetches, picks by a lane mask
//! or comes to a join with, seen through the lane form.

use super::descriptor::LEVELS;
use super::origin::{COPIES, Def};
use super::{Facts, Origin, Reason, Site, Source, Tracer, read};
use crate::front::ir::Value;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};
use crate::lanes::form::LaneExit;

/// The most values one search for what a VGPR holds visits.
const HELD: usize = 64;

impl Tracer<'_> {
    /// The one edge into `block` a lane meeting `facts` can come by: the
    /// block a join no loop comes back to, and the lane form showing every
    /// other edge empty.
    pub(super) fn only_edge(&mut self, block: usize, facts: &Facts) -> Option<usize> {
        self.lanes?;
        let program = self.program;
        let body = program.blocks.get(block)?;
        if body.predecessors.len() < 2 || self.loops_back(block) {
            return None;
        }
        let mut found = None;
        for (edge, &predecessor) in body.predecessors.iter().enumerate() {
            let conditions = self.edge_facts(facts, predecessor, block);
            if self.possible(&conditions) {
                if found.is_some() {
                    return None;
                }
                found = Some(edge);
            }
        }
        found
    }

    /// Whether some predecessor of `block` comes at or after it in reverse
    /// postorder.
    fn loops_back(&self, block: usize) -> bool {
        let place = |at: usize| self.place.get(at).copied().unwrap_or(usize::MAX);
        let here = place(block);
        self.program
            .blocks
            .get(block)
            .is_some_and(|body| body.predecessors.iter().any(|&from| place(from) >= here))
    }

    /// `facts` with what holds in a lane going from `predecessor` to
    /// `block`: its reach, and its branch's condition toward `block`.
    pub(super) fn edge_facts(&self, facts: &Facts, predecessor: usize, block: usize) -> Facts {
        let mut conditions = facts.clone();
        let Some(lanes) = self.lanes else {
            return conditions;
        };
        if let Some(&reach) = lanes.reach.get(predecessor) {
            conditions.push((reach, true));
        }
        if let Some(&LaneExit::Branch {
            when,
            taken,
            not_taken,
        }) = lanes.exits.get(predecessor)
            && taken != not_taken
        {
            conditions.push((when, taken == block));
        }
        conditions
    }

    /// The load of a descriptor whose words are first-lane reads of VGPRs
    /// that `v_mov_b32` filled from the same dwords of loads from one
    /// address, recording those loads as lane-copied.
    pub(super) fn kept_per_lane(&mut self, words: &[Origin]) -> Option<Source> {
        let mut first: Option<u32> = None;
        let mut loads: Vec<Site> = Vec::new();
        for (word, &origin) in (0_u32..).zip(words) {
            let held = self.plain_first_lane(origin)?;
            let mut any = false;
            for scalar in self.held_scalars(held)? {
                let Some((load, dword)) = self.loaded_by(scalar) else {
                    continue;
                };
                let start = dword.checked_sub(word)?;
                match first {
                    None => first = Some(start),
                    Some(other) if other == start => {}
                    Some(_) => return None,
                }
                if !loads.contains(&load) {
                    loads.push(load);
                }
                any = true;
            }
            if !any {
                return None;
            }
        }
        let first = first?;
        loads.sort_unstable();
        let address = self.scalar_address(*loads.first()?, false).ok()?;
        if address.computed.is_some() {
            return None;
        }
        for &load in loads.get(1..)? {
            if self.scalar_address(load, false).ok()? != address {
                return None;
            }
        }
        let load = loads
            .iter()
            .copied()
            .find(|&load| self.based_on_entry(load))?;
        self.lane_copied.extend(loads.iter().copied());
        Some(Source::Loaded { load, first })
    }

    /// The VGPR value a `v_readfirstlane_b32` with no modifiers making
    /// `origin` reads.
    fn plain_first_lane(&self, origin: Origin) -> Option<Value> {
        let op = self.made_by(origin, "v_readfirstlane_b32")?;
        if op.fields.has_modifiers() {
            return None;
        }
        let Some(Field::Vector { register, .. }) = op.fields.sources[0] else {
            return None;
        };
        read(op, Register::vector(u16::from(register)))
    }

    /// The origins of the scalars VGPR value `value` may hold through
    /// joins, `v_mov_b32` and `v_cndmask_b32`; none when it may hold a
    /// global load's data or the search grows too large.
    fn held_scalars(&self, value: Value) -> Option<Vec<Origin>> {
        let mut stack = vec![value];
        let mut seen: Vec<Value> = Vec::new();
        let mut scalars = Vec::new();
        while let Some(current) = stack.pop() {
            if seen.contains(&current) {
                continue;
            }
            if seen.len() >= HELD {
                return None;
            }
            seen.push(current);
            match self.def(current) {
                Def::Phi { .. } => {
                    if let Some((_, phi)) = self.phi_of(Origin::Value(current)) {
                        stack.extend(phi.arguments.iter().copied());
                    }
                }
                Def::Op { site, .. } => {
                    let op = self.op(site);
                    let name = op.machine.name();
                    if name.starts_with("global_load_") {
                        return None;
                    }
                    let sources = match name {
                        "v_mov_b32" => 1,
                        "v_cndmask_b32" => 2,
                        _ => 0,
                    };
                    if sources == 0 || op.fields.has_modifiers() {
                        continue;
                    }
                    for field in op.fields.sources.iter().take(sources).flatten() {
                        match *field {
                            Field::Vector { register, .. } => {
                                stack.extend(read(op, Register::vector(u16::from(register))));
                            }
                            Field::Scalar { code, .. } if code != NULL => {
                                if let Some(read) = read(op, Register::scalar(u16::from(code))) {
                                    scalars.push(self.origin(read));
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(Field::Vector { register, .. }) = op.fields.destination {
                        stack.extend(read(op, Register::vector(u16::from(register))));
                    }
                }
                Def::Input(_) | Def::None => {}
            }
        }
        Some(scalars)
    }

    /// Whether the scalar load at `site` has no offset register and a base
    /// whose low dword `s_mov_*` copies of registers bring from an entry
    /// value.
    fn based_on_entry(&self, site: Site) -> bool {
        let op = self.op(site);
        let Some(memory) = op.fields.memory else {
            return false;
        };
        if memory.soffset.is_some() {
            return false;
        }
        let Some(Field::Scalar { code, .. }) = memory.rsrc else {
            return false;
        };
        let Some(mut current) = read(op, Register::scalar(u16::from(code))) else {
            return false;
        };
        for _ in 0..COPIES {
            let Def::Op { site, write } = self.def(current) else {
                return matches!(self.def(current), Def::Input(_));
            };
            let op = self.op(site);
            if !matches!(op.machine.name(), "s_mov_b32" | "s_mov_b64") {
                return false;
            }
            let (Some(Field::Scalar { code: to, .. }), Some(Field::Scalar { code: from, .. })) =
                (op.fields.destination, op.fields.sources[0])
            else {
                return false;
            };
            let Some(&(register, _)) = op.writes.get(write) else {
                return false;
            };
            let Some(dword) = register.0.checked_sub(u16::from(to)) else {
                return false;
            };
            if from == NULL {
                return false;
            }
            let Some(next) = read(op, Register::scalar(u16::from(from) + dword)) else {
                return false;
            };
            current = next;
        }
        false
    }

    /// Where descriptor words each lane holds its own of come from, in a
    /// lane meeting `facts`.
    pub(super) fn per_lane(
        &mut self,
        words: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Source, Reason> {
        let values = words
            .iter()
            .map(|&word| self.lane_value(word, facts))
            .collect::<Result<Vec<_>, _>>()?;
        if !values.iter().any(|&value| self.vgpr_held(value)) {
            return self.classify(&values, facts, resolving, depth);
        }
        if let Some(source) = self.fetched(&values, facts)? {
            return Ok(source);
        }
        if let Some(source) = self.lane_selected(&values, facts, resolving, depth)? {
            return Ok(source);
        }
        if let Some(source) = self.lane_joined(&values, facts, resolving, depth)? {
            return Ok(source);
        }
        Err(self.per_lane_reason(&values))
    }

    /// What `word` holds in a lane meeting `facts`, through plain
    /// `v_mov_b32` copies and origins, each VGPR write stepped over running
    /// in every such lane.
    fn lane_value(&mut self, word: Origin, facts: &Facts) -> Result<Origin, Reason> {
        let mut current = word;
        for _ in 0..COPIES {
            let Origin::Value(value) = current else {
                break;
            };
            let copied = self
                .made_by(current, "v_mov_b32")
                .filter(|op| !op.fields.has_modifiers())
                .and_then(|op| self.operand(op, 0, 0));
            let next = copied.unwrap_or_else(|| self.origin(value));
            if next == current {
                break;
            }
            if self.vgpr_held(current)
                && let Def::Op { site, .. } = self.def(value)
                && !self.everywhere(site, facts)
            {
                return Err(Reason::OldKept);
            }
            current = next;
        }
        Ok(current)
    }

    /// The fetched source of words that are lined-up dwords of
    /// `global_load_dword*` results.
    fn fetched(&mut self, values: &[Origin], facts: &Facts) -> Result<Option<Source>, Reason> {
        let mut loads = Vec::with_capacity(values.len());
        for &value in values {
            let Origin::Value(fetched) = value else {
                return Ok(None);
            };
            let (Some(site), Some((op, dword))) = (self.site_of(fetched), self.result(fetched))
            else {
                return Ok(None);
            };
            if !op.machine.name().starts_with("global_load_dword") {
                return Ok(None);
            }
            loads.push((site, u32::from(dword)));
        }
        let Some(&(load, first)) = loads.first() else {
            return Ok(None);
        };
        let mut start = None;
        for (word, &(site, dword)) in (0_u32..).zip(&loads) {
            if !self.everywhere(site, facts) {
                return Err(Reason::OldKept);
            }
            let address = self.global_address(site)?;
            let start = *start.get_or_insert(address);
            let at = address.offset.wrapping_add(dword.wrapping_mul(4));
            let expected = start
                .offset
                .wrapping_add(first.wrapping_add(word).wrapping_mul(4));
            if address.base != start.base || address.computed != start.computed || at != expected {
                return Err(Reason::NotLinedUp);
            }
        }
        Ok(Some(Source::Fetched { load, first }))
    }

    /// One source or another in each lane by its bit of the mask plain
    /// `v_cndmask_b32`s pick some words by.
    fn lane_selected(
        &mut self,
        values: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Option<Source>, Reason> {
        let mut mask = None;
        let mut set = values.to_vec();
        let mut clear = values.to_vec();
        let mut pickers = Vec::new();
        for (index, &value) in values.iter().enumerate() {
            let Some(op) = self
                .made_by(value, "v_cndmask_b32")
                .filter(|op| !op.fields.has_modifiers())
            else {
                continue;
            };
            let Some(Field::Scalar { code, .. }) = op.fields.sources[2] else {
                continue;
            };
            let Some(low) = read(op, Register::scalar(u16::from(code))) else {
                continue;
            };
            let (Some(on), Some(off)) = (self.operand(op, 1, 0), self.operand(op, 0, 0)) else {
                continue;
            };
            match mask {
                None => mask = Some(low),
                Some(other) if other == low => {}
                Some(_) => return Err(Reason::SeveralMasks),
            }
            set[index] = on;
            clear[index] = off;
            if let Origin::Value(picked) = value
                && let Some(site) = self.site_of(picked)
            {
                pickers.push(site);
            }
        }
        let Some(mask) = mask else {
            return Ok(None);
        };
        for site in pickers {
            if !self.everywhere(site, facts) {
                return Err(Reason::OldKept);
            }
        }
        if depth >= LEVELS {
            return Err(Reason::TooDeep);
        }
        let lane = self.lanes.and_then(|lanes| lanes.masks.get(&mask).copied());
        let mut when_set = facts.clone();
        let mut when_clear = facts.clone();
        if let Some(lane) = lane {
            when_set.push((lane, true));
            when_clear.push((lane, false));
        }
        let set = self.per_lane(&set, &when_set, resolving, depth + 1)?;
        let clear = self.per_lane(&clear, &when_clear, resolving, depth + 1)?;
        Ok(Some(Source::Lanes {
            mask,
            set: Box::new(set),
            clear: Box::new(clear),
        }))
    }

    /// One source for each edge a lane comes to the join some words are
    /// phis of; none for an edge no lane meeting `facts` takes.
    fn lane_joined(
        &mut self,
        values: &[Origin],
        facts: &Facts,
        resolving: &mut Vec<usize>,
        depth: usize,
    ) -> Result<Option<Source>, Reason> {
        let Some(block) = self.join_of(values)? else {
            return Ok(None);
        };
        if resolving.contains(&block) {
            return Err(Reason::InLoop);
        }
        if self.loops_back(block) {
            return Err(Reason::LoopHeader);
        }
        if self.lanes.is_none() {
            return Err(Reason::NoLanePaths);
        }
        for &value in values {
            if self.phi_of(value).is_none()
                && let Some(defined) = self.defined_in(value)
                && self.reaches(block, defined)
            {
                return Err(Reason::PartlyJoined);
            }
        }
        if depth >= LEVELS {
            return Err(Reason::TooDeep);
        }
        let program = self.program;
        let predecessors = program
            .blocks
            .get(block)
            .map_or(&[][..], |body| &body.predecessors);
        resolving.push(block);
        let mut edges = Vec::with_capacity(predecessors.len());
        for (edge, &predecessor) in predecessors.iter().enumerate() {
            let conditions = self.edge_facts(facts, predecessor, block);
            if !self.possible(&conditions) {
                edges.push(None);
                continue;
            }
            let across: Vec<Origin> = values
                .iter()
                .map(|&value| match self.phi_of(value) {
                    Some((_, phi)) => phi
                        .arguments
                        .get(edge)
                        .map_or(value, |&argument| Origin::Value(argument)),
                    None => value,
                })
                .collect();
            match self.per_lane(&across, &conditions, resolving, depth + 1) {
                Ok(source) => edges.push(Some(source)),
                Err(reason) => {
                    resolving.pop();
                    return Err(reason);
                }
            }
        }
        resolving.pop();
        Ok(Some(Source::LaneJoin { block, edges }))
    }

    /// The block defining `origin`, when an instruction or phi does.
    fn defined_in(&self, origin: Origin) -> Option<usize> {
        let Origin::Value(value) = origin else {
            return None;
        };
        match self.def(value) {
            Def::Op { site, .. } => Some(site.block),
            Def::Phi { block, .. } => Some(block),
            Def::Input(_) | Def::None => None,
        }
    }

    /// Whether `to` is `from` or a block control can go to from it.
    fn reaches(&self, from: usize, to: usize) -> bool {
        let blocks = &self.program.blocks;
        let mut seen = vec![false; blocks.len()];
        let mut stack = vec![from];
        while let Some(block) = stack.pop() {
            if block == to {
                return true;
            }
            let Some(slot) = seen.get_mut(block) else {
                continue;
            };
            if *slot {
                continue;
            }
            *slot = true;
            if let Some(body) = blocks.get(block) {
                stack.extend(body.exit.successors());
            }
        }
        false
    }

    /// Why per-lane words no rule takes are refused: where the first one a
    /// VGPR holds comes from.
    fn per_lane_reason(&self, values: &[Origin]) -> Reason {
        let Some(&Origin::Value(value)) = values.iter().find(|&&value| self.vgpr_held(value))
        else {
            return Reason::ComputedVgprs;
        };
        match self.def(value) {
            Def::Input(_) => Reason::InputVgpr,
            Def::Phi { .. } => Reason::PhiVgpr,
            Def::Op { site, .. } => {
                let name = self.op(site).machine.name();
                if name.starts_with("ds_read") {
                    Reason::LdsRead
                } else if name.starts_with("buffer_load") {
                    Reason::BufferLoad
                } else if name.starts_with("global_load") || name.starts_with("flat_load") {
                    Reason::PartialLoad
                } else {
                    Reason::ComputedVgprs
                }
            }
            Def::None => Reason::ComputedVgprs,
        }
    }
}
