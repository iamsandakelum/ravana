//! The ledger of Ravana's allocations: sites by file and line, told the
//! most bytes first with their memory, and on the card a buffer counted at
//! the line that asked for it until its last reference goes.

use std::collections::HashSet;

use super::{Buffers, Side, Site, Split, buffers, held, short, split, told, totals};
use crate::resource::copies::Written;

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

/// Buffers are summed by their file without its folder and extension,
/// textures by what they are, in the memory asked for, the most first and
/// a tie by name; the card's sites split into textures and buffers.
#[test]
fn sites_are_summed_by_maker() {
    let sites: [(Site, u64, u64); 5] = [
        ((true, "named buffer", "memory/feed.rs", 339), 5 << 20, 1),
        (
            (true, "named buffer", "memory\\allotted.rs", 738),
            3 << 20,
            2,
        ),
        (
            (true, "buffer for lists", "memory/allotted.rs", 9),
            2 << 20,
            1,
        ),
        (
            (true, "texture apart, depth", "resource/copies.rs", 2070),
            4 << 20,
            3,
        ),
        ((false, "upload buffer", "memory/arena.rs", 240), 1 << 20, 1),
    ];
    assert_eq!(
        super::by_maker(&sites, true),
        [
            ("allotted", 5 << 20),
            ("feed", 5 << 20),
            ("texture apart, depth", 4 << 20)
        ]
    );
    assert_eq!(super::by_maker(&sites, false), [("arena", 1 << 20)]);
    assert_eq!(super::card_parts(&sites), (4 << 20, 10 << 20));
    assert!(super::is_texture("twin of a depth texture"));
    assert!(!super::is_texture("named buffer"));
}

/// Copies of textures the card writes split by the pool: a member's title
/// range is in the pool's span, its pages counted once where two members
/// show the same page, its pages no view shows told apart; a copy with no
/// title memory, a twin's side or streamed levels', is the rest's and
/// shows nothing; the twins and those named are summed over both.
#[test]
fn written_copies_split_by_the_pool() {
    let page = 64 << 10;
    let pool = 0x10_0000_0000_u64;
    let copy = |at: u64, bytes: u64, twins: (u64, u64), named: (u64, u64)| Written {
        title: (at, bytes),
        bytes: bytes / 2,
        twins,
        named,
    };
    let written = [
        copy(pool, 2 * page, (1, 100), (1, 100)),
        copy(pool + 0x1000_0000, 2 * page, (0, 0), (0, 0)),
        copy(0x20_0000_0000, page, (2, 300), (0, 0)),
        copy(0, 0, (0, 0), (0, 0)),
    ];
    let shown = |at: u64, bytes: u64, pages: &mut HashSet<(u64, u64)>| {
        let first = u64::from(at >= pool + 0x1000_0000);
        let count = bytes / page;
        let mut unshown = 0;
        for index in 0..count {
            if at == 0x20_0000_0000 && index == 0 {
                unshown += page;
                continue;
            }
            pages.insert((7, (first + index) * page));
        }
        unshown
    };
    let got = split(
        &written,
        |at, _| (pool..pool + 0x2000_0000).contains(&at),
        shown,
    );
    assert_eq!(
        got,
        Split {
            pool: Side {
                copies: 2,
                bytes: 2 * page,
                title: 4 * page,
                pages: 3 * page,
                unshown: 0,
                twins: 100,
            },
            other: Side {
                copies: 2,
                bytes: page / 2,
                title: page,
                pages: 0,
                unshown: page,
                twins: 300,
            },
            twins: (3, 400),
            named: (1, 100),
        }
    );
}

/// The pool's buffers count each page their ranges show once, a page two
/// of them show among them, and of those the pages the textures' copies
/// show too; a buffer of no bytes shows none but is counted.
#[test]
fn buffers_count_their_pages_once_beside_the_textures() {
    let page = 64 << 10;
    let first = 0x10_0000_0000_u64;
    let second = first + 0x10_0000;
    let textures: HashSet<(u64, u64)> = [(7, 0), (7, page)].into_iter().collect();
    let shown = |at: u64, bytes: u64, pages: &mut HashSet<(u64, u64)>| {
        assert_ne!(bytes, 0);
        let firsts = if at == first {
            [page, 2 * page]
        } else {
            [2 * page, 2 * page]
        };
        pages.extend(firsts.into_iter().map(|offset| (7, offset)));
        0
    };
    let got = buffers(
        &[(first, 2 * page), (second, page), (second + page, 0)],
        &textures,
        shown,
    );
    assert_eq!(
        got,
        Buffers {
            copies: 3,
            pages: 2 * page,
            shared: page,
        }
    );
    assert_eq!(buffers(&[], &textures, shown), Buffers::default());
}
