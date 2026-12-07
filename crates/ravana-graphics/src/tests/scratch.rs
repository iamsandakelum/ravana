//! Spec 05 3.25.2 to 3.25.4 with values of their own: the scratch slots
//! lists on the card hold, counted as such until they come back; a take
//! that finds no run free waiting for those, and only for those, for as
//! long as it is let; a list giving back at once the slots of its blocks
//! its commands did not read; and the runs of many lists given back in one
//! step, the tables made in them forgotten only at their reset.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::descriptor::heap::heap_of;
use crate::descriptor::scratch::{Ring, Scratch};
use crate::draw::tables::FreshKey;
use crate::list::host::{HostList, SLOT_BLOCK, SlotReturns};
use crate::object::S_OK;

/// Spec 05 3.25.2 and 3.25.3: a ring counts no more slots on the card than
/// it has taken, and takes them off as lists on the card give theirs back;
/// slots given back twice count once.
#[test]
fn rings_count_the_slots_on_the_card() {
    let mut ring = Ring::new(64);
    assert_eq!(ring.take(40), Some(0));
    ring.fly(50);
    assert_eq!((ring.in_use(), ring.flying()), (40, 40));
    assert_eq!(ring.give_back(0, 10), 10);
    ring.landed(10);
    assert_eq!((ring.in_use(), ring.flying()), (30, 30));
    assert_eq!(ring.give_back(0, 10), 0);
    assert_eq!(ring.take(24), Some(40));
    assert_eq!((ring.in_use(), ring.flying(), ring.slots()), (54, 30, 64));
    ring.landed(40);
    assert_eq!(ring.flying(), 0);
}

/// Spec 05 3.25.4: a take that finds no run free while lists on the card
/// hold slots waits for them, and has its run as soon as one of those
/// lists gives its slots back, long before its time is up.
#[test]
fn a_take_waits_for_slots_on_the_card() {
    let scratch = Arc::new(Scratch::new(64));
    assert_eq!(scratch.take(64), Some(0));
    scratch.fly(64);
    let giver = Arc::clone(&scratch);
    let giving = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        giver.give_back_runs([(16, 16)], 16);
    });
    let started = Instant::now();
    let taken = scratch.take_waiting(16, Duration::from_secs(5));
    let waited = started.elapsed();
    giving.join().unwrap();
    assert_eq!(taken, Some(16));
    assert!(waited < Duration::from_secs(4), "waited {waited:?}");
    assert_eq!(scratch.held(), (64, 48));
}

/// Spec 05 3.25.4: with every slot held by lists still recorded, which no
/// landing gives back, a take that finds no run free waits for nothing
/// and is refused at once, as is a take of no slots whatever the card
/// holds.
#[test]
fn a_take_waits_for_nothing_off_the_card() {
    let scratch = Scratch::new(64);
    assert_eq!(scratch.take(64), Some(0));
    let started = Instant::now();
    assert_eq!(scratch.take_waiting(8, Duration::from_secs(5)), None);
    let off_the_card = started.elapsed();
    scratch.fly(64);
    let started = Instant::now();
    assert_eq!(scratch.take_waiting(0, Duration::from_secs(5)), None);
    let none_asked = started.elapsed();
    assert!(
        off_the_card < Duration::from_secs(4),
        "waited {off_the_card:?}"
    );
    assert!(none_asked < Duration::from_secs(4), "waited {none_asked:?}");
    assert_eq!(scratch.held(), (64, 64));
}

/// Spec 05 3.25.4: a wait for slots on the card lasts no longer than it is
/// let; with lists on the card that do not come back, the take is
/// refused once its time is up, and a take let no time never waits.
#[test]
fn a_wait_for_slots_ends_in_its_time() {
    let scratch = Scratch::new(64);
    assert_eq!(scratch.take(64), Some(0));
    scratch.fly(64);
    let started = Instant::now();
    assert_eq!(scratch.take_waiting(8, Duration::from_millis(30)), None);
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(30), "waited {waited:?}");
    assert!(waited < Duration::from_secs(4), "waited {waited:?}");
    let started = Instant::now();
    assert_eq!(scratch.take_waiting(8, Duration::ZERO), None);
    assert!(started.elapsed() < Duration::from_secs(4));
}

