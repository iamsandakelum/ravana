//! The card's time by program: stretches between stamps counted for their
//! programs, and the programs it spent longest on.

use std::collections::HashMap;

use std::sync::atomic::Ordering;

use super::{
    BETWEEN_BARRIERS, FIRST_BARRIERS, LEAD_IN, LIST_START, Longest, Program, STARTS, Stamps,
    TESTED, TOLD, barrier, barrier_program, begun, by_host, by_queue, host_of, leads, phased,
    placed, queue_name, stretches, top, window_lines, window_of, work,
};
use crate::host::HostQueue;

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

/// Each stretch counts for its phase as for its program: one whose first
/// stamp was never written or whose stamps run backwards counts nothing.
#[test]
fn stretches_count_for_their_phases() {
    let ticks = [0, 1_000, 1_600, 2_500, 2_400];
    let named = [
        (String::from("compute 0b3c2a11"), 2),
        (String::from("compute 6d7fe774"), 3),
        (String::from("mesh 89d510b4 pixel b15ba489"), 1),
        (String::from("compute f22a76fc"), 1),
    ];
    let counted = phased(&ticks, &named, &[5, 1, 67, crate::phase::NONE]);
    assert_eq!(
        counted,
        vec![
            (1, String::from("compute 6d7fe774"), 600, 3),
            (67, String::from("mesh 89d510b4 pixel b15ba489"), 900, 1),
        ]
    );
}

/// The game's queues come with the card's longest first, ties by address,
/// each named by the kind of list it runs and its address; lists sent on
/// no queue of the game's and a queue let go are named so.
#[test]
fn queues_are_told_longest_first_by_kind() {
    let queues: HashMap<usize, (u64, u64)> = [
        (0x2000, (500, 4)),
        (0x1000, (9_000, 120)),
        (0x3000, (500, 2)),
        (0, (10, 1)),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        by_queue(&queues),
        vec![
            (0x1000, 9_000, 120),
            (0x2000, 500, 4),
            (0x3000, 500, 2),
            (0, 10, 1)
        ]
    );
    assert_eq!(queue_name(0x1000, Some(0)), "direct 0x1000");
    assert_eq!(queue_name(0x2000, Some(2)), "compute 0x2000");
    assert_eq!(queue_name(0x3000, Some(3)), "copy 0x3000");
    assert_eq!(queue_name(0x4000, None), "gone 0x4000");
    assert_eq!(queue_name(0, None), "on no queue of the game's");
}

/// A window reads as a start and a length in seconds; nothing else reads.
/// Its lines name their fields first, then each phase and program with the
/// card's longest first, milliseconds and calls a frame and its share, `-`
/// for no phase.
#[test]
fn windows_read_and_write_every_program_by_phase() {
    assert_eq!(window_of("140,150"), Some((140.0, 150.0)));
    assert_eq!(window_of(" 12.5 , 3 "), Some((12.5, 3.0)));
    assert_eq!(window_of("140"), None);
    assert_eq!(window_of("140,0"), None);
    assert_eq!(window_of("-1,5"), None);
    assert_eq!(window_of("a,5"), None);
    let totals: HashMap<(u16, String), (u64, u64)> = [
        ((1, String::from("compute 6d7fe774")), (3_000, 40)),
        (
            (crate::phase::NONE, String::from("list start")),
            (1_000, 20),
        ),
    ]
    .into_iter()
    .collect();
    let lines = window_lines(&totals, 10, 100.0);
    assert_eq!(
        lines,
        vec![
            String::from("phase\tprogram\tms\tcalls\tshare"),
            String::from("1\tcompute 6d7fe774\t3.000\t4.0\t75.00"),
            String::from("-\tlist start\t1.000\t2.0\t25.00"),
        ]
    );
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

/// The card's time by host queue comes a frame, each queue's milliseconds
/// and lists over the second's frames; a list that stamped nothing has no
/// host queue to note and counts as the main one's.
#[test]
fn tells_the_card_time_by_host_queue() {
    let mut none: Option<Stamps> = None;
    placed(&mut none, HostQueue::Second);
    assert_eq!(host_of(none.as_ref()), HostQueue::Main);
    let hosts = [(30_000, 60), (10_000, 20)];
    let (main, second) = by_host(&hosts, 1_000.0, 2.0);
    assert!((main.0 - 15.0).abs() < 1e-9 && (main.1 - 30.0).abs() < 1e-9);
    assert!((second.0 - 5.0).abs() < 1e-9 && (second.1 - 10.0).abs() < 1e-9);
}
