//! Trackers of ranges the card's side keeps its own records of (the
//! descriptor heaps): each hands out the byte ranges written since it last
//! handed them out, by 4 KiB parts where the log knows them.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use crate::log::{LOG, WHOLE};
use crate::quiet::{BLOCK, address_of};
use crate::{ask, settings};

/// Bytes of a part of a page.
const PART: usize = 0x1000;

/// One tracked range.
#[derive(Debug)]
pub struct Tracker {
    /// Its first byte.
    start: usize,
    /// Its bytes.
    len: usize,
    /// Whether it may be view memory, asked of the guards.
    views: bool,
    /// Per page, the stamp of the last write handed out.
    seen: HashMap<u64, u64>,
}

impl Tracker {
    /// Tracks `[start, start + len)`; `None` when the range is empty, its
    /// end overflows, or a first query of it cannot say.
    pub fn track(start: usize, len: usize, views: bool) -> Option<Self> {
        let end = start.checked_add(len)?;
        if len == 0 {
            return None;
        }
        let mut found = Vec::new();
        ask::query(start, end, views, &mut found)?;
        Some(Self {
            start,
            len,
            views,
            seen: HashMap::new(),
        })
    }

    /// The byte ranges of `[from, to)`, cut to the tracked range, written
    /// since they were last handed out, joined where they touch, into
    /// `out`. A page only partly inside `[from, to)` stays changed, so a
    /// later take reads its other bytes.
    pub fn take(&mut self, from: usize, to: usize, out: &mut Vec<(usize, usize)>) {
        out.clear();
        let from = from.max(self.start);
        let to = to.min(self.start + self.len);
        if from >= to {
            return;
        }
        let mut found = Vec::new();
        if ask::query(from, to, self.views, &mut found).is_none() {
            return;
        }
        let parts = settings::get().take_parts.load(Ordering::Relaxed);
        let mut changed = Vec::new();
        for (page, stamp) in found {
            let last_seen = self.seen.get(&page).copied().unwrap_or(0);
            if stamp <= last_seen {
                continue;
            }
            let base = address_of(page);
            let page_start = base.max(self.start);
            let page_end = (base + BLOCK).min(self.start + self.len);
            if page_end <= from || page_start >= to {
                continue;
            }
            if page_start >= from && page_end <= to {
                self.seen.insert(page, stamp);
            }
            changed.push((page, last_seen));
        }
        let log = LOG.read();
        for (page, last_seen) in changed {
            let mask = if parts && last_seen != 0 {
                log.parts_since(page, last_seen)
            } else {
                WHOLE
            };
            let base = address_of(page);
            for part in 0..16 {
                if mask & (1 << part) == 0 {
                    continue;
                }
                let low = (base + part * PART).max(from);
                let high = (base + (part + 1) * PART).min(to);
                if low >= high {
                    continue;
                }
                match out.last_mut() {
                    Some(run) if run.1 == low => run.1 = high,
                    _ => out.push((low, high)),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Tracker;
    use crate::quiet::BLOCK;
    use crate::tests::{Watched, poke, serial};

    /// Case 8.9.69: what is taken again is what was written, by 4 KiB parts
    /// once a page was taken, joined where parts touch.
    #[test]
    fn takes_what_was_written() {
        let _serial = serial();
        let memory = Watched::new(4);
        let base = memory.base;
        let mut tracker = Tracker::track(base, 4 * BLOCK, false).unwrap();
        let mut out = Vec::new();
        for page in 0..4 {
            poke(memory.at(page, 100), 1);
        }
        tracker.take(base, base + 4 * BLOCK, &mut out);
        assert_eq!(out, vec![(base, base + 4 * BLOCK)]);
        tracker.take(base, base + 4 * BLOCK, &mut out);
        assert_eq!(out, Vec::new());
        for offset in [BLOCK + 5000, BLOCK + 8192, BLOCK + 65_535, 2 * BLOCK] {
            poke(base + offset, 2);
        }
        tracker.take(base, base + 4 * BLOCK, &mut out);
        assert_eq!(
            out,
            vec![
                (base + BLOCK + 0x1000, base + BLOCK + 0x3000),
                (base + 2 * BLOCK - 0x1000, base + 2 * BLOCK + 0x1000),
            ]
        );
        poke(base + 2 * BLOCK + 0x3000, 3);
        let mut found = Vec::new();
        crate::ask::query(base, base + 4 * BLOCK, false, &mut found).unwrap();
        poke(base + 2 * BLOCK + 0x7000, 3);
        tracker.take(base, base + 4 * BLOCK, &mut out);
        assert_eq!(
            out,
            vec![
                (base + 2 * BLOCK + 0x3000, base + 2 * BLOCK + 0x4000),
                (base + 2 * BLOCK + 0x7000, base + 2 * BLOCK + 0x8000),
            ]
        );
    }
}
