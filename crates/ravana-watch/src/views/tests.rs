//! The view book's pages: a page the game shows at two addresses counts
//! once, and the pages of a range no view shows are told apart.

use std::collections::HashSet;

use super::{forget, note_view, pages_shown};
use crate::quiet::BLOCK;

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
