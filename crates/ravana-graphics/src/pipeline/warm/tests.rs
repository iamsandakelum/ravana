//! The warm child's requests, its keys' lines and the pipelines it cannot
//! read from the book, spec 09 3.17.

use std::collections::HashMap;

use super::{Request, build, keep_list, of_rays, one_line, parse, tell_keys};
use crate::pipeline::book::Entry;
use crate::pipeline::left_out::{Named, fnv1a};

/// Requests read as keys, hosts of numbers, a first pipeline and a count,
/// or a list; others, and a count that runs past the numbers, do not.
#[test]
fn reads_requests() {
    let of_book = |request| Some((None, request));
    assert_eq!(parse("keys"), of_book(Request::Keys));
    assert_eq!(parse("120+3"), of_book(Request::Build(vec![120, 121, 122])));
    assert_eq!(parse(" 0+1\n"), of_book(Request::Build(vec![0])));
    assert_eq!(
        parse("7,3,30000"),
        of_book(Request::Build(vec![7, 3, 30_000]))
    );
    assert_eq!(parse("12"), of_book(Request::Build(vec![12])));
    assert_eq!(parse("hosts:3,5"), of_book(Request::Hosts(vec![3, 5])));
    assert_eq!(parse("hosts:2+2"), of_book(Request::Hosts(vec![2, 3])));
    assert_eq!(parse("hosts:x"), None);
    assert_eq!(parse("a+1"), None);
    assert_eq!(parse("1,x"), None);
    assert_eq!(parse(&format!("1+{}", usize::MAX)), None);
}

/// A request after the name of a book the game's files give and a colon
/// is of that book; `ship`, `pack`, `library`, `library again` and
/// `serve` read alone, and a name no book has does not read.
#[test]
fn reads_requests_of_the_games_books() {
    assert_eq!(
        parse("shipped:keys"),
        Some((Some("shipped"), Request::Keys))
    );
    assert_eq!(
        parse("pack:4,9"),
        Some((Some("pack"), Request::Build(vec![4, 9])))
    );
    assert_eq!(
        parse("shipped:hosts:1+2"),
        Some((Some("shipped"), Request::Hosts(vec![1, 2])))
    );
    assert_eq!(parse(" ship\n"), Some((None, Request::Ship)));
    assert_eq!(parse("pack"), Some((None, Request::Pack)));
    assert_eq!(parse("library"), Some((None, Request::Keep(false))));
    assert_eq!(parse("library again\n"), Some((None, Request::Keep(true))));
    assert_eq!(parse("library twice"), None);
    assert_eq!(parse(" serve\n"), Some((None, Request::Serve)));
    assert_eq!(parse("pack:serve"), None);
    assert_eq!(parse("shipped:library"), None);
    assert_eq!(parse("shipped:ship"), None);
    assert_eq!(parse("other:keys"), None);
}

/// Each key is told by its number in full hex, with no mark for an entry
/// of no compute program, and a reason is put on one line.
#[test]
fn tells_keys() {
    let entry = |byte: u8| Entry {
        key: [byte; 16],
        stages: Vec::new(),
        state: None,
    };
    let mut out = Vec::new();
    let entries = [entry(0xAB), entry(0x01)];
    let book = (std::env::temp_dir(), HashMap::new());
    assert!(tell_keys((&book.0, &entries, &book.1), &mut out));
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("key 0 {}\nkey 1 {}\n", "ab".repeat(16), "01".repeat(16))
    );
    assert_eq!(
        one_line("  the device\nrefused   it "),
        "the device refused it"
    );
}

/// A compute program that resolves traced rays' hits, known by its name
/// after `CS_`, makes another pipeline where host structures are kept; one
/// of another name, listed for no lift, does not.
#[test]
fn rays_programs_are_known() {
    let resolve = Named {
        length: 13,
        hash: fnv1a(b"CS_Resolve_Me"),
    };
    assert!(of_rays(b"..CS_Resolve_Me\0..", resolve));
    assert!(!of_rays(b"..CS_Other_Name\0..", resolve));
}

/// A number past the book, or an entry whose shader the book does not
/// hold, is refused with its reason.
#[test]
fn refuses_what_does_not_read() {
    let folder = std::env::temp_dir();
    let shaders = HashMap::new();
    assert_eq!(
        build(&folder, None, &shaders),
        Err(String::from("no such pipeline in the book"))
    );
    let entry = Entry {
        key: [5; 16],
        stages: vec![(5, [9; 32])],
        state: None,
    };
    assert_eq!(
        build(&folder, Some(&entry), &shaders),
        Err(String::from("its entry in the book does not read"))
    );
}

/// The keep list names each pipeline by its book and number, the book of
/// created pipelines as `book`; a line of a book no one knows, or one that
/// does not read, is passed over.
#[test]
fn reads_the_keep_list() {
    let text = "book 12\nshipped 0\n\npack 7\nother 3\nshipped x\nbook\n book 5 \n";
    assert_eq!(
        keep_list(text),
        vec![
            (None, 12),
            (Some("shipped"), 0),
            (Some("pack"), 7),
            (None, 5),
        ]
    );
}
