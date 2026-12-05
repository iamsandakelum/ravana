//! Whether a waterfall's lane can leave its waiting set before its first
//! key: a compare that clears it outside the match, read with the state a
//! lane has as it enters the loop, against what EXEC holds on entry. Its
//! sides are then constants or values from before the loop, and a value
//! fails a compare with a constant where EXEC on entry holds only lanes in
//! which another compare of it with a constant takes none of the values
//! that pass, as the lane form's diagram tells.

use super::Waterfall;
use crate::front::ir::{Def, Op, Site, Value};
use crate::hash::FastSet;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::lanes::bdd::{Atom, Node, Store};
use crate::lower::operand::{inline, within};

/// The sign bit of a dword, which a signed compare reads flipped.
const SIGN: u32 = 1 << 31;

/// How many nodes of a diagram a test of whether its lanes all set one
/// atom visits before taking it as not.
const HOLDS_BUDGET: usize = 4096;

/// A side of a compare in a lane that waits for its first key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entered {
    /// A constant.
    Constant(u32),
    /// A value from before the loop.
    Value(Value),
}

/// What a compare of two dwords tests, its first source against its
/// second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    /// Nothing passes.
    Never,
    /// The first is less.
    Less,
    /// They are equal.
    Equal,
    /// The first is less or equal.
    AtMost,
    /// The first is greater.
    Greater,
    /// They differ.
    Unequal,
    /// The first is greater or equal.
    AtLeast,
    /// Everything passes.
    Always,
}

impl Relation {
    /// The relation with its sources the other way round.
    const fn flipped(self) -> Self {
        match self {
            Self::Less => Self::Greater,
            Self::AtMost => Self::AtLeast,
            Self::Greater => Self::Less,
            Self::AtLeast => Self::AtMost,
            other => other,
        }
    }
}

/// A 32-bit integer compare's test: what it tests and whether it reads its
/// sources as signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Order {
    /// What it tests.
    relation: Relation,
    /// Whether it reads its sources as signed.
    signed: bool,
}

impl Order {
    /// The test of the compare `op`, which sets a mask or EXEC: a 32-bit
    /// integer compare without SDWA or DPP; none for any other.
    fn of(op: &Op) -> Option<Self> {
        let name = op.machine.name();
        let rest = name
            .strip_prefix("v_cmpx_")
            .or_else(|| name.strip_prefix("v_cmp_"))?;
        let (relation, kind) = rest.split_once('_')?;
        let signed = match kind {
            "i32" => true,
            "u32" => false,
            _ => return None,
        };
        let relation = match relation {
            "f" => Relation::Never,
            "lt" => Relation::Less,
            "eq" => Relation::Equal,
            "le" => Relation::AtMost,
            "gt" => Relation::Greater,
            "ne" => Relation::Unequal,
            "ge" => Relation::AtLeast,
            "t" => Relation::Always,
            _ => return None,
        };
        let modifiers = &op.fields.modifiers;
        (modifiers.sdwa.is_none() && modifiers.dpp.is_none()).then_some(Self { relation, signed })
    }

    /// The dword `value` placed so that the test reads it in unsigned
    /// order.
    const fn key(self, value: u32) -> u32 {
        if self.signed { value ^ SIGN } else { value }
    }

    /// Whether the compare passes `first` against `second`.
    fn holds(self, first: u32, second: u32) -> bool {
        let (first, second) = (self.key(first), self.key(second));
        match self.relation {
            Relation::Never => false,
            Relation::Less => first < second,
            Relation::Equal => first == second,
            Relation::AtMost => first <= second,
            Relation::Greater => first > second,
            Relation::Unequal => first != second,
            Relation::AtLeast => first >= second,
            Relation::Always => true,
        }
    }

    /// The dwords one source passes the compare with, the other holding
    /// `constant`, the first source where `first`: closed ranges.
    fn taking(self, constant: u32, first: bool) -> Vec<(u32, u32)> {
        let relation = if first {
            self.relation
        } else {
            self.relation.flipped()
        };
        let at = self.key(constant);
        let below = at.checked_sub(1).map(|top| (0, top));
        let above = at.checked_add(1).map(|bottom| (bottom, u32::MAX));
        let keyed: Vec<(u32, u32)> = match relation {
            Relation::Never => Vec::new(),
            Relation::Less => below.into_iter().collect(),
            Relation::Equal => vec![(at, at)],
            Relation::AtMost => vec![(0, at)],
            Relation::Greater => above.into_iter().collect(),
            Relation::Unequal => below.into_iter().chain(above).collect(),
            Relation::AtLeast => vec![(at, u32::MAX)],
            Relation::Always => vec![(0, u32::MAX)],
        };
        keyed
            .into_iter()
            .flat_map(|range| self.unkeyed(range))
            .collect()
    }

