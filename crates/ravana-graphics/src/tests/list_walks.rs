//! Tables read through lists walk the entries their programs read alone,
//! `RAVANA_LIST_READS_ONLY`: on a title heap as large as the card's view
//! heap, the same binds with the switch off and on give the same words,
//! note the same slots made, read in place and read elsewhere, in the same
//! calls, and leave the same entries readied, for a sparse table past the
//! mirrored slots made, held at its place and read by a program picking
//! two more, its records filled anew elsewhere and found by them, a table
//! in the mirrored slots some of whose card views show older records, so
//! the list names those elsewhere, the same read with
//! `RAVANA_STAGED_MIRRORED` off, a table reaching past the heap's end, and
//! a wide table reading eight of its 128 entries. Off, each bind asks of
//! every entry the heap holds whether the program reads it, twice when the
//! list was held and three times when it is new at the table's place; on,
//! it asks none and steps on the entries read alone, as often. A bench, run
//! by hand in release, times binds of the wide table's list held and binds
//! making it, the switch off and on in turn.

use std::ffi::c_void;

use ravana_programs::native::{Binding, ResourceKind, RootKind};

use super::method;
use super::table_lists::{Count, buffer, fill_again, large_heap, on_256, readying};
use crate::descriptor::copy::simple;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::write::shader_resource;
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::heap_pass::{SLOTS_NOTED_TESTED, SlotsNoted};
use crate::draw::plan::{SlotPlan, TablePlan};
use crate::draw::reads::{ASKED_TESTED, READS_ONLY_TESTED, STEPS_TESTED};
use crate::draw::run::CardHeaps;
use crate::draw::tables::{Covered, FreshKey, records_hash_at};
use crate::host::Host;
use crate::list::host::HostList;
use crate::object::Object;

/// What one bind of a table through its list left: its words, the slots
/// each call noting a table's slots noted with whether they were read and
/// kept, the entries the readying held at the table's place covers, the
/// entries asked whether they are read and the entries read a walk stepped
/// on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bound {
    /// The words.
    words: Vec<u32>,
    /// The slots noted, a call each.
    noted: Vec<SlotsNoted>,
    /// The entries the readying covers.
    covered: Option<Covered>,
    /// The entries asked.
    asked: u64,
    /// The entries stepped on.
    steps: u64,
}

impl Bound {
    /// What both ways of walking must leave alike: all but the counts.
    fn left(&self) -> (&[u32], &[SlotsNoted], Option<Covered>) {
        (&self.words, &self.noted, self.covered)
    }
}

/// The plan of a table whose program reads shader resources at the
/// descriptors `read`, the last its highest, and those of `given` by
/// address, from root slot 1.
fn plan_reading(read: &[u32], given: &[u32]) -> SlotPlan {
    let bindings: Vec<Binding> = read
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
    TablePlan::of(&bindings, &[])
        .given(&given)
        .slots
        .swap_remove(0)
}

/// The table of `plan`'s descriptors from title slot `slot` of `state`,
/// with the descriptors `picked` a root constant picks, for a stage that
/// does not store.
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

/// Writes into each of `slots` of `state` a typed view of 64 elements of
/// the buffer `object`, from an element the slot picks, so the records of
/// slots 32 apart alone are alike.
pub(super) fn write_typed(
    state: &DescriptorHeap,
    object: *mut c_void,
    slots: impl Iterator<Item = u32>,
) {
    for slot in slots {
        let mut typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
        typed[4] = (slot % 32) * 64;
        let handle = state.handle(slot).unwrap();
        unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    }
}

/// Binds `table`, from title slot `slot` of `state`, through its list on
/// `card`: what the bind left, the readying read at the table's place.
fn bind(card: &mut CardHeaps<'_>, state: &DescriptorHeap, slot: u32, table: &Fresh<'_>) -> Bound {
    SLOTS_NOTED_TESTED.set(Some(Vec::new()));
    ASKED_TESTED.set(0);
    STEPS_TESTED.set(0);
    let words = card.list(table).unwrap().to_vec();
    let asked = ASKED_TESTED.get();
    let steps = STEPS_TESTED.get();
    let noted = SLOTS_NOTED_TESTED.take().unwrap();
    let start = state.handle(slot).unwrap();
    let inside = table.count.min(state.count() - slot);
    let key = FreshKey {
        handle: start as u64,
        count: table.count,
        hash: unsafe { records_hash_at(start, inside) } ^ table.plan.by_address_key(),
        written: card.list.scratch.written(),
    };
    let covered = card
        .list
        .listed
        .get(&key)
        .and_then(|(_, ready)| ready)
        .map(|ready| ready.entries);
    Bound {
        words,
        noted,
        covered,
        asked,
        steps,
    }
}

