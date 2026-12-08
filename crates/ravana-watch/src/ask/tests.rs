use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    Tally, asking_for, batch, begin_submission, end_standing, hold, kernel_calls_for_record,
    merged, more, query, query_now, rest_of_submission, submission, take_by_caller, take_tally,
};
use crate::log::LOG;
use crate::quiet::block_of;
use crate::tests::{Watched, poke, serial};

/// The log's stamp of the page holding `address`.
fn stamp_at(address: usize) -> u64 {
    LOG.read().stamp_of(block_of(address))
}

/// Case 8.8.44: written pages reach every asker, and plain heap memory
/// cannot be queried even with guards allowed.
#[test]
fn written_pages_reach_every_asker() {
    let _serial = serial();
    let memory = Watched::new(4);
    let (start, end) = (memory.at(0, 0), memory.at(4, 0));
    let mut found = Vec::new();
    let first = query(start, end, false, &mut found).unwrap();
    assert!(found.iter().all(|&(_, stamp)| stamp < first));
    poke(memory.at(1, 77), 1);
    let second = query(start, end, false, &mut found).unwrap();
    let page = block_of(memory.at(1, 0));
    found.retain(|&(_, stamp)| stamp > first);
    assert_eq!(found, vec![(page, second)]);
    let third = query(memory.at(1, 0), memory.at(2, 0), true, &mut found).unwrap();
    assert_eq!(found, vec![(page, second)]);
    assert!(third > second);
    let heap = vec![0_u8; 3 * crate::BLOCK];
    let at = heap.as_ptr().addr();
    assert!(query(at, at + heap.len(), true, &mut found).is_none());
}

