//! The copy queue's runs worked out from sorted copies
//! (`RAVANA_COPY_PLANS_SORTED`). A send whose copies write each buffer in
//! rising order, none sharing a byte with another, is one run as given.
//! Otherwise its copies are sorted by the buffer they write and where:
//! copies that share no byte with another go in whatever run is current,
//! a copy all of whose bytes later copies write is left out, and only the
//! copies left that share a byte with another are put in runs in the
//! order cut, one beginning the next run where it meets a byte an earlier
//! copy of the run writes. Each run's copies go up sorted by where they
//! write, so those that go on where the one before ended join.

use super::Spans;

/// The most buffers a send's copies may write for its copies to be taken
/// as one run as given.
const MOST_WRITTEN: usize = 8;

/// A copy as the planner sees it: the buffer it writes by its address,
/// where its bytes start and end there, and its place in the send.
type Item = (usize, u64, u64, usize);

/// What becomes of a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Left out: later copies write all of its bytes, or it has none.
    Out,
    /// Kept, sharing no byte with another copy kept.
    Apart,
    /// Kept, sharing a byte with another copy kept.
    Shared,
}

/// A send's runs: places in its copies, run after run.
#[derive(Debug, Default)]
pub(super) struct Runs {
    /// The places, run after run.
    order: Vec<usize>,
    /// Where each run ends in `order`.
    ends: Vec<usize>,
}

impl From<Vec<Vec<usize>>> for Runs {
    /// The runs `lists` gives, one list each, in order.
    fn from(lists: Vec<Vec<usize>>) -> Self {
        let mut runs = Self::default();
        for list in lists {
            runs.order.extend(list);
            runs.close();
        }
        runs
    }
}

impl Runs {
    /// The runs, in order.
    pub(super) fn each(&self) -> impl Iterator<Item = &[usize]> {
        let starts = std::iter::once(0).chain(self.ends.iter().copied());
        starts
            .zip(self.ends.iter().copied())
            .filter_map(|(start, end)| self.order.get(start..end))
    }

    /// Ends the run being made, when it holds any place.
    fn close(&mut self) {
        if self.ends.last().copied().unwrap_or(0) < self.order.len() {
            self.ends.push(self.order.len());
        }
    }
}

/// What the planner keeps from one send to the next on a thread, so a
/// send makes nothing new.
#[derive(Debug, Default)]
pub(super) struct Planner {
    /// The copies, sorted.
    items: Vec<Item>,
    /// Each copy's fate, by its place in the send.
    fates: Vec<Fate>,
    /// The bytes the copies of a group written later than one hold.
    later: Spans,
    /// The bytes the shared copies of the run being made write, by buffer.
    run: Vec<(usize, Spans)>,
}

impl Planner {
    /// The runs of `copies`, each the buffer it writes by its address, the
    /// offset there and its bytes, in the order their bytes were taken.
    pub(super) fn runs(&mut self, copies: &[(usize, u64, u64)]) -> Runs {
        let mut runs = Runs::default();
        if copies.is_empty() {
            return runs;
        }
        if in_order(copies) {
            runs.order.extend(0..copies.len());
            runs.close();
            return runs;
        }
        self.sort(copies);
        let shared = self.settle();
        if shared {
            self.split(copies, &mut runs);
        } else {
            runs.order.extend(
                self.items
                    .iter()
                    .map(|&(.., place)| place)
                    .filter(|&place| self.fates.get(place) == Some(&Fate::Apart)),
            );
            runs.close();
        }
        runs
    }

    /// Takes `copies` in, each with bytes, sorted by the buffer written and
    /// where, every copy apart until [`Planner::settle`] says otherwise and
    /// those without bytes left out.
    fn sort(&mut self, copies: &[(usize, u64, u64)]) {
        self.items.clear();
        self.fates.clear();
        self.fates.resize(copies.len(), Fate::Apart);
        for (place, &(to, at, length)) in copies.iter().enumerate() {
            match at.checked_add(length) {
                Some(end) if length > 0 => self.items.push((to, at, end, place)),
                _ => {
                    if let Some(fate) = self.fates.get_mut(place) {
                        *fate = Fate::Out;
                    }
                }
            }
        }
        self.items.sort_unstable_by_key(|&(to, at, ..)| (to, at));
    }

