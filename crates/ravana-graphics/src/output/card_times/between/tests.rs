//! The card's time between lists: stretches counted by how the list after
//! each came to its queue, and the work they followed.

use super::{Gaps, Queue, Sent, Span, Sum, WAIT_COPY, WAIT_OTHER, followed, gaps};

/// A list from `start` to `end` stamps, sent as `sent`, its last work
/// `last`.
fn span(start: u64, end: u64, sent: Option<Sent>, last: &str) -> Span {
    Span {
        start,
        end,
        sent,
        last: last.to_owned(),
    }
}

/// A submission numbered `submission`, sent at `clock` behind `waits`.
const fn sent(submission: u64, clock: u64, waits: u8) -> Sent {
    Sent {
        submission,
        clock,
        waits,
    }
}

/// Lists out of order are put in the order the card ran them. The stretch
/// before a list of the same submission as the list ahead is counted
/// inside; before a submission sent after the list ahead ended, the part
/// before the send as unsent and the rest by its waits; before one sent
/// long before, all of it after the send, by its waits; before one whose
/// clock read past its own start, all of it unsent; before a list whose
/// sending was not read, as not known; overlapping lists count nothing. The
/// time after a send is told by the work it followed, and the reach is
/// kept for the next lists.
#[test]
fn gaps_are_counted_by_how_the_next_list_came() {
    let mut queue = Queue {
        spans: vec![
            span(400, 500, Some(sent(2, 350, WAIT_COPY)), "dlss"),
            span(100, 200, Some(sent(1, 90, 0)), "list start"),
            span(210, 300, Some(sent(1, 90, 0)), "mesh a"),
            span(520, 600, Some(sent(3, 250, WAIT_OTHER)), "compute b"),
            span(590, 640, Some(sent(3, 250, WAIT_OTHER)), "compute c"),
            span(700, 760, None, "lead-in"),
            span(
                770,
                800,
                Some(sent(4, 780, WAIT_COPY | WAIT_OTHER)),
                "mesh d",
            ),
        ],
        ..Queue::default()
    };
    let counted = gaps(&mut queue);
    let one = |ticks: u64| Sum {
        stretches: 1,
        ticks,
        longest: ticks,
    };
    assert_eq!(counted.inside, one(10));
    assert_eq!(
        counted.unsent,
        Sum {
            stretches: 2,
            ticks: 60,
            longest: 50,
        }
    );
    assert_eq!(
        counted.sent,
        [Sum::default(), one(50), one(20), Sum::default()]
    );
    assert_eq!(counted.unknown, one(60));
    assert_eq!(
        counted.all,
        Sum {
            stretches: 5,
            ticks: 200,
            longest: 100,
        }
    );
    assert_eq!(
        followed(&counted.after, 3),
        vec![("mesh a", 50), ("dlss", 20), ("list start", 10)]
    );
    assert_eq!((queue.reach, queue.last.as_str()), (800, "mesh d"));
    assert_eq!(queue.spans, Vec::new());
    queue.spans = vec![span(900, 950, Some(sent(5, 800, 0)), "mesh e")];
    let next = gaps(&mut queue);
    assert_eq!(next.sent[0], one(100));
    assert_eq!(next.after.get("mesh d"), Some(&100));
    assert_eq!(Gaps::default().all, Sum::default());
}
