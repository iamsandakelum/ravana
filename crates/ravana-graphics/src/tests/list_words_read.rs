//! Tables read through lists make the words their programs read alone,
//! `RAVANA_LIST_WORDS_READ`: on a title heap as large as the card's view
//! heap, the same binds with the switch off and on give the same word at
//! every entry a program's code reads through the list or its plan
//! declares, note the same slots made, read in place and read elsewhere,
//! and leave the same entries readied; every other word is the null slot,
//! and the word the passes after a program make for such an entry when they
//! look in its tables, as the fill light does, is the one the list made
//! with the switch off. So for a sparse table past the mirrored slots whose
//! code reads a word between its declared entries and its last declared
//! one, made, held and found by its records filled anew elsewhere, and read
//! by a program picking two entries more; a table in the mirrored slots
//! some of whose card views show older records, read with
//! `RAVANA_STAGED_MIRRORED` and without; a table reaching past the heap's
//! end; a wide table of 128 entries reading 9; and a table of a program
//! whose reads are not known, as a replacement's. Off, a list made makes a
//! word for each of its entries; on, for those listed alone, the counts a
//! bind. In a process of its own, with `RAVANA_BUFFER_RECORDS`: a table's
//! binds with records read and not give the same words but the null slot
//! for the entries whose records read by address, the word the passes after
//! a program make for such an entry being the one the list made with
//! records not read; the same slots are noted and the same words made, and
//! those entries are not readied. A bench, run by hand in release, times
//! binds of the wide table's list held and binds making it, the switch off
//! and on in turn.

use std::ffi::c_void;

use ravana_programs::native::{Binding, ResourceKind, RootKind};

use super::list_walks::{median, mirrored_with_older, write_typed};
use super::method;
use super::table_lists::{Count, buffer, fill_again, large_heap, on_256, readying};
use crate::descriptor::heap::DescriptorHeap;
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::heap_pass::{SLOTS_NOTED_TESTED, SlotsNoted};
use crate::draw::listing::{self, Listing, WORDS_READ_TESTED};
use crate::draw::plan::{SlotPlan, TablePlan};
use crate::draw::run::{CardHeaps, READIED_TESTED, WORDS_MADE_TESTED};
use crate::draw::tables::Covered;
use crate::host::Host;
use crate::list::host::HostList;
use crate::object::Object;

/// What one bind of a table through its list left: its words, the slots
/// each call noting a table's slots noted with whether they were read and
/// kept, the entries the readying held at the table's place covers, the
/// words its list made, and each entry whose word the list left out with
/// the word made for it again afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bound {
    /// The words.
    words: Vec<u32>,
    /// The slots noted, a call each.
    noted: Vec<SlotsNoted>,
    /// The entries the readying covers.
    covered: Option<Covered>,
    /// The words the list made.
    made: u64,
    /// The entries left out, each with its word made again.
    left_out: Vec<(u32, u32)>,
}

/// The plan of a table whose program declares shader resources at the
/// descriptors `declared`, the last its highest, reads those of `given`
/// by address, and whose code reads the list words of `reads`, none where
/// they are not known, from root slot 1.
fn plan_reading(declared: &[u32], given: &[u32], reads: Option<&[u32]>) -> SlotPlan {
    let bindings: Vec<Binding> = declared
        .iter()
        .map(|&number| Binding {
            kind: ResourceKind::Srv,
            root: RootKind::Table,
            table_offset: 8 * number,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 8,
            user_data: 0,
            slot: 1,
        })
        .collect();
    let given: Vec<(u8, u32)> = given.iter().map(|&number| (1, number)).collect();
    let reads: Option<Vec<(u8, u32)>> =
        reads.map(|reads| reads.iter().map(|&number| (1, number)).collect());
    TablePlan::of(&bindings, &[])
        .given(&given)
        .lists_read(reads.as_deref())
        .slots
        .swap_remove(0)
}

/// The table of `plan`'s descriptors from title slot `slot` of `state`,
/// its program picking `picked`, for a stage that does not store.
fn table_at<'a>(
    state: &DescriptorHeap,
    slot: u32,
    (plan, picked): (&'a SlotPlan, &'a [u32]),
) -> Fresh<'a> {
    Fresh {
        handle: state.handle(slot).unwrap() as u64,
        count: plan.highest / 8 + 1,
        plan,
        selected: picked,
        stores: false,
    }
}

