//! The entries a table's program reads, walked: over plans of entries
//! declared at random, some sharing a descriptor, root constants picking
//! others, a descriptor whose first entry the plan lacks, and bounds below,
//! at and past the last declared, the walk gives in order exactly the
//! entries asked one by one finds read, and the gaps exactly those it finds
//! not read, asking nothing; asking walks every entry to the bound; the
//! walk steps on the descriptors below the bound alone; and the walk of the
//! descriptors read by address answers as the search does.

use ravana_programs::native::{Binding, ResourceKind, RootKind};
use ravana_programs::trace::View;

use super::{ASKED_TESTED, ByAddress, Reads, STEPS_TESTED};
use crate::draw::binder::Fresh;
use crate::draw::plan::{SlotPlan, TablePlan};

/// Repeatable random draws (xorshift).
struct Draws {
    /// The state, never 0.
    state: u64,
}

impl Draws {
    /// The next draw.
    fn next(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }

    /// A draw below `bound`.
    fn below(&mut self, bound: u32) -> u32 {
        u32::try_from(self.next() % u64::from(bound.max(1))).unwrap()
    }
}

/// A binding of a shader resource at dword `offset` of the table in root
/// slot 2.
fn binding(offset: u32) -> Binding {
    Binding {
        kind: ResourceKind::Srv,
        root: RootKind::Table,
        table_offset: offset,
        lower_bound: 0,
        stride: 32,
        descriptor_dwords: 8,
        user_data: 0,
        slot: 2,
    }
}

/// The plan of a program declaring `declared` entries at random dwords
/// below 64 descriptors, some sharing one, and reading the descriptors in
/// `given` by address.
fn plan_drawn(draws: &mut Draws, declared: u32, given: &[(u8, u32)]) -> SlotPlan {
    let bindings: Vec<Binding> = (0..declared.max(1))
        .map(|_| binding(draws.below(64 * 8)))
        .collect();
    let views: [View; 0] = [];
    TablePlan::of(&bindings, &views)
        .given(given)
        .slots
        .swap_remove(0)
}

/// `count` sorted descriptor numbers below 72 a root constant picks, some
/// repeated.
fn picked_drawn(draws: &mut Draws, count: u32) -> Vec<u32> {
    let mut picked: Vec<u32> = (0..count).map(|_| draws.below(72)).collect();
    picked.sort_unstable();
    picked
}

/// The table of `plan` picking `picked`, of as many entries as its last
/// declared descriptor reaches.
fn table<'a>(plan: &'a SlotPlan, picked: &'a [u32]) -> Fresh<'a> {
    Fresh {
        handle: 0,
        count: plan.highest / 8 + 1,
        plan,
        selected: picked,
        stores: false,
    }
}

/// The entries of `table` below `inside` asked one by one: those read and
/// those not.
fn asked(table: &Fresh<'_>, inside: u32) -> (Vec<u32>, Vec<u32>) {
    (0..inside).partition(|&number| table.reads(number))
}

/// Over 2,000 plans drawn at random, with picks and without, each at bounds
/// below, at and past its last declared descriptor, the walk gives the
/// entries read and its gaps those not read, as asking finds them, with no
/// entry asked; asking itself gives the same.
#[test]
fn walks_give_the_entries_asking_finds() {
    let mut draws = Draws {
        state: 0x9E37_79B9_7F4A_7C15,
    };
    for round in 0..2_000 {
        let declared = 1 + draws.below(12);
        let plan = plan_drawn(&mut draws, declared, &[]);
        let picks = if round % 3 == 0 { 0 } else { draws.below(5) };
        let picked = picked_drawn(&mut draws, picks);
        let table = table(&plan, &picked);
        for inside in [0, 1, draws.below(80), table.count, table.count + 9] {
            let (read, unread) = asked(&table, inside);
            ASKED_TESTED.set(0);
            let walked: Vec<u32> = Reads::walked(&table, inside).collect();
            let gaps: Vec<u32> = Reads::walked(&table, inside).unread().collect();
            assert_eq!(ASKED_TESTED.get(), 0);
            assert_eq!(
                (&walked, &gaps),
                (&read, &unread),
                "plan {plan:?} picked {picked:?}"
            );
            let every = Reads::Asked {
                table,
                numbers: 0..inside,
            };
            let every_gaps: Vec<u32> = every.clone().unread().collect();
            assert_eq!((every.collect::<Vec<u32>>(), every_gaps), (read, unread));
        }
    }
}

/// A plan whose first entry of a descriptor is not among its entries does
/// not read that descriptor, walked or asked, unless a root constant
/// picks it.
#[test]
fn a_descriptor_with_no_entry_is_not_read() {
    let mut plan = TablePlan::of(&[binding(8), binding(24)], &[])
        .slots
        .remove(0);
    plan.descriptors.push((5, 7));
    for picked in [vec![], vec![5]] {
        let table = table(&plan, &picked);
        let (read, unread) = asked(&table, 8);
        assert_eq!(Reads::walked(&table, 8).collect::<Vec<u32>>(), read);
        assert_eq!(
            Reads::walked(&table, 8).unread().collect::<Vec<u32>>(),
            unread
        );
    }
    assert_eq!(asked(&table(&plan, &[]), 8).0, [1, 3]);
    assert_eq!(asked(&table(&plan, &[5]), 8).0, [1, 3, 5]);
}

/// A walk steps on the descriptors below its bound alone, asking nothing,
/// its gaps no more, where asking asks every entry to the bound.
#[test]
fn walks_step_on_the_entries_read_alone() {
    let plan = TablePlan::of(&[binding(24), binding(72), binding(160), binding(328)], &[])
        .slots
        .remove(0);
    let table = table(&plan, &[]);
    let counted = |reads: Reads<'_>, gaps: bool| {
        STEPS_TESTED.set(0);
        ASKED_TESTED.set(0);
        let given = if gaps {
            reads.unread().count()
        } else {
            reads.count()
        };
        (given, STEPS_TESTED.get(), ASKED_TESTED.get())
    };
    assert_eq!(counted(Reads::walked(&table, 64), false), (4, 4, 0));
    assert_eq!(counted(Reads::walked(&table, 64), true), (60, 4, 0));
    assert_eq!(counted(Reads::walked(&table, 21), false), (3, 3, 0));
    let every = Reads::Asked {
        table,
        numbers: 0..64,
    };
    assert_eq!(counted(every.clone(), false), (4, 0, 64));
    assert_eq!(counted(every, true), (60, 0, 64));
}

/// Over plans reading descriptors by address drawn at random, the walk of
/// those answers each entry asked in ascending order, with gaps, as the
/// plan's search does.
#[test]
fn the_walk_by_address_answers_as_the_search() {
    let mut draws = Draws {
        state: 0x2545_F491_4F6C_DD1D,
    };
    for _ in 0..500 {
        let count = draws.below(9);
        let given: Vec<(u8, u32)> = (0..count).map(|_| (2, draws.below(40))).collect();
        let declared = 1 + draws.below(12);
        let plan = plan_drawn(&mut draws, declared, &given);
        let mut by_address = ByAddress::of(&plan);
        let mut number = 0;
        while number < 48 {
            assert_eq!(by_address.at(number), plan.by_address(number), "{plan:?}");
            number += 1 + draws.below(3);
        }
    }
}
