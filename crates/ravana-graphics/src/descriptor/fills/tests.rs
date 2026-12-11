//! The notes the game's table fills leave for the binds on their thread,
//! and the tables told to the rounds.

use std::sync::atomic::Ordering;

use super::{COUNTS, Counted, MINE, cut, filled, noted, take_described};

/// The count of `what` now.
fn counted(what: Counted) -> u64 {
    COUNTS[what as usize].load(Ordering::Relaxed)
}

/// A bind of the table its thread last filled takes the fill's layout, once;
/// a bind of another address, or of the same one again, finds none; a fill
/// no bind took is replaced by the next and counted; a note is the filling
/// thread's alone.
#[test]
fn binds_take_their_threads_fill() {
    let (noted_before, replaced_before) = (counted(Counted::Noted), counted(Counted::Replaced));
    filled(0x1000, 0xA0);
    assert_eq!(noted(0x1000), Some(0xA0));
    assert_eq!(noted(0x1000), None);
    filled(0x2000, 0xB0);
    assert_eq!(noted(0x3000), None);
    filled(0x3000, 0xC0);
    assert!(counted(Counted::Replaced) > replaced_before);
    assert_eq!(std::thread::spawn(|| noted(0x3000)).join().unwrap(), None);
    assert_eq!(noted(0x3000), Some(0xC0));
    assert!(counted(Counted::Noted) >= noted_before + 2);
}

/// Written runs less the tables told: the parts before, between and after
/// them, a table reaching past a run's end cut at it, tables in any order
/// or overlapping taken together, and the bytes cut counted; with no
/// tables the runs stay whole.
#[test]
fn rounds_cut_the_tables_out_of_their_runs() {
    let runs = [(0x1000, 0x3000), (0x5000, 0x6000)];
    let tables = [(0x2F00, 0x3100), (0x1800, 0x1900), (0x1880, 0x1A00)];
    assert_eq!(
        cut(&runs, &tables),
        (
            vec![(0x1000, 0x1800), (0x1A00, 0x2F00), (0x5000, 0x6000)],
            0x200 + 0x100
        )
    );
    assert_eq!(cut(&runs, &[]), (runs.to_vec(), 0));
    assert_eq!(cut(&runs, &[(0x5000, 0x6000)]).0, vec![(0x1000, 0x3000)]);
}

/// The tables each thread tells are taken by the round together, once.
/// It holds the card's turn, as the rounds of the tests at the card take
/// every thread's tables too.
#[test]
fn the_round_takes_every_threads_tables() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    MINE.with(|mine| mine.lock().unwrap().push((0x7_0000, 4)));
    std::thread::spawn(|| MINE.with(|mine| mine.lock().unwrap().push((0x8_0000, 2))))
        .join()
        .unwrap();
    let taken = take_described();
    assert!(taken.contains(&(0x7_0000, 4)) && taken.contains(&(0x8_0000, 2)));
    assert!(!take_described().contains(&(0x7_0000, 4)));
}