/// Binds `table` through its list on `card`: what the bind left, the
/// readying read at the table's place under the key the list holds it by,
/// and each word it left out made again as the passes after a program make
/// it.
fn bind(card: &mut CardHeaps<'_>, table: &Fresh<'_>) -> Bound {
    card.list.listed.begin_bind();
    SLOTS_NOTED_TESTED.set(Some(Vec::new()));
    WORDS_MADE_TESTED.set(0);
    let words = card.list(table).unwrap().to_vec();
    let made = WORDS_MADE_TESTED.get();
    let noted = SLOTS_NOTED_TESTED.take().unwrap();
    let key = card.list_key(table).unwrap();
    let covered = card
        .list
        .listed
        .get(&key)
        .and_then(|(_, ready)| ready)
        .map(|ready| ready.entries);
    let listed: Vec<u32> = Listing::of(table, table.count).collect();
    let left_out = (0..table.count)
        .filter(|number| !listed.contains(number))
        .map(|number| {
            assert!(!listing::makes(table.plan, number));
            let word = card.listed_word((table.handle, table.count), table.plan, number);
            (number, word.unwrap())
        })
        .collect();
    Bound {
        words,
        noted,
        covered,
        made,
        left_out,
    }
}

/// The places of the tables the test binds: the sparse table past the
/// mirrored slots and where its records are filled anew, the table in the
/// mirrored slots read with `RAVANA_STAGED_MIRRORED` and the one read
/// without, the table reaching past the heap's end, the wide table and
/// the table whose program's reads are not known.
#[derive(Debug, Clone, Copy)]
struct Places {
    /// The sparse table.
    sparse: u32,
    /// Its records filled anew.
    again: u32,
    /// The table in the mirrored slots, read with the switch.
    mirrored: u32,
    /// The same, read without.
    unmirrored: u32,
    /// The table reaching past the heap's end.
    end: u32,
    /// The wide table.
    wide: u32,
    /// The table whose program's reads are not known.
    unknown: u32,
}

/// The plans the test reads its tables with: the sparse table's, giving
/// its descriptor 4 by address and reading word 9 between its declared
/// entries; one of the same entries for a program picking two more; the
/// mirrored tables'; the one reaching past the heap's end; the wide
/// table's; and one whose reads are not known.
#[derive(Debug)]
struct Plans {
    /// The sparse table's.
    sparse: SlotPlan,
    /// The sparse table's for a program picking entries.
    picking: SlotPlan,
    /// The mirrored tables'.
    mirrored: SlotPlan,
    /// The one reaching past the heap's end.
    end: SlotPlan,
    /// The wide table's.
    wide: SlotPlan,
    /// The one whose reads are not known.
    unknown: SlotPlan,
}

/// The list words the sparse table's program reads: one between its
/// declared entries and its last declared one among them.
const SPARSE_READS: [u32; 5] = [1, 5, 9, 11, 23];

/// The list words the program picking entries of the sparse table reads.
const PICKING_READS: [u32; 2] = [1, 9];

/// The list words the mirrored tables' program reads.
const MIRRORED_READS: [u32; 4] = [0, 2, 3, 12];

/// The list words the program of the table reaching past the heap's end
/// reads, one past the heap's end among them.
const END_READS: [u32; 3] = [0, 1, 6];

/// The list words the wide table's program reads.
const WIDE_READS: [u32; 3] = [3, 50, 127];

/// The list words each bind's program reads, in the order of the binds.
const BIND_READS: [&[u32]; 11] = [
    &SPARSE_READS,
    &SPARSE_READS,
    &SPARSE_READS,
    &PICKING_READS,
    &MIRRORED_READS,
    &MIRRORED_READS,
    &MIRRORED_READS,
    &END_READS,
    &WIDE_READS,
    &WIDE_READS,
    &[],
];

