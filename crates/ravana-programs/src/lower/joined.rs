//! Descriptors chosen by control flow, by a condition or per lane. Words
//! loaded on each path into a join, the same SGPRs whichever way the wave
//! came, read the heap at a phi, in the join's block, of the index each
//! reached predecessor computes at its end; a path's own join gives its
//! phi in turn, up to eight deep. Each phi is filled once every block is
//! lowered, as a loop's back edge is lowered after its header. A choice by
//! an SCC selects between two indices. Descriptors that differ by lane,
//! fetched by each lane, chosen by a lane mask, joined per lane or loaded
//! in a waterfall loop, give each lane its own index, which reads the heap
//! through a handle not the same in every lane.

use super::attempt::{Attempt, Failure, Form, refused};
use super::descriptor::{Need, ORDERED_KINDS, Pick};
use super::reads::{self, ViewNeed};
use crate::dxil::{self, Predicate, op::properties};
use crate::emit::program::HeapAccess;
use crate::trace::Source;

/// Why a check on made-up views cannot give a program a view chosen from
/// anything but loaded descriptors.
const UNLOADED: &str = "a view chosen among others not loaded from a table";

/// Why a descriptor chosen by control flow from anything but loads, or
/// through more joins than followed, is refused.
pub(super) const BY_FLOW: &str = "a descriptor chosen by control flow";

/// Why a descriptor chosen by an SCC without a bit or a lane mask the lane
/// form does not follow is refused.
const UNTRACKED_CHOICE: &str = "a descriptor chosen by an untracked condition";

/// The joins followed into one another.
const DEPTH: usize = 8;

/// The descriptors the edges into a join bring, in predecessor order.
#[derive(Debug, Clone, Copy)]
enum Edges<'a> {
    /// Each edge a wave enters by brings one.
    Wave(&'a [Source]),
    /// Each edge a lane enters by brings one, none an edge no lane takes.
    Lanes(&'a [Option<Source>]),
}

/// A phi of heap indices, filled once every block is lowered.
#[derive(Debug, Clone, Copy)]
pub(super) struct IndexJoin<'a> {
    /// The join's block.
    block: usize,
    /// The descriptor each edge brings.
    edges: Edges<'a>,
    /// Whether the indices are of samplers.
    sampler: bool,
    /// The joins this one is nested in.
    depth: usize,
    /// The phi made for it.
    phi: dxil::Value,
    /// For a choice among immediate samplers, its place in the attempt's
    /// choices: each edge then brings the position of its words.
    choice: Option<usize>,
}

/// Whether the descriptor `source` may differ between lanes: fetched by
/// each lane, chosen by a lane mask, joined per lane, loaded in a
/// waterfall loop, or made of such.
fn per_lane(source: &Source, waterfall: &[crate::front::ir::Site]) -> bool {
    match source {
        Source::Loaded { load, .. } => waterfall.contains(load),
        Source::Fetched { .. } | Source::Lanes { .. } | Source::LaneJoin { .. } => true,
        Source::Join { edges, .. } => edges.iter().any(|edge| per_lane(edge, waterfall)),
        Source::Select { set, clear, .. } => per_lane(set, waterfall) || per_lane(clear, waterfall),
        Source::Constant(_) | Source::Built { .. } => false,
    }
}

