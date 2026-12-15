//! What the allocator holds of its arena: the blocks and small pages
//! handed out, the free blocks, those resting under a storage read, and
//! its own count of the bytes handed out.

use std::collections::{BTreeMap, BTreeSet};

use super::buddy::{Buddy, order_for};
use super::{Count, Locked, PAGE_BYTES, add, breach, exact, round_page};

/// The allocator's page.
pub(super) const PAGE: usize = 0x1_0000;

/// A small page's slot.
pub(super) const SLOT: usize = 0x1000;

/// The slots of a small page.
pub(super) const SLOTS: usize = 16;

/// Which processor a chunk is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    /// A resource map's processor chunk.
    Processor,
    /// A resource map's card chunk.
    Card,
}

impl Side {
    /// The side of a chunk that is the card's when `card`.
    pub(super) fn of(card: bool) -> Self {
        if card { Self::Card } else { Self::Processor }
    }
}

/// A block handed out.
#[derive(Debug, Clone, Copy)]
struct Block {
    /// Its order: 2^order pages.
    order: usize,
    /// The side it was handed out for.
    side: Side,
    /// Its first pages that are committed: its chunk's.
    committed: usize,
}

/// A small page: whether its chunks are the card's, and its slots handed
/// out, a bit each.
#[derive(Debug, Clone, Copy)]
struct Small {
    /// Whether its chunks are the card's.
    card: bool,
    /// Its slots handed out.
    used: u16,
}

/// What the allocator asks of the system: commits and decommits of the
/// arena's pages, each `false` when refused, and whether a storage read not
/// finished writes a range.
#[derive(Debug, Clone, Copy)]
pub(super) struct Calls {
    /// Commits `[at, at + len)`.
    pub(super) commit: fn(usize, usize) -> bool,
    /// Decommits `[at, at + len)`.
    pub(super) decommit: fn(usize, usize) -> bool,
    /// Whether a storage read not finished writes `[at, at + len)`.
    pub(super) writes: fn(usize, usize) -> bool,
}

/// The arena and what is handed out of it.
#[derive(Debug)]
pub(super) struct Arena {
    /// Its first byte.
    base: usize,
    /// Its pages.
    pages: usize,
    /// Its free blocks.
    buddy: Buddy,
    /// The blocks handed out, by first page.
    blocks: BTreeMap<usize, Block>,
    /// The small pages, by page.
    small: BTreeMap<usize, Small>,
    /// The small pages by side, the processor's then the card's, and by
    /// their longest run of free slots, 1 to 16.
    runs: [[BTreeSet<usize>; SLOTS + 1]; 2],
    /// Blocks given back while a storage read still wrote them: first page,
    /// order and committed pages.
    resting: Vec<(usize, usize, usize)>,
    /// The bytes handed out by its own count: blocks by their chunks' bytes
    /// rounded to 64 KiB, small pages by 64 KiB each.
    counted: u64,
    /// The most it hands out by that count: the pool the game asked for.
    capacity: u64,
    /// What it asks of the system.
    calls: Calls,
}

impl Arena {
    /// The arena of `pages` pages from `base`, nothing handed out.
    pub(super) fn new(base: usize, pages: usize, calls: Calls) -> Self {
        Self {
            base,
            pages,
            buddy: Buddy::new(pages),
            blocks: BTreeMap::new(),
            small: BTreeMap::new(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            resting: Vec::new(),
            counted: 0,
            capacity: u64::MAX,
            calls,
        }
    }

    /// Hands out no more than `bytes` by its own count from now on, as the
    /// game's pool held no more pages.
    pub(super) fn cap(&mut self, bytes: u64) {
        self.capacity = bytes;
    }

    /// Whether `bytes` more fit under the capacity; counted when they do
    /// not.
    fn fits(&self, bytes: u64) -> bool {
        let fits = self.counted.saturating_add(bytes) <= self.capacity;
        if !fits {
            add(Count::RefusedCapacity, 1);
        }
        fits
    }

    /// The most it hands out by its own count but for blocks of texture
    /// levels.
    pub(super) fn capacity(&self) -> u64 {
        self.capacity
    }

    /// The bytes handed out by its own count, and the blocks resting.
    pub(super) fn held(&self) -> (u64, usize) {
        (self.counted, self.resting.len())
    }

    /// Its free pages.
    pub(super) fn free_pages(&self) -> usize {
        self.buddy.free_pages()
    }

    /// The address of `page`.
    fn address(&self, page: usize) -> usize {
        self.base + page * PAGE
    }

    /// The page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<usize> {
        let page = address.checked_sub(self.base)? / PAGE;
        (page < self.pages).then_some(page)
    }

