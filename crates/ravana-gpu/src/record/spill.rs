//! Spill tables: where a program whose root parameters lie past its
//! stage's user-data registers reads them, in title memory of Ravana's own
//! whose address its context names. A recording takes them from chunks it
//! gives back when it is reset, and uses a table again while what it holds
//! stays the same.

use crate::own;
use crate::pipeline::{RootInputs, SPILL_DWORDS, StageInfo};
use crate::timeline::Stamp;

/// The alignment of a table: a cache line.
const ALIGN: usize = 64;

/// The contexts a table is kept for: the compute one, then each graphics
/// stage's.
pub(super) const SLOTS: usize = 3;

/// A table written: its dwords, how many it holds, and its title address.
type Written = ([u32; SPILL_DWORDS], usize, u64);

/// The spill tables of a recording.
#[derive(Debug, Default)]
pub(super) struct Spills {
    /// Chunks of title memory in use; the last one is being filled.
    chunks: Vec<usize>,
    /// Bytes used of the last chunk.
    used: usize,
    /// The last table written for each context.
    last: [Option<Written>; SLOTS],
}

impl Spills {
    /// The title address of the spill table `stage`'s program reads from
    /// `inputs`, written now unless the last one for context `slot` holds
    /// the same; 0 when its program reads none, `None` when there is no
    /// memory for it.
    pub(super) fn place(
        &mut self,
        slot: usize,
        stage: &StageInfo,
        inputs: &RootInputs<'_>,
    ) -> Option<u64> {
        if !stage.recipe.spills() {
            return Some(0);
        }
        let mut table = [0; SPILL_DWORDS];
        let dwords = stage.recipe.spill(inputs, &mut table);
        if let Some(Some((last, count, address))) = self.last.get(slot)
            && *count == dwords
            && last[..dwords] == table[..dwords]
        {
            return Some(*address);
        }
        let address = self.take(dwords * 4)?;
        let at = std::ptr::with_exposed_provenance_mut::<u32>(address);
        unsafe { at.copy_from_nonoverlapping(table.as_ptr(), dwords) };
        let address = u64::try_from(address).ok()?;
        if let Some(last) = self.last.get_mut(slot) {
            *last = Some((table, dwords, address));
        }
        Some(address)
    }

    /// `bytes` of title memory aligned to [`ALIGN`]; its address, or `None`
    /// when no chunk can be had.
    fn take(&mut self, bytes: usize) -> Option<usize> {
        let start = self.used.next_multiple_of(ALIGN);
        let start = if !self.chunks.is_empty() && start + bytes <= own::CHUNK {
            start
        } else {
            self.chunks.push(own::chunk()?);
            0
        };
        self.used = start + bytes;
        Some(self.chunks.last()? + start)
    }

    /// Gives every chunk back, to be lent again once the GPU has passed
    /// `stamp`; no table written before is used again.
    pub(super) fn give_back(&mut self, stamp: &Stamp) {
        for chunk in self.chunks.drain(..) {
            own::give_chunk(chunk, stamp);
        }
        self.used = 0;
        self.last = [None; SLOTS];
    }
}
