//! A mesh program's outputs stored where their values are made rather than
//! at the export, so the host need not keep them in registers until then.
//! A channel of a position or parameter export that is the only one
//! writing its output moves where its value is made by instructions, or
//! entered with, through joins, none of them inside a whole-wave section or
//! after the export, nor before the counts where the request's are set at a
//! block's end: after each instruction making it, and at the start of the
//! first block for a value the program enters with, it is stored for the
//! vertex or primitive the thread's flat id names, under the maxima and the
//! counts alone, and the export stores the rest. Every making writes the
//! one register the export reads, so along any thread's way the last of
//! those stores is of the value the export would store; a thread whose lane
//! the export leaves out writes a vertex or primitive no other writes.

use super::attempt::Attempt;
use super::request::reached_from;
use super::section::section_end_in;
use crate::front::ir::{Def, Program, Site, Value};
use crate::hash::{FastMap, FastSet};
use crate::stage_io::{Export, Target};

/// How many values the makings of one channel's value are followed
/// through.
const MAKINGS: usize = 256;

/// A channel stored where its value is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Moved {
    /// The export's place among the program's exports.
    export: usize,
    /// The channel.
    channel: u8,
    /// The value made there.
    value: Value,
}

/// The channels a mesh program stores where their values are made.
#[derive(Debug, Default)]
pub(super) struct EarlyStores {
    /// The stores after each instruction making a value, by its site.
    after: FastMap<Site, Vec<Moved>>,
    /// The stores at the start of the first block, of values the program
    /// enters with.
    entry: Vec<Moved>,
    /// The channels each export leaves to them, a bit each, by its site.
    moved: FastMap<Site, u8>,
    /// The channels moved, and those of the exports that could be.
    pub(super) counted: [u32; 2],
}

impl EarlyStores {
    /// Whether any channel moves.
    pub(super) fn any(&self) -> bool {
        !self.moved.is_empty()
    }
}

/// The output a channel of an export to `target` writes, as the kind of
/// target and its row; none for a target whose channels no store moves.
const fn written(target: Target) -> Option<(u8, u8)> {
    match target {
        Target::Position(0) => Some((0, 0)),
        Target::Parameter(output) => Some((1, output.row)),
        Target::PrimitiveOutput(output) if !output.half => Some((2, output.row)),
        _ => None,
    }
}

/// How many of `exports` write channel `channel` of the output `output`.
fn writers(exports: &[Export], output: (u8, u8), channel: u8) -> usize {
    exports
        .iter()
        .filter(|export| {
            export.channels[usize::from(channel)].is_some()
                && written(export.target) == Some(output)
        })
        .count()
}

/// The sites of `ir` inside a whole-wave section, between its start and
/// its end.
fn inside_sections(ir: &Program) -> FastSet<Site> {
    let mut inside = FastSet::default();
    for (block, body) in ir.blocks.iter().enumerate() {
        for start in 0..body.ops.len() {
            if let Some(end) = section_end_in(&body.ops, start) {
                inside.extend((start + 1..end).map(|op| Site { block, op }));
            }
        }
    }
    inside
}

/// The makings of `value`, as `defs` defines the values of `ir`, through
/// joins: each instruction's site with the value it makes there, or none
/// for a value the program enters with; none at all where nothing defines
/// one, or past [`MAKINGS`] values.
fn makings(ir: &Program, defs: &[Def], value: Value) -> Option<Vec<(Option<Site>, Value)>> {
    let mut pending = vec![value];
    let mut seen = FastSet::default();
    let mut found = Vec::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > MAKINGS {
            return None;
        }
        match *defs.get(value.0 as usize)? {
            Def::Phi { block, index } => {
                pending.extend(&ir.blocks.get(block)?.phis.get(index)?.arguments);
            }
            Def::Op { site, .. } => found.push((Some(site), value)),
            Def::Input(_) => found.push((None, value)),
            Def::None => return None,
        }
    }
    Some(found)
}

