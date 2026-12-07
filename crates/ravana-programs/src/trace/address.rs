//! Addresses: what a scalar or global access's address counts from, and
//! the constant and computed parts added to it.

use super::{Address, Base, Origin, Reason, Site, Tracer};
use crate::front::ir::{Def, Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::native::RootKind;

/// The most additions followed from a join's argument to the code's
/// address.
const CODE_ADDITIONS: u32 = 4;

/// The deepest sum or carry chain followed.
const DEPTH: u32 = 256;

/// The most joins the live form of a term looks through.
const LIVE_PHIS: usize = 8;

/// What a 32-bit term adds up to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Sum {
    /// What it counts from, if anything.
    base: Option<Start>,
    /// The constant part.
    offset: u32,
    /// The part computed at run time.
    computed: Option<Value>,
    /// Whether the computed part joins addresses in the code.
    code_join: bool,
}

impl Sum {
    /// A sum of `value` computed at run time.
    const fn computed(value: Value) -> Self {
        Self {
            base: None,
            offset: 0,
            computed: Some(value),
            code_join: false,
        }
    }

    /// The sum of `self` and `other`, unless both count from something or
    /// both have a computed part.
    fn plus(self, other: Self) -> Option<Self> {
        if (self.base.is_some() && other.base.is_some())
            || (self.computed.is_some() && other.computed.is_some())
        {
            return None;
        }
        Some(Self {
            base: self.base.or(other.base),
            offset: self.offset.wrapping_add(other.offset),
            computed: self.computed.or(other.computed),
            code_join: self.code_join || other.code_join,
        })
    }
}

/// What a sum counts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// A root parameter's first dword, by its place in the layout.
    Parameter(usize),
    /// The low dword the `s_getpc_b64` at this site writes.
    Code(Site),
}

/// Whether `name` is an addition sums follow, and whether it is a vector
/// one.
fn addition(name: &str) -> Option<bool> {
    match name {
        "s_add_u32" | "s_add_i32" => Some(false),
        "v_add_co_u32" | "v_add_nc_u32" => Some(true),
        _ => None,
    }
}