    /// Whether `address` lies in the arena.
    pub(super) fn holds(&self, address: usize) -> bool {
        self.page_of(address).is_some()
    }

    /// The page a block handed out starts at `address` on, if one does.
    fn block_at(&self, address: usize) -> Option<(usize, Block)> {
        let page = self
            .page_of(address)
            .filter(|&page| self.address(page) == address)?;
        Some((page, *self.blocks.get(&page)?))
    }

    /// The order of the block handed out at `address`, if one is.
    pub(super) fn block_order(&self, address: usize) -> Option<usize> {
        self.block_at(address).map(|(_, block)| block.order)
    }

    /// Whether a storage read still writes the block of 2^`order` pages at
    /// `page`.
    fn written(&self, page: usize, order: usize) -> bool {
        (self.calls.writes)(self.address(page), PAGE << order)
    }

    /// A block nothing holds any more, its first `committed` pages
    /// committed, goes back to the free ones and its pages to the system,
    /// unless a storage read still writes it: then it rests as it is.
    fn give(&mut self, page: usize, order: usize, committed: usize) {
        if self.written(page, order) {
            self.resting.push((page, order, committed));
            add(Count::Rested, 1);
            return;
        }
        self.decommit(page, committed);
        self.buddy.give(page, order);
    }

    /// The resting blocks whose reads are done go back to the free ones.
    fn settle(&mut self) {
        if self.resting.is_empty() {
            return;
        }
        for (page, order, committed) in std::mem::take(&mut self.resting) {
            if self.written(page, order) {
                self.resting.push((page, order, committed));
            } else {
                self.decommit(page, committed);
                self.buddy.give(page, order);
            }
        }
    }

    /// Commits `pages` pages from `page`, which a hand-out takes from the
    /// free ones; `false` when the system refused.
    fn commit(&self, page: usize, pages: usize) -> bool {
        let done = (self.calls.commit)(self.address(page), pages * PAGE);
        if done {
            add(Count::Commits, 1);
            add(Count::Committed, u64::try_from(pages * PAGE).unwrap_or(0));
        }
        done
    }

    /// The `pages` committed pages from `page`, of a block going back to
    /// the free ones, go back to the system. Refused, they stay committed,
    /// and the next hand-out's commit finds them so.
    fn decommit(&self, page: usize, pages: usize) {
        if pages == 0 {
            return;
        }
        if (self.calls.decommit)(self.address(page), pages * PAGE) {
            add(Count::Decommits, 1);
            add(Count::Decommitted, u64::try_from(pages * PAGE).unwrap_or(0));
        } else {
            breach(format_args!(
                "the system refused to decommit {:#x}+{:#x} of the arena; it stays committed",
                self.address(page),
                pages * PAGE
            ));
        }
    }

    /// A block holding `bytes`, a multiple of 64 KiB, handed out for
    /// `side`: its address, counting `bytes`; `None` when they pass the
    /// capacity, no block is free or its pages could not be committed.
    pub(super) fn block(&mut self, bytes: u64, side: Side) -> Option<usize> {
        self.settle();
        if !self.fits(round_page(bytes)) {
            return None;
        }
        self.take_block(bytes, side)
    }

    /// A block for texture levels holding `bytes`, a multiple of 64 KiB,
    /// handed out for the card as [`Arena::block`] hands one out but past
    /// the capacity too, counted: the game asks for one only once its
    /// pool's budget took the level set's bytes, and makes its texture at
    /// the answer without looking, its own pool holding more pages than
    /// the budget for the slab's blocks and the small sets' whole pages,
    /// which the budget counts only by the bytes they reserve. `None` when
    /// no block is free or its pages could not be committed.
    pub(super) fn level_block(&mut self, bytes: u64) -> Option<usize> {
        self.settle();
        if self.counted.saturating_add(round_page(bytes)) > self.capacity {
            add(Count::PastCapacity, 1);
        }
        self.take_block(bytes, Side::Card)
    }