/// The places of the tables the test binds: the sparse table past the
/// mirrored slots and where its records are filled anew, the table in the
/// mirrored slots read with `RAVANA_STAGED_MIRRORED` and the one read
/// without, the table reaching past the heap's end and the wide table.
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
}

/// The plans the test reads its tables with: the sparse table's, giving
/// its descriptor 4 by address, the mirrored tables', the one reaching
/// past the heap's end and the wide table's.
#[derive(Debug)]
struct Plans {
    /// The sparse table's.
    sparse: SlotPlan,
    /// The mirrored tables'.
    mirrored: SlotPlan,
    /// The one reaching past the heap's end.
    end: SlotPlan,
    /// The wide table's.
    wide: SlotPlan,
}

/// Binds the test's tables on a list of its own through `host` with the
/// switch as `walked` says: the sparse table made, held, held for a
/// program picking two more and found by its records elsewhere; the
/// mirrored table with `RAVANA_STAGED_MIRRORED` made and held; the other
/// without it; the table reaching past the heap's end; and the wide table
/// made and held. What each bind left, in that order.
fn binds(
    (host, views, state): (&'static Host, *mut c_void, &DescriptorHeap),
    (places, plans): (Places, &Plans),
    walked: bool,
) -> Vec<Bound> {
    READS_ONLY_TESTED.set(Some(walked));
    crate::draw::lists::TESTED.set((true, false));
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    let picked = [2, 7];
    let sparse = (&plans.sparse, &[][..]);
    let mut bound = Vec::new();
    for (slot, plan) in [
        (places.sparse, sparse),
        (places.sparse, sparse),
        (places.sparse, (&plans.sparse, &picked[..])),
        (places.again, sparse),
    ] {
        bound.push(bind(&mut card, state, slot, &table_at(state, slot, plan)));
    }
    let mirrored = (&plans.mirrored, &[][..]);
    crate::descriptor::staged::MIRRORED_TESTED.set(true);
    for _ in 0..2 {
        let table = table_at(state, places.mirrored, mirrored);
        bound.push(bind(&mut card, state, places.mirrored, &table));
    }
    crate::descriptor::staged::MIRRORED_TESTED.set(false);
    let table = table_at(state, places.unmirrored, mirrored);
    bound.push(bind(&mut card, state, places.unmirrored, &table));
    let table = table_at(state, places.end, (&plans.end, &[][..]));
    bound.push(bind(&mut card, state, places.end, &table));
    for _ in 0..2 {
        let table = table_at(state, places.wide, (&plans.wide, &[][..]));
        bound.push(bind(&mut card, state, places.wide, &table));
    }
    assert!(list.reset().is_ok());
    crate::draw::lists::TESTED.set((false, false));
    READS_ONLY_TESTED.set(None);
    bound
}

/// Writes typed views into the 32 mirrored slots from `first`, then copies
/// over the records of slots `first + 3`, `first + 7` and `first + 10`
/// those of the slots 16 on, other views, the copies left to the rounds,
/// so the card views there show older records.
pub(super) fn mirrored_with_older(state: &DescriptorHeap, object: *mut c_void, first: u32) {
    write_typed(state, object, first..first + 32);
    crate::descriptor::copy::TESTED.set(true);
    for at in [3, 7, 10] {
        let to = state.handle(first + at).unwrap();
        let from = state.handle(first + 16 + at).unwrap();
        unsafe { simple(std::ptr::null_mut(), 1, to, from, 0) };
    }
    crate::descriptor::copy::TESTED.set(false);
}

/// The test's tables bound with the switch off and on, as the module says,
/// after a first run with it on, so both runs compared find what binds
/// leave for every list, the staged views and the copies of the title's
/// memory, made already: the same words, slots noted and entries readied a
/// bind; off, each entry the heap holds asked whether it is read twice or
/// three times a bind, and on none, the entries read stepped on as often.
#[test]
fn lists_walking_the_entries_read_alone_bind_alike() {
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
    };
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_typed(
        state,
        object,
        (places.sparse..places.sparse + 24).filter(|at| at % 6 != 2),
    );
    fill_again(state, (places.sparse, 24), &[places.again]);
    mirrored_with_older(state, object, places.mirrored);
    mirrored_with_older(state, object, places.unmirrored);
    write_typed(state, object, places.end..state.count());
    write_typed(state, object, places.wide..places.wide + 128);
    let plans = Plans {
        sparse: plan_reading(&[1, 4, 5, 11, 17, 23], &[4]),
        mirrored: plan_reading(&[0, 1, 3, 7, 10, 12], &[]),
        end: plan_reading(&[0, 2, 4, 6, 9], &[]),
        wide: plan_reading(&[3, 17, 30, 44, 61, 80, 99, 127], &[]),
    };
    readying(true);
    binds((host, views, state), (places, &plans), true);
    let asking = binds((host, views, state), (places, &plans), false);
    let walking = binds((host, views, state), (places, &plans), true);
    readying(false);
    let elsewhere: Vec<u32> = walking[4]
        .noted
        .iter()
        .filter(|&&(_, read, keep)| read && keep)
        .flat_map(|(slots, ..)| slots.iter().copied())
        .collect();
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    for (number, (off, on)) in asking.iter().zip(&walking).enumerate() {
        assert_eq!(off.left(), on.left(), "bind {number}");
    }
    assert_eq!(elsewhere, [43, 47, 50]);
    let asked: Vec<u64> = asking.iter().map(|bound| bound.asked).collect();
    let stepped: Vec<(u64, u64)> = walking
        .iter()
        .map(|bound| (bound.asked, bound.steps))
        .collect();
    assert_eq!(asked, [72, 48, 48, 72, 39, 26, 39, 15, 384, 256]);
    assert_eq!(
        stepped,
        [
            (0, 18),
            (0, 12),
            (0, 16),
            (0, 18),
            (0, 18),
            (0, 12),
            (0, 18),
            (0, 9),
            (0, 24),
            (0, 16)
        ]
    );
}

