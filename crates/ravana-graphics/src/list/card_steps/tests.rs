//! How a submission's steps done on the card are laid out in its buffer.

use super::{JOIN, Place, Span, lay_out};

/// A place of copy `copy` at title address `from` of `length` bytes, at
/// level `level`.
const fn place(copy: usize, from: u64, length: u64, level: u32) -> Place {
    Place {
        copy,
        from,
        length,
        level,
        at: 0,
    }
}

/// Every place lies in a run of its copy and level as far from the run's
/// start as in title memory, on 256 bytes in the buffer; runs do not meet
/// and none passes `end`.
fn places_fit_spans(places: &[Place], spans: &[Span], end: u64) {
    for place in places {
        let held = spans.iter().any(|span| {
            span.copy == place.copy
                && span.level == place.level
                && span.from <= place.from
                && place.from + place.length <= span.from + span.length
                && span.at + (place.from - span.from) == place.at
        });
        assert!(held, "no run holds {place:?}: {spans:?}");
        assert!(place.at.is_multiple_of(256), "{place:?} is off 256 bytes");
    }
    let mut taken: Vec<(u64, u64)> = spans
        .iter()
        .map(|span| (span.at, span.at + span.length))
        .collect();
    taken.sort_unstable();
    assert!(
        taken.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "{taken:?}"
    );
    assert!(
        taken.iter().all(|&(_, to)| to <= end),
        "{taken:?} past {end}"
    );
}

/// A frame's constant buffers one after the other in the title's ring, read
/// in no order and some twice, are one copy into the buffer.
#[test]
fn neighbouring_fills_are_one_copy() {
    let mut places: Vec<Place> = (0..40_u64)
        .rev()
        .map(|number| place(3, 0x10_0000 + number * 0x300, 0x200, 0))
        .collect();
    places.push(place(3, 0x10_0000 + 7 * 0x300, 0x200, 0));
    let (spans, end) = lay_out(&mut places, JOIN);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].from, 0x10_0000);
    assert_eq!(end, 39 * 0x300 + 0x200);
    places_fit_spans(&places, &spans, end);
    assert_eq!(places[0].at, places[40].at + 32 * 0x300);
}

/// Places of other copies or levels, past the gap, or off 256 bytes in
/// title memory are copies of their own, each starting on 256 bytes.
#[test]
fn far_and_unaligned_fills_are_apart() {
    let mut places = vec![
        place(1, 0x1000, 0x100, 0),
        place(1, 0x1100, 0x100, 0),
        place(1, 0x1400 + JOIN + 0x100, 0x100, 0),
        place(2, 0x1300, 0x100, 0),
        place(1, 0x1210, 0x40, 0),
        place(1, 0x1300, 0x100, 0),
        place(1, 0x1200, 0x100, 1),
    ];
    let (spans, end) = lay_out(&mut places, JOIN);
    assert_eq!(spans.len(), 6, "{spans:?}");
    places_fit_spans(&places, &spans, end);
    assert_eq!(places[1].at, places[0].at + 0x100);
}

/// No places, no copies and no bytes.
#[test]
fn nothing_to_lay_out() {
    assert_eq!(lay_out(&mut [], JOIN), (Vec::new(), 0));
}
