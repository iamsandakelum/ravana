//! Copy propagation: what each value holds once moves of registers and
//! constants are seen through, and the scalars `v_readlane_b32` takes back
//! from the lanes `v_writelane_b32` parked them in.

use super::{Origin, Reason, Site, Tracer, read, value};
use crate::front::ir::{Op, Phi, Program, Value};
use crate::isa::Operand;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};
use crate::native::RootKind;

/// The most rounds copy propagation takes to settle.
const ROUNDS: usize = 64;

/// The most copies followed back from one value.
pub(super) const COPIES: usize = 16;

/// The most steps one search for a parked lane takes.
const LANE_STEPS: u32 = 4096;

/// What defines a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Def {
    /// Nothing reached defines it.
    None,
    /// The program's entry, in this register.
    Input(Register),
    /// A join's phi.
    Phi {
        /// The join's block.
        block: usize,
        /// The phi's place among the block's phis.
        index: usize,
    },
    /// An instruction's write.
    Op {
        /// The instruction.
        site: Site,
        /// The write's place among its writes.
        write: usize,
    },
}

/// How a search for a parked lane ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// At the write of the lane, which put this there.
    Found(Origin),
    /// Back at a join the search is already in.
    Cycle,
    /// Somewhere it cannot follow.
    Lost,
}

/// What defines each value of `program`.
pub(super) fn defs(program: &Program) -> Vec<Def> {
    let mut defs = vec![Def::None; program.values as usize];
    let mut set = |value: Value, def: Def| {
        if let Some(slot) = defs.get_mut(value.0 as usize) {
            *slot = def;
        }
    };
    for &(register, value) in &program.inputs {
        set(value, Def::Input(register));
    }
    for (block, body) in program.blocks.iter().enumerate() {
        for (index, phi) in body.phis.iter().enumerate() {
            set(phi.value, Def::Phi { block, index });
        }
        for (op, instruction) in body.ops.iter().enumerate() {
            for (write, &(_, value)) in instruction.writes.iter().enumerate() {
                set(
                    value,
                    Def::Op {
                        site: Site { block, op },
                        write,
                    },
                );
            }
        }
    }
    defs
}

/// The value inline constant `code` stands for in a 32-bit operation: an
/// integer, or a float's bits.
pub(super) fn inline_value(code: u16) -> Option<u32> {
    match Operand::source(code, 0) {
        Operand::Int(value) => Some(i32::from(value).cast_unsigned()),
        Operand::Float(value) => Some(value.value().to_bits()),
        _ => None,
    }
}

/// The integer inline constant `code` stands for.
pub(super) fn inline_integer(code: u16) -> Option<i32> {
    match Operand::source(code, 0) {
        Operand::Int(value) => Some(i32::from(value)),
        _ => None,
    }
}

/// Dword `dword` of the 64-bit integer `value` sign-extends to.
pub(super) const fn widened(value: i32, dword: u16) -> u32 {
    if dword == 0 {
        value.cast_unsigned()
    } else if value < 0 {
        u32::MAX
    } else {
        0
    }
}

/// The value `op` writes to `register`.
pub(super) fn written_to(op: &Op, register: Register) -> Option<Value> {
    op.writes
        .iter()
        .find(|(written, _)| *written == register)
        .map(|&(_, value)| value)
}

impl<'a> Tracer<'a> {
    /// Finds every value's origin by optimistic copy propagation over the
    /// blocks in `order`.
    pub(super) fn propagate(&mut self, order: &[usize]) -> Result<(), Reason> {
        let program = self.program;
        let count = self.defs.len();
        self.origins = (0..count)
            .map(|index| Origin::Value(value(index)))
            .collect();
        let mut known = vec![false; count];
        for &(_, input) in &program.inputs {
            if let Some(slot) = known.get_mut(input.0 as usize) {
                *slot = true;
            }
        }
        for _ in 0..ROUNDS {
            let mut changed = false;
            for &block in order {
                let Some(body) = program.blocks.get(block) else {
                    continue;
                };
                for phi in &body.phis {
                    let origin = self.agreed(phi, &known);
                    changed |= self.settle(phi.value, origin, &mut known);
                }
                for (op, instruction) in body.ops.iter().enumerate() {
                    let site = Site { block, op };
                    for &(register, written) in &instruction.writes {
                        let origin = self.moved(site, register).unwrap_or(Origin::Value(written));
                        changed |= self.settle(written, origin, &mut known);
                    }
                }
            }
            if !changed {
                return Ok(());
            }
        }
        Err(Reason::Unsettled)
    }