impl Plans {
    /// The test's plans.
    fn new() -> Self {
        let sparse = [1, 4, 5, 11, 17, 23];
        let wide = [3, 17, 30, 44, 61, 80, 99, 127];
        Self {
            sparse: plan_reading(&sparse, &[4], Some(&SPARSE_READS)),
            picking: plan_reading(&sparse, &[], Some(&PICKING_READS)),
            mirrored: plan_reading(&[0, 1, 3, 7, 10, 12], &[], Some(&MIRRORED_READS)),
            end: plan_reading(&[0, 2, 4, 6, 9], &[], Some(&END_READS)),
            wide: plan_reading(&wide, &[], Some(&WIDE_READS)),
            unknown: plan_reading(&sparse, &[], None),
        }
    }
}

/// Binds the test's tables on a list of its own through `host` with the
/// switch as `on` says: the sparse table made, held, found by its records
/// elsewhere and read by the program picking two more; the mirrored table
/// with `RAVANA_STAGED_MIRRORED` made and held; the other without it; the
/// table reaching past the heap's end; the wide table made and held; and
/// the table whose program's reads are not known. What each bind left, in
/// that order.
fn binds(
    (host, views, state): (&'static Host, *mut c_void, &DescriptorHeap),
    (places, plans): (Places, &Plans),
    on: bool,
) -> Vec<Bound> {
    WORDS_READ_TESTED.set(Some(on));
    crate::draw::lists::TESTED.set((true, false));
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    let alone = |plan| (plan, &[][..]);
    let picked = [2, 7];
    let mut bound = Vec::new();
    for (slot, read) in [
        (places.sparse, alone(&plans.sparse)),
        (places.sparse, alone(&plans.sparse)),
        (places.again, alone(&plans.sparse)),
        (places.sparse, (&plans.picking, &picked[..])),
    ] {
        bound.push(bind(&mut card, &table_at(state, slot, read)));
    }
    crate::descriptor::staged::MIRRORED_TESTED.set(true);
    for _ in 0..2 {
        let table = table_at(state, places.mirrored, alone(&plans.mirrored));
        bound.push(bind(&mut card, &table));
    }
    crate::descriptor::staged::MIRRORED_TESTED.set(false);
    for (slot, plan) in [
        (places.unmirrored, &plans.mirrored),
        (places.end, &plans.end),
        (places.wide, &plans.wide),
        (places.wide, &plans.wide),
        (places.unknown, &plans.unknown),
    ] {
        bound.push(bind(&mut card, &table_at(state, slot, alone(plan))));
    }
    assert!(list.reset().is_ok());
    crate::draw::lists::TESTED.set((false, false));
    WORDS_READ_TESTED.set(None);
    bound
}

/// The test's tables bound with the switch off and on, as the module says,
/// after a first run with it off, so both runs compared find what binds
/// leave for every list and every word, the staged views and the copies of
/// the title's memory, made already: at each entry a list makes on, every
/// word its program's code reads among them, the same word, the rest the
/// null slot on and, made again, the word made off; the same slots noted
/// and entries readied; off, a word made for every entry of a list made,
/// and on for its listed entries alone.
#[test]
fn lists_making_the_words_read_alone_bind_alike() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 600;
    let places = Places {
        sparse: past,
        again: past + 64,
        mirrored: 40,
        unmirrored: 140,
        end: state.count() - 5,
        wide: past + 200,
        unknown: past + 400,
    };
    let title = vec![0_u8; 8192 + 256];
    let object = buffer(on_256(&title));
    write_typed(
        state,
        object,
        (places.sparse..places.sparse + 24).filter(|at| at % 6 != 2),
    );
    fill_again(state, (places.sparse, 24), &[places.again]);
    write_typed(state, object, places.unknown..places.unknown + 24);
    mirrored_with_older(state, object, places.mirrored);
    mirrored_with_older(state, object, places.unmirrored);
    write_typed(state, object, places.end..state.count());
    write_typed(state, object, places.wide..places.wide + 128);
    let plans = Plans::new();
    let null = host.views().null_slot();
    readying(true);
    binds((host, views, state), (places, &plans), false);
    let off = binds((host, views, state), (places, &plans), false);
    let on = binds((host, views, state), (places, &plans), true);
    readying(false);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    for (number, (off, on)) in off.iter().zip(&on).enumerate() {
        assert_eq!(off.words.len(), on.words.len(), "bind {number}");
        for (place, (&was, &now)) in (0_u32..).zip(off.words.iter().zip(&on.words)) {
            match on.left_out.iter().find(|&&(left, _)| left == place) {
                Some(&(_, again)) => {
                    assert_eq!(now, null, "bind {number} entry {place}");
                    assert_eq!(again, was, "bind {number} entry {place} made again");
                }
                None => assert_eq!(now, was, "bind {number} entry {place}"),
            }
        }
        assert_eq!(off.noted, on.noted, "bind {number}");
        assert_eq!(off.covered, on.covered, "bind {number}");
        assert!(off.left_out.is_empty(), "bind {number}");
        let read_left_out = on
            .left_out
            .iter()
            .find(|(left, _)| BIND_READS[number].contains(left));
        assert_eq!(read_left_out, None, "bind {number}");
    }
    let made = |bound: &[Bound]| bound.iter().map(|bound| bound.made).collect::<Vec<_>>();
    assert_eq!(made(&off), [24, 0, 0, 24, 13, 0, 13, 10, 128, 0, 24]);
    assert_eq!(made(&on), [7, 0, 0, 24, 7, 0, 7, 6, 9, 0, 24]);
    let left_out: Vec<usize> = on.iter().map(|bound| bound.left_out.len()).collect();
    assert_eq!(left_out, [17, 17, 17, 0, 6, 6, 6, 4, 119, 119, 0]);
}

