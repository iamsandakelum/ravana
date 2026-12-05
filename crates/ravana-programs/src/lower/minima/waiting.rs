//! The waiting set of a minimum waterfall: the one mask besides EXEC the
//! loop's header joins and something reads. Rounds only clear lanes of it,
//! EXEC holds its lanes as each round starts, and outside the match a lane
//! leaves it only by a test of its state that no lane passes as it enters
//! ([`super::entry`]). So a lane's bits change only in a round in which it
//! takes a key, or the one it is done in, as on the console.

use std::collections::BTreeSet;

use super::{Waterfall, is_exec, is_mask, narrows, writes_exec};
use crate::front::ir::{Def, Op, Phi, Site, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::bdd::Node;

/// The mask a waterfall's lanes wait in, as the loop's header joins it:
/// rounds clear the lanes they are done with, and EXEC as each round
/// starts holds the lanes it holds.
#[derive(Debug)]
pub(super) struct Waiting {
    /// The code of its first SGPR.
    code: u8,
    /// Its dwords' joins at the header.
    joins: Vec<Phi>,
    /// The values each dword takes in the loop: its join, the updates
    /// clearing lanes of it, and the joins of the body among them.
    values: Vec<BTreeSet<Value>>,
    /// The updates clearing lanes of it in the loop.
    pub(super) updates: BTreeSet<Site>,
}

impl Waterfall<'_> {
    /// The mask the waterfall's lanes wait in: of the masks the header
    /// joins and something reads, the one besides EXEC, whose dwords' joins
    /// take along every back edge what updates clearing lanes of it
    /// ([`clears`]) and joins of the body made of them; none where there is
    /// not exactly one such mask, or it is made otherwise.
    pub(super) fn waiting(&self) -> Option<Waiting> {
        let mut joins: Vec<Phi> = self.program.blocks[self.header]
            .phis
            .iter()
            .filter(|phi| {
                self.live.contains(&phi.value)
                    && is_mask(self.lanes, phi.value)
                    && !is_exec(phi.register)
            })
            .cloned()
            .collect();
        joins.sort_by_key(|phi| phi.register.0);
        let code = u8::try_from(joins.first()?.register.0).ok()?;
        let laid = joins.len() == self.exec_dwords().len()
            && joins
                .iter()
                .zip(0..)
                .all(|(phi, dword)| phi.register == Register::scalar(u16::from(code) + dword));
        if !laid {
            return None;
        }
        let mut waiting = Waiting {
            code,
            values: joins
                .iter()
                .map(|phi| BTreeSet::from([phi.value]))
                .collect(),
            joins,
            updates: BTreeSet::new(),
        };
        let backs: Vec<Vec<Value>> = waiting.joins.iter().map(|phi| self.back(phi)).collect();
        for (dword, back) in backs.into_iter().enumerate() {
            if !back
                .into_iter()
                .all(|value| self.cleared(value, dword, &mut waiting))
            {
                return None;
            }
        }
        Some(waiting)
    }

    /// Whether `value`, which dword `dword` of the waiting set's join takes
    /// along a back edge, comes from that join only through updates
    /// clearing lanes of it outside the section and joins of the body,
    /// each gathered in `waiting`.
    fn cleared(&self, value: Value, dword: usize, waiting: &mut Waiting) -> bool {
        let register = Register(u16::from(waiting.code) + dword_of(dword));
        let mut pending = vec![value];
        while let Some(at) = pending.pop() {
            if !waiting.values[dword].insert(at) {
                continue;
            }
            match self.defs.get(at.0 as usize) {
                Some(&Def::Phi { block, index })
                    if block != self.header && self.body.contains(&block) =>
                {
                    pending.extend(
                        self.program.blocks[block].phis[index]
                            .arguments
                            .iter()
                            .copied(),
                    );
                }
                Some(&Def::Op { site, .. })
                    if self.body.contains(&site.block) && !self.in_section(site) =>
                {
                    let op = self.program.op(site);
                    let old = op
                        .read(register)
                        .filter(|_| clears(op, waiting.code, self.program.wave64));
                    let Some(old) = old else {
                        return false;
                    };
                    waiting.updates.insert(site);
                    pending.push(old);
                }
                _ => return false,
            }
        }
        true
    }

    /// Whether `value`, dword `dword` of a mask, holds every lane the
    /// waiting set `waiting` holds where it is read, the round's lanes being
    /// the waiting set's as each round starts: EXEC's join at the header, a
    /// value of the waiting set, a join of the body of such values, or a
    /// copy or an and of them made outside the match ([`Waterfall::copied`]).
    fn spans(
        &self,
        value: Value,
        dword: usize,
        waiting: &Waiting,
        seen: &mut BTreeSet<Value>,
    ) -> bool {
        if waiting.values[dword].contains(&value) {
            return true;
        }
        if !seen.insert(value) {
            return false;
        }
        match self.defs.get(value.0 as usize) {
            Some(&Def::Phi { block, index }) => {
                let phi = &self.program.blocks[block].phis[index];
                if block == self.header {
                    return phi.register == Register(u16::from(EXEC) + dword_of(dword));
                }
                self.body.contains(&block)
                    && phi
                        .arguments
                        .iter()
                        .all(|&argument| self.spans(argument, dword, waiting, seen))
            }
            Some(&Def::Op { site, write }) => {
                self.copied(site, write, dword).is_some_and(|sources| {
                    sources
                        .into_iter()
                        .all(|source| self.spans(source, dword, waiting, seen))
                })
            }
            _ => false,
        }
    }

    /// The values dword `dword` of what the instruction at `site` writes in
    /// its write `write` is a copy or an and of, made in the loop outside
    /// the match: an `s_mov` or `s_and` writing that dword, or a save of
    /// EXEC writing its copy of the old EXEC; none for any other write. The
    /// write of EXEC that ends the match makes no value of the match, and
    /// counts.
    fn copied(&self, site: Site, write: usize, dword: usize) -> Option<Vec<Value>> {
        let op = self.program.op(site);
        let ends = writes_exec(op) && !narrows(op);
        let outside = !self.under.contains(&site) || ends;
        if !self.body.contains(&site.block) || site == self.matched || !outside {
            return None;
        }
        let &(register, _) = op.writes.get(write)?;
        let Some(Field::Scalar { code, .. }) = op.fields.destination else {
            return None;
        };
        if register != Register(u16::from(code) + dword_of(dword)) {
            return None;
        }
        let read = |field: Option<Field>| match field {
            Some(Field::Scalar { code, .. }) => {
                op.read(Register(u16::from(code) + dword_of(dword)))
            }
            _ => None,
        };
        let name = op.machine.name();
        match name {
            "s_mov_b64" | "s_mov_b32" => Some(vec![read(op.fields.sources[0])?]),
            "s_and_b64" | "s_and_b32" => Some(vec![
                read(op.fields.sources[0])?,
                read(op.fields.sources[1])?,
            ]),
            _ if name.ends_with("_saveexec_b64") || name.ends_with("_saveexec_b32") => {
                let old = op.read(Register(u16::from(EXEC) + dword_of(dword)))?;
                (!is_exec(register)).then(|| vec![old])
            }
            _ => None,
        }
    }

    /// Whether the masks the loop carries keep each lane's state, as the
    /// waiting set `waiting` holds it: EXEC holds its lanes as each round
    /// starts ([`Waterfall::rounds_kept`]), both hold the same lanes on
    /// every way in ([`Waterfall::enters_waiting`]), and it loses a lane
    /// outside the match only by a test of the lane's state that no lane
    /// passes before its first key ([`Waterfall::updates_kept`]).
    pub(super) fn waits_kept(&self, waiting: &Waiting) -> bool {
        self.rounds_kept(waiting) && self.enters_waiting(waiting) && self.updates_kept(waiting)
    }

    /// Whether EXEC along each back edge holds just the lanes the waiting
    /// set `waiting` holds there: each dword a copy of the waiting set's
    /// value along that edge, or an and of it with a value holding every
    /// lane the waiting set holds ([`Waterfall::spans`]), made outside the
    /// match.
    fn rounds_kept(&self, waiting: &Waiting) -> bool {
        let Some(joins) = self.exec_joins() else {
            return false;
        };
        let header = &self.program.blocks[self.header];
        header
            .predecessors
            .iter()
            .enumerate()
            .filter(|(_, from)| self.body.contains(from))
            .all(|(edge, _)| {
                joins
                    .iter()
                    .zip(&waiting.joins)
                    .enumerate()
                    .all(|(dword, (exec, wait))| {
                        let (exec, wait) = (exec.arguments[edge], wait.arguments[edge]);
                        let Some(&Def::Op { site, write }) = self.defs.get(exec.0 as usize) else {
                            return false;
                        };
                        self.copied(site, write, dword).is_some_and(|sources| {
                            sources.contains(&wait)
                                && sources.into_iter().all(|source| {
                                    source == wait
                                        || self.spans(source, dword, waiting, &mut BTreeSet::new())
                                })
                        })
                    })
            })
    }

    /// Whether `read`, EXEC's dwords as an instruction reads them, are
    /// what EXEC takes along a back edge, the waiting set's lanes there.
    pub(super) fn rounds_end(&self, read: &[Value]) -> bool {
        let Some(joins) = self.exec_joins() else {
            return false;
        };
        let back: Vec<Vec<Value>> = joins.iter().map(|phi| self.back(phi)).collect();
        read.len() == joins.len()
            && (0..back.first().map_or(0, Vec::len)).any(|edge| {
                back.iter()
                    .zip(read)
                    .all(|(values, value)| values.get(edge) == Some(value))
            })
    }

    /// The diagrams of EXEC on each way into the loop, and of the waiting
    /// set `waiting` there, as the header's joins take them on entry.
    fn entering_masks(&self, waiting: &Waiting) -> Option<Vec<(Node, Node)>> {
        let joins = self.exec_joins()?;
        let header = &self.program.blocks[self.header];
        header
            .predecessors
            .iter()
            .enumerate()
            .filter(|(_, from)| !self.body.contains(from))
            .map(|(edge, _)| {
                let exec: Vec<Value> = joins.iter().map(|phi| phi.arguments[edge]).collect();
                let wait: Vec<Value> = waiting
                    .joins
                    .iter()
                    .map(|phi| phi.arguments[edge])
                    .collect();
                Some((
                    self.mask_node(Self::key_of(&exec)?)?,
                    self.mask_node(Self::key_of(&wait)?)?,
                ))
            })
            .collect()
    }

    /// Whether EXEC and the waiting set `waiting` hold the same lanes on
    /// every way into the loop, as the lane form's diagrams say.
    fn enters_waiting(&self, waiting: &Waiting) -> bool {
        self.entering_masks(waiting).is_some_and(|entries| {
            !entries.is_empty() && entries.iter().all(|(exec, wait)| exec == wait)
        })
    }

    /// Whether each update of the waiting set `waiting` outside the match
    /// clears lanes only by tests of their state, one of which no lane
    /// passes before its first key: it runs under a value holding every
    /// lane the waiting set holds narrowed by compares setting EXEC
    /// ([`Waterfall::tested`]), one of them failing in every lane that
    /// enters the loop ([`Waterfall::fails_on_entry`]).
    fn updates_kept(&self, waiting: &Waiting) -> bool {
        let Some(entries) = self.entering_masks(waiting) else {
            return false;
        };
        let entries: Vec<Node> = entries.into_iter().map(|(exec, _)| exec).collect();
        waiting
            .updates
            .iter()
            .filter(|site| !self.under.contains(site))
            .all(|&site| {
                let op = self.program.op(site);
                let mut compares = BTreeSet::new();
                let tested = self
                    .exec_dwords()
                    .into_iter()
                    .enumerate()
                    .all(|(dword, register)| {
                        op.read(register)
                            .is_some_and(|exec| self.tested(exec, dword, waiting, &mut compares))
                    });
                tested
                    && compares
                        .iter()
                        .any(|&compare| self.fails_on_entry(compare, &entries))
            })
    }

    /// Whether `exec`, dword `dword` of EXEC, holds every lane the waiting
    /// set `waiting` holds ([`Waterfall::spans`]) narrowed in the loop
    /// outside the match only by compares setting EXEC that read no scalar
    /// made in the loop, gathered in `compares`.
    fn tested(
        &self,
        exec: Value,
        dword: usize,
        waiting: &Waiting,
        compares: &mut BTreeSet<Site>,
    ) -> bool {
        let mut at = exec;
        while let Some(&Def::Op { site, .. }) = self.defs.get(at.0 as usize) {
            let op = self.program.op(site);
            let compare = op.machine.name().starts_with("v_cmpx_")
                && self.body.contains(&site.block)
                && !self.under.contains(&site)
                && !self.in_section(site);
            if !compare {
                break;
            }
            let scalars = op.fields.sources().all(|field| match field {
                Field::Scalar { code, dwords } => (0..u16::from(dwords.max(1))).all(|dword| {
                    op.read(Register::scalar(u16::from(code) + dword))
                        .is_some_and(|value| self.outside(value))
                }),
                _ => true,
            });
            let Some(old) = op.read(Register(u16::from(EXEC) + dword_of(dword))) else {
                return false;
            };
            if !scalars {
                return false;
            }
            compares.insert(site);
            at = old;
        }
        self.spans(at, dword, waiting, &mut BTreeSet::new())
    }
}

/// Whether `op` clears, in a mask whose first SGPR is `code`, the lanes
/// EXEC holds, keeping the others: `s_andn2` of the mask and EXEC into
/// the mask, of the wave's width, a wave of 64 lanes' where `wave64`.
fn clears(op: &Op, code: u8, wave64: bool) -> bool {
    let dwords = if wave64 { 2 } else { 1 };
    let mask = Field::Scalar { code, dwords };
    let name = if wave64 { "s_andn2_b64" } else { "s_andn2_b32" };
    op.machine.name() == name
        && op.fields.destination == Some(mask)
        && op.fields.sources[0] == Some(mask)
        && op.fields.sources[1] == Some(Field::Scalar { code: EXEC, dwords })
}

/// Dword `dword` of a register range as an offset from its first
/// register.
fn dword_of(dword: usize) -> u16 {
    u16::try_from(dword).unwrap_or(u16::MAX)
}
