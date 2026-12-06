//! The card's time by program: stretches between stamps counted for their
//! programs, and the programs it spent longest on.

use std::collections::HashMap;

use super::{stretches, top};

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