    /// Gives `value` the origin `origin`; whether that is news.
    fn settle(&mut self, value: Value, origin: Origin, known: &mut [bool]) -> bool {
        let index = value.0 as usize;
        let (Some(slot), Some(seen)) = (self.origins.get_mut(index), known.get_mut(index)) else {
            return false;
        };
        let news = !*seen || *slot != origin;
        *seen = true;
        *slot = origin;
        news
    }

    /// The one origin the known arguments of `phi` other than itself agree
    /// on, or the phi itself.
    fn agreed(&self, phi: &Phi, known: &[bool]) -> Origin {
        let own = Origin::Value(phi.value);
        let mut agreed = None;
        for &argument in &phi.arguments {
            if argument == phi.value || !known.get(argument.0 as usize).copied().unwrap_or(false) {
                continue;
            }
            let origin = self.origin(argument);
            if origin == own {
                continue;
            }
            match agreed {
                None => agreed = Some(origin),
                Some(found) if found == origin => {}
                Some(_) => return own,
            }
        }
        agreed.unwrap_or(own)
    }

    /// What the instruction at `site` moves into `register`: a constant, a
    /// scalar's origin or a restored lane's.
    fn moved(&self, site: Site, register: Register) -> Option<Origin> {
        let op = self.op(site);
        let Some(Field::Scalar { code, dwords }) = op.fields.destination else {
            return None;
        };
        if register.is_vector() || register == Register::SCC {
            return None;
        }
        let dword = register.0.checked_sub(u16::from(code))?;
        if dword >= u16::from(dwords) {
            return None;
        }
        let name = op.machine.name();
        match name {
            "s_movk_i32" => Some(Origin::Constant(
                i32::from(op.fields.immediate.cast_signed()).cast_unsigned(),
            )),
            "s_bfm_b32" => {
                let width = inline_source(op, 0)?;
                let at = inline_source(op, 1)?;
                Some(Origin::Constant(
                    1_u32
                        .wrapping_shl(width & 31)
                        .wrapping_sub(1)
                        .wrapping_shl(at & 31),
                ))
            }
            "s_mov_b32" | "s_mov_b64" => self.move_source(op, dword, name == "s_mov_b64"),
            "s_brev_b32" => inline_source(op, 0).map(|bits| Origin::Constant(bits.reverse_bits())),
            "s_not_b32" => inline_source(op, 0).map(|bits| Origin::Constant(!bits)),
            "v_readlane_b32" => self.restored(site, false).map(|scalar| match scalar {
                Origin::Value(value) => self.origin(value),
                constant @ Origin::Constant(_) => constant,
            }),
            _ => None,
        }
    }

    /// Dword `dword` of what the move `op` copies, 64 bits wide when
    /// `wide`.
    fn move_source(&self, op: &Op, dword: u16, wide: bool) -> Option<Origin> {
        match op.fields.sources[0]? {
            Field::Scalar { code, .. } if code == NULL => Some(Origin::Constant(0)),
            Field::Scalar { code, .. } => {
                read(op, Register::scalar(u16::from(code) + dword)).map(|value| self.origin(value))
            }
            Field::Literal(literal) if !wide => Some(Origin::Constant(literal)),
            Field::Literal(literal) if literal >> 31 == 0 => {
                Some(Origin::Constant(if dword == 0 { literal } else { 0 }))
            }
            Field::Inline(code) if !wide => inline_value(code).map(Origin::Constant),
            Field::Inline(code) => {
                inline_integer(code).map(|value| Origin::Constant(widened(value, dword)))
            }
            _ => None,
        }
    }

