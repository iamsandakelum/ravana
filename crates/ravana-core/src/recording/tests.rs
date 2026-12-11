//! A recording run's progress: its steps and their words, the share of
//! the bar each step fills and how, the bar shown never going back and
//! reading 100 only once done, the time left at each stage, totals known
//! and not, and the line the run tells its progress in.

use std::time::Duration;

use super::{Left, MOST, QUIET, STEPS, Shown, Snapshot, Step, WHOLE, percent};
use crate::panel::grouped;

/// `seconds` as a duration.
const fn at(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// The run at `step`, begun at `began` s and `elapsed` s in, the step
/// lasting `lasts` s where known.
fn on(step: Step, (began, elapsed): (u64, u64), lasts: Option<u64>) -> Snapshot {
    Snapshot {
        step,
        began: at(began),
        elapsed: at(elapsed),
        lasts: lasts.map(at),
        ..Snapshot::start()
    }
}

/// The run settling since the render phases at `phases` s, its book's last
/// new pipeline at `last_new` s, `elapsed` s in.
fn settling(phases: u64, last_new: u64, elapsed: u64) -> Snapshot {
    Snapshot {
        phases: Some(at(phases)),
        last_new: at(last_new),
        ..on(Step::Settling, (phases, elapsed), None)
    }
}

/// The steps are numbered 1 to 8 in the order the run takes them, each
/// with its words, and no number outside them names one; a step's place
/// reads "step n of 8". The screens the driver presses past blind are
/// told as they may not show; the first screen as seen, or as not seen
/// where the driver went on without it, which no other step tells.
#[test]
fn numbers_the_steps() {
    assert_eq!(usize::from(STEPS), Step::ALL.len());
    for (number, step) in (1_u8..).zip(Step::ALL) {
        assert_eq!(step.number(), number);
        assert_eq!(Step::from_number(number), Some(step));
        assert_ne!(step.words(), "");
    }
    assert_eq!(Step::from_number(0), None);
    assert_eq!(Step::from_number(9), None);
    assert!(Step::ALL.windows(2).all(|pair| pair[0] < pair[1]));
    let phases = on(Step::Phases, (30, 40), None);
    assert_eq!(phases.place(), "step 6 of 8");
    assert_eq!(phases.doing(), "waiting for the render phases");
    let first = on(Step::FirstScreen, (7, 8), Some(2));
    assert_eq!(first.doing(), "at the game's first screen");
    let unseen = Snapshot {
        unseen: true,
        ..first
    };
    assert_eq!(unseen.doing(), "first screen not seen: going on");
    assert_eq!(
        on(Step::Notices, (9, 12), Some(10)).doing(),
        "passing any legal notices"
    );
    assert_eq!(
        on(Step::Boxes, (19, 20), Some(8)).doing(),
        "ticking any boxes shown"
    );
    for step in Step::ALL {
        let later = Snapshot {
            step,
            unseen: true,
            ..phases
        };
        let said = Snapshot {
            unseen: false,
            ..later
        };
        if step != Step::FirstScreen {
            assert_eq!(later.doing(), said.doing(), "{step:?}");
        }
    }
}

/// The shares follow one another from 0 to the whole bar, each step's
/// starting where the last ended; a step of a known length fills its share
/// as its time passes and stops at its end; a wait of no known length
/// fills half its share in ten seconds and never all of it; the settling
/// fills its share as the quiet window runs down, up to a thousandth short
/// of the whole bar; the last fills the bar.
#[test]
fn fills_each_step_in_its_share() {
    let starts: Vec<u16> = Step::ALL
        .iter()
        .map(|&step| on(step, (50, 50), Some(5)).reached())
        .collect();
    assert_eq!(starts[0], 0);
    assert!(
        starts.windows(2).all(|pair| pair[0] < pair[1]),
        "{starts:?}"
    );
    assert_eq!(starts[7], WHOLE);
    assert_eq!(on(Step::FirstScreen, (7, 7), Some(2)).reached(), 90);
    assert_eq!(on(Step::FirstScreen, (7, 8), Some(2)).reached(), 105);
    assert_eq!(on(Step::FirstScreen, (7, 9), Some(2)).reached(), 120);
    assert_eq!(on(Step::FirstScreen, (7, 30), Some(2)).reached(), 120);
    assert_eq!(on(Step::Notices, (9, 14), Some(10)).reached(), 185);
    assert_eq!(on(Step::Starting, (0, 10), None).reached(), 45);
    assert!(on(Step::Starting, (0, 290), None).reached() < 90);
    assert_eq!(on(Step::Phases, (30, 40), None).reached(), 455);
    assert!(on(Step::Phases, (30, 299), None).reached() < 520);
    assert_eq!(settling(40, 40, 40).reached(), 520);
    assert_eq!(settling(40, 40, 55).reached(), 760);
    assert_eq!(settling(40, 40, 70).reached(), WHOLE - 1);
    assert_eq!(settling(40, 40, 400).reached(), WHOLE - 1);
    assert_eq!(on(Step::Done, (75, 75), None).reached(), WHOLE);
}

/// Only the last step reads 100 per cent: the settling at the end of its
/// quiet window reads 99, and a pipeline new to the book then, which
/// starts the window again before the run sees it recorded, holds the bar
/// at 99 beside the whole window left, not at 100; once done it reads
/// 100. No step but the last reaches the whole bar at any time.
#[test]
fn reads_100_only_when_done() {
    let mut shown = Shown::default();
    let ending = settling(40, 40, 70);
    assert_eq!(ending.left(), Left::About(Duration::ZERO));
    assert_eq!(percent(shown.reach(ending.reached())), 99);
    let again = settling(40, 70, 70);
    assert_eq!(again.left(), Left::About(QUIET));
    assert_eq!(percent(shown.reach(again.reached())), 99);
    assert_eq!(percent(shown.reach(settling(40, 70, 99).reached())), 99);
    let done = on(Step::Done, (100, 100), None);
    assert_eq!(percent(shown.reach(done.reached())), 100);
    for step in Step::ALL {
        for elapsed in [0, 1, 30, 299, 300, 10_000] {
            let late = Snapshot {
                step,
                phases: Some(Duration::ZERO),
                ..on(step, (0, elapsed), Some(1))
            };
            assert_eq!(
                late.reached() == WHOLE,
                step == Step::Done,
                "{step:?} at {elapsed} s"
            );
        }
    }
}

/// The bar shown only moves forward: a new pipeline in the settling starts
/// the quiet window again, which takes the share reached back, and the bar
/// holds where it was until the run passes it; it never goes past the
/// whole bar, and only the whole bar reads 100 per cent.
#[test]
fn the_bar_never_goes_back() {
    let mut shown = Shown::default();
    let before = settling(40, 40, 55);
    let after = settling(40, 56, 57);
    assert!(after.reached() < before.reached());
    assert_eq!(shown.reach(before.reached()), 760);
    assert_eq!(shown.reach(after.reached()), 760);
    assert_eq!(shown.reach(settling(40, 56, 80).reached()), 937);
    assert_eq!(shown.reach(u16::MAX), WHOLE);
    let mut seen = Shown::default();
    let mut last = 0;
    for elapsed in 0..=MOST.as_secs() {
        let step = match elapsed {
            0..7 => on(Step::Starting, (0, elapsed), None),
            7..9 => on(Step::FirstScreen, (7, elapsed), Some(2)),
            9..19 => on(Step::Notices, (9, elapsed), Some(10)),
            19..27 => on(Step::Boxes, (19, elapsed), Some(8)),
            27..30 => on(Step::Story, (27, elapsed), Some(3)),
            30..40 => on(Step::Phases, (30, elapsed), None),
            _ => settling(40, 40 + elapsed % 25, elapsed),
        };
        let now = seen.reach(step.reached());
        assert!(now >= last, "{elapsed}: {now} after {last}");
        last = now;
    }
    assert_eq!(percent(999), 99);
    assert_eq!(percent(WHOLE), 100);
}

/// Before the render phases the time left is at most the rest of the
/// run's five minutes; once they are made it is the rest of the quiet
/// window, which a new pipeline starts again, or of the limit where that
/// comes first; once done the run closes. Times read in whole seconds
/// rounded up.
#[test]
fn estimates_the_time_left() {
    let early = on(Step::Notices, (9, 72), Some(10));
    assert_eq!(early.left(), Left::AtMost(at(228)));
    assert_eq!(early.left().words(), "at most 3:48 left");
    let late = Snapshot {
        elapsed: Duration::from_millis(72_400),
        ..early
    };
    assert_eq!(late.left().words(), "at most 3:48 left");
    assert_eq!(settling(40, 40, 45).left(), Left::About(at(25)));
    assert_eq!(settling(40, 40, 45).left().words(), "about 0:25 left");
    assert_eq!(settling(40, 50, 55).left(), Left::About(at(25)));
    assert_eq!(settling(40, 40, 90).left(), Left::About(Duration::ZERO));
    assert_eq!(settling(285, 285, 290).left(), Left::About(at(10)));
    assert_eq!(
        on(Step::Phases, (30, MOST.as_secs() + 5), None).left(),
        Left::AtMost(Duration::ZERO)
    );
    let done = on(Step::Done, (75, 75), None);
    assert_eq!(done.left(), Left::Closing);
    assert_eq!(done.left().words(), "closing");
    assert_eq!(settling(40, 40, 52).quiet(), Some(at(12)));
    assert_eq!(settling(40, 40, 100).quiet(), Some(QUIET));
    assert_eq!(on(Step::Phases, (30, 40), None).quiet(), None);
    assert_eq!(
        settling(40, 40, 52).doing(),
        "settling: nothing new for 0:12"
    );
}

/// The book's count reads alone while no whole book was ever counted, and
/// against that count once one was while the book holds fewer; once it
/// holds as many or more, that count is no total to reach and the book's
/// reads alone again. The render phases read made or not yet.
#[test]
fn reads_totals_known_and_not() {
    let unknown = Snapshot {
        learned: 23_481,
        book: 60_012,
        ..Snapshot::start()
    };
    assert_eq!(unknown.held(), "60,012");
    assert_eq!(unknown.against(), None);
    assert_eq!(unknown.phases_made(), "not yet");
    let known = Snapshot {
        expected: Some(88_798),
        phases: Some(at(38)),
        ..unknown
    };
    assert_eq!(known.held(), "60,012 of about 88,798");
    assert_eq!(known.against().as_deref(), Some("of about 88,798"));
    assert_eq!(known.phases_made(), "yes");
    for book in [88_798, 90_100] {
        let past = Snapshot { book, ..known };
        assert_eq!(past.against(), None, "{book}");
        assert_eq!(past.held(), grouped(book));
    }
}

/// The line the run tells its progress in reads back as it was, with the
/// thousandths shown and whether the first screen went unseen; one cut
/// short, without its end, naming no step or with a yes that is neither 0
/// nor 1 is refused, and the thousandths read never pass the whole bar.
/// Times as long as a line can hold, or a step under a millisecond long,
/// still give a share inside the step's and the time left.
#[test]
fn reads_back_its_line() {
    let longest = "step=6 elapsed=18446744073709551615 began=0 lasts=- learned=0 book=0 expected=- phases=- last_new=0 unseen=0 shown=0 end";
    let (late, _) = Snapshot::read(longest).unwrap();
    assert!((390..520).contains(&late.reached()), "{}", late.reached());
    assert_eq!(late.left(), Left::AtMost(Duration::ZERO));
    let settled = Snapshot {
        step: Step::Settling,
        phases: Some(Duration::ZERO),
        ..late
    };
    assert_eq!(settled.reached(), WHOLE - 1);
    let brief = Snapshot {
        lasts: Some(Duration::from_micros(500)),
        ..on(Step::Notices, (9, 9), None)
    };
    assert_eq!(brief.reached(), 120);
    let snapshot = Snapshot {
        step: Step::Settling,
        elapsed: Duration::from_millis(52_345),
        began: Duration::from_millis(38_914),
        lasts: None,
        learned: 83_487,
        book: 83_487,
        expected: Some(88_798),
        phases: Some(Duration::from_millis(38_914)),
        last_new: Duration::from_millis(40_002),
        unseen: true,
    };
    let line = snapshot.line(641);
    assert!(line.ends_with(" end\n"), "{line}");
    assert!(line.contains(" unseen=1 "), "{line}");
    assert_eq!(Snapshot::read(&line), Some((snapshot, 641)));
    let early = on(Step::Notices, (9, 12), Some(10));
    assert!(early.line(130).contains(" unseen=0 "));
    assert_eq!(Snapshot::read(&early.line(130)), Some((early, 130)));
    let cut = &line[..line.len() - 6];
    assert_eq!(Snapshot::read(cut), None);
    assert_eq!(Snapshot::read(""), None);
    assert_eq!(Snapshot::read(&line.replace("step=7", "step=9")), None);
    assert_eq!(Snapshot::read(&line.replace("book=83487 ", "")), None);
    assert_eq!(Snapshot::read(&line.replace("unseen=1", "unseen=2")), None);
    assert_eq!(Snapshot::read(&line.replace("unseen=1 ", "")), None);
    let over = Snapshot::read(&snapshot.line(4_000)).map(|(_, shown)| shown);
    assert_eq!(over, Some(WHOLE));
}