impl<'a> Attempt<'a> {
    /// The view `source`, a join of loaded descriptors, gives an access
    /// needing `need`, made in the current block: at the joined index, or
    /// its raw twin where the host keeps them and the access reads raw
    /// bytes or a constant buffer from the view heap; an ordered view at
    /// that index of the table of its kind.
    ///
    /// # Errors
    ///
    /// Refuses a join of anything but loads and more kinds of ordered views
    /// than the host's tables hold, and returns why an index cannot be had.
    pub(super) fn joined_view(
        &mut self,
        source: &'a Source,
        need: Need,
    ) -> Result<dxil::Value, &'static str> {
        self.note_choices(source, ViewNeed::of(need), 0);
        let described = self.coherent_described(Self::described(need));
        let index = self.source_index(source, false, 0)?;
        let non_uniform = per_lane(source, &self.trace.waterfall.loads);
        if let Need::Texture { ordered: true, .. } = need {
            return self
                .out
                .ordered_view(self.current, index, described, non_uniform)
                .ok_or(ORDERED_KINDS);
        }
        let twinned = self.host.raw_twins != 0
            && match need {
                Need::Raw { .. } => true,
                Need::Constant => self.reads_view_heap(source),
                Need::Typed { .. }
                | Need::TypedWord { .. }
                | Need::Texture { .. }
                | Need::Structured { .. } => false,
            };
        let index = if twinned { self.twin(index) } else { index };
        Ok(self.out.heap(
            self.current,
            index,
            HeapAccess {
                sampler: false,
                non_uniform,
                properties: described,
                bounded: twinned || self.switches.handles_once,
            },
        ))
    }

    /// The sampler `source`, a join of loaded descriptors, gives, one that
    /// compares where `comparison`, made in the current block at the
    /// joined index of the sampler heap.
    ///
    /// # Errors
    ///
    /// Refuses a join of anything but loads, and returns why an index
    /// cannot be had.
    pub(super) fn joined_sampler(
        &mut self,
        source: &'a Source,
        comparison: bool,
    ) -> Result<dxil::Value, &'static str> {
        self.note_choices(source, ViewNeed::Sampler { comparison }, 0);
        let kind = if comparison {
            properties::SAMPLER | properties::COMPARISON
        } else {
            properties::SAMPLER
        };
        let index = self.source_index(source, true, 0)?;
        let non_uniform = per_lane(source, &self.trace.waterfall.loads);
        Ok(self.out.heap(
            self.current,
            index,
            HeapAccess {
                sampler: true,
                non_uniform,
                properties: [kind, 0],
                bounded: self.switches.handles_once,
            },
        ))
    }

    /// Notes, for a check that runs the program on made-up views, the view
    /// each descriptor `source` may choose names, `depth` joins in, taken
    /// as `need`: those loads give at the places they read, each as a
    /// descriptor loaded alone would be noted.
    fn note_choices(&self, source: &Source, need: ViewNeed, depth: usize) {
        match source {
            Source::Loaded { load, first } | Source::Fetched { load, first } => {
                self.note_read(*load, *first, need);
            }
            Source::Join { edges, .. } if depth < DEPTH => {
                for edge in edges {
                    self.note_choices(edge, need, depth + 1);
                }
            }
            Source::LaneJoin { edges, .. } if depth < DEPTH => {
                for edge in edges.iter().flatten() {
                    self.note_choices(edge, need, depth + 1);
                }
            }
            Source::Select { set, clear, .. } | Source::Lanes { set, clear, .. } => {
                self.note_choices(set, need, depth);
                self.note_choices(clear, need, depth);
            }
            _ => reads::unseen(UNLOADED),
        }
    }

    /// The heap index of the descriptor `source`, of a sampler where
    /// `sampler`, `depth` joins in, made in the current block: a load's
    /// own, a waterfall loop's each lane's from its own offset; a fetch's
    /// from each lane's address; for a join, a phi in its block filled at
    /// the end, a lane join's 0 for an edge no lane takes; for a choice by
    /// an SCC or a lane mask, a select of the two.
    ///
    /// # Errors
    ///
    /// Refuses constants and descriptors built around an address, joins
    /// nested past eight, and a choice by an SCC without a bit or a lane
    /// mask the lane form does not follow; returns why a load's index or a
    /// choice's condition cannot be had.
    fn source_index(
        &mut self,
        source: &'a Source,
        sampler: bool,
        depth: usize,
    ) -> Result<dxil::Value, &'static str> {
        match source {
            Source::Loaded { load, first } | Source::Fetched { load, first } => {
                let pick = if sampler {
                    Pick::Sampler
                } else {
                    Pick::Unreported
                };
                self.heap_index(*load, *first, pick)
            }
            Source::Join { block, edges } if depth < DEPTH => {
                Ok(self.index_join(*block, Edges::Wave(edges), (sampler, depth)))
            }
            Source::LaneJoin { block, edges } if depth < DEPTH => {
                Ok(self.index_join(*block, Edges::Lanes(edges), (sampler, depth)))
            }
            Source::Select {
                condition,
                set,
                clear,
            } => {
                let bit = match self.form(*condition) {
                    Some(Form::Bit(bit)) => bit,
                    Some(Form::Number(number)) => {
                        let zero = self.int(0);
                        self.compare(Predicate::Ne, number, zero)
                    }
                    Some(Form::Missing(reason)) => return Err(reason),
                    None => return Err(UNTRACKED_CHOICE),
                };
                let set = self.source_index(set, sampler, depth)?;
                let clear = self.source_index(clear, sampler, depth)?;
                Ok(self.select(bit, set, clear))
            }
            Source::Lanes { mask, set, clear } => {
                let node = *self.lanes.masks.get(mask).ok_or(UNTRACKED_CHOICE)?;
                let bit = self.lane(node)?;
                let set = self.source_index(set, sampler, depth)?;
                let clear = self.source_index(clear, sampler, depth)?;
                Ok(self.select(bit, set, clear))
            }
            _ => Err(BY_FLOW),
        }
    }

    /// The phi of heap indices of the join at `block` whose edges bring
    /// `edges`, of samplers where `sampler`, `depth` joins in, made at the
    /// block's start and filled at the end.
    fn index_join(
        &mut self,
        block: usize,
        edges: Edges<'a>,
        (sampler, depth): (bool, usize),
    ) -> dxil::Value {
        let int = self.out.types.int;
        let head = self.made(block);
        let phi = self.out.module.phi(head, int);
        self.index_joins.push(IndexJoin {
            block,
            edges,
            sampler,
            depth: depth + 1,
            phi,
            choice: None,
        });
        phi
    }

    /// The position among the distinct samplers of choice `choice` of the
    /// immediate sampler `source` gives, `depth` joins in: its words' own,
    /// or for a join a phi in its block of each edge's, filled at the end.
    ///
    /// # Errors
    ///
    /// Refuses anything but immediate samplers and their joins, and joins
    /// nested past eight.
    pub(super) fn choice_index(
        &mut self,
        source: &'a Source,
        choice: usize,
        depth: usize,
    ) -> Result<dxil::Value, &'static str> {
        match source {
            Source::Constant(words) => {
                let position = self
                    .choices
                    .get(choice)
                    .and_then(|distinct| {
                        distinct
                            .iter()
                            .position(|known| words.get(..4) == Some(&known[..]))
                    })
                    .ok_or(BY_FLOW)?;
                Ok(self.int(u32::try_from(position).unwrap_or(0)))
            }
            Source::Join { block, edges } if depth < DEPTH => {
                let int = self.out.types.int;
                let head = self.made(*block);
                let phi = self.out.module.phi(head, int);
                self.index_joins.push(IndexJoin {
                    block: *block,
                    edges: Edges::Wave(edges),
                    sampler: true,
                    depth: depth + 1,
                    phi,
                    choice: Some(choice),
                });
                Ok(phi)
            }
            _ => Err(BY_FLOW),
        }
    }

    /// Whether every load `source` reaches reads the view heap.
    fn reads_view_heap(&self, source: &Source) -> bool {
        match source {
            Source::Loaded { load, .. } | Source::Fetched { load, .. } => self.heap_loaded(*load),
            Source::Join { edges, .. } => edges.iter().all(|edge| self.reads_view_heap(edge)),
            Source::LaneJoin { edges, .. } => edges
                .iter()
                .flatten()
                .all(|edge| self.reads_view_heap(edge)),
            Source::Select { set, clear, .. } | Source::Lanes { set, clear, .. } => {
                self.reads_view_heap(set) && self.reads_view_heap(clear)
            }
            Source::Constant(_) | Source::Built { .. } => false,
        }
    }

    /// Fills each phi of heap indices with the index each reached
    /// predecessor computes, made in the block its edge arrives from.
    ///
    /// # Errors
    ///
    /// Refuses a join whose edges cannot give an index.
    pub(super) fn fill_index_joins(&mut self) -> Result<(), Failure> {
        let mut at = 0;
        while let Some(&join) = self.index_joins.get(at) {
            for (edge, from) in self.sources(join.block) {
                self.current = self.arrival(from, join.block);
                let source = match join.edges {
                    Edges::Wave(edges) => edges.get(edge),
                    Edges::Lanes(edges) => edges.get(edge).ok_or(refused(0, BY_FLOW))?.as_ref(),
                };
                let index = match (source, join.choice) {
                    (Some(source), Some(choice)) => self
                        .choice_index(source, choice, join.depth)
                        .map_err(|reason| refused(0, reason))?,
                    (Some(source), None) => self
                        .source_index(source, join.sampler, join.depth)
                        .map_err(|reason| refused(0, reason))?,
                    (None, _) if matches!(join.edges, Edges::Lanes(_)) => self.int(0),
                    (None, _) => return Err(refused(0, BY_FLOW)),
                };
                self.out.module.incoming(join.phi, index, self.current);
            }
            at += 1;
        }
        Ok(())
    }
}