    /// The scalar the `v_readlane_b32` at `site` takes back from a constant
    /// lane, followed through `v_writelane_b32` writes to the one that put
    /// it there: in the same block when `local`, else through phis whose
    /// arguments agree.
    pub(super) fn restored(&self, site: Site, local: bool) -> Option<Origin> {
        let op = self.op(site);
        if op.machine.name() != "v_readlane_b32" || op.fields.has_modifiers() {
            return None;
        }
        let Some(Field::Vector { register, .. }) = op.fields.sources[0] else {
            return None;
        };
        let lane = constant_lane(op.fields.sources[1]?)?;
        if lane >= self.wave_size() {
            return None;
        }
        let held = read(op, Register::vector(u16::from(register)))?;
        let mut visiting = Vec::new();
        let mut steps = 0;
        match self.parked(
            held,
            lane,
            local.then_some(site.block),
            &mut visiting,
            &mut steps,
        ) {
            Walk::Found(origin) => Some(origin),
            Walk::Cycle | Walk::Lost => None,
        }
    }

    /// Follows VGPR value `value` back to the write of `lane`, staying in
    /// `block` when given, `visiting` holding the phis being searched.
    fn parked(
        &self,
        value: Value,
        lane: u32,
        block: Option<usize>,
        visiting: &mut Vec<Value>,
        steps: &mut u32,
    ) -> Walk {
        let mut current = value;
        loop {
            *steps += 1;
            if *steps > LANE_STEPS {
                return Walk::Lost;
            }
            match self.def(current) {
                Def::Op { site, .. } => {
                    if block.is_some_and(|block| block != site.block) {
                        return Walk::Lost;
                    }
                    let op = self.op(site);
                    if op.machine.name() != "v_writelane_b32" || op.fields.has_modifiers() {
                        return Walk::Lost;
                    }
                    let Some(Field::Vector { register, .. }) = op.fields.destination else {
                        return Walk::Lost;
                    };
                    let Some(written) = op.fields.sources[1].and_then(constant_lane) else {
                        return Walk::Lost;
                    };
                    if written == lane {
                        return lane_data(op).map_or(Walk::Lost, Walk::Found);
                    }
                    let Some(old) = read(op, Register::vector(u16::from(register))) else {
                        return Walk::Lost;
                    };
                    current = old;
                }
                Def::Phi { block: join, index } if block.is_none() => {
                    return self.parked_join(current, join, index, lane, visiting, steps);
                }
                _ => return Walk::Lost,
            }
        }
    }

    /// Follows the arguments of phi `index` of block `join`, which defines
    /// `value`, back to the write of `lane`: found when those that do not
    /// come back to a phi being searched agree.
    fn parked_join(
        &self,
        value: Value,
        join: usize,
        index: usize,
        lane: u32,
        visiting: &mut Vec<Value>,
        steps: &mut u32,
    ) -> Walk {
        if visiting.contains(&value) {
            return Walk::Cycle;
        }
        let program = self.program;
        let Some(phi) = program
            .blocks
            .get(join)
            .and_then(|body| body.phis.get(index))
        else {
            return Walk::Lost;
        };
        visiting.push(value);
        let mut found = None;
        let mut walk = Walk::Cycle;
        for &argument in &phi.arguments {
            match self.parked(argument, lane, None, visiting, steps) {
                Walk::Lost => {
                    walk = Walk::Lost;
                    break;
                }
                Walk::Cycle => {}
                Walk::Found(origin) => match found {
                    None => found = Some(origin),
                    Some(other) if other == origin => {}
                    Some(_) => {
                        walk = Walk::Lost;
                        break;
                    }
                },
            }
        }
        visiting.pop();
        if walk == Walk::Lost {
            return walk;
        }
        found.map_or(Walk::Cycle, Walk::Found)
    }

    /// The lanes in a wave.
    pub(super) const fn wave_size(&self) -> u32 {
        if self.program.wave64 { 64 } else { 32 }
    }

    /// The root parameter dword each entry value holds: an SGPR input that
    /// a layout entry other than a static sampler covers.
    pub(super) fn parameters(&self) -> Vec<Option<(usize, u32)>> {
        let mut params = vec![None; self.defs.len()];
        for &(register, value) in &self.program.inputs {
            if register.is_vector() || register == Register::SCC {
                continue;
            }
            let found = self.layout.iter().enumerate().find_map(|(index, entry)| {
                if entry.kind == RootKind::StaticSampler {
                    return None;
                }
                let dword = register
                    .0
                    .checked_sub(self.stage.user_sgpr(entry.user_data))?;
                (u32::from(dword) < entry.dwords).then_some((index, u32::from(dword)))
            });
            if let Some(slot) = params.get_mut(value.0 as usize) {
                *slot = found;
            }
        }
        params
    }