impl Tracer<'_> {
    /// The address of the scalar access at `site`, first-lane reads of
    /// values with no base kept as the computed part when `first_lane`.
    pub(super) fn scalar_address(
        &mut self,
        site: Site,
        first_lane: bool,
    ) -> Result<Address, Reason> {
        let saved = self.first_lane;
        self.first_lane = first_lane;
        let found = self.scalar_address_now(site);
        self.first_lane = saved;
        found
    }

    /// The address of the scalar access at `site`.
    fn scalar_address_now(&mut self, site: Site) -> Result<Address, Reason> {
        let op = self.op(site);
        let memory = op.fields.memory.ok_or(Reason::BaseNotInSgprs)?;
        let (low, high) = self.scalar_pair(op, memory.rsrc)?;
        let term = match memory.soffset {
            None => Origin::Constant(0),
            Some(Field::Scalar { code, .. }) => op
                .read(Register::scalar(u16::from(code)))
                .map(|value| self.origin(value))
                .ok_or(Reason::UnknownOffset)?,
            Some(Field::Inline(code)) => super::origin::inline_value(code)
                .map(Origin::Constant)
                .ok_or(Reason::UnknownOffset)?,
            Some(Field::Literal(literal)) => Origin::Constant(literal),
            Some(_) => return Err(Reason::UnknownOffset),
        };
        let mut extra = self.sum(term, 0);
        if extra.base.is_some() {
            return Err(Reason::OffsetFromParameter);
        }
        extra.offset = extra.offset.wrapping_add(memory.offset.cast_unsigned());
        self.address(low, high, extra)
    }

    /// The origins of the SGPR pair `field` names, both read by `op`.
    fn scalar_pair(&self, op: &Op, field: Option<Field>) -> Result<(Origin, Origin), Reason> {
        let Some(Field::Scalar { code, dwords }) = field else {
            return Err(Reason::BaseNotInSgprs);
        };
        if dwords < 2 {
            return Err(Reason::BaseNotInSgprs);
        }
        let dword = |at: u16| op.read(Register::scalar(u16::from(code) + at));
        match (dword(0), dword(1)) {
            (Some(low), Some(high)) => Ok((self.origin(low), self.origin(high))),
            _ => Err(Reason::BaseNotInSgprs),
        }
    }

    /// The address of the global access at `site`.
    pub(super) fn global_address(&mut self, site: Site) -> Result<Address, Reason> {
        let op = self.op(site);
        let memory = op.fields.memory.ok_or(Reason::AddressNotInVgprs)?;
        let Some(Field::Vector { register, .. }) = memory.address[0] else {
            return Err(Reason::AddressNotInVgprs);
        };
        let vgpr = |at: u16| {
            op.read(Register::vector(u16::from(register) + at))
                .map(|value| self.through_copies(Origin::Value(value)))
                .ok_or(Reason::AddressNotInVgprs)
        };
        let offset = memory.offset.cast_unsigned();
        if memory.saddr.is_none() {
            let (low, high) = (vgpr(0)?, vgpr(1)?);
            let extra = Sum {
                offset,
                ..Sum::default()
            };
            return self.address(low, high, extra);
        }
        let (low, high) = self.scalar_pair(op, memory.saddr)?;
        let mut extra = self.sum(vgpr(0)?, 0);
        if extra.base.is_some() {
            return Err(Reason::OffsetFromParameter);
        }
        extra.offset = extra.offset.wrapping_add(offset);
        self.address(low, high, extra)
    }

    /// The address whose low dword is `low` and high dword `high`, with
    /// `extra` added.
    pub(super) fn address(
        &mut self,
        low: Origin,
        high: Origin,
        extra: Sum,
    ) -> Result<Address, Reason> {
        let live = self.live_form(high);
        let high = if matches!(live, Origin::Constant(_)) || self.is_input(live) {
            live
        } else {
            high
        };
        let low = self.sum(low, 0);
        if low.computed.is_some() && extra.computed.is_some() {
            return Err(Reason::TwoComputed);
        }
        let offset = low.offset.wrapping_add(extra.offset);
        let computed = low.computed.or(extra.computed);
        match low.base {
            None => Err(self.no_base(computed)),
            Some(Start::Code(site)) => {
                let getpc = self.op(site);
                let top = match getpc.fields.destination {
                    Some(Field::Scalar { code, .. }) => {
                        super::origin::written_to(getpc, Register::scalar(u16::from(code) + 1))
                    }
                    _ => None,
                }
                .map(Origin::Value)
                .ok_or(Reason::UntrackedHigh)?;
                if !self.plus_zero_carry(high, top) && !self.carry_chained(high, top, 0) {
                    return Err(Reason::UntrackedHigh);
                }
                let start = if low.code_join {
                    0
                } else {
                    getpc.machine.offset.wrapping_add(4)
                };
                Ok(Address {
                    base: Base::Code,
                    offset: start.wrapping_add(offset),
                    computed,
                })
            }
            Some(Start::Parameter(index)) => {
                let kind = self.layout.get(index).map(|entry| entry.kind);
                match kind {
                    Some(RootKind::Table | RootKind::ResourceHeap | RootKind::SamplerHeap) => {
                        let zero = Origin::Constant(0);
                        if high != zero && !self.plus_zero_carry(high, zero) {
                            return Err(Reason::UntrackedHigh);
                        }
                    }
                    Some(RootKind::Descriptor) => {
                        let top = self
                            .parameter_input(index, 1)
                            .map(Origin::Value)
                            .ok_or(Reason::NoHighHalf)?;
                        let chained = computed.is_some() && self.carry_chained(high, top, 0);
                        if high != top && !self.plus_zero_carry(high, top) && !chained {
                            return Err(Reason::UntrackedHigh);
                        }
                    }
                    _ => return Err(Reason::NoAddress),
                }
                Ok(Address {
                    base: Base::Parameter(index),
                    offset,
                    computed,
                })
            }
        }
    }

    /// Why an address with no base and computed part `computed` is refused.
    fn no_base(&self, computed: Option<Value>) -> Reason {
        let Some(value) = computed else {
            return Reason::ConstantAddress;
        };
        let term = Origin::Value(value);
        match self.def(value) {
            Def::Input(_) => Reason::NotParameterSgpr,
            _ if self.leaf_from_code(term, 0) => Reason::ProgramCounter,
            _ if self.loaded_by(term).is_some() => Reason::FromMemory,
            Def::Phi { .. } => Reason::FromPhi,
            _ => Reason::NotFromParameter,
        }
    }

    /// Whether some leaf of the additions making `term` is an
    /// `s_getpc_b64` result.
    fn leaf_from_code(&self, term: Origin, depth: u32) -> bool {
        let Origin::Value(value) = term else {
            return false;
        };
        if depth >= DEPTH {
            return false;
        }
        let Some((op, dword)) = self.result(value) else {
            return false;
        };
        let name = op.machine.name();
        if name == "s_getpc_b64" {
            return true;
        }
        if dword != 0 {
            return false;
        }
        if name == "v_readfirstlane_b32" {
            return self
                .lane_held(op)
                .is_some_and(|held| self.leaf_from_code(held, depth + 1));
        }
        let Some(vector) = addition(name) else {
            return false;
        };
        (0..2).any(|index| {
            self.added_term(op, index, vector)
                .is_some_and(|term| self.leaf_from_code(term, depth + 1))
        })
    }

    /// Source `index` of the addition `op`, through copies when it is a
    /// vector one.
    fn added_term(&self, op: &Op, index: usize, vector: bool) -> Option<Origin> {
        let term = self.operand(op, index, 0)?;
        Some(if vector {
            self.through_copies(term)
        } else {
            term
        })
    }

    /// What the 32-bit term `term` adds up to, `depth` additions in.
    pub(super) fn sum(&self, term: Origin, depth: u32) -> Sum {
        let value = match term {
            Origin::Constant(offset) => {
                return Sum {
                    offset,
                    ..Sum::default()
                };
            }
            Origin::Value(value) => value,
        };
        let computed = Sum::computed(value);
        if depth >= DEPTH {
            return computed;
        }
        match self.def(value) {
            Def::Input(_) => {
                return match self.params.get(value.0 as usize).copied().flatten() {
                    Some((index, 0)) => Sum {
                        base: Some(Start::Parameter(index)),
                        ..Sum::default()
                    },
                    _ => computed,
                };
            }
            Def::Phi { .. } => {
                return self.code_join(value).map_or(computed, |site| Sum {
                    base: Some(Start::Code(site)),
                    code_join: true,
                    ..computed
                });
            }
            Def::Op { .. } | Def::None => {}
        }
        let Some((op, 0)) = self.result(value) else {
            return computed;
        };
        let name = op.machine.name();
        if name == "s_getpc_b64" {
            return self.site_of(value).map_or(computed, |site| Sum {
                base: Some(Start::Code(site)),
                ..Sum::default()
            });
        }
        if name == "v_readfirstlane_b32" {
            let Some(held) = self.lane_held(op) else {
                return computed;
            };
            let sum = self.sum(held, depth + 1);
            return if sum.base.is_none() && self.first_lane {
                computed
            } else {
                sum
            };
        }
        let Some(vector) = addition(name) else {
            return computed;
        };
        if vector && op.fields.has_modifiers() {
            return computed;
        }
        let (Some(first), Some(second)) = (
            self.added_term(op, 0, vector),
            self.added_term(op, 1, vector),
        ) else {
            return computed;
        };
        self.sum(first, depth + 1)
            .plus(self.sum(second, depth + 1))
            .unwrap_or(computed)
    }

    /// The first `s_getpc_b64` the arguments of phi `value` each add to,
    /// when every one does.
    fn code_join(&self, value: Value) -> Option<Site> {
        let (_, phi) = self.phi_of(Origin::Value(value))?;
        let mut first = None;
        for &argument in &phi.arguments {
            let site = self.adds_to_code(self.origin(argument), CODE_ADDITIONS)?;
            first.get_or_insert(site);
        }
        first
    }

    /// The `s_getpc_b64` whose low dword `term` adds to, at most
    /// `additions` additions away, a `v_readfirstlane_b32` of the sum a
    /// lane holds counting as one.
    fn adds_to_code(&self, term: Origin, additions: u32) -> Option<Site> {
        let Origin::Value(value) = term else {
            return None;
        };
        let (op, 0) = self.result(value)? else {
            return None;
        };
        let name = op.machine.name();
        if name == "s_getpc_b64" {
            return self.site_of(value);
        }
        if name == "v_readfirstlane_b32" && additions > 0 {
            return self
                .lane_held(op)
                .and_then(|held| self.adds_to_code(held, additions - 1));
        }
        let vector = addition(name)?;
        if additions == 0 {
            return None;
        }
        (0..2).find_map(|index| {
            self.added_term(op, index, vector)
                .and_then(|term| self.adds_to_code(term, additions - 1))
        })
    }

    /// Whether `term` is an `s_addc_u32` of `expected` and zero.
    fn plus_zero_carry(&self, term: Origin, expected: Origin) -> bool {
        let Some(op) = self.made_by(term, "s_addc_u32") else {
            return false;
        };
        let (Some(first), Some(second)) = (self.operand(op, 0, 0), self.operand(op, 1, 0)) else {
            return false;
        };
        let zero = Origin::Constant(0);
        (first == expected && second == zero) || (second == expected && first == zero)
    }

    /// Whether `term` carries on from high dword `top`.
    fn carry_chained(&self, term: Origin, top: Origin, depth: u32) -> bool {
        if term == top {
            return true;
        }
        if depth >= DEPTH {
            return false;
        }
        if let Some((_, phi)) = self.phi_of(term) {
            return phi.arguments.iter().all(|&argument| {
                let held = self.through_copies(Origin::Value(argument));
                held == term || self.high_like(held, top) || self.carried_add(held, top)
            });
        }
        if let Some(op) = self.made_by(term, "v_readfirstlane_b32") {
            return self
                .lane_held(op)
                .is_some_and(|held| self.carry_chained(held, top, depth + 1));
        }
        let carried = self
            .made_by(term, "s_addc_u32")
            .or_else(|| self.made_by(term, "v_add_co_ci_u32"));
        carried.is_some_and(|op| {
            (0..2).any(|index| {
                self.operand(op, index, 0)
                    .is_some_and(|operand| self.carry_chained(operand, top, depth + 1))
            })
        })
    }

    /// Whether `term` is `top`, an `s_addc_u32` with `top` as an operand,
    /// or the code's high dword.
    fn high_like(&self, term: Origin, top: Origin) -> bool {
        if term == top {
            return true;
        }
        if let Some(op) = self.made_by(term, "s_addc_u32")
            && (0..2).any(|index| self.operand(op, index, 0) == Some(top))
        {
            return true;
        }
        self.pc_high(term, CODE_ADDITIONS)
    }

    /// Whether `term` is the high dword an `s_getpc_b64` writes, through at
    /// most `levels` `s_addc_u32`s.
    fn pc_high(&self, term: Origin, levels: u32) -> bool {
        let Origin::Value(value) = term else {
            return false;
        };
        let Some((op, dword)) = self.result(value) else {
            return false;
        };
        match op.machine.name() {
            "s_getpc_b64" => dword == 1,
            "s_addc_u32" if dword == 0 && levels > 0 => (0..2).any(|index| {
                self.operand(op, index, 0)
                    .is_some_and(|operand| self.pc_high(operand, levels - 1))
            }),
            _ => false,
        }
    }

    /// Whether `term`, or what the lane holds that one `v_readfirstlane_b32`
    /// makes it of, is a `v_add_co_ci_u32` with a high-like first or second
    /// operand.
    fn carried_add(&self, term: Origin, top: Origin) -> bool {
        let mut held = term;
        if let Some(op) = self.made_by(term, "v_readfirstlane_b32") {
            match self.lane_held(op) {
                Some(lane @ Origin::Value(_)) => held = lane,
                _ => return false,
            }
        }
        self.made_by(held, "v_add_co_ci_u32").is_some_and(|op| {
            (0..2).any(|index| {
                self.operand(op, index, 0)
                    .map(|operand| self.through_copies(operand))
                    .is_some_and(|operand| self.high_like(operand, top))
            })
        })
    }

    /// `term` followed through joins where the instruction being traced
    /// can only have come by one edge.
    fn live_form(&mut self, term: Origin) -> Origin {
        let Some(site) = self.site else {
            return term;
        };
        let facts = self.facts(site);
        let mut current = term;
        for _ in 0..LIVE_PHIS {
            let Some((block, phi)) = self.phi_of(current) else {
                break;
            };
            let Some(edge) = self.sole_edge(block, &facts) else {
                break;
            };
            let Some(&argument) = phi.arguments.get(edge) else {
                break;
            };
            current = self.origin(argument);
        }
        current
    }
}
