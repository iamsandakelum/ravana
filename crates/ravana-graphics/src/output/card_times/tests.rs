//! The card's time by program: stretches between stamps counted for their
//! programs, and the programs it spent longest on.

use std::collections::HashMap;

use std::sync::atomic::Ordering;

use super::{
    BETWEEN_BARRIERS, FIRST_BARRIERS, LEAD_IN, LIST_START, Longest, Program, STARTS, TESTED, TOLD,
    barrier, barrier_program, begun, leads, stretches, top, work,
};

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

/// What a list records before its first work is stamped while its start,
/// or the same, runs, or nothing does, and never once other work ran;
/// anything else always is.
#[test]
fn leading_stretches_stand_only_before_work() {
    let leading = Program::Leading(FIRST_BARRIERS);
    assert!(leads(None, &leading));
    assert!(leads(Some(&Program::Own(LIST_START)), &leading));
    assert!(leads(Some(&leading), &leading));
    assert!(!leads(Some(&Program::Own("a pass")), &leading));
    assert!(leads(
        Some(&Program::Own("a pass")),
        &Program::Own("another pass")
    ));
}

/// A barrier of the title's is stamped as the barriers before work while
/// nothing but the list's start or such barriers ran, else as the
/// barriers between work.
#[test]
fn barriers_stand_before_or_between_work() {
    let name = |running: Option<&Program>| barrier_program(running).name();
    assert_eq!(name(None), FIRST_BARRIERS);
    assert_eq!(name(Some(&Program::Own(LIST_START))), FIRST_BARRIERS);
    assert_eq!(
        name(Some(&Program::Leading(FIRST_BARRIERS))),
        FIRST_BARRIERS
    );
    assert_eq!(name(Some(&Program::Own("a pass"))), BETWEEN_BARRIERS);
    assert_eq!(
        name(Some(&Program::Own(BETWEEN_BARRIERS))),
        BETWEEN_BARRIERS
    );
}

/// On the card, with the card's clock stamped on the test's thread: the
/// title's barriers between a list's work stand as one stretch of their
/// own, with their calls, up to the work after them.
#[test]
fn barriers_between_work_stand_apart() {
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
    barrier(host, list.list(), &mut stamps);
    work(host, list.list(), &mut stamps, Program::Own("a pass"));
    barrier(host, list.list(), &mut stamps);
    barrier(host, list.list(), &mut stamps);
    work(host, list.list(), &mut stamps, Program::Own("a pass"));
    TESTED.set(false);
    let stretches: Vec<(String, u64)> = stamps.as_ref().map_or_default(|stamps| {
        stamps
            .stretches
            .iter()
            .map(|(program, calls)| (program.name(), *calls))
            .collect()
    });
    assert_eq!(
        stretches,
        [
            (String::from(LIST_START), 1),
            (String::from(FIRST_BARRIERS), 1),
            (String::from("a pass"), 1),
            (String::from(BETWEEN_BARRIERS), 2),
            (String::from("a pass"), 1),
        ]
    );
    list.recycle();
}

/// On the card, with the card's clock stamped on the test's thread: the
/// title's barriers before a list's first work stand as one stretch of
/// their own after its start, with their calls, and one after the first
/// work is left out; a lead-in's stamp is counted.
#[test]
fn leading_barriers_and_lead_ins_stand_apart() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let list = crate::list::host::HostList::fresh(host).unwrap();
    let (mut stamps, mut lead) = (None, None);
    TESTED.set(true);
    let lead_ins = STARTS[1].load(Ordering::Relaxed);
    begun(host, list.list(), &mut stamps);
    work(
        host,
        list.list(),
        &mut stamps,
        Program::Leading(FIRST_BARRIERS),
    );
    work(
        host,
        list.list(),
        &mut stamps,
        Program::Leading(FIRST_BARRIERS),
    );
    work(host, list.list(), &mut stamps, Program::Own("a pass"));
    work(
        host,
        list.list(),
        &mut stamps,
        Program::Leading(FIRST_BARRIERS),
    );
    work(host, list.list(), &mut lead, Program::Own(LEAD_IN));
    TESTED.set(false);
    let stretches: Vec<(String, u64)> = stamps.as_ref().map_or_default(|stamps| {
        stamps
            .stretches
            .iter()
            .map(|(program, calls)| (program.name(), *calls))
            .collect()
    });
    assert_eq!(
        stretches,
        [
            (String::from(LIST_START), 1),
            (String::from(FIRST_BARRIERS), 2),
            (String::from("a pass"), 1),
        ]
    );
    assert!(STARTS[1].load(Ordering::Relaxed) > lead_ins);
    list.recycle();
}

/// The longest list runs from its first written stamp to its last, and the
/// longest stretch keeps its program and calls; later lists keep the
/// longest of each.
#[test]
fn the_longest_list_and_stretch_are_kept() {
    let mut longest = Longest::new();
    let spans = [
        (String::from("compute 1"), 400, 2),
        (String::from("ray-tracing structures"), 900, 5),
    ];
    longest.take_in(&[0, 1_000, 1_400, 2_300], &spans);
    assert_eq!(longest.list, 1_300);
    assert_eq!(
        longest.stretch,
        (900, String::from("ray-tracing structures"), 5)
    );
    longest.take_in(&[5_000, 5_100], &[(String::from("compute 2"), 100, 1)]);
    assert_eq!(longest.list, 1_300);
    assert_eq!(longest.stretch.0, 900);
    longest.take_in(&[10, 3_010], &[(String::from("compute 3"), 3_000, 1)]);
    assert_eq!(longest.list, 3_000);
    assert_eq!(longest.stretch.1, "compute 3");
}
