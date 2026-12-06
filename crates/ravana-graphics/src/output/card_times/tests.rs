//! The card's time by program: stretches between stamps counted for their
//! programs, and the programs it spent longest on.

use std::collections::HashMap;

use super::{Program, TESTED, TOLD, begun, stretches, top, work};

/// Each stretch between two stamps counts for its program with its calls;
/// one whose first stamp was never written or whose stamps run backwards
/// counts nothing, and a stretch past the stamps is left out.
#[test]
fn stretches_count_for_their_programs() {
    let ticks = [1_000, 1_600, 1_600, 2_500, 2_400];
    let named = [
        (String::from("compute 6d7fe774"), 3),
        (String::from("mesh 89d510b4 pixel b15ba489"), 1),
        (String::from("compute 6d7fe774"), 2),
        (String::from("compute f22a76fc"), 1),
        (String::from("left past the stamps"), 9),
    ];
    let counted = stretches(&ticks, &named);
    assert_eq!(
        counted,
        vec![
            (String::from("compute 6d7fe774"), 600, 3),
            (String::from("mesh 89d510b4 pixel b15ba489"), 0, 1),
            (String::from("compute 6d7fe774"), 900, 2),
        ]
    );
    assert_eq!(stretches(&[0, 500], &named[..1]), Vec::new());
}

/// The programs come longest first, ties by name, as many as asked.
#[test]
fn the_longest_programs_come_first() {
    let totals: HashMap<String, (u64, u64)> = [
        (String::from("a"), (10, 1)),
        (String::from("b"), (30, 2)),
        (String::from("c"), (30, 5)),
        (String::from("d"), (5, 9)),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        top(&totals, 3),
        vec![("b", 30, 2), ("c", 30, 5), ("a", 10, 1)]
    );
    assert_eq!(top(&totals, 10).len(), 4);
}

/// The line tells the forty programs the card spent longest on, of fifty,
/// longest first.
#[test]
fn forty_programs_are_told() {
    let totals: HashMap<String, (u64, u64)> = (0..50_u64)
        .map(|number| (format!("program {number:02}"), (number, 1)))
        .collect();
    let told = top(&totals, TOLD);
    assert_eq!(told.len(), 40);
    assert_eq!((told[0].0, told[39].0), ("program 49", "program 10"));
}

/// On the card, with the card's clock stamped on the test's thread: a list
/// opening stamps its start as "list start", the stretch to its first call
/// counted under that name.
#[test]
fn lists_stamp_their_start() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let list = crate::list::host::HostList::fresh(host).unwrap();
    let mut stamps = None;
    TESTED.set(true);
    begun(host, list.list(), &mut stamps);
    work(host, list.list(), &mut stamps, Program::Own("a pass"));
    TESTED.set(false);
    let names: Vec<String> = stamps.as_ref().map_or_default(|stamps| {
        stamps
            .stretches
            .iter()
            .map(|(program, _)| program.name())
            .collect()
    });
    assert_eq!(names, ["list start", "a pass"]);
    list.recycle();
}