    /// What defines `value`.
    pub(super) fn def(&self, value: Value) -> Def {
        self.defs
            .get(value.0 as usize)
            .copied()
            .unwrap_or(Def::None)
    }

    /// What `value` holds once copies are seen through.
    pub(super) fn origin(&self, value: Value) -> Origin {
        self.origins
            .get(value.0 as usize)
            .copied()
            .unwrap_or(Origin::Value(value))
    }

    /// Where the instruction writing `value` is.
    pub(super) fn site_of(&self, value: Value) -> Option<Site> {
        match self.def(value) {
            Def::Op { site, .. } => Some(site),
            _ => None,
        }
    }

    /// The instruction writing `value` to its destination, with the
    /// destination's dword it is.
    pub(super) fn result(&self, value: Value) -> Option<(&'a Op, u16)> {
        let Def::Op { site, write } = self.def(value) else {
            return None;
        };
        let op = self.op(site);
        let &(register, _) = op.writes.get(write)?;
        let (first, dwords) = match op.fields.destination? {
            Field::Scalar { code, dwords } => (Register::scalar(u16::from(code)), dwords),
            Field::Vector { register, dwords } => (Register::vector(u16::from(register)), dwords),
            _ => return None,
        };
        let dword = register.0.checked_sub(first.0)?;
        (dword < u16::from(dwords)).then_some((op, dword))
    }