    /// A block holding `bytes` taken from the free ones for `side` and its
    /// pages committed: its address, counting `bytes`; `None` when no block
    /// is free or the system refused the commit.
    fn take_block(&mut self, bytes: u64, side: Side) -> Option<usize> {
        let order = order_for(bytes);
        let Some(page) = self.buddy.take(order) else {
            add(Count::RefusedRoom, 1);
            return None;
        };
        let committed = usize::try_from(round_page(bytes) / PAGE_BYTES).unwrap_or(usize::MAX);
        if !self.commit(page, committed) {
            self.buddy.give(page, order);
            add(Count::RefusedRoom, 1);
            return None;
        }
        self.blocks.insert(
            page,
            Block {
                order,
                side,
                committed,
            },
        );
        self.counted += round_page(bytes);
        Some(self.address(page))
    }

    /// Gives back the block at `address` handed out for `side` and `bytes`,
    /// as [`given_back`] matches them: the bytes that come off the counts,
    /// none when no block matches, as `what` says loudly.
    pub(super) fn unblock(
        &mut self,
        address: usize,
        bytes: u64,
        side: Side,
        what: &str,
    ) -> Option<u64> {
        let Some((page, block)) = self.block_at(address) else {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} is no block handed out; nothing is given back"
            ));
            return None;
        };
        let room = u64::try_from(PAGE << block.order).unwrap_or(u64::MAX);
        let committed = u64::try_from(block.committed)
            .unwrap_or(u64::MAX)
            .saturating_mul(PAGE_BYTES);
        let freed = given_back(bytes, room, committed, exact()).filter(|_| block.side == side);
        let Some(freed) = freed else {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} does not match the block handed out there ({:?}, {room:#x} bytes, {committed:#x} committed); nothing is given back",
                block.side
            ));
            return None;
        };
        self.blocks.remove(&page);
        self.give(page, block.order, block.committed);
        self.counted = self.counted.saturating_sub(freed);
        Some(freed)
    }

    /// Indexes `page` by its longest run of free slots when `on`, else
    /// takes it out of that index.
    fn index(&mut self, page: usize, small: Small, on: bool) {
        let run = longest_free(small.used).1;
        if run == 0 {
            return;
        }
        let Some(pages) = self
            .runs
            .get_mut(usize::from(small.card))
            .and_then(|runs| runs.get_mut(run))
        else {
            return;
        };
        if on {
            pages.insert(page);
        } else {
            pages.remove(&page);
        }
    }

    /// Notes `page` as the small page `small`, indexed again.
    fn set_small(&mut self, page: usize, small: Small) {
        if let Some(old) = self.small.insert(page, small) {
            self.index(page, old, false);
        }
        self.index(page, small, true);
    }

    /// `slots` slots, 1 to 16, in a small page of the side, from one that
    /// has them if any: their address. A new page adds 64 KiB to the
    /// game's count, and is refused while the count stands at the budget
    /// with nothing allowed past it, `past`.
    pub(super) fn slots(
        &mut self,
        title: &Locked,
        slots: usize,
        card: bool,
        past: u64,
    ) -> Option<usize> {
        if slots < SLOTS {
            let found = (slots..=SLOTS)
                .filter_map(|run| self.runs[usize::from(card)][run].first().copied())
                .min();
            if let Some(page) = found {
                let mut small = *self.small.get(&page)?;
                let slot = first_fit(small.used, slots)?;
                small.used |= slot_bits(slot, slots);
                self.set_small(page, small);
                return Some(self.address(page) + slot * SLOT);
            }
        }
        if past == 0 && title.used() == title.budget() {
            add(Count::RefusedBudget, 1);
            return None;
        }
        self.settle();
        if !self.fits(PAGE_BYTES) {
            return None;
        }
        let Some(page) = self.buddy.take(0) else {
            add(Count::RefusedRoom, 1);
            return None;
        };
        if !self.commit(page, 1) {
            self.buddy.give(page, 0);
            add(Count::RefusedRoom, 1);
            return None;
        }
        title.set_used(title.used().wrapping_add(PAGE_BYTES));
        self.counted += PAGE_BYTES;
        self.set_small(
            page,
            Small {
                card,
                used: slot_bits(0, slots),
            },
        );
        add(Count::SmallPages, 1);
        Some(self.address(page))
    }

    /// Gives back `slots` slots from `address`: a page handed out as a
    /// one-page block becomes a small page first, all its slots handed out;
    /// an emptied small page goes back and takes 64 KiB from the game's
    /// count. A release that does not match what is handed out is refused,
    /// as `what` says loudly.
    pub(super) fn unslot(&mut self, title: &Locked, address: usize, slots: usize, what: &str) {
        let Some(page) = self.page_of(address) else {
            breach(format_args!(
                "{what}: {address:#x} is outside the arena; nothing is given back"
            ));
            return;
        };
        let slot = (address - self.address(page)) / SLOT;
        if slots == 0 || slot + slots > SLOTS || !address.is_multiple_of(SLOT) {
            breach(format_args!(
                "{what}: {slots} slots from {address:#x} do not lie in one small page; nothing is given back"
            ));
            return;
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page).copied() {
                Some(block) if block.order == 0 => {
                    self.blocks.remove(&page);
                    self.set_small(
                        page,
                        Small {
                            card: block.side == Side::Card,
                            used: u16::MAX,
                        },
                    );
                    add(Count::MadeSmall, 1);
                }
                _ => {
                    breach(format_args!(
                        "{what}: {slots} slots from {address:#x}, a page that is no small page; nothing is given back"
                    ));
                    return;
                }
            }
        }
        let Some(mut small) = self.small.get(&page).copied() else {
            return;
        };
        let bits = slot_bits(slot, slots);
        if small.used & bits != bits {
            breach(format_args!(
                "{what}: {slots} slots from {address:#x}, some of them not handed out (page {:#06x}); nothing is given back",
                small.used
            ));
            return;
        }
        small.used &= !bits;
        if small.used != 0 {
            self.set_small(page, small);
            return;
        }
        if let Some(old) = self.small.remove(&page) {
            self.index(page, old, false);
        }
        self.give(page, 0, 1);
        title.release_used(PAGE_BYTES);
        self.counted = self.counted.saturating_sub(PAGE_BYTES);
        add(Count::SmallEmptied, 1);
    }
}