    /// Settles the fate of each group of sorted copies that share bytes
    /// with one another in one buffer: the newest first, a copy whose bytes
    /// those after it all write is left out, and where more than one is
    /// left, they are shared. Whether any copy is.
    fn settle(&mut self) -> bool {
        let mut shared = false;
        let mut start = 0;
        while start < self.items.len() {
            let Some(&(to, _, mut reach, _)) = self.items.get(start) else {
                break;
            };
            let mut end = start + 1;
            while let Some(&(other, at, until, _)) = self.items.get(end) {
                if other != to || at >= reach {
                    break;
                }
                reach = reach.max(until);
                end += 1;
            }
            if end - start > 1 {
                shared |= self.settle_group(start, end);
            }
            start = end;
        }
        shared
    }

    /// Settles the group of sorted copies `start..end`, which share bytes in
    /// one buffer, as [`Planner::settle`] says. Whether more than one is
    /// kept. The group is left sorted newest first.
    fn settle_group(&mut self, start: usize, end: usize) -> bool {
        let Some(group) = self.items.get_mut(start..end) else {
            return false;
        };
        group.sort_unstable_by_key(|&(.., place)| std::cmp::Reverse(place));
        self.later = Spans::default();
        let mut kept = 0;
        for &(_, at, until, place) in group.iter() {
            let fate = if self.later.covers(at, until) {
                Fate::Out
            } else {
                self.later.add(at, until);
                kept += 1;
                Fate::Apart
            };
            if let Some(slot) = self.fates.get_mut(place) {
                *slot = fate;
            }
        }
        if kept < 2 {
            return false;
        }
        for &(.., place) in group.iter() {
            if let Some(fate) = self.fates.get_mut(place)
                && *fate == Fate::Apart
            {
                *fate = Fate::Shared;
            }
        }
        true
    }

    /// Puts the copies kept in runs in the order cut: a shared copy that
    /// meets a byte a shared copy of the run being made writes begins the
    /// next run; a copy apart goes in the run being made. Each run is then
    /// sorted by the buffer written and where.
    fn split(&mut self, copies: &[(usize, u64, u64)], runs: &mut Runs) {
        self.run.clear();
        for (place, &(to, at, length)) in copies.iter().enumerate() {
            match self.fates.get(place) {
                Some(Fate::Apart) => runs.order.push(place),
                Some(Fate::Shared) => {
                    let end = at.saturating_add(length);
                    let meets = self
                        .run
                        .iter()
                        .find(|(buffer, _)| *buffer == to)
                        .is_some_and(|(_, spans)| spans.meets(at, end));
                    if meets {
                        runs.close();
                        self.run.clear();
                    }
                    if let Some((_, spans)) = self.run.iter_mut().find(|(buffer, _)| *buffer == to)
                    {
                        spans.add(at, end);
                    } else {
                        let mut spans = Spans::default();
                        spans.add(at, end);
                        self.run.push((to, spans));
                    }
                    runs.order.push(place);
                }
                _ => {}
            }
        }
        runs.close();
        let mut start = 0;
        for &end in &runs.ends {
            if let Some(run) = runs.order.get_mut(start..end) {
                run.sort_unstable_by_key(|&place| {
                    copies.get(place).map_or((0, 0), |&(to, at, _)| (to, at))
                });
            }
            start = end;
        }
    }
}

