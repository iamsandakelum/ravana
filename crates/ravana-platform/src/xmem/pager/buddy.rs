//! The arena's free blocks: a buddy allocator over its 64 KiB pages, each
//! free block a power of two of pages at a page aligned to its size.

use std::collections::BTreeSet;

/// The largest block's order: 2^20 pages, 64 GiB.
pub(super) const MOST_ORDER: usize = 20;

/// The arena's free blocks, by order.
#[derive(Debug)]
pub(super) struct Buddy {
    /// The first pages of the free blocks of each order.
    free: Vec<BTreeSet<usize>>,
}

impl Buddy {
    /// `pages` pages, all free, in the largest aligned blocks they make.
    pub(super) fn new(pages: usize) -> Self {
        let mut free = vec![BTreeSet::new(); MOST_ORDER + 1];
        let mut at = 0;
        while at < pages {
            let order = (0..=MOST_ORDER)
                .rev()
                .find(|&order| at % (1 << order) == 0 && at + (1 << order) <= pages)
                .unwrap_or(0);
            if let Some(blocks) = free.get_mut(order) {
                blocks.insert(at);
            }
            at += 1 << order;
        }
        Self { free }
    }

    /// A free block of 2^`order` pages: the lowest that fits, split from a
    /// larger one when it must be.
    pub(super) fn take(&mut self, order: usize) -> Option<usize> {
        let (mut from, at) = (order..=MOST_ORDER)
            .filter_map(|larger| Some((larger, *self.free.get(larger)?.first()?)))
            .min_by_key(|&(_, at)| at)?;
        self.free.get_mut(from)?.remove(&at);
        while from > order {
            from -= 1;
            self.free.get_mut(from)?.insert(at + (1 << from));
        }
        Some(at)
    }

    /// The block of 2^`order` pages at `at` free again, joined with its
    /// free buddies.
    pub(super) fn give(&mut self, at: usize, order: usize) {
        let (mut at, mut order) = (at, order);
        while order < MOST_ORDER {
            let buddy = at ^ (1 << order);
            if !self
                .free
                .get_mut(order)
                .is_some_and(|blocks| blocks.remove(&buddy))
            {
                break;
            }
            at = at.min(buddy);
            order += 1;
        }
        if let Some(blocks) = self.free.get_mut(order) {
            blocks.insert(at);
        }
    }

    /// The free pages.
    pub(super) fn free_pages(&self) -> usize {
        self.free
            .iter()
            .enumerate()
            .map(|(order, blocks)| blocks.len() << order)
            .sum()
    }
}

/// The order of the block that holds `bytes`: the power of two of pages
/// that holds them, at least one page.
pub(super) fn order_for(bytes: u64) -> usize {
    bytes
        .div_ceil(super::PAGE_BYTES)
        .max(1)
        .checked_next_power_of_two()
        .and_then(|pages| usize::try_from(pages.trailing_zeros()).ok())
        .unwrap_or(usize::MAX)
}