/// Spec 05 3.25.4: a wait ends once the lists left on the card hold too
/// few slots for the run: slots that came back but make no run long enough
/// leave the take refused without waiting out its time.
#[test]
fn a_wait_ends_when_the_card_holds_too_few() {
    let scratch = Arc::new(Scratch::new(64));
    for first in [0, 16, 32, 48] {
        assert_eq!(scratch.take(16), Some(first));
    }
    scratch.fly(32);
    let giver = Arc::clone(&scratch);
    let giving = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        giver.give_back_runs([(32, 16)], 16);
    });
    let started = Instant::now();
    let taken = scratch.take_waiting(24, Duration::from_secs(5));
    let waited = started.elapsed();
    giving.join().unwrap();
    assert_eq!(taken, None);
    assert!(waited < Duration::from_secs(4), "waited {waited:?}");
    assert_eq!(scratch.held(), (48, 16));
}

/// On the card, spec 05 3.25.3: a list that starts a new block gives back
/// at once the slots of the block before that its commands did not read,
/// and the rest of its last block as it closes; the slots it read stay
/// taken until the card has run it, then come back whole.
#[test]
fn lists_hold_only_the_slots_their_commands_read() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, views) = super::descriptor::heap(0, 1_000, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        panic!("no card side of a view heap");
    };
    let mut list = HostList::fresh(host).unwrap();
    let first = list.take_slots(&card, 10).unwrap();
    let one_block = card.scratch_held();
    let next = list.take_slots(&card, SLOT_BLOCK - 4).unwrap();
    let two_blocks = (card.scratch_held(), list.slots_held());
    assert!(list.close().is_ok());
    let closed = (card.scratch_held(), list.slots_held());
    list.let_slots_go();
    let gone = (card.scratch_held(), list.slots_held());
    assert!(list.reset().is_ok());
    drop(list);
    drop(card);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    assert!(first >= 1_000);
    assert_eq!(next, first + SLOT_BLOCK);
    assert_eq!(one_block, (SLOT_BLOCK, 0));
    assert_eq!(two_blocks, ((10 + SLOT_BLOCK, 0), 10 + SLOT_BLOCK));
    assert_eq!(closed, ((10 + SLOT_BLOCK - 4, 0), 10 + SLOT_BLOCK - 4));
    assert_eq!(gone, ((0, 0), 0));
}

/// A small generator of the numbers the ring tests draw from, the same
/// every run.
struct Draws(u64);

impl Draws {
    /// The next number below `below`, at least 1.
    fn below(&mut self, below: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 % u64::from(below.max(1))).unwrap()
    }
}

/// A ring gives back a run in one step as it gave back slot by slot:
/// against a flag per slot kept beside it, through takes and give-backs
/// of runs that overlap, repeat, and reach past its end, the slots freed,
/// those in use and every later take agree.
#[test]
fn runs_go_back_as_slot_by_slot() {
    let mut ring = Ring::new(500);
    let mut model = vec![false; 500];
    let mut draws = Draws(0x9E37_79B9_7F4A_7C15);
    for _ in 0..4_000 {
        if draws.below(3) == 0 {
            let first = draws.below(560);
            let count = draws.below(90);
            let end = usize::try_from((first + count).min(500)).unwrap();
            let start = usize::try_from(first.min(500)).unwrap();
            let expected = model[start..end].iter().filter(|&&taken| taken).count();
            model[start..end].fill(false);
            assert_eq!(
                ring.give_back(first, count),
                u32::try_from(expected).unwrap()
            );
        } else {
            let count = draws.below(70) + 1;
            if let Some(first) = ring.take(count) {
                let start = usize::try_from(first).unwrap();
                let run = &mut model[start..start + usize::try_from(count).unwrap()];
                assert!(
                    run.iter().all(|&taken| !taken),
                    "a run taken twice at {first}"
                );
                run.fill(true);
            }
        }
        let taken = model.iter().filter(|&&taken| taken).count();
        assert_eq!(ring.in_use(), u32::try_from(taken).unwrap());
    }
}