impl Attempt<'_> {
    /// The channels of the program's reached exports that move to where
    /// their values are made, as the module says, the blocks the counts
    /// are set before being those the request gives where it sets them at
    /// a block's end.
    pub(super) fn early_stores(&self) -> EarlyStores {
        let (ir, exports) = (self.ir, &self.io.exports);
        let counted_after = match &self.request {
            Some(Ok(request)) if request.block.is_some() => Some(request.after.as_slice()),
            _ => None,
        };
        let inside = inside_sections(ir);
        let mut plan = EarlyStores::default();
        for (place, export) in exports.iter().enumerate() {
            let Some(output) = written(export.target) else {
                continue;
            };
            if !self.reached(export.site.block) {
                continue;
            }
            let at = export.site;
            let later = reached_from(ir, ir.blocks[at.block].exit.successors(), usize::MAX);
            let before =
                |site: Site| !later[site.block] && (site.block != at.block || site.op < at.op);
            for (channel, value) in (0_u8..).zip(export.channels) {
                let Some(value) = value else {
                    continue;
                };
                plan.counted[1] += 1;
                if writers(exports, output, channel) != 1 {
                    continue;
                }
                let Some(makings) = makings(ir, &self.defs, value) else {
                    continue;
                };
                let fits = makings.iter().all(|&(site, _)| match site {
                    None => counted_after.is_none(),
                    Some(site) => {
                        before(site)
                            && !inside.contains(&site)
                            && counted_after
                                .is_none_or(|after| after.get(site.block).copied().unwrap_or(false))
                    }
                });
                if !fits || makings.is_empty() {
                    continue;
                }
                for (site, made) in makings {
                    let moved = Moved {
                        export: place,
                        channel,
                        value: made,
                    };
                    match site {
                        Some(site) => plan.after.entry(site).or_default().push(moved),
                        None => plan.entry.push(moved),
                    }
                }
                *plan.moved.entry(at).or_default() |= 1 << channel;
                plan.counted[0] += 1;
            }
        }
        plan
    }

    /// `channels` of the export at the current site without those stored
    /// where their values are made.
    pub(super) fn left_at_export(&self, channels: [Option<Value>; 4]) -> [Option<Value>; 4] {
        let moved = self
            .early_stores
            .moved
            .get(&self.site)
            .copied()
            .unwrap_or(0);
        let mut left = channels;
        for (channel, value) in left.iter_mut().enumerate() {
            if moved >> channel & 1 != 0 {
                *value = None;
            }
        }
        left
    }

    /// The stores of the values the instruction at `site` makes, after it,
    /// a run of skipped loads closed first.
    ///
    /// # Errors
    ///
    /// As [`Attempt::stores_of`].
    pub(super) fn stores_after(&mut self, site: Site) -> Result<(), &'static str> {
        let Some(moved) = self.early_stores.after.get(&site).cloned() else {
            return Ok(());
        };
        self.close_span();
        self.stores_of(&moved)
    }

    /// The stores of the values the program enters with, at the start of
    /// its first block.
    ///
    /// # Errors
    ///
    /// As [`Attempt::stores_of`].
    pub(super) fn stores_on_entry(&mut self) -> Result<(), &'static str> {
        let moved = std::mem::take(&mut self.early_stores.entry);
        self.stores_of(&moved)
    }

    /// Stores each value `moved` makes where its export's channel goes, for
    /// the vertex or primitive the thread's flat id names: the per-vertex
    /// outputs, then the per-primitive ones, each in one block under the
    /// maxima and the counts alone.
    ///
    /// # Errors
    ///
    /// As [`Attempt::mesh_stores`].
    fn stores_of(&mut self, moved: &[Moved]) -> Result<(), &'static str> {
        let Some(outputs) = self.mesh else {
            return Ok(());
        };
        for (primitive, count) in [(false, outputs.vertices), (true, outputs.primitives)] {
            let mut stores = Vec::new();
            for moved in moved {
                let target = self.io.exports[moved.export].target;
                if matches!(target, Target::PrimitiveOutput(_)) != primitive {
                    continue;
                }
                let mut channels = [None; 4];
                channels[usize::from(moved.channel)] = Some(moved.value);
                stores.extend(self.mesh_stores(target, channels, primitive)?);
            }
            if stores.is_empty() {
                continue;
            }
            let below = self.below_count(count);
            let held = self.within_asked(below, primitive);
            let flat = self.flat_id();
            self.guarded(held, |attempt| {
                for (id, row, column, bits) in stores {
                    attempt.store_mesh_output(primitive, (id, row, column), bits, flat);
                }
            });
        }
        Ok(())
    }
}
