//! The plan of fills copied in front of their list, with copies of its
//! own: which fills the earlier lists' writes or the card's own ranges
//! reach, out of which copy, how many bytes, and which are left.

use super::{Against, Fill, Source, Spans, Why, join, meets_sorted, plan};

/// A copy as the plan sees it: its number, first address and bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held(u32, u64, u64);

impl Source for Held {
    /// Its first address and bytes.
    fn span(&self) -> (u64, u64) {
        (self.1, self.2)
    }

    /// Whether both have one number.
    fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// Writes of title `ranges` through `copy`.
fn wrote(copy: Held, ranges: &[(u64, u64)]) -> (Held, Spans) {
    let mut spans = Spans::default();
    for &(from, to) in ranges {
        spans.add(from, to);
    }
    (copy, spans)
}

/// The writes of `through`, joined.
fn joined(through: &[(Held, Spans)]) -> Spans {
    let mut all = Spans::default();
    for (_, spans) in through {
        all.join(spans);
    }
    all
}

/// A fill of `read` bytes from `from` into a piece of `length` bytes at
/// processor address `into`.
const fn fill(from: u64, read: u64, length: u64, into: usize) -> Fill {
    Fill {
        from,
        read,
        length,
        into,
    }
}

/// A fill an earlier list writes is copied out of the copy the write went
/// through, its whole piece where the copy holds it, cut to the copy's end
/// where it does not; one next to the write is not, nor one whose writes
/// went through two copies, nor one past what its copy holds, nor one
/// after a write of its own list; those are counted left.
#[test]
fn fills_are_copied_out_of_the_copy_written() {
    let earlier = [
        wrote(
            Held(1, 0x1000, 0x1000),
            &[(0x1300, 0x1310), (0x1F90, 0x1FA0)],
        ),
        wrote(Held(2, 0x3000, 0x1000), &[(0x3100, 0x3200)]),
        wrote(Held(3, 0x3000, 0x2000), &[(0x31F0, 0x3210)]),
    ];
    let fills = [
        fill(0x1300, 0x10, 0x100, 10),
        fill(0x1F80, 0x40, 0x10000, 11),
        fill(0x1310, 0x10, 0x100, 12),
        fill(0x3180, 0x80, 0x100, 13),
        fill(0x1308, 0x10, 0x100, 14),
        fill(0x1300, 0x10, 0x100, 15),
        fill(0x1F98, 0x70, 0x100, 16),
    ];
    let written = joined(&earlier);
    let against = Against {
        through: &earlier,
        written: &written,
        card_own: &[],
        fed: None,
    };
    let (planned, left) = plan(fills, |into| into == 15, &against);
    let taken: Vec<(usize, u32, u64, Why)> = planned
        .iter()
        .map(|planning| {
            (
                planning.fill.into,
                planning.source.0,
                planning.copied,
                planning.why,
            )
        })
        .collect();
    assert_eq!(
        taken,
        [
            (10, 1, 0x100, Why::Lists),
            (11, 1, 0x80, Why::Lists),
            (14, 1, 0x100, Why::Lists)
        ]
    );
    assert_eq!(left, 3);
    let nothing = Against::<Held> {
        through: &[],
        written: &Spans::default(),
        card_own: &[],
        fed: None,
    };
    let (none, none_left) = plan(fills, |_| false, &nothing);
    assert!(none.is_empty());
    assert_eq!(none_left, 0);
}

/// A fill no earlier list writes is copied out of the fed heap's copy where
/// it meets the card's own ranges and the copy holds it, and left where the
/// heap has no copy; an earlier list's write goes first.
#[test]
fn fills_of_the_cards_own_ranges_are_copied_out_of_the_heap() {
    let heap = Held(9, 0x10_0000, 0x10_0000);
    let own = [(0x10_2000, 0x10_3000), (0x10_8000, 0x10_8100)];
    let fills = [
        fill(0x10_2F80, 0x100, 0x100, 20),
        fill(0x10_3000, 0x100, 0x100, 21),
        fill(0x10_80F0, 0x20, 0x100, 22),
        fill(0x10_2000, 0x10, 0x100, 23),
    ];
    let earlier = [wrote(Held(4, 0x10_2000, 0x100), &[(0x10_2000, 0x10_2010)])];
    let written = joined(&earlier);
    let against = Against {
        through: &earlier,
        written: &written,
        card_own: &own,
        fed: Some(&heap),
    };
    let (planned, left) = plan(fills, |_| false, &against);
    let taken: Vec<(usize, u32, Why)> = planned
        .iter()
        .map(|planning| (planning.fill.into, planning.source.0, planning.why))
        .collect();
    assert_eq!(
        taken,
        [
            (20, 9, Why::CardOwn),
            (22, 9, Why::CardOwn),
            (23, 4, Why::Lists)
        ]
    );
    assert_eq!(left, 0);
    let unfed = Against::<Held> {
        through: &[],
        written: &Spans::default(),
        card_own: &own,
        fed: None,
    };
    let (unheld, unheld_left) = plan(fills.into_iter().take(1), |_| false, &unfed);
    assert!(unheld.is_empty());
    assert_eq!(unheld_left, 1);
}

/// Writes join by copy, and sorted ranges meet only what they overlap.
#[test]
fn writes_join_by_copy() {
    let mut earlier = vec![wrote(Held(1, 0, 0x1000), &[(0x100, 0x200)])];
    join(
        &mut earlier,
        &[
            wrote(Held(1, 0, 0x1000), &[(0x200, 0x280)]),
            wrote(Held(2, 0, 0x1000), &[(0x800, 0x900)]),
        ],
    );
    assert_eq!(earlier.len(), 2);
    assert!(earlier[0].1.meets(0x27F, 0x280));
    assert!(!earlier[0].1.meets(0x280, 0x300));
    let ranges = [(0x100, 0x200), (0x400, 0x500)];
    assert!(meets_sorted(&ranges, 0x1FF, 0x300));
    assert!(!meets_sorted(&ranges, 0x200, 0x400));
    assert!(meets_sorted(&ranges, 0x300, 0x401));
    assert!(!meets_sorted(&ranges, 0x500, 0x600));
    assert!(!meets_sorted(&ranges, 0x150, 0x150));
}