    /// The instruction `name` when it writes `origin` to its destination's
    /// first dword.
    pub(super) fn made_by(&self, origin: Origin, name: &str) -> Option<&'a Op> {
        let Origin::Value(value) = origin else {
            return None;
        };
        let (op, dword) = self.result(value)?;
        (dword == 0 && op.machine.name() == name).then_some(op)
    }

    /// Dword `dword` of source `index` of `op`: zero for the null register,
    /// a scalar's origin, a VGPR's value, or a constant in dword 0.
    pub(super) fn operand(&self, op: &Op, index: usize, dword: u16) -> Option<Origin> {
        match op.fields.sources.get(index).copied().flatten()? {
            Field::Scalar { code, .. } if code == NULL => Some(Origin::Constant(0)),
            Field::Scalar { code, .. } => {
                read(op, Register::scalar(u16::from(code) + dword)).map(|value| self.origin(value))
            }
            Field::Vector { register, .. } => {
                read(op, Register::vector(u16::from(register) + dword)).map(Origin::Value)
            }
            Field::Inline(code) if dword == 0 => inline_value(code).map(Origin::Constant),
            Field::Literal(literal) if dword == 0 => Some(Origin::Constant(literal)),
            _ => None,
        }
    }

    /// What the plain `v_mov_b32` writing `value` copies.
    fn copy_source(&self, value: Value) -> Option<Origin> {
        let op = self.made_by(Origin::Value(value), "v_mov_b32")?;
        if op.fields.has_modifiers() {
            return None;
        }
        self.operand(op, 0, 0)
    }

    /// `origin` followed back through `v_mov_b32` copies and moves.
    pub(super) fn through_copies(&self, origin: Origin) -> Origin {
        let mut current = origin;
        for _ in 0..COPIES {
            let Origin::Value(value) = current else {
                break;
            };
            let next = self
                .copy_source(value)
                .unwrap_or_else(|| self.origin(value));
            if next == current {
                break;
            }
            current = next;
        }
        current
    }

    /// What the lane `op` reads from holds: its first source through
    /// copies.
    pub(super) fn lane_held(&self, op: &Op) -> Option<Origin> {
        self.operand(op, 0, 0)
            .map(|origin| self.through_copies(origin))
    }

    /// `origin` when it is what a `v_readfirstlane_b32` of a VGPR, with no
    /// SDWA or DPP, reads.
    pub(super) fn first_lane_read(&self, origin: Origin) -> Option<Value> {
        let op = self.made_by(origin, "v_readfirstlane_b32")?;
        let modifiers = &op.fields.modifiers;
        let plain = modifiers.sdwa.is_none() && modifiers.dpp.is_none();
        let Origin::Value(value) = origin else {
            return None;
        };
        (plain && matches!(op.fields.sources[0], Some(Field::Vector { .. }))).then_some(value)
    }

    /// The VGPR value the first-lane read `value` reads.
    pub(super) fn first_lane_source(&self, value: Value) -> Option<Value> {
        let op = self.made_by(Origin::Value(value), "v_readfirstlane_b32")?;
        let Some(Field::Vector { register, .. }) = op.fields.sources[0] else {
            return None;
        };
        read(op, Register::vector(u16::from(register)))
    }

    /// Whether `origin` is a value held in a VGPR.
    pub(super) fn vgpr_held(&self, origin: Origin) -> bool {
        let Origin::Value(value) = origin else {
            return false;
        };
        match self.def(value) {
            Def::Input(register) => register.is_vector(),
            Def::Phi { .. } => self
                .phi_of(origin)
                .is_some_and(|(_, phi)| phi.register.is_vector()),
            Def::Op { site, write } => self
                .op(site)
                .writes
                .get(write)
                .is_some_and(|(register, _)| register.is_vector()),
            Def::None => false,
        }
    }

    /// The block and phi defining `origin`, when a phi does.
    pub(super) fn phi_of(&self, origin: Origin) -> Option<(usize, &'a Phi)> {
        let Origin::Value(value) = origin else {
            return None;
        };
        let Def::Phi { block, index } = self.def(value) else {
            return None;
        };
        let program = self.program;
        let phi = program.blocks.get(block)?.phis.get(index)?;
        Some((block, phi))
    }

    /// The `s_load_*` writing `origin` and its dword.
    pub(super) fn loaded_by(&self, origin: Origin) -> Option<(Site, u32)> {
        let Origin::Value(value) = origin else {
            return None;
        };
        let Def::Op { site, write } = self.def(value) else {
            return None;
        };
        let op = self.op(site);
        if !op.machine.name().starts_with("s_load_") {
            return None;
        }
        let Some(Field::Scalar { code, .. }) = op.fields.memory.and_then(|memory| memory.data)
        else {
            return None;
        };
        let &(register, _) = op.writes.get(write)?;
        let dword = register.0.checked_sub(u16::from(code))?;
        Some((site, u32::from(dword)))
    }

    /// Whether `origin` is an entry value.
    pub(super) fn is_input(&self, origin: Origin) -> bool {
        matches!(origin, Origin::Value(value) if matches!(self.def(value), Def::Input(_)))
    }

    /// The entry value holding dword `dword` of layout entry `index`.
    pub(super) fn parameter_input(&self, index: usize, dword: u32) -> Option<Value> {
        self.params
            .iter()
            .position(|held| *held == Some((index, dword)))
            .map(value)
    }
}

/// The value of source `index` of `op` when it is an inline constant.
fn inline_source(op: &Op, index: usize) -> Option<u32> {
    match op.fields.sources.get(index).copied().flatten()? {
        Field::Inline(code) => inline_value(code),
        _ => None,
    }
}

/// What the `v_writelane_b32` `op` writes into its lane: the value of its
/// scalar source, or a constant.
fn lane_data(op: &Op) -> Option<Origin> {
    match op.fields.sources[0]? {
        Field::Scalar { code, .. } if code == NULL => Some(Origin::Constant(0)),
        Field::Scalar { code, .. } => {
            read(op, Register::scalar(u16::from(code))).map(Origin::Value)
        }
        Field::Inline(code) => inline_value(code).map(Origin::Constant),
        Field::Literal(literal) => Some(Origin::Constant(literal)),
        _ => None,
    }
}

/// The lane a lane select field names when it is a constant.
fn constant_lane(field: Field) -> Option<u32> {
    match field {
        Field::Inline(code) => inline_integer(code).and_then(|lane| u32::try_from(lane).ok()),
        Field::Literal(literal) => Some(literal),
        _ => None,
    }
}
