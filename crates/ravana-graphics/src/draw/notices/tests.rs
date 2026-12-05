//! Spec 05 3.19 with values of their own: ranges kept and joined, the
//! slots they make due and when, a table's lately left out, writes kept for
//! bakes, and the backlog's slots due only when uploaded before.

use std::sync::{Arc, Mutex, PoisonError};

use ravana_watch::hooks::Told;

use super::{Due, joined, merged, queue, take, told};
use crate::draw::backlog::{Backlog, Shadow};
use crate::draw::footprints::{Footprints, Rule};
use crate::draw::stamps::{Stamps, Switches};

/// The notices are kept for every heap at once: one test at a time.
static TURN: Mutex<()> = Mutex::new(());

/// A texture start well inside title memory.
const AT: u64 = 0x3_4000_0000;

/// The bytes of each texture at full size.
const SPAN: u64 = 0x1_0000;

/// Footprints of slots 4 and 5, at [`AT`] and `SPAN * 4` past it.
fn footprints() -> Footprints {
    let mut footprints = Footprints::new(Rule::SharedStart);
    assert_eq!(footprints.note(4, AT, AT + SPAN, true).len(), 0);
    assert_eq!(
        footprints.note(5, AT + SPAN * 4, AT + SPAN * 5, true).len(),
        0
    );
    footprints
}

/// Tells the notices `told` of `len` bytes from `at`.
fn tell(kind: Told, at: u64, len: u64) {
    told(
        kind,
        usize::try_from(at).unwrap(),
        usize::try_from(len).unwrap(),
    );
}

/// Ranges sorted, those that touch or overlap joined.
#[test]
fn ranges_are_joined() {
    let ranges = vec![(30, 40), (0, 10), (10, 20), (35, 50), (60, 70)];
    assert_eq!(joined(ranges), [(0, 20), (30, 50), (60, 70)]);
}

/// A slot named twice is due once, at its earliest, and only when
/// uploaded before when every notice says so.
#[test]
fn slots_are_due_once() {
    let due = |slot, frame, uploaded_before| Due {
        slot,
        frame,
        uploaded_before,
    };
    let merged = merged(vec![due(7, 12, true), due(3, 9, true), due(7, 10, false)]);
    assert_eq!(merged, [due(3, 9, true), due(7, 10, false)]);
}

/// Ranges changed with no descriptor written, mapped anew or about to go
/// make the slots in them due the next frame, one a table made lately
/// left out; a write behind the guards is kept for bakes and makes its
/// slot due in the frame a bake takes it; other notices and memory
/// outside every span are left out.
#[test]
fn notices_make_slots_due() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let footprints = footprints();
    let stamps = Stamps::new(16);
    let _ = take(&footprints, &stamps, 0, true);
    tell(Told::Changed, AT + 0x100, 0x100);
    tell(Told::Unmapping, AT + SPAN * 4, 0x1000);
    tell(Told::Moved, AT + SPAN * 4, 0x1000);
    tell(Told::PagesWritten, AT + 0x200, 0x10);
    tell(Told::Remapped, 0x10, 0x10);
    let due = take(&footprints, &stamps, 100, false);
    assert_eq!(
        due,
        [
            Due {
                slot: 4,
                frame: 101,
                uploaded_before: false
            },
            Due {
                slot: 5,
                frame: 101,
                uploaded_before: false
            }
        ]
    );
    let baked = take(&footprints, &stamps, 101, true);
    assert_eq!(
        baked,
        [Due {
            slot: 4,
            frame: 101,
            uploaded_before: true
        }]
    );
    let shadow = Arc::new(Shadow::new(16));
    let backlog = Mutex::new(Backlog::new(Arc::clone(&shadow)));
    stamps.table((5, 102, false), (&backlog, &shadow), Switches::chosen());
    tell(Told::Remapped, AT, SPAN * 5);
    assert_eq!(
        take(&footprints, &stamps, 102, false),
        [Due {
            slot: 4,
            frame: 103,
            uploaded_before: false
        }]
    );
}

/// The slots made due enter the backlog with their memory changed, but
/// one due only when uploaded before is left while it waits queued and
/// was never uploaded.
#[test]
fn queued_slots_wait_for_their_first_upload() {
    let shadow = Arc::new(Shadow::new(16));
    let mut backlog = Backlog::new(shadow);
    backlog.write(6, 50, 0, false);
    let due = [
        Due {
            slot: 6,
            frame: 52,
            uploaded_before: true,
        },
        Due {
            slot: 8,
            frame: 52,
            uploaded_before: true,
        },
        Due {
            slot: 9,
            frame: 51,
            uploaded_before: false,
        },
    ];
    assert_eq!(queue(&mut backlog, &due, 50), 2);
    assert!(backlog.queued(6) && backlog.queued(8) && backlog.queued(9));
}