/// Spec 05 3.25.3: the runs of several lists come back in one step, those
/// sent to the card counted off it once, and a take waiting for slots on
/// the card has its run from them, long before its time is up.
#[test]
fn runs_of_many_lists_come_back_in_one_step() {
    let scratch = Arc::new(Scratch::new(256));
    for first in [0, 32, 64, 96, 128, 160, 192, 224] {
        assert_eq!(scratch.take(32), Some(first));
    }
    scratch.fly(192);
    let giver = Arc::clone(&scratch);
    let giving = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        giver.give_back_runs([(0, 32), (64, 32), (32, 32), (96, 32)], 128);
    });
    let started = Instant::now();
    let taken = scratch.take_waiting(128, Duration::from_secs(5));
    let waited = started.elapsed();
    giving.join().unwrap();
    assert_eq!(taken, Some(0));
    assert!(waited < Duration::from_secs(4), "waited {waited:?}");
    assert_eq!(scratch.held(), (256, 64));
    scratch.give_back_runs([(0, 128), (128, 128)], 64);
    assert_eq!(scratch.held(), (0, 0));
}

/// On the card, spec 05 3.25.3: the blocks two lists took of a heap are
/// handed to one return and given back together, every slot of both, and
/// a list hands back nothing twice.
#[test]
fn lists_hand_back_their_blocks_together() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, views) = super::descriptor::heap(0, 1_000, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        panic!("no card side of a view heap");
    };
    let mut lists = [
        HostList::fresh(host).unwrap(),
        HostList::fresh(host).unwrap(),
    ];
    let took = lists
        .iter_mut()
        .map(|list| {
            list.take_slots(&card, 10).is_some() && list.take_slots(&card, SLOT_BLOCK).is_some()
        })
        .collect::<Vec<bool>>();
    let closed = lists.iter_mut().all(|list| list.close().is_ok());
    let held = card.scratch_held();
    let mut returns = SlotReturns::default();
    for list in &mut lists {
        list.hand_back_slots(&mut returns);
        list.hand_back_slots(&mut returns);
    }
    let runs = returns.runs();
    let before = card.scratch_held();
    returns.give_back();
    let after = card.scratch_held();
    let reset = lists.iter_mut().all(|list| list.reset().is_ok());
    drop(lists);
    drop(card);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    assert_eq!((took, closed, reset), (vec![true, true], true, true));
    assert_eq!(held, (2 * (10 + SLOT_BLOCK), 0));
    assert_eq!(runs, 4);
    assert_eq!(before, held);
    assert_eq!(after, (0, 0));
}

/// On the card, spec 05 3.25.3: a list's slots go back once the card has
/// run it while the tables it made in them stay noted, forgotten at its
/// reset, off the thread that gives slots back.
#[test]
fn tables_stay_noted_until_the_reset() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, views) = super::descriptor::heap(0, 1_000, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        panic!("no card side of a view heap");
    };
    let mut list = HostList::fresh(host).unwrap();
    let first = list.take_slots(&card, 10).unwrap();
    let key = FreshKey {
        handle: 0x4000,
        count: 10,
        hash: 7,
        written: 0,
    };
    list.tables.insert(key, (first, 0x4000));
    assert!(list.close().is_ok());
    list.let_slots_go();
    let back = card.scratch_held();
    let noted = list
        .tables
        .get(&key)
        .map(|(slot, handle, _)| (slot, handle));
    assert!(list.reset().is_ok());
    let forgotten = list.tables.get(&key).is_none();
    drop(list);
    drop(card);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    assert_eq!(back, (0, 0));
    assert_eq!(noted, Some((first, 0x4000)));
    assert!(forgotten);
}