    /// The dwords whose places in the test's order lie in `range`: one or
    /// two closed ranges.
    fn unkeyed(self, (low, high): (u32, u32)) -> Vec<(u32, u32)> {
        if !self.signed {
            return vec![(low, high)];
        }
        let mut ranges = Vec::new();
        if low < SIGN {
            ranges.push((low ^ SIGN, high.min(SIGN - 1) ^ SIGN));
        }
        if high >= SIGN {
            ranges.push((low.max(SIGN) ^ SIGN, high ^ SIGN));
        }
        ranges
    }
}

impl Waterfall<'_> {
    /// Whether no lane EXEC holds on entering the loop, by its diagrams
    /// `entries`, passes the compare at `site` while it waits for its
    /// first key: each side of it is then a constant or a value from before
    /// the loop ([`Waterfall::side`]); two constants fail it outright, and
    /// a value and a constant where every entry holds only lanes in which
    /// a compare of that value with a constant takes none of the values
    /// that pass ([`Waterfall::keeps_out`]).
    pub(super) fn fails_on_entry(&self, site: Site, entries: &[Node]) -> bool {
        let op = self.program.op(site);
        let Some(order) = Order::of(op) else {
            return false;
        };
        let (Some(first), Some(second)) = (self.side(op, 0), self.side(op, 1)) else {
            return false;
        };
        let (value, passing) = match (first, second) {
            (Entered::Constant(first), Entered::Constant(second)) => {
                return !order.holds(first, second);
            }
            (Entered::Value(value), Entered::Constant(constant)) => {
                (value, order.taking(constant, true))
            }
            (Entered::Constant(constant), Entered::Value(value)) => {
                (value, order.taking(constant, false))
            }
            (Entered::Value(_), Entered::Value(_)) => return false,
        };
        !entries.is_empty()
            && entries
                .iter()
                .all(|&entry| self.keeps_out(entry, value, &passing))
    }

    /// What source `place` of the compare `op` holds in a lane that waits
    /// for its first key: a constant, or a value from before the loop.
    fn side(&self, op: &Op, place: usize) -> Option<Entered> {
        match op.fields.sources[place]? {
            Field::Inline(code) => inline(code).map(Entered::Constant),
            Field::Literal(constant) => Some(Entered::Constant(constant)),
            Field::Vector { register, .. } => {
                let value = op.read(Register::vector(u16::from(register)))?;
                self.entered(value, &mut Vec::new())
            }
            Field::Scalar { code, .. } => op
                .read(Register::scalar(u16::from(code)))
                .filter(|&value| self.outside(value))
                .map(Entered::Value),
            _ => None,
        }
    }

    /// What the VGPR value `value` holds in a lane that waits for its first
    /// key: a value from before the loop, or the constant a move of one
    /// made in every lane EXEC holds on entry ([`Waterfall::moved`]); what
    /// the header's join takes on entry; what every argument of a join of
    /// the body holds, where they agree; or what a write under the match,
    /// which leaves such a lane alone, read as its old value. `path` holds
    /// the joins on the way.
    fn entered(&self, value: Value, path: &mut Vec<Value>) -> Option<Entered> {
        if path.contains(&value) {
            return None;
        }
        if self.outside(value) {
            return Some(
                self.moved(value)
                    .map_or(Entered::Value(value), Entered::Constant),
            );
        }
        match *self.defs.get(value.0 as usize)? {
            Def::Phi { block, index } => {
                let phi = &self.program.blocks[block].phis[index];
                let arguments: Vec<Value> = if block == self.header {
                    self.entering(phi).into_iter().collect()
                } else {
                    phi.arguments.clone()
                };
                path.push(value);
                let mut held = None;
                for argument in arguments {
                    let found = self.entered(argument, path);
                    if found.is_none() || (held.is_some() && found != held) {
                        held = None;
                        break;
                    }
                    held = found;
                }
                path.pop();
                held
            }
            Def::Op { site, write } if self.under.contains(&site) && site != self.matched => {
                let op = self.program.op(site);
                let &(register, _) = op.writes.get(write)?;
                let old = op.read(register).filter(|_| register.is_vector())?;
                path.push(value);
                let held = self.entered(old, path);
                path.pop();
                held
            }
            _ => None,
        }
    }

    /// The constant `value` holds in every lane EXEC holds on entering the
    /// loop: a move of an inline constant or a literal, unmodified, made
    /// under an EXEC whose diagram holds every lane each way in does.
    fn moved(&self, value: Value) -> Option<u32> {
        let Some(&Def::Op { site, .. }) = self.defs.get(value.0 as usize) else {
            return None;
        };
        let op = self.program.op(site);
        let modifiers = &op.fields.modifiers;
        let plain = modifiers.sdwa.is_none()
            && modifiers.dpp.is_none()
            && modifiers.neg == 0
            && modifiers.abs == 0
            && !modifiers.clamp
            && modifiers.omod == 0;
        if op.machine.name() != "v_mov_b32" || !plain {
            return None;
        }
        let constant = match op.fields.sources[0]? {
            Field::Inline(code) => inline(code)?,
            Field::Literal(constant) => constant,
            _ => return None,
        };
        let ran = self.mask_node(self.exec_key(site)?)?;
        let joins = self.exec_joins()?;
        let header = &self.program.blocks[self.header];
        let store = &self.lanes.store;
        let covered = header
            .predecessors
            .iter()
            .enumerate()
            .filter(|(_, from)| !self.body.contains(from))
            .all(|(edge, _)| {
                let exec: Vec<Value> = joins.iter().map(|phi| phi.arguments[edge]).collect();
                Self::key_of(&exec)
                    .and_then(|key| self.mask_node(key))
                    .is_some_and(|entry| !store.overflowed() && within(store, entry, ran))
            });
        covered.then_some(constant)
    }

    /// Whether every lane `entry`, EXEC's diagram on a way into the loop,
    /// holds in gives `value` none of the values `passing` holds: it holds
    /// only lanes in which a compare of `value` with a constant takes none
    /// of them, or only lanes in which such a compare fails and none of the
    /// values it does not take are among them.
    fn keeps_out(&self, entry: Node, value: Value, passing: &[(u32, u32)]) -> bool {
        let store = &self.lanes.store;
        store.support(entry).into_iter().any(|variable| {
            let Some((Atom::Lane(result), _)) = store.atom_of(variable) else {
                return false;
            };
            let Some(taking) = self.compared(result, value) else {
                return false;
            };
            (disjoint(&taking, passing) && holds_in(store, entry, variable, true))
                || (disjoint(&complement(&taking), passing)
                    && holds_in(store, entry, variable, false))
        })
    }

    /// The values of `value` the compare whose result's low dword is
    /// `result` passes, where it compares `value` with a constant; none
    /// for any other result.
    fn compared(&self, result: Value, value: Value) -> Option<Vec<(u32, u32)>> {
        let Some(&Def::Op { site, .. }) = self.defs.get(result.0 as usize) else {
            return None;
        };
        let op = self.program.op(site);
        let order = Order::of(op)?;
        let side = |place: usize| match op.fields.sources[place]? {
            Field::Inline(code) => inline(code).map(Entered::Constant),
            Field::Literal(constant) => Some(Entered::Constant(constant)),
            Field::Vector { register, .. } => (op.read(Register::vector(u16::from(register)))
                == Some(value))
            .then_some(Entered::Value(value)),
            Field::Scalar { code, .. } => (op.read(Register::scalar(u16::from(code)))
                == Some(value))
            .then_some(Entered::Value(value)),
            _ => None,
        };
        match (side(0)?, side(1)?) {
            (Entered::Value(_), Entered::Constant(constant)) => Some(order.taking(constant, true)),
            (Entered::Constant(constant), Entered::Value(_)) => Some(order.taking(constant, false)),
            _ => None,
        }
    }
}