/// The bytes a give-back of `bytes` takes off the counts of a block of
/// `room` bytes, `committed` of them committed: when `exact` its committed
/// bytes, for `bytes` that fill its committed 64 KiB pages and no more;
/// else `bytes` rounded up to 64 KiB, for any it has room for, as before.
/// None for `bytes` that do not match.
pub(super) fn given_back(bytes: u64, room: u64, committed: u64, exact: bool) -> Option<u64> {
    if exact {
        (bytes.div_ceil(PAGE_BYTES) == committed / PAGE_BYTES).then_some(committed)
    } else {
        (room >= round_page(bytes)).then_some(round_page(bytes))
    }
}

/// The longest run of free slots in a small page's `used`: its start and
/// length.
pub(super) fn longest_free(used: u16) -> (usize, usize) {
    let (mut best, mut at, mut run) = ((0, 0), 0, 0);
    for slot in 0..SLOTS {
        if used >> slot & 1 == 0 {
            if run == 0 {
                at = slot;
            }
            run += 1;
            if run > best.1 {
                best = (at, run);
            }
        } else {
            run = 0;
        }
    }
    best
}

/// The first run of `slots` free slots in a small page's `used`.
pub(super) fn first_fit(used: u16, slots: usize) -> Option<usize> {
    (0..=SLOTS.checked_sub(slots)?).find(|&slot| used & slot_bits(slot, slots) == 0)
}

/// The bits of `slots` slots from `slot`.
pub(super) fn slot_bits(slot: usize, slots: usize) -> u16 {
    u16::try_from(((1_u32 << slots) - 1) << slot).unwrap_or(u16::MAX)
}
