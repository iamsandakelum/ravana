//! The ledger of Ravana's allocations: sites by file and line, told the
//! most bytes first with their memory, and on the card a buffer counted at
//! the line that asked for it until its last reference goes.

use super::{Site, held, short, told, totals};

/// A file is told from its crate's `src` on, whichever slash the build
/// used; a path with no `src` is told whole.
#[test]
fn sites_are_told_from_src() {
    assert_eq!(
        short("crates\\ravana-graphics\\src\\memory\\owned.rs"),
        "memory\\owned.rs"
    );
    assert_eq!(
        short("crates/ravana-graphics/src/resource/copies.rs"),
        "resource/copies.rs"
    );
    assert_eq!(short("lib.rs"), "lib.rs");
}

/// Sites are told with their memory, mebibytes, objects, what they are and
/// their line, and their bytes summed by memory.
#[test]
fn sites_are_told_and_summed() {
    let sites: [(Site, u64, u64); 2] = [
        ((true, "named buffer", "memory/owned.rs", 117), 3 << 20, 2),
        ((false, "upload buffer", "memory/arena.rs", 240), 1 << 20, 1),
    ];
    assert_eq!(
        told(&sites),
        "card 3 MiB 2 named buffer memory/owned.rs:117; pc 1 MiB 1 upload buffer memory/arena.rs:240"
    );
    assert_eq!(totals(&sites), (3 << 20, 1 << 20));
}

/// On the card: a buffer of the card's memory made while this thread counts
/// allocations is held at this file and the line that asked for it, its
/// bytes on 64 KiB, until its last reference goes.
#[test]
fn buffers_are_held_where_they_were_asked_for() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    super::TESTED.set(true);
    let asked = line!() + 1;
    let buffer = crate::memory::factory::make(host, crate::memory::factory::Kind::Unordered, 1000);
    let here = |sites: &[(Site, u64, u64)]| {
        sites
            .iter()
            .find(|&&((card, _, file, line), ..)| {
                card && line == asked
                    && (file.ends_with("ledger\\tests.rs") || file.ends_with("ledger/tests.rs"))
            })
            .map(|&(_, bytes, objects)| (bytes, objects))
    };
    let while_made = here(&held());
    drop(buffer);
    let once_gone = here(&held());
    super::TESTED.set(false);
    assert_eq!(while_made, Some((64 << 10, 1)));
    assert_eq!(once_gone, None);
}
