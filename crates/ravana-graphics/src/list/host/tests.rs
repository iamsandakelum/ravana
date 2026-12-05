//! Title copies joined end to end, with values of our own.

use std::sync::PoisonError;

use super::{HostList, Step, goes_on};

/// A copy goes on from the one before only when both its ends do and the
/// two as one read none of the bytes they write.
#[test]
fn copies_go_on_only_end_to_end_and_apart() {
    assert!(goes_on((1000, 5000, 16), (1016, 5016, 32)));
    assert!(goes_on((5000, 1000, 16), (5016, 1016, 32)));
    assert!(!goes_on((1000, 5000, 16), (1020, 5016, 32)));
    assert!(!goes_on((1000, 5000, 16), (1016, 5020, 32)));
    assert!(!goes_on((1000, 5000, 16), (1000, 5000, 16)));
    assert!(!goes_on((1000, 1016, 16), (1016, 1032, 16)));
    assert!(!goes_on((1016, 1000, 16), (1032, 1016, 16)));
    assert!(goes_on((1000, 1032, 16), (1016, 1048, 16)));
    assert!(!goes_on((u64::MAX - 8, 0, 8), (0, 8, 8)));
}

/// On the card: a title copy going on from the one recorded just before it
/// joins it, and one recorded after a fill stands on its own.
#[test]
fn copies_that_go_on_are_joined() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut list = HostList::fresh(host).unwrap();
    list.defer_copy(0x10_0000, 0x50_0000, 16);
    list.defer_copy(0x10_0010, 0x50_0010, 32);
    assert!(list.fill(host, 0x70_0000, 64).is_some());
    list.defer_copy(0x10_0030, 0x50_0030, 16);
    let copies: Vec<(u64, u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Copy { to, from, length } => Some((to, from, length)),
            _ => None,
        })
        .collect();
    assert!(list.close().is_ok());
    assert_eq!(
        copies,
        [(0x10_0000, 0x50_0000, 48), (0x10_0030, 0x50_0030, 16)]
    );
}
