//! Spec 09 3.14's list of static samplers: its lines and the order it
//! makes them in.

use std::collections::HashSet;

use super::{Words, line, parse, places_in, places_of, queue};

/// A sampler's words with `lod` as its coarsest level, so each test's own.
fn sampler(lod: f32) -> Words {
    [0x15, 3, 3, 1, 0, 16, 4, 2, 0, lod.to_bits()]
}

/// A line is the ten words in unpadded lowercase hex and reads back; lines
/// of nine or eleven words, or a word not hex, do not read.
#[test]
fn lines_read_back() {
    let words = sampler(13.0);
    assert_eq!(line(&words), "15 3 3 1 0 10 4 2 0 41500000");
    assert_eq!(parse(&line(&words)), Some(words));
    assert_eq!(parse("15 3 3 1 0 10 4 2 0"), None);
    assert_eq!(parse("15 3 3 1 0 10 4 2 0 41500000 1"), None);
    assert_eq!(parse("15 3 3 1 0 10 4 2 0 4150000g"), None);
    assert_eq!(parse(""), None);
}

/// The list's samplers come in its order, those made already left out and
/// a line that does not read passed over; this process's new ones follow
/// and are appended, after a newline the list lacked, each once.
#[test]
fn queues_in_the_lists_order() {
    let (first, second, third) = (sampler(1.0), sampler(2.0), sampler(3.0));
    let text = format!(
        "{}
not a sampler
{}",
        line(&first),
        line(&second)
    );
    let made = HashSet::from([first]);
    let (queued, append) = queue(&text, &[third, second, third], &made);
    assert_eq!(queued, vec![second, third]);
    assert_eq!(
        append,
        format!(
            "
{}
",
            line(&third)
        )
    );
    let (queued, append) = queue("", &[first], &HashSet::new());
    assert_eq!(queued, vec![first]);
    assert_eq!(
        append,
        format!(
            "{}
",
            line(&first)
        )
    );
    let (queued, append) = queue(
        &format!(
            "{}
",
            line(&first)
        ),
        &[first],
        &made,
    );
    assert!(queued.is_empty() && append.is_empty());
}

/// Samplers made as the device is made hold their places in the order
/// made; a pipeline's samplers have places only when every one of them was
/// made so.
#[test]
fn primed_samplers_hold_their_places() {
    let (first, second, third) = (sampler(1.0), sampler(2.0), sampler(3.0));
    let primed = places_of(&[first, second]);
    assert_eq!(primed.get(&first), Some(&0));
    assert_eq!(primed.get(&second), Some(&1));
    assert_eq!(
        places_in(&primed, [second, first].into_iter()),
        Some(vec![1, 0])
    );
    assert_eq!(places_in(&primed, [first, third].into_iter()), None);
    assert_eq!(places_in(&primed, std::iter::empty()), Some(Vec::new()));
}