/// Binds held a round of the bench.
const HELD_BINDS: u32 = 4_000;

/// Places a round of the bench makes a list at.
const MADE_PLACES: u32 = 32;

/// Rounds of the bench, the switch off and on in turn.
const BENCH_ROUNDS: usize = 16;

/// A bench, with `--ignored --nocapture` in release: a table of 128 entries
/// past the mirrored slots whose program declares 8 and whose code reads 9
/// words, its views readied as play readies them, bound by one list after
/// another with the switch off and on in turn, 16 rounds: each round makes
/// the list, binds it held 4,000 times and makes lists of the same records
/// filled anew at 32 places, lists not found by their records; it tells the
/// microseconds a held bind and a bind making its list took at the median
/// of each way, and the paired ratios of on to off.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn lists_making_words_bench() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let wide = pc.sizing().mirrored + 800;
    let title = vec![0_u8; 8192 + 256];
    let object = buffer(on_256(&title));
    write_typed(state, object, wide..wide + 128);
    let places: Vec<u32> = (0..MADE_PLACES).map(|at| wide + 128 * (at + 1)).collect();
    fill_again(state, (wide, 128), &places);
    let plan = Plans::new().wide;
    readying(true);
    let mut held = [Vec::new(), Vec::new()];
    let mut made = [Vec::new(), Vec::new()];
    for round in 0..BENCH_ROUNDS {
        let on = round % 2 == 1;
        WORDS_READ_TESTED.set(Some(on));
        let mut list = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut list,
            title: [views.expose_provenance(), 0],
        };
        let table = table_at(state, wide, (&plan, &[][..]));
        assert!(card.list(&table).is_some());
        let began = std::time::Instant::now();
        for _ in 0..HELD_BINDS {
            card.list.listed.begin_bind();
            assert!(card.list(&table).is_some());
        }
        held[usize::from(on)].push(began.elapsed().as_secs_f64() * 1e6 / f64::from(HELD_BINDS));
        let began = std::time::Instant::now();
        for &place in &places {
            card.list.listed.begin_bind();
            assert!(
                card.list(&table_at(state, place, (&plan, &[][..])))
                    .is_some()
            );
        }
        made[usize::from(on)].push(began.elapsed().as_secs_f64() * 1e6 / f64::from(MADE_PLACES));
        assert!(list.reset().is_ok());
    }
    WORDS_READ_TESTED.set(None);
    readying(false);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    for (name, times) in [("held", &mut held), ("made", &mut made)] {
        let mut ratios: Vec<f64> = times[1]
            .iter()
            .zip(&times[0])
            .map(|(on, off)| on / off)
            .collect();
        println!(
            "lists making words bench, a bind {name}: off {:.3} us, on {:.3} us at the median, on to off paired {:.3} (range {:.3}-{:.3}, {} pairs)",
            median(&mut times[0]),
            median(&mut times[1]),
            median(&mut ratios),
            ratios.first().copied().unwrap_or(0.0),
            ratios.last().copied().unwrap_or(0.0),
            ratios.len()
        );
    }
}

