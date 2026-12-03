//! Descriptors chosen by control flow: words loaded on each path into a
//! join, the same SGPRs whichever way the wave came. The handle reads the
//! heap at a phi, in the join's block, of the index each reached
//! predecessor computes at its end; a path's own join gives its phi in
//! turn, up to eight deep. Each phi is filled once every block is lowered,
//! as a loop's back edge is lowered after its header.

use super::attempt::{Attempt, Failure, refused};
use super::descriptor::Need;
use crate::dxil::{self, op::properties};
use crate::emit::program::HeapAccess;
use crate::trace::Source;

/// Why a descriptor chosen by control flow from anything but loads, or
/// through more joins than followed, is refused.
pub(super) const BY_FLOW: &str = "a descriptor chosen by control flow";

/// The joins followed into one another.
const DEPTH: usize = 8;

/// A phi of heap indices, filled once every block is lowered.
#[derive(Debug, Clone, Copy)]
pub(super) struct IndexJoin<'a> {
    /// The join's block.
    block: usize,
    /// The descriptor each edge brings, in predecessor order.
    edges: &'a [Source],
    /// Whether the indices are of samplers.
    sampler: bool,
    /// The joins this one is nested in.
    depth: usize,
    /// The phi made for it.
    phi: dxil::Value,
}

impl<'a> Attempt<'a> {
    /// The view `source`, a join of loaded descriptors, gives an access
    /// needing `need`, made in the current block: at the joined index, or
    /// its raw twin where the host keeps them and the access reads raw
    /// bytes or a constant buffer from the view heap.
    ///
    /// # Errors
    ///
    /// Refuses a structured view and a join of anything but loads, and
    /// returns why an index cannot be had.
    pub(super) fn joined_view(
        &mut self,
        source: &'a Source,
        need: Need,
    ) -> Result<dxil::Value, &'static str> {
        let described = Self::described(need)?;
        let index = self.source_index(source, false, 0)?;
        let twinned = self.host.raw_twins != 0
            && match need {
                Need::Raw { .. } => true,
                Need::Constant => self.reads_view_heap(source),
                Need::Typed { .. } | Need::Texture { .. } | Need::Structured => false,
            };
        let index = if twinned { self.twin(index) } else { index };
        Ok(self.out.heap(
            self.current,
            index,
            HeapAccess {
                sampler: false,
                non_uniform: false,
                properties: described,
                bounded: twinned,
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
        let kind = if comparison {
            properties::SAMPLER | properties::COMPARISON
        } else {
            properties::SAMPLER
        };
        let index = self.source_index(source, true, 0)?;
        Ok(self.out.heap(
            self.current,
            index,
            HeapAccess {
                sampler: true,
                non_uniform: false,
                properties: [kind, 0],
                bounded: false,
            },
        ))
    }

    /// The heap index of the descriptor `source`, of a sampler where
    /// `sampler`, `depth` joins in: a load's own, made in the current
    /// block; for a join, a phi in its block filled at the end.
    ///
    /// # Errors
    ///
    /// Refuses anything but loads and their joins, and joins nested past
    /// eight; returns why a load's index cannot be had.
    fn source_index(
        &mut self,
        source: &'a Source,
        sampler: bool,
        depth: usize,
    ) -> Result<dxil::Value, &'static str> {
        match source {
            Source::Loaded { load, first } => self.heap_index(*load, *first, sampler),
            Source::Join { block, edges } if depth < DEPTH => {
                let int = self.out.types.int;
                let head = self.made(*block);
                let phi = self.out.module.phi(head, int);
                self.index_joins.push(IndexJoin {
                    block: *block,
                    edges,
                    sampler,
                    depth: depth + 1,
                    phi,
                });
                Ok(phi)
            }
            _ => Err(BY_FLOW),
        }
    }

    /// Whether every load `source` reaches reads the view heap.
    fn reads_view_heap(&self, source: &Source) -> bool {
        match source {
            Source::Loaded { load, .. } => self.heap_loaded(*load),
            Source::Join { edges, .. } => edges.iter().all(|edge| self.reads_view_heap(edge)),
            _ => false,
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
                let source = join.edges.get(edge).ok_or(refused(0, BY_FLOW))?;
                let index = self
                    .source_index(source, join.sampler, join.depth)
                    .map_err(|reason| refused(0, reason))?;
                self.out.module.incoming(join.phi, index, self.current);
            }
            at += 1;
        }
        Ok(())
    }
}