/// Whether every lane `node` of `store` holds in sets `variable` to
/// `value`, read without making a node; no where it cannot tell within
/// [`HOLDS_BUDGET`] nodes.
fn holds_in(store: &Store, node: Node, variable: u32, value: bool) -> bool {
    let mut seen: FastSet<Node> = FastSet::default();
    let mut pending = vec![node];
    while let Some(at) = pending.pop() {
        if at == Node::FALSE || !seen.insert(at) {
            continue;
        }
        if at == Node::TRUE || seen.len() > HOLDS_BUDGET {
            return false;
        }
        let tested = store.variable(at);
        let (low, high) = store.cofactors(at, tested);
        if tested == variable {
            pending.push(if value { low } else { high });
        } else {
            pending.extend([low, high]);
        }
    }
    true
}

/// Whether no dword lies in both `first` and `second`, each closed ranges.
fn disjoint(first: &[(u32, u32)], second: &[(u32, u32)]) -> bool {
    first.iter().all(|&(low, high)| {
        second
            .iter()
            .all(|&(other_low, other_high)| high < other_low || other_high < low)
    })
}

/// The dwords `ranges`, closed ranges, leave out, as closed ranges.
fn complement(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut sorted = ranges.to_vec();
    sorted.sort_unstable();
    let mut gaps = Vec::new();
    let mut next = Some(0_u32);
    for (low, high) in sorted {
        if let Some(from) = next
            && from < low
        {
            gaps.push((from, low - 1));
        }
        next = match next {
            Some(from) if high >= from => high.checked_add(1),
            kept => kept,
        };
    }
    if let Some(from) = next {
        gaps.push((from, u32::MAX));
    }
    gaps
}

#[cfg(test)]
mod tests;
