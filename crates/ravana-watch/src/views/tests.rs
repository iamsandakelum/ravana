//! The view book's pages: a page the game shows at two addresses counts
//! once, and the pages of a range no view shows are told apart.

use std::collections::HashSet;

use super::{forget, note_view, pages_shown, sections_shown};
use crate::quiet::BLOCK;

/// A range across two views tells the section bytes under it a run per
/// page, from the byte it starts at to the one it ends at, the second
/// view's runs where it shows its section, and the part past both views
/// as unshown.
#[test]
fn sections_shown_per_page() {
    let _serial = crate::tests::serial();
    let section = 0x0091_0002;
    let first = 0x7f20_0000_0000_usize;
    note_view(first, 2 * BLOCK, section, 4 * BLOCK as u64);
    note_view(first + 2 * BLOCK, BLOCK, section, 0);
    let mut runs = Vec::new();
    let unshown = sections_shown(first + 100, 3 * BLOCK + 50, &mut runs);
    let page = BLOCK as u64;
    assert_eq!(
        runs,
        [
            (section, 4 * page + 100, 5 * page),
            (section, 5 * page, 6 * page),
            (section, 0, page)
        ]
    );
    assert_eq!(unshown, 150);
    forget(first, 3 * BLOCK);
    runs.clear();
    assert_eq!(sections_shown(first, BLOCK, &mut runs), BLOCK);
    assert_eq!(runs, [] as [(u64, u64, u64); 0]);
}

/// Two views showing one section, the second from the first's second page,
/// give three pages between them, the page they share once; a range
/// reaching a page past the second view tells that page as unshown.
#[test]
fn shared_pages_count_once() {
    let _serial = crate::tests::serial();
    let section = 0x0091_0001;
    let first = 0x7f10_0000_0000_usize;
    let second = first + 64 * BLOCK;
    note_view(first, 2 * BLOCK, section, 0);
    note_view(second, 2 * BLOCK, section, BLOCK as u64);
    let mut pages = HashSet::new();
    assert_eq!(pages_shown(first + 100, 2 * BLOCK - 100, &mut pages), 0);
    assert_eq!(pages.len(), 2);
    assert_eq!(pages_shown(second, 3 * BLOCK, &mut pages), BLOCK);
    assert_eq!(
        pages,
        HashSet::from([
            (section, 0),
            (section, BLOCK as u64),
            (section, 2 * BLOCK as u64)
        ])
    );
    forget(first, 2 * BLOCK);
    forget(second, 2 * BLOCK);
    let mut gone = HashSet::new();
    assert_eq!(pages_shown(first, BLOCK, &mut gone), BLOCK);
    assert!(gone.is_empty());
}
