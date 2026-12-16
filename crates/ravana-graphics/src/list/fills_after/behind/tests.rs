//! The plan of fills copied in front of their list, with copies of its
//! own: which fills the earlier lists' writes or the card's own ranges
//! reach, out of which copy, how many bytes, and which are left.

use super::{Against, Fill, Planned, Source, Spans, Why, join, meets_sorted, plan, within_sorted};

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

/// The runs of `planned`, each as its fill's piece, its copy's number,
/// where it starts, its bytes and why it is copied.
fn runs_of(planned: &[Planned<Held>]) -> Vec<(usize, u32, u64, u64, Why)> {
    planned
        .iter()
        .map(|planning| {
            (
                planning.fill.into,
                planning.source.0,
                planning.at,
                planning.copied,
                planning.why,
            )
        })
        .collect()
}

/// Plans against no takes.
const NO_TAKES: &[Held] = &[];

/// A fill an earlier list writes is copied out of the copy the write went
/// through, all of what the copy holds of the bytes it reads, cut at the
/// copy's end, the rest left to the processor's fill; one next to the
/// write is not; one two copies over the same bytes wrote takes from each
/// the bytes written through it, the later list's first; one after a
/// write of its own list is counted left.
#[test]
fn fills_are_copied_out_of_the_copies_written() {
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
        takes: NO_TAKES,
    };
    let (planned, left) = plan(fills, |into| into == 15, &against);
    assert_eq!(
        runs_of(&planned),
        [
            (10, 1, 0x1300, 0x10, Why::Lists),
            (11, 1, 0x1F80, 0x40, Why::Lists),
            (13, 3, 0x31F0, 0x10, Why::Lists),
            (13, 2, 0x3180, 0x70, Why::Lists),
            (14, 1, 0x1308, 0x10, Why::Lists),
            (16, 1, 0x1F98, 0x68, Why::Lists),
        ]
    );
    assert_eq!(left, 1);
    let nothing = Against::<Held> {
        through: &[],
        written: &Spans::default(),
        card_own: &[],
        fed: None,
        takes: NO_TAKES,
    };
    let (none, none_left) = plan(fills, |_| false, &nothing);
    assert!(none.is_empty());
    assert_eq!(none_left, 0);
}

/// A fill no earlier list writes is copied out of the fed heap's copy where
/// it meets the card's own ranges, all the heap holds of it; where an
/// earlier list's write through another copy meets the same bytes, the
/// write's copy gives them and the heap only its own ranges past them; no
/// heap copy, nothing.
#[test]
fn fills_of_the_cards_own_ranges_are_copied_out_of_the_heap() {
    let heap = Held(9, 0x10_0000, 0x10_0000);
    let own = [(0x10_2000, 0x10_3000), (0x10_8000, 0x10_8100)];
    let fills = [
        fill(0x10_2F80, 0x100, 0x100, 20),
        fill(0x10_3000, 0x100, 0x100, 21),
        fill(0x10_80F0, 0x20, 0x100, 22),
        fill(0x10_2000, 0x10, 0x100, 23),
        fill(0x10_1FF8, 0x10, 0x100, 24),
    ];
    let earlier = [wrote(Held(4, 0x10_1F00, 0x200), &[(0x10_1FF8, 0x10_2004)])];
    let written = joined(&earlier);
    let against = Against {
        through: &earlier,
        written: &written,
        card_own: &own,
        fed: Some(&heap),
        takes: NO_TAKES,
    };
    let (planned, left) = plan(fills, |_| false, &against);
    assert_eq!(
        runs_of(&planned),
        [
            (20, 9, 0x10_2F80, 0x100, Why::CardOwn),
            (22, 9, 0x10_80F0, 0x20, Why::CardOwn),
            (23, 4, 0x10_2000, 0x4, Why::Lists),
            (23, 9, 0x10_2004, 0xC, Why::CardOwn),
            (24, 4, 0x10_1FF8, 0xC, Why::Lists),
            (24, 9, 0x10_2004, 0x4, Why::CardOwn),
        ]
    );
    assert_eq!(left, 0);
    let unfed = Against::<Held> {
        through: &[],
        written: &Spans::default(),
        card_own: &own,
        fed: None,
        takes: NO_TAKES,
    };
    let (unheld, unheld_left) = plan(fills.into_iter().take(1), |_| false, &unfed);
    assert!(unheld.is_empty());
    assert_eq!(unheld_left, 0);
}

/// A fill meeting a buffer taken as the card's takes the part the take
/// holds out of its copy, though the fill runs past it and nothing of the
/// submission writes it, and before an earlier list's write through a copy
/// over it, which gives the rest.
#[test]
fn fills_of_takes_are_copied_out_of_the_take() {
    let takes = [Held(7, 0x5000, 0x40)];
    let earlier = [wrote(Held(8, 0x4000, 0x2000), &[(0x5000, 0x5100)])];
    let written = joined(&earlier);
    let fills = [
        fill(0x4FF0, 0x100, 0x100, 30),
        fill(0x5000, 0x100, 0x100, 31),
        fill(0x6000, 0x10, 0x100, 32),
    ];
    let alone = Against::<Held> {
        through: &[],
        written: &Spans::default(),
        card_own: &[],
        fed: None,
        takes: &takes,
    };
    let (planned, left) = plan(fills, |_| false, &alone);
    assert_eq!(
        runs_of(&planned),
        [
            (30, 7, 0x5000, 0x40, Why::Takes),
            (31, 7, 0x5000, 0x40, Why::Takes),
        ]
    );
    assert_eq!(left, 0);
    let behind = Against {
        through: &earlier,
        written: &written,
        card_own: &[],
        fed: None,
        takes: &takes,
    };
    let (planned, left) = plan(fills, |_| false, &behind);
    assert_eq!(
        runs_of(&planned),
        [
            (30, 7, 0x5000, 0x40, Why::Takes),
            (30, 8, 0x4FF0, 0x10, Why::Lists),
            (30, 8, 0x5040, 0xB0, Why::Lists),
            (31, 7, 0x5000, 0x40, Why::Takes),
            (31, 8, 0x5040, 0xC0, Why::Lists),
        ]
    );
    assert_eq!(left, 0);
}

/// Spans give the ranges they hold within a range, cut to it, and the gaps
/// they leave in it; sorted ranges likewise.
#[test]
fn spans_give_what_they_hold_and_leave_within_a_range() {
    let mut spans = Spans::default();
    spans.add(0x100, 0x200);
    spans.add(0x300, 0x400);
    assert_eq!(
        spans.within(0x180, 0x380).collect::<Vec<_>>(),
        [(0x180, 0x200), (0x300, 0x380)]
    );
    assert_eq!(spans.within(0x200, 0x300).count(), 0);
    assert_eq!(spans.missing(0x180, 0x380), [(0x200, 0x300)]);
    assert_eq!(
        spans.missing(0, 0x500),
        [(0, 0x100), (0x200, 0x300), (0x400, 0x500)]
    );
    assert_eq!(spans.missing(0x200, 0x300), [(0x200, 0x300)]);
    assert_eq!(spans.missing(0x100, 0x200), Vec::<(u64, u64)>::new());
    let ranges = [(0x100, 0x200), (0x400, 0x500)];
    assert_eq!(
        within_sorted(&ranges, 0x150, 0x450).collect::<Vec<_>>(),
        [(0x150, 0x200), (0x400, 0x450)]
    );
    assert_eq!(within_sorted(&ranges, 0x200, 0x400).count(), 0);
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