/// Whether `copies` write each buffer in rising order with bytes, none
/// sharing a byte with the one before it in that buffer, at most
/// [`MOST_WRITTEN`] buffers written: then no copy shares a byte with
/// another and they are one run as given.
fn in_order(copies: &[(usize, u64, u64)]) -> bool {
    let mut ends = [(0_usize, 0_u64); MOST_WRITTEN];
    let mut known = 0;
    for &(to, at, length) in copies {
        let Some(end) = at.checked_add(length).filter(|_| length > 0) else {
            return false;
        };
        if let Some((_, last)) = ends
            .get_mut(..known)
            .and_then(|ends| ends.iter_mut().find(|(buffer, _)| *buffer == to))
        {
            if at < *last {
                return false;
            }
            *last = end;
            continue;
        }
        let Some(slot) = ends.get_mut(known) else {
            return false;
        };
        *slot = (to, end);
        known += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{Planner, in_order};

    /// Copies that write each buffer in rising order with bytes, buffers
    /// interleaved, are one run as given; a step back, a copy of no bytes or
    /// a ninth buffer is not.
    #[test]
    fn copies_in_order_are_one_run_as_given() {
        let given = [(1, 0, 16), (2, 0, 16), (1, 16, 16), (2, 64, 8), (1, 40, 8)];
        assert!(in_order(&given));
        let runs = Planner::default().runs(&given);
        assert_eq!(runs.each().collect::<Vec<_>>(), [[0, 1, 2, 3, 4]]);
        assert!(!in_order(&[(1, 16, 16), (1, 0, 16)]));
        assert!(!in_order(&[(1, 0, 16), (1, 8, 16)]));
        assert!(!in_order(&[(1, 0, 16), (1, 16, 0)]));
        assert!(!in_order(&[(1, u64::MAX, 2)]));
        let many: Vec<(usize, u64, u64)> = (0..9).map(|to| (to, 0, 16)).collect();
        assert!(!in_order(&many));
        assert!(in_order(&many[..8]));
    }

    /// The same cases the runs of copies in cut order are held to: a copy
    /// all of whose bytes later copies write is left out, and one sharing a
    /// byte with an earlier copy of its run begins the next.
    #[test]
    fn sorted_runs_write_each_byte_once() {
        let mut planner = Planner::default();
        let mut runs = |copies: &[(usize, u64, u64)]| -> Vec<Vec<usize>> {
            planner.runs(copies).each().map(<[usize]>::to_vec).collect()
        };
        assert_eq!(runs(&[]), Vec::<Vec<usize>>::new());
        assert_eq!(
            runs(&[(1, 16, 16), (1, 0, 16), (2, 0, 16)]),
            [vec![1, 0, 2]]
        );
        assert_eq!(runs(&[(1, 0, 16), (1, 0, 16)]), [vec![1]]);
        assert_eq!(
            runs(&[(1, 0, 32), (1, 8, 8), (1, 0, 8)]),
            [vec![0], vec![2, 1]]
        );
        assert_eq!(runs(&[(1, 8, 8), (1, 0, 32)]), [vec![1]]);
        assert_eq!(
            runs(&[(1, 0, 16), (2, 0, 16), (1, 8, 16), (2, 16, 4)]),
            [vec![0, 1], vec![2, 3]]
        );
        assert_eq!(runs(&[(1, 0, 0), (1, 32, 8), (1, 0, 8)]), [vec![2, 1]]);
    }

    /// Random sends of copies that overlap, touch, nest and come out of
    /// order, into a few buffers, put up run after run, each run's copies
    /// written in its order and then backwards, leave the bytes that
    /// writing every copy in cut order leaves, and no run writes a byte
    /// twice.
    #[test]
    fn sorted_runs_leave_the_bytes_the_order_cut_leaves() {
        let mut seed = 0x2545_F491_u64;
        let mut next = |below: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % below
        };
        let mut planner = Planner::default();
        for round in 0..500 {
            let count = 1 + next(80);
            let shape = next(4);
            let copies: Vec<(usize, u64, u64)> = (0..count)
                .map(|place| {
                    let to = usize::try_from(next(3)).unwrap();
                    let (at, length) = match shape {
                        0 => (place * 16, 16),
                        1 => (next(32) * 8, 8 + next(3) * 8),
                        2 => (next(256), 1 + next(64)),
                        _ => (next(16) * 16, next(4) * 16),
                    };
                    (to, at, length)
                })
                .collect();
            let mut wanted = vec![[0_u64; 2048]; 3];
            for (place, &(to, at, length)) in copies.iter().enumerate() {
                for byte in at..at + length {
                    wanted[to][usize::try_from(byte).unwrap()] = u64::try_from(place).unwrap() + 1;
                }
            }
            let runs = planner.runs(&copies);
            for backwards in [false, true] {
                let mut card = vec![[0_u64; 2048]; 3];
                for run in runs.each() {
                    let mut written = vec![[false; 2048]; 3];
                    let order: Vec<usize> = if backwards {
                        run.iter().rev().copied().collect()
                    } else {
                        run.to_vec()
                    };
                    for place in order {
                        let (to, at, length) = copies[place];
                        for byte in at..at + length {
                            let byte = usize::try_from(byte).unwrap();
                            assert!(
                                !written[to][byte],
                                "round {round}: a run writes a byte twice"
                            );
                            written[to][byte] = true;
                            card[to][byte] = u64::try_from(place).unwrap() + 1;
                        }
                    }
                }
                assert_eq!(card, wanted, "round {round}, backwards {backwards}");
            }
        }
    }
}