/// Case 8.8.45: no write is lost between askers: eight threads write a
/// page and query a range around it, and the page's stamp in the answer is
/// always above the last stamp that thread copied for it.
#[test]
fn no_write_is_lost_between_askers() {
    let _serial = serial();
    let memory = Arc::new(Watched::new(48));
    let seed = Arc::new(AtomicU64::new(0x2545_F491_4F6C_DD1D));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let memory = Arc::clone(&memory);
            let seed = Arc::clone(&seed);
            std::thread::spawn(move || {
                let mut copied = [0_u64; 48];
                let mut found = Vec::new();
                for _ in 0..4_000 {
                    let noise = seed.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
                    let page = usize::try_from(noise % 48).unwrap();
                    let before = usize::try_from((noise >> 8) % 3).unwrap().min(page);
                    let after = usize::try_from((noise >> 16) % 3).unwrap().min(47 - page);
                    poke(memory.at(page, 64), 1);
                    let start = memory.at(page - before, 0);
                    let end = memory.at(page + after + 1, 0);
                    let stamp = query(start, end, false, &mut found).unwrap();
                    let wanted = block_of(memory.at(page, 0));
                    let noted = found
                        .iter()
                        .find(|&&(at, _)| at == wanted)
                        .map(|&(_, stamp)| stamp)
                        .unwrap();
                    assert!(noted > copied[page], "{noted} after {}", copied[page]);
                    for (index, slot) in copied.iter_mut().enumerate() {
                        if (page - before..=page + after).contains(&index) {
                            *slot = stamp;
                        }
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

/// Case 8.8.46: the rest of the submission query has a stamp of its own,
/// above any query another thread made between.
#[test]
fn the_rest_has_a_stamp_of_its_own() {
    let _serial = serial();
    let memory = Watched::new(600);
    let ranges = [
        (memory.at(0, 0), memory.at(2, 0)),
        (memory.at(4, 0), memory.at(6, 0)),
        (memory.at(500, 0), memory.at(502, 0)),
    ];
    poke(memory.at(0, 8), 1);
    poke(memory.at(501, 8), 1);
    batch(&ranges);
    let mut found = Vec::new();
    let copied = query(ranges[2].0, ranges[2].1, false, &mut found).unwrap();
    poke(memory.at(500, 8), 2);
    rest_of_submission(&ranges);
    assert!(stamp_at(memory.at(500, 0)) > copied);
    end_standing();
}

/// A query asked now sees a write made inside a range a standing
/// submission query covers, which a plain query answers from the coverage
/// without, and moves the coverage up to its stamp, so the plain query's
/// answer stays at least every stamp it lists.
#[test]
fn queries_asked_now_see_writes_under_a_standing_query() {
    let _serial = serial();
    let memory = Watched::new(4);
    let range = (memory.at(0, 0), memory.at(2, 0));
    submission(&[range]);
    let mut found = Vec::new();
    let covered = query(range.0, range.1, false, &mut found).unwrap();
    poke(memory.at(1, 40), 1);
    assert_eq!(query(range.0, range.1, false, &mut found), Some(covered));
    assert!(found.iter().all(|&(_, stamp)| stamp <= covered));
    let now = query_now(range.0, range.1, &mut found).unwrap();
    assert!(now > covered);
    assert!(found.contains(&(block_of(memory.at(1, 0)), now)));
    assert!(query(range.0, range.1, false, &mut found).unwrap() >= now);
    end_standing();
}

/// Case 8.8.47: an early query is made and more is asked: what was written
/// before the early start is in the log once it is waited for; a range the
/// early query did not hold is queried by "more"; an early start with
/// nothing to query completes.
#[test]
fn early_queries_and_more() {
    let _serial = serial();
    let memory = Watched::new(400);
    let held = vec![
        (memory.at(0, 0), memory.at(1, 0)),
        (memory.at(2, 0), memory.at(3, 0)),
    ];
    let before = stamp_at(memory.at(2, 0));
    poke(memory.at(2, 3), 1);
    begin_submission(held.clone()).wait();
    assert!(stamp_at(memory.at(2, 0)) > before);
    let other = stamp_at(memory.at(300, 0));
    poke(memory.at(300, 3), 1);
    let mut all = held;
    all.push((memory.at(300, 0), memory.at(301, 0)));
    assert!(more(&all));
    assert!(stamp_at(memory.at(300, 0)) > other);
    end_standing();
    begin_submission(Vec::new()).wait();
}

/// The questions' tally: a submission query over two ranges of
/// write-watched memory far apart, one of them written, counts one query
/// of two ranges, both loud, asked in kernel calls that walked their
/// blocks and found the page written, their time within the query's, and
/// the frame's record takes the same calls with their time and the longest;
/// a query outside a submission counts as another thread's kernel call and
/// no query, and nothing of the frame's, and is tallied for the caller
/// named and this thread's kind, the longest within their time.
#[test]
fn questions_are_tallied() {
    let _serial = serial();
    let memory = Watched::new(600);
    let ranges = [
        (memory.at(0, 0), memory.at(2, 0)),
        (memory.at(500, 0), memory.at(502, 0)),
    ];
    let _ = take_tally();
    let _ = kernel_calls_for_record();
    poke(memory.at(1, 8), 1);
    submission(&ranges);
    end_standing();
    let (tally, longest) = take_tally();
    let of = |kind: Tally| tally[kind as usize];
    assert_eq!(
        (of(Tally::Submissions), of(Tally::Ranges), of(Tally::Loud)),
        (1, 2, 2)
    );
    assert!(of(Tally::Calls) >= 2, "{tally:?}");
    assert!(of(Tally::WalkedKib) >= 4 * 64, "{tally:?}");
    assert!(of(Tally::Found) >= 1, "{tally:?}");
    assert!(of(Tally::KernelNs) > 0 && longest > 0);
    assert!(of(Tally::SubmissionNs) >= of(Tally::KernelNs));
    let [calls, nanos, slowest] = kernel_calls_for_record();
    assert_eq!(calls, of(Tally::Calls));
    assert_eq!(nanos, of(Tally::KernelNs));
    assert_eq!(slowest, longest);
    let _ = take_by_caller();
    let mut found = Vec::new();
    {
        let _asking = asking_for("tally test");
        assert!(query(memory.at(100, 0), memory.at(101, 0), false, &mut found).is_some());
    }
    let (other, _) = take_tally();
    assert_eq!(other[Tally::Submissions as usize], 0);
    assert!(other[Tally::OtherCalls as usize] >= 1, "{other:?}");
    assert_eq!(kernel_calls_for_record(), [0, 0, 0]);
    let current = std::thread::current();
    let by = take_by_caller();
    let ours = by
        .iter()
        .find(|entry| entry.caller == "tally test")
        .unwrap_or_else(|| panic!("{by:?}"));
    assert_eq!(ours.thread, super::kind_of(current.name()));
    assert!(ours.calls >= 1 && ours.longest <= ours.nanos, "{ours:?}");
    assert_eq!(ours.who(), format!("tally test@{}", ours.thread));
}

/// A thread's kind is its name without a number behind its last dash, the
/// whole name without one, and the title's for a thread with no name.
#[test]
fn threads_are_tallied_by_kind() {
    assert_eq!(super::kind_of(Some("ravana-helper-3")), "ravana-helper");
    assert_eq!(super::kind_of(Some("ravana-land-12")), "ravana-land");
    assert_eq!(super::kind_of(Some("ravana-relay")), "ravana-relay");
    assert_eq!(super::kind_of(Some("worker-")), "worker-");
    assert_eq!(super::kind_of(Some("main")), "main");
    assert_eq!(super::kind_of(None), "title");
}

/// Case 8.8.48: ranges merge in order and drop empty ones; touching
/// ranges do not overlap; a query of a held page waits until it is let
/// go, a query of other pages does not; several ranges are taken together.
#[test]
fn holds() {
    assert_eq!(
        merged(vec![(9, 12), (1, 3), (3, 5), (4, 4), (11, 20), (30, 31)]),
        vec![(1, 5), (9, 20), (30, 31)]
    );
    let first = hold(vec![(1_000_000, 1_000_010), (1_000_020, 1_000_030)]);
    let touching = hold(vec![(1_000_010, 1_000_020)]);
    let (sender, answers) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let held = hold(vec![(1_000_025, 1_000_026)]);
        sender.send(()).unwrap();
        drop(held);
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(answers.try_recv().is_err());
    drop(first);
    answers
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    waiter.join().unwrap();
    drop(touching);
}

/// The slowest calls kept are the three slowest seen, slowest first; one
/// no slower than the third of three is left out.
#[test]
fn the_slowest_calls_are_kept_slowest_first() {
    let mut kept = Vec::new();
    for (nanos, start) in [(5, 0x10), (9, 0x20), (1, 0x30), (7, 0x40), (5, 0x50)] {
        super::ranked(&mut kept, (nanos, start, 0x1000, format!("{start}")));
    }
    let starts: Vec<(u64, usize, String)> = kept
        .iter()
        .map(|(nanos, start, _, who)| (*nanos, *start, who.clone()))
        .collect();
    assert_eq!(
        starts,
        [
            (9, 0x20, "32".to_owned()),
            (7, 0x40, "64".to_owned()),
            (5, 0x10, "16".to_owned())
        ]
    );
    super::ranked(&mut kept, (5, 0x60, 0x1000, String::new()));
    assert_eq!(kept[2].1, 0x10);
    assert_eq!(super::group_gap(), super::GROUP_GAP);
}