/// The child test of lists of records read by address, in a process of
/// its own.
const RECORD_WORDS_CHILD: &str = "tests::list_words_read::record_words_child";

/// In a process of its own: lists give the entries whose records read by
/// address the null slot and bind alike otherwise, [`record_words_child`].
#[test]
fn lists_of_records_read_by_address_bind_alike_otherwise() {
    crate::tests::in_own_process(RECORD_WORDS_CHILD);
}

/// The body of [`lists_of_records_read_by_address_bind_alike_otherwise`], on
/// a title heap as large as the card's view heap: a sparse table past the
/// mirrored slots of placed raw views in the fed heap and typed views of a
/// buffer object, whose program reads five entries through their records,
/// three of them by address, and one more of the fed heap through its view.
/// Bound through its list with records not read and then read, each on a
/// list of its own: the same words but the null slot for the three, whose
/// words the passes after a program make are those the list made without
/// records; the same slots noted and words made; the three not readied.
#[test]
fn record_words_child() {
    if !crate::tests::own_process(RECORD_WORDS_CHILD) {
        return;
    }
    let Some((_turn, host)) = super::records::begin_records() else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some(fed) = super::records::fed_heap(host, 0x1E_8000_0000, |_| {}) else {
        return;
    };
    crate::memory::address::pass(host);
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 600;
    let title = vec![0_u8; 8192 + 256];
    let object = buffer(on_256(&title));
    write_typed(state, object, [2, 5, 9].map(|at| past + at).into_iter());
    for (number, at) in [(1, 0x100), (4, 0x200), (6, 0x300), (11, 0x400)] {
        super::records::placed_raw(state, past + number, fed + at, 64);
    }
    let by_address = [1, 4, 6];
    assert!(
        by_address
            .iter()
            .all(|&number| super::records::read_by_address(state, past + number))
    );
    let declared = [1, 2, 4, 5, 6, 9, 11];
    let bindings: Vec<Binding> = declared
        .iter()
        .map(|&number| Binding {
            kind: ResourceKind::Srv,
            root: RootKind::Table,
            table_offset: 8 * number,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 4,
            user_data: 0,
            slot: 1,
        })
        .collect();
    let plan = TablePlan::of(&bindings, &[])
        .lists_read(Some(&declared.map(|number| (1, number))))
        .records(&[1, 2, 4, 6, 9].map(|number| (1, number)))
        .slots
        .swap_remove(0);
    readying(true);
    WORDS_READ_TESTED.set(Some(true));
    let table = table_at(state, past, (&plan, &[]));
    let title_heaps = [views.expose_provenance(), 0];
    let bind_with = |records: bool| {
        crate::draw::records::TESTED.store(records, std::sync::atomic::Ordering::Relaxed);
        let mut list = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        };
        READIED_TESTED.set(0);
        let bound = bind(&mut card, &table);
        let readied = READIED_TESTED.get();
        let again: Vec<u32> = by_address
            .iter()
            .map(|&number| card.listed_word((table.handle, table.count), &plan, number))
            .collect::<Option<_>>()
            .unwrap();
        assert!(list.reset().is_ok());
        (bound, readied, again)
    };
    let (off, off_readied, _) = bind_with(false);
    let (on, on_readied, again) = bind_with(true);
    readying(false);
    WORDS_READ_TESTED.set(None);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    let null = host.views().null_slot();
    for (number, (&was, &now)) in (0_u32..).zip(off.words.iter().zip(&on.words)) {
        if by_address.contains(&number) {
            assert_eq!(now, null, "entry {number}");
        } else {
            assert_eq!(now, was, "entry {number}");
        }
    }
    let made_again: Vec<u32> = by_address
        .iter()
        .map(|&number| off.words[usize::try_from(number).unwrap()])
        .collect();
    assert_eq!(again, made_again);
    assert_eq!(off.noted, on.noted);
    assert_eq!(off.made, on.made);
    assert_eq!((off_readied, on_readied), (7, 4));
}
