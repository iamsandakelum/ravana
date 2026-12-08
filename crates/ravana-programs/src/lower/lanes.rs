//! Lane booleans: the lane form's conditions made as bits in the block
//! that needs them, from the facts they test.

use super::attempt::{Attempt, Form, UNDEFINED};
use super::operand::UNREAD;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::{Def, Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};
use crate::lanes::bdd::{Atom, Node};
use crate::native::Stage;

/// Why a lane's bit of a carry result is missing when nothing made it.
const CARRY_MASK: &str = "a lane mask from a carry";

/// Why a lane boolean testing a mask held as a number, or a constant set
/// of lanes, is refused where the host lanes are not the console's: the
/// lane would need its own bit of the number.
const OPAQUE_MASK: &str = "a lane mask held as a number";

/// Why a lane boolean testing a variable the store does not hold is
/// refused.
const UNKNOWN_FACT: &str = "a lane condition the lane form does not hold";

/// Why a lane-mask join whose join is not a reachable phi is refused.
const UNJOINED: &str = "a lane-mask join outside a join";

/// The lanes of the host waves a vertex or pixel program in waves of 32
/// lanes reads its masks' bits by.
const HOST_LANES: u32 = 32;

impl Attempt<'_> {
    /// The lane boolean `node` as a bit in the current block, made once
    /// per block: split where its paths meet when lane booleans split,
    /// else the fact its top variable stands for, combined with its two
    /// branches.
    ///
    /// # Errors
    ///
    /// Returns why a fact it tests cannot be had.
    pub(super) fn lane(&mut self, node: Node) -> Result<dxil::Value, &'static str> {
        if node.is_constant() {
            return Ok(self.out.module.bool(node == Node::TRUE));
        }
        let key = (self.current, node);
        if let Some(&made) = self.booleans.made.get(&key) {
            return Ok(made);
        }
        if self.switches.lane_split
            && let Some(made) = self.split_lane(node)?
        {
            self.booleans.made.insert(key, made);
            return Ok(made);
        }
        let lanes = self.lanes;
        let variable = lanes.store.variable(node);
        let (low, high) = lanes.store.cofactors(node, variable);
        let fact = self.fact(variable)?;
        let block = self.current;
        let made = match (low, high) {
            (Node::FALSE, Node::TRUE) => fact,
            (Node::TRUE, Node::FALSE) => self.not(fact),
            (Node::FALSE, high) => {
                let high = self.lane(high)?;
                self.out.module.binary(block, Binary::And, fact, high)
            }
            (low, Node::TRUE) => {
                let low = self.lane(low)?;
                self.out.module.binary(block, Binary::Or, fact, low)
            }
            (low, high) => {
                let high = self.lane(high)?;
                let low = self.lane(low)?;
                self.out.module.select(block, fact, high, low)
            }
        };
        self.booleans.made.insert(key, made);
        Ok(made)
    }

    /// The lane boolean of the mask `op` reads through `field`, as a bit
    /// in the current block: the mask the lane form follows for its
    /// dwords, both of them in a wave of 64 lanes; where the host lanes are
    /// the console's, the lane's own bit of a mask it does not follow; no
    /// lane for the null SGPR.
    ///
    /// # Errors
    ///
    /// Refuses a mask the lane form does not follow where the host lanes
    /// are not the console's, and returns why a fact it tests or the
    /// number cannot be had.
    pub(super) fn mask_lane(&mut self, op: &Op, field: Field) -> Result<dxil::Value, &'static str> {
        let code = match field {
            Field::Scalar { code: NULL, .. } => return Ok(self.out.module.bool(false)),
            Field::Scalar { code, .. } => u16::from(code),
            _ => return Err(OPAQUE_MASK),
        };
        let low = op.read(Register::scalar(code)).ok_or(UNREAD)?;
        let lanes = self.lanes;
        let node = if self.ir.wave64 {
            let high = op.read(Register::scalar(code + 1)).ok_or(UNREAD)?;
            lanes.pairs.get(&(low, high))
        } else {
            lanes.masks.get(&low)
        };
        let Some(&node) = node else {
            if self.console_lanes || self.host_lanes() {
                let word = self.number(low)?;
                let high = if self.ir.wave64 {
                    let high = op.read(Register::scalar(code + 1)).ok_or(UNREAD)?;
                    Some(self.number(high)?)
                } else {
                    None
                };
                return Ok(self.own_bit(word, high));
            }
            self.held = true;
            return Err(OPAQUE_MASK);
        };
        self.lane(node)
    }

    /// When the lane boolean `node` is exactly the negation of one fact,
    /// that fact as a bit in the current block.
    ///
    /// # Errors
    ///
    /// Returns why the fact cannot be had.
    pub(super) fn negated(&mut self, node: Node) -> Option<Result<dxil::Value, &'static str>> {
        if node.is_constant() {
            return None;
        }
        let lanes = self.lanes;
        let variable = lanes.store.variable(node);
        (lanes.store.cofactors(node, variable) == (Node::TRUE, Node::FALSE))
            .then(|| self.fact(variable))
    }

    /// The bit `bit` inverted.
    pub(super) fn not(&mut self, bit: dxil::Value) -> dxil::Value {
        let set = self.out.module.bool(true);
        self.out.module.binary(self.current, Binary::Xor, bit, set)
    }

    /// The fact `variable` stands for, as a bit in the current block: the
    /// lane's bit of a vector compare or carry result; an SCC, or a dword
    /// that is not 0; a lane-mask join's phi; true for whether some lane of
    /// the quad is in a mask, as the host runs a quad's helper lanes
    /// itself; where the host lanes are the console's, the lane's own bit of
    /// a mask held as a number or of a constant set of lanes.
    pub(super) fn fact(&mut self, variable: u32) -> Result<dxil::Value, &'static str> {
        let Some((atom, _)) = self.lanes.store.atom_of(variable) else {
            return Err(UNKNOWN_FACT);
        };
        match atom {
            Atom::Lane(value) => match self.lane_bits.get(&value) {
                Some(&bit) => Ok(bit),
                None => Err(self
                    .lane_failures
                    .get(&value)
                    .copied()
                    .unwrap_or(CARRY_MASK)),
            },
            Atom::Uniform(value) => match self.form(value) {
                Some(Form::Bit(bit)) => Ok(bit),
                Some(Form::Number(number)) => {
                    let zero = self.int(0);
                    Ok(self
                        .out
                        .module
                        .compare(self.current, Predicate::Ne, number, zero))
                }
                Some(Form::Missing(reason)) => Err(reason),
                None => Err(UNDEFINED),
            },
            Atom::Join(value) => self.mask_join(value),
            Atom::Quad(_) => Ok(self.out.module.bool(true)),
            Atom::Opaque(value) if self.console_lanes || self.host_lanes() => {
                let word = self.number(value)?;
                let high = if self.ir.wave64 {
                    let high = self.high_dword(value).ok_or(OPAQUE_MASK)?;
                    Some(self.number(high)?)
                } else {
                    None
                };
                Ok(self.own_bit(word, high))
            }
            Atom::Constant(lanes) if self.console_lanes || self.host_lanes() => {
                let [low, high] = [lanes, lanes >> 32]
                    .map(|word| u32::try_from(word & u64::from(u32::MAX)).unwrap_or(0));
                let word = self.int(low);
                let high = self.ir.wave64.then(|| self.int(high));
                Ok(self.own_bit(word, high))
            }
            Atom::Opaque(_) | Atom::Constant(_) => {
                self.held = true;
                Err(OPAQUE_MASK)
            }
        }
    }

    /// Whether a vertex or pixel program's host wave is its console wave
    /// lane for lane: a program in waves of 32 lanes on a host whose waves
    /// have 32, whose masks the host wave's ballots give.
    fn host_lanes(&self) -> bool {
        matches!(self.native.stage, Stage::Vs | Stage::Ps)
            && !self.ir.wave64
            && self.host.widest_wave == HOST_LANES
    }

    /// Whether the lane's own bit of the mask whose low dword is `word`,
    /// and whose high dword in a console wave of 64 lanes is `high`, is
    /// set, in the current block: the console lane picks the dword and the
    /// bit in it.
    fn own_bit(&mut self, word: dxil::Value, high: Option<dxil::Value>) -> dxil::Value {
        let lane = self.console_lane();
        let word = match high {
            Some(high) => {
                let half = self.int(32);
                let upper = self.compare(Predicate::UGe, lane, half);
                self.select(upper, high, word)
            }
            None => word,
        };
        let within = self.masked(lane, 31);
        let shifted = self.binary(Binary::LShr, word, within);
        let bit = self.masked(shifted, 1);
        let zero = self.int(0);
        self.compare(Predicate::Ne, bit, zero)
    }

    /// The high dword of the mask held as a number whose low dword is
    /// `low`: the next SGPR of the same input, join or instruction; else
    /// the next SGPR an instruction reading `low` through an operand of two
    /// SGPRs reads with it, as the lane form named the mask by such a pair.
    fn high_dword(&self, low: Value) -> Option<Value> {
        self.same_high(low).or_else(|| self.paired_high(low))
    }

    /// The high dword of `low`'s mask written beside it: the next SGPR of
    /// the same input, join or instruction.
    fn same_high(&self, low: Value) -> Option<Value> {
        let next = |register: Register| Register::scalar(register.0 + 1);
        match *self.defs.get(low.0 as usize)? {
            Def::Input(register) => self
                .ir
                .inputs
                .iter()
                .find(|&&(known, _)| known == next(register))
                .map(|&(_, value)| value),
            Def::Phi { block, index } => {
                let phis = &self.ir.blocks.get(block)?.phis;
                let register = phis.get(index)?.register;
                phis.iter()
                    .find(|phi| phi.register == next(register))
                    .map(|phi| phi.value)
            }
            Def::Op { site, .. } => {
                let op = self.ir.op(site);
                let register = op.writes.iter().find(|&&(_, value)| value == low)?.0;
                op.writes
                    .iter()
                    .find(|&&(known, _)| known == next(register))
                    .map(|&(_, value)| value)
            }
            Def::None => None,
        }
    }

    /// The value an instruction reads with `low` through an operand of two
    /// SGPRs whose first is `low`'s.
    fn paired_high(&self, low: Value) -> Option<Value> {
        self.ir
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .find_map(|op| {
                op.fields.sources().find_map(|field| match field {
                    Field::Scalar { code, dwords: 2 } => {
                        let first = op.read(Register::scalar(u16::from(code)))?;
                        (first == low)
                            .then(|| op.read(Register::scalar(u16::from(code) + 1)))
                            .flatten()
                    }
                    _ => None,
                })
            })
    }

    /// The phi of the lane-mask join `value`, made the first time at the
    /// start of the join's block and filled at the end.
    fn mask_join(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        if let Some(&(_, phi)) = self.mask_joins.iter().find(|(join, _)| *join == value) {
            return Ok(phi);
        }
        let Some(&Def::Phi { block, .. }) = self.defs.get(value.0 as usize) else {
            return Err(UNJOINED);
        };
        let Some(made) = self.blocks.get(block).copied().flatten() else {
            return Err(UNJOINED);
        };
        let bit = self.out.types.bit;
        let phi = self.out.module.phi(made, bit);
        self.mask_joins.push((value, phi));
        Ok(phi)
    }
}