/// Binds held a round of the bench.
const HELD_BINDS: u32 = 4_000;

/// Places a round of the bench makes a list at.
const MADE_PLACES: u32 = 32;

/// Rounds of the bench, the switch off and on in turn.
const BENCH_ROUNDS: usize = 16;

/// The median of `times`, sorted on the way.
pub(super) fn median(times: &mut [f64]) -> f64 {
    times.sort_by(f64::total_cmp);
    times.get(times.len() / 2).copied().unwrap_or(0.0)
}

/// A bench, with `--ignored --nocapture` in release: a table of 128 entries
/// past the mirrored slots whose program reads 8, its views readied as play
/// readies them, bound by one list after another with the switch off and on
/// in turn, 16 rounds: each round makes the list, binds it held 4,000 times
/// and makes lists of the same records filled anew at 32 places, lists not
/// found by their records; it tells the microseconds a held bind and a bind
/// making its list took at the median of each way, and the paired ratios of
/// on to off.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn lists_walking_bench() {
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
    let start = on_256(&title);
    let object = buffer(start);
    write_typed(state, object, wide..wide + 128);
    let places: Vec<u32> = (0..MADE_PLACES).map(|at| wide + 128 * (at + 1)).collect();
    fill_again(state, (wide, 128), &places);
    let plan = plan_reading(&[3, 17, 30, 44, 61, 80, 99, 127], &[]);
    readying(true);
    let mut held = [Vec::new(), Vec::new()];
    let mut made = [Vec::new(), Vec::new()];
    for round in 0..BENCH_ROUNDS {
        let walked = round % 2 == 1;
        READS_ONLY_TESTED.set(Some(walked));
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
        held[usize::from(walked)].push(began.elapsed().as_secs_f64() * 1e6 / f64::from(HELD_BINDS));
        let began = std::time::Instant::now();
        for &place in &places {
            card.list.listed.begin_bind();
            assert!(
                card.list(&table_at(state, place, (&plan, &[][..])))
                    .is_some()
            );
        }
        made[usize::from(walked)]
            .push(began.elapsed().as_secs_f64() * 1e6 / f64::from(MADE_PLACES));
        assert!(list.reset().is_ok());
    }
    READS_ONLY_TESTED.set(None);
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
            "lists walking bench, a bind {name}: off {:.3} us, on {:.3} us at the median, on to off paired {:.3} (range {:.3}-{:.3}, {} pairs)",
            median(&mut times[0]),
            median(&mut times[1]),
            median(&mut ratios),
            ratios.first().copied().unwrap_or(0.0),
            ratios.last().copied().unwrap_or(0.0),
            ratios.len()
        );
    }
}
