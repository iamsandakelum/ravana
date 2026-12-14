//! Ravana's own record of placeholder memory, kept under the compatibility
//! layer, whose query of a region tells no placeholder: the ranges
//! reserved as placeholders, less the views mapped into them, and those
//! views by start with their lengths. Splits and joins of placeholders
//! leave the ranges as they are; a release takes its range out.

use std::collections::BTreeMap;

/// The record.
#[derive(Debug, Default)]
pub(super) struct Places {
    /// Placeholder ranges, start to end, apart from one another.
    ranges: BTreeMap<usize, usize>,
    /// Views mapped into placeholder memory, start to length.
    views: BTreeMap<usize, usize>,
}

impl Places {
    /// An empty record.
    pub(super) const fn new() -> Self {
        Self {
            ranges: BTreeMap::new(),
            views: BTreeMap::new(),
        }
    }

    /// Notes `[start, end)` as placeholder memory, joined with the ranges
    /// it overlaps or touches.
    pub(super) fn add(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        let touched: Vec<(usize, usize)> = self
            .ranges
            .range(..=end)
            .rev()
            .take_while(|&(_, &last)| last >= start)
            .map(|(&first, &last)| (first, last))
            .collect();
        let (mut start, mut end) = (start, end);
        for (first, last) in touched {
            self.ranges.remove(&first);
            start = start.min(first);
            end = end.max(last);
        }
        self.ranges.insert(start, end);
    }

    /// Takes `[start, end)` out of the placeholder ranges.
    fn remove(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        let cut: Vec<(usize, usize)> = self
            .ranges
            .range(..end)
            .rev()
            .take_while(|&(_, &last)| last > start)
            .map(|(&first, &last)| (first, last))
            .collect();
        for (first, last) in cut {
            self.ranges.remove(&first);
            if first < start {
                self.ranges.insert(first, start);
            }
            if last > end {
                self.ranges.insert(end, last);
            }
        }
    }

    /// Whether `address` lies in placeholder memory.
    pub(super) fn holds(&self, address: usize) -> bool {
        self.ranges
            .range(..=address)
            .next_back()
            .is_some_and(|(_, &end)| address < end)
    }

    /// Notes a view of `len` bytes mapped at `start` into placeholder
    /// memory.
    pub(super) fn mapped(&mut self, start: usize, len: usize) {
        self.remove(start, start.saturating_add(len));
        self.views.insert(start, len);
    }

    /// Notes that the view at `start` was unmapped, its range left a
    /// placeholder.
    pub(super) fn unmapped(&mut self, start: usize) {
        if let Some(len) = self.views.remove(&start) {
            self.add(start, start.saturating_add(len));
        }
    }

    /// Notes that `[start, end)` was released: no placeholder or view of
    /// Ravana's is left there.
    pub(super) fn released(&mut self, start: usize, end: usize) {
        self.remove(start, end);
        let gone: Vec<usize> = self.views.range(start..end).map(|(&at, _)| at).collect();
        for at in gone {
            self.views.remove(&at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Places;

    /// Ranges join where they touch or overlap and are cut where views
    /// are mapped; an unmapped view's range is a placeholder again; a
    /// release takes its range and the views in it out; empty ranges
    /// change nothing.
    #[test]
    fn keeps_placeholder_ranges() {
        let mut places = Places::new();
        places.add(0x1_0000, 0x3_0000);
        places.add(0x3_0000, 0x4_0000);
        places.add(0x2_0000, 0x5_0000);
        places.add(0x9_0000, 0x9_0000);
        assert!(!places.holds(0xffff));
        assert!(places.holds(0x1_0000) && places.holds(0x4_ffff));
        assert!(!places.holds(0x5_0000) && !places.holds(0x9_0000));
        places.mapped(0x2_0000, 0x2_0000);
        assert!(places.holds(0x1_ffff) && places.holds(0x4_0000));
        assert!(!places.holds(0x2_0000) && !places.holds(0x3_ffff));
        places.unmapped(0x2_0000);
        assert!(places.holds(0x2_0000) && places.holds(0x3_ffff));
        places.unmapped(0x2_0000);
        places.mapped(0x1_0000, 0x1_0000);
        places.released(0x1_0000, 0x3_0000);
        places.unmapped(0x1_0000);
        assert!(!places.holds(0x1_0000) && !places.holds(0x2_ffff));
        assert!(places.holds(0x3_0000) && places.holds(0x4_ffff));
        places.released(0, usize::MAX);
        assert!(!places.holds(0x3_0000));
    }
}
