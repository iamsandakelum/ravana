//! The notes the game's table fills leave for the binds on their thread,
//! and the tables told to the rounds.

use std::sync::atomic::Ordering;

use super::{COUNTS, Counted, HELD_TESTED, MINE, cut, filled, noted, take_described};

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

/// A bench, with `--ignored --nocapture` in release: eight threads each
/// filling and binding 500,000 tables at once, a fill and a bind taking its
/// note, the counts held on each thread as the game holds them and added
/// at once in turn, five rounds each; the nanoseconds a fill and its bind
/// took at the median thread of the median round of each way.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn fill_counts_bench() {
    crate::output::tally::GAME_BATCHES.store(true, Ordering::Relaxed);
    let mut taken = [Vec::new(), Vec::new()];
    for round in 0..10 {
        let held = round % 2 == 1;
        let mut each: Vec<f64> = (0..8_u64)
            .map(|thread| {
                std::thread::spawn(move || {
                    HELD_TESTED.set(Some(held));
                    let began = std::time::Instant::now();
                    for table in 0..500_000_u64 {
                        let at = (thread << 32 | table) * 64;
                        filled(at, 0xA0);
                        std::hint::black_box(noted(at));
                    }
                    began.elapsed().as_secs_f64() * 1e9 / 500_000.0
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        each.sort_by(f64::total_cmp);
        taken[usize::from(held)].push(each[each.len() / 2]);
    }
    crate::output::tally::GAME_BATCHES.store(false, Ordering::Relaxed);
    for times in &mut taken {
        times.sort_by(f64::total_cmp);
    }
    println!(
        "a table's fill and bind on eight threads at once: {:.1} ns counted at once, {:.1} ns held",
        taken[0][2], taken[1][2]
    );
}
