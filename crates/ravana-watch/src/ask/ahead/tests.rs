//! Questions asked ahead: answers standing for the lists whose last write
//! came before them, lists written after an answer asked again, a
//! preparation waiting for an answer still being asked and taking back one
//! not begun, and our own writes noted at any time once a question was
//! asked ahead.

use std::sync::mpsc::channel;
use std::time::Duration;

use super::super::{Tally, end_standing, hold, our_writes, take_tally};
use super::{Ahead, Wanted, ahead, answered_after, cover, holds, meets, stamp, take_ahead_tally};
use crate::log::LOG;
use crate::quiet::block_of;
use crate::tests::{Watched, poke, serial};

/// The log's stamp of the page holding `address`.
fn stamp_at(address: usize) -> u64 {
    LOG.read().stamp_of(block_of(address))
}

/// Waits until no question asked ahead is being asked, at most five
/// seconds.
fn settled() {
    let began = std::time::Instant::now();
    while !super::locked(&super::ASKING).is_empty() && began.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits until the question of the submission whose submit took `put` is
/// being asked, at most five seconds.
fn begun(put: u64) {
    let began = std::time::Instant::now();
    let asked = || {
        super::locked(&super::ASKING)
            .iter()
            .any(|&(asking, begun)| asking == put && begun)
    };
    while !asked() && began.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Answers begun after a range are found by its union, a range across two
/// touching answers too, and one reaching past them is not; ranges meet
/// only where they overlap.
#[test]
fn answers_hold_what_they_asked() {
    let recent = vec![(5, vec![(10, 20)]), (9, vec![(20, 30), (40, 50)])];
    let after_four = answered_after(&recent, 4);
    assert_eq!(after_four, vec![(10, 30), (40, 50)]);
    assert!(holds(&after_four, (12, 28)));
    assert!(!holds(&after_four, (28, 41)));
    let after_five = answered_after(&recent, 5);
    assert!(!holds(&after_five, (12, 18)));
    assert!(holds(&after_five, (22, 30)));
    assert!(meets(&after_four, (29, 35)));
    assert!(!meets(&after_four, (30, 40)));
    assert!(!meets(&[], (0, 1)));
}

/// A list whose submission was asked ahead, its range written before the
/// question, is answered at its preparation without a kernel call: the
/// write is in the log, the span stands as covered and nothing is asked
/// there.
#[test]
fn answers_asked_ahead_stand_for_their_lists() {
    let _serial = serial();
    let memory = Watched::new(8);
    let range = (memory.at(0, 0), memory.at(4, 0));
    poke(memory.at(2, 9), 1);
    let put = stamp();
    ahead(put, vec![range]);
    settled();
    assert!(stamp_at(memory.at(2, 0)) > put);
    let _ = take_tally();
    let _ = take_ahead_tally();
    let wanted = Wanted {
        put,
        after: put,
        ranges: vec![range],
    };
    cover(&[wanted], &[range]);
    let (tally, _) = take_tally();
    let (asked, _) = take_ahead_tally();
    end_standing();
    assert_eq!(tally[Tally::Calls as usize], 0, "{tally:?}");
    assert_eq!(
        (
            asked[Ahead::Covers as usize],
            asked[Ahead::Covered as usize],
            asked[Ahead::Asked as usize]
        ),
        (1, 1, 0)
    );
}

/// A list whose queue's wait went after the answer, its range written
/// before the wait went and lying inside a span answered for another list,
/// has the span asked again at the preparation: the write is found, above
/// the wait's stamp.
#[test]
fn lists_written_after_an_answer_are_asked_again() {
    let _serial = serial();
    let memory = Watched::new(8);
    let span = (memory.at(0, 0), memory.at(4, 0));
    let early = stamp();
    ahead(early, vec![span]);
    settled();
    let late = stamp();
    poke(memory.at(1, 5), 1);
    let went = stamp();
    let lists = [
        Wanted {
            put: early,
            after: early,
            ranges: vec![span],
        },
        Wanted {
            put: late,
            after: went,
            ranges: vec![(memory.at(1, 0), memory.at(2, 0))],
        },
    ];
    let _ = take_ahead_tally();
    cover(&lists, &[span]);
    let (asked, _) = take_ahead_tally();
    end_standing();
    assert!(stamp_at(memory.at(1, 0)) > went);
    assert_eq!(
        (asked[Ahead::Covered as usize], asked[Ahead::Asked as usize]),
        (0, 1)
    );
}

/// A preparation whose list's question is still being asked waits for its
/// answer and then stands on it: held here, the question cannot finish,
/// and the preparation ends only once the hold is let go.
#[test]
fn preparations_wait_for_answers_still_asked() {
    let _serial = serial();
    let memory = Watched::new(8);
    let range = (memory.at(0, 0), memory.at(2, 0));
    let (first, last) = crate::ask::pages_of(range.0, range.1);
    let held = hold(vec![(first, last)]);
    let put = stamp();
    ahead(put, vec![range]);
    begun(put);
    let _ = take_ahead_tally();
    let (done, ended) = channel();
    let preparing = std::thread::spawn(move || {
        let wanted = Wanted {
            put,
            after: put,
            ranges: vec![range],
        };
        cover(&[wanted], &[range]);
        end_standing();
        done.send(()).unwrap();
    });
    assert!(ended.recv_timeout(Duration::from_millis(150)).is_err());
    drop(held);
    ended.recv_timeout(Duration::from_secs(5)).unwrap();
    preparing.join().unwrap();
    let (asked, _) = take_ahead_tally();
    assert_eq!(asked[Ahead::Waits as usize], 1);
    assert_eq!(asked[Ahead::Covered as usize], 1);
    assert_eq!(asked[Ahead::TakenBack as usize], 0);
}

/// A preparation takes back its question when the thread asking ahead has
/// not begun it, held behind a question it is still asking, and asks it
/// there: the write is found and nothing waits; the thread then passes the
/// question by.
#[test]
fn preparations_take_back_questions_not_begun() {
    let _serial = serial();
    let memory = Watched::new(8);
    let blocking = (memory.at(0, 0), memory.at(2, 0));
    let (first, last) = crate::ask::pages_of(blocking.0, blocking.1);
    let held = hold(vec![(first, last)]);
    let ahead_of = stamp();
    ahead(ahead_of, vec![blocking]);
    begun(ahead_of);
    let range = (memory.at(5, 0), memory.at(6, 0));
    poke(memory.at(5, 3), 1);
    let put = stamp();
    ahead(put, vec![range]);
    let _ = take_ahead_tally();
    let wanted = Wanted {
        put,
        after: put,
        ranges: vec![range],
    };
    cover(&[wanted], &[range]);
    end_standing();
    let (asked, _) = take_ahead_tally();
    drop(held);
    settled();
    assert!(stamp_at(memory.at(5, 0)) > put);
    assert_eq!(
        (
            asked[Ahead::TakenBack as usize],
            asked[Ahead::Waits as usize],
            asked[Ahead::Asked as usize]
        ),
        (1, 0, 1)
    );
}

/// Once a question was asked ahead, our own writes into the game's memory
/// are noted with no query standing.
#[test]
fn our_writes_are_noted_once_asked_ahead() {
    let _serial = serial();
    let memory = Watched::new(4);
    ahead(stamp(), vec![(memory.at(0, 0), memory.at(1, 0))]);
    settled();
    assert!(!LOG.standing());
    let before = stamp();
    poke(memory.at(3, 1), 7);
    our_writes(memory.at(3, 0), 16);
    assert!(stamp_at(memory.at(3, 0)) > before);
}
