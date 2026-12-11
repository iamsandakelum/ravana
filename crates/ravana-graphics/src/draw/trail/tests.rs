//! The trail of numbered operations: their notes in words, with what a
//! clamp let run, markers told by the notes they name, and marks cut to
//! 32 bits.

use std::sync::PoisonError;

use super::{Clamped, MARK, Note, What, clamped, describe, keep, mark_of, note, told};
use crate::list::host::HostList;

/// The whole path of [`marked_child`], which
/// [`markers_are_not_counted_as_recordings`] runs in a process of its own.
const MARKED_CHILD: &str = "draw::trail::tests::marked_child";

/// On the card: the marker a note puts on a list with the removal records
/// following each list's operations, `RAVANA_DRED_LEAN=0` in a process of
/// its own, is not counted as a recording, so executions noted one after
/// another may still run together; lean, as by default, a note marks
/// nothing and counts nothing either.
#[test]
fn markers_are_not_counted_as_recordings() {
    notes_record_nothing();
    crate::tests::in_own_process_with(MARKED_CHILD, &[("RAVANA_DRED_LEAN", "0")]);
}

/// The body of [`markers_are_not_counted_as_recordings`] with the records
/// following each list's operations.
#[test]
fn marked_child() {
    if !crate::tests::own_process(MARKED_CHILD) {
        return;
    }
    assert_eq!(crate::removal::marked(), crate::removal::kept());
    notes_record_nothing();
}

/// On the card: two notes on a fresh list, marked or not, leave its count
/// of recordings as it was.
fn notes_record_nothing() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let list = HostList::fresh(host).unwrap();
    let before = list.recorded();
    note(&list, bare(What::Dispatch { groups: [1, 1, 1] }));
    note(&list, bare(What::Dispatch { groups: [2, 1, 1] }));
    assert_eq!(list.recorded(), before);
    list.recycle();
}

/// A note of what, with no host pipeline or record.
const fn bare(what: What) -> Note {
    Note {
        what,
        pipeline: None,
        record: None,
    }
}

/// An indirect execution's note says its records, stride and most, and
/// with its clamp's trail the counts and the first record as asked and as
/// run; a dispatch's note says its groups.
#[test]
fn notes_in_words() {
    let indirect = bare(What::Indirect {
        kind: 2,
        stride: 12,
        most: 37,
    });
    assert_eq!(
        describe(7, &indirect, None),
        "op 7, an indirect execution of dispatches, stride 12, most 37, no host pipeline noted"
    );
    let ran = Clamped {
        counted: 900,
        kept: 37,
        most: 37,
        asked: [70_000, 1, 1],
        ran: [65_535, 1, 1],
    };
    assert_eq!(
        describe(7, &indirect, Some(ran)),
        "op 7, an indirect execution of dispatches, stride 12, most 37, no host pipeline noted; \
         the clamp let 37 of 37 run, the title counting 900, the first record asked 70000 1 1 and \
         ran 65535 1 1"
    );
    let dispatch = bare(What::Dispatch { groups: [8, 4, 1] });
    assert_eq!(
        describe(9, &dispatch, None),
        "op 9, a dispatch of 8 x 4 x 1 groups, no host pipeline noted"
    );
}

/// A marker naming a kept number is told by its note; any other context,
/// or a number the notes no longer keep, stays as it is; with no trail the
/// clamp's part is left out.
#[test]
fn markers_are_told_by_their_notes() {
    let number = keep(bare(What::Indirect {
        kind: 0,
        stride: 16,
        most: 3,
    }));
    assert_eq!(
        told(&format!("{MARK}{number}")),
        format!(
            "op {number}, an indirect execution of draws, stride 16, most 3, no host pipeline noted"
        )
    );
    assert_eq!(clamped(number), None);
    assert_eq!(told("a shadow pass"), "a shadow pass");
    let forgotten = format!("{MARK}{}", number + 1_000_000);
    assert_eq!(told(&forgotten), forgotten);
}

/// The clamp writes a number's low 32 bits.
#[test]
fn marks_are_cut_to_32_bits() {
    assert_eq!(mark_of(5), 5);
    assert_eq!(mark_of((1 << 32) + 5), 5);
    assert_eq!(mark_of(u64::MAX), u32::MAX);
}
