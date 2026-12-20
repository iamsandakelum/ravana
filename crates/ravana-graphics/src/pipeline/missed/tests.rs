//! The hold's line of the pipelines the driver built while the game
//! loaded: builds noted as given by the library or made, refusals passed
//! over, the first few kept with their shaders; each one's reason from
//! what the warm left; the names looked for in the warm's files; the
//! line's words.

use std::collections::HashSet;

use super::{
    BUILT_NAMES, Found, KEPT_NAMES, Missed, NAMED, Noted, Why, Window, named_in, summed, why_of,
};
use crate::pipeline::built::Warmed;
use crate::pipeline::intern;
use crate::pipeline::library::Word;
use crate::pipeline::record::Record;
use crate::pipeline::state::GraphicsState;

/// A graphics record of two made-up shaders told apart by `tag`.
fn record(tag: u8) -> Record {
    Record::new(
        vec![
            intern("vertex", &[tag; 40]),
            intern("pixel", &[tag.wrapping_add(1); 44]),
        ],
        Some(GraphicsState::default()),
    )
}

/// A pipeline made of the record of `key`, named `name`, with the
/// library's `word` on it.
fn noted(key: &str, name: &str, word: Option<Word>) -> Noted {
    Noted {
        key: key.to_owned(),
        name: name.to_owned(),
        word,
        quad: false,
        shaders: None,
    }
}

/// A pipeline the library gave is counted, one the driver made, around the
/// library or with none, counted and kept, the first few with their
/// shaders, a quad-mask variant marked so; a refusal is not noted.
#[test]
fn notes_builds_by_the_library_word() {
    let first = record(0x31);
    let mut window = Window::new();
    window.note(&first, Some("aa"), Some(Word::Held));
    window.note(&first, None, Some(Word::NotHeld));
    window.note(&first, Some("bb"), Some(Word::NotHeld));
    window.note(first.masked(), Some("cc"), Some(Word::Around));
    for _ in 0..NAMED {
        window.note(&first, Some("dd"), None);
    }
    assert_eq!(window.loaded, 1);
    assert_eq!(window.built, 2 + NAMED as u64);
    assert_eq!(window.noted.len(), 2 + NAMED);
    assert!(
        window.noted[..NAMED]
            .iter()
            .all(|noted| noted.shaders.is_some())
    );
    assert!(
        window.noted[NAMED..]
            .iter()
            .all(|noted| noted.shaders.is_none())
    );
    assert_eq!(window.noted[0].key, first.key_hex());
    assert_eq!(window.noted[0].name, "bb");
    assert!(!window.noted[0].quad);
    assert!(window.noted[1].quad);
    assert_eq!(window.noted[1].key, first.masked_key_hex());
    assert_eq!(window.noted[1].word, Some(Word::Around));
}

/// A pipeline made with no library, or around it, says so whatever the
/// warm did; one whose own name the warm kept was refused by the library,
/// and one it built and did not keep was never kept, whatever book's
/// record built it; else with no warm for this translator, that; its
/// record not among the warm's keys is in no book after a warm that built
/// every record and left by one not done; among them, another name.
#[test]
fn tells_why_each_was_missing() {
    let keys: HashSet<String> = ["k1", "k2", "k3"].map(String::from).into();
    let done = Warmed {
        complete: true,
        keys: keys.clone(),
    };
    let partial = Warmed {
        complete: false,
        keys,
    };
    let found = Found {
        built: ["n2", "n3"].map(String::from).into(),
        kept: [String::from("n3")].into(),
    };
    let made = Some(Word::NotHeld);
    let cases = [
        (noted("k3", "n3", None), Some(&done), Why::NoLibrary),
        (
            noted("k3", "n3", Some(Word::Around)),
            Some(&done),
            Why::Around,
        ),
        (noted("k3", "n3", made), Some(&partial), Why::Refused),
        (noted("k9", "n3", made), Some(&done), Why::Refused),
        (noted("k9", "n2", made), None, Why::NeverKept),
        (noted("k2", "n2", made), Some(&done), Why::NeverKept),
        (noted("k1", "n1", made), None, Why::NoWarm),
        (noted("k9", "n9", made), Some(&done), Why::NotInAnyBook),
        (noted("k9", "n9", made), Some(&partial), Why::LeftByWarm),
        (noted("k1", "n1", made), Some(&done), Why::OtherName),
    ];
    for (pipeline, warmed, why) in cases {
        assert_eq!(why_of(&pipeline, warmed, &found), why, "{}", pipeline.key);
    }
}

/// The line counts what the library gave and what the driver made, each
/// reason in its order with its count, and names the first few by key and
/// name with why, a quad-mask variant marked so, and their shaders; a
/// window with nothing made says none.
#[test]
fn sums_the_line() {
    let plain = record(0x41);
    let mut window = Window::new();
    window.note(&plain, Some("n1"), Some(Word::NotHeld));
    window.note(plain.masked(), Some("n9"), Some(Word::NotHeld));
    window.note(&plain, Some("n0"), Some(Word::Held));
    let warmed = Warmed {
        complete: true,
        keys: [plain.key_hex()].into(),
    };
    let missed = summed(&window, Some(&warmed), &Found::default());
    assert_eq!((missed.loaded, missed.built), (1, 2));
    assert_eq!(
        missed.reasons,
        [(Why::NotInAnyBook, 1), (Why::OtherName, 1)]
    );
    assert_eq!(
        missed.reasons_text(),
        "not in any book 1, a name the warm never built 1"
    );
    let shaders = crate::pipeline::host_build::shaders(&plain);
    assert_eq!(
        missed.named,
        [
            format!(
                "{} n1 (a name the warm never built) {shaders}",
                plain.key_hex()
            ),
            format!(
                "{} n9 (not in any book, quad-mask variant) {shaders}",
                plain.masked_key_hex()
            ),
        ]
    );
    assert_eq!(missed.named_text(), missed.named.join("; "));
    let none = summed(&Window::new(), None, &Found::default());
    assert_eq!(none, Missed::default());
    assert_eq!(none.reasons_text(), "none");
    assert_eq!(none.named_text(), "none");
}

/// The names of the pipelines made are found in the warm's files of names
/// built and kept, each the second word of its line, others passed over;
/// a file that is not there finds none.
#[test]
fn finds_names_in_the_warms_files() {
    let folder = std::env::temp_dir().join(format!("ravana-missed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(BUILT_NAMES),
        "c1 n1\nc2 n2\nbroken\nc1 n5\nc3 n4 more\n",
    )
    .unwrap();
    std::fs::write(folder.join(KEPT_NAMES), "c1 n2\n").unwrap();
    let made: Vec<Noted> = ["n1", "n2", "n3", "n4"]
        .map(|name| noted("k", name, Some(Word::NotHeld)))
        .into();
    let found = Found::read(&folder, &made);
    assert_eq!(
        found.built,
        HashSet::from(["n1", "n2", "n4"].map(String::from))
    );
    assert_eq!(found.kept, HashSet::from([String::from("n2")]));
    assert!(named_in(&folder.join("absent.txt"), &HashSet::from(["n1"])).is_empty());
    let _ = std::fs::remove_dir_all(&folder);
}
