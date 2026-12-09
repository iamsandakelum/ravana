//! The warm's last stage: every pipeline its books' marks say was built and
//! the pipeline library does not hold yet goes into the library, so a
//! start loads each from there rather than leaning on the driver's own
//! cache. One process of the image, asked `library`, makes them all on half
//! the processor's threads through the library, each found in the driver's
//! cache the builds before filled, and saves the library once; each one it
//! tells of is marked kept once the library is saved, by its pipeline's
//! name, the name the library keeps it under, as the books' marks hold it,
//! under the key the names of built pipelines are kept under, so a later
//! warm passes it over whatever book, mode or translator gave it; records
//! sharing a name are kept once. `RAVANA_WARM_KEEP=0` leaves the library to
//! the pipelines play makes.
//!
//! The library stays across translator changes, a pipeline whose programs
//! changed kept under its new name beside the old one, so it grows. Once
//! its file passes `RAVANA_LIBRARY_CAP_MB`, 1,536 MiB by default, and half
//! as much again as the last time it was made again, the stage makes it
//! again from the books: the process, asked `library again`, keeps every
//! pipeline the books' marks say was built, each lent by the library kept
//! before or made, in an empty library it saves in its place, and the marks
//! of kept pipelines then name only those.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ravana_core::progress::{Stage, Tone};
use ravana_core::switches::{Flag, Number, Rule};

/// Keeps every pipeline the warm built in the pipeline library unless `0`.
static KEEP: Flag = Flag::new("RAVANA_WARM_KEEP", Rule::OnUnlessZero);

/// The MiB past which the library is made again from the books.
static CAP_MB: Number = Number::new("RAVANA_LIBRARY_CAP_MB");

/// The cap by default, in MiB.
const CAP_DEFAULT: i64 = 1_536;

/// The list of the pipelines to keep, in the pipelines folder, which the
/// process reads.
const LIST: &str = "library-keep.txt";

/// The marks of the pipelines kept, in the pipelines folder.
const KEPT: &str = "library-kept.txt";

/// The mark of the bytes the library held when it was last made again, in
/// the pipelines folder.
const AGAIN: &str = "library-again.txt";

/// What the stage shows while it makes the library again.
const AGAIN_WORDS: &str = "made again from the books";

/// What the stage says when no pipeline is new to keep.
const NOTHING_TO_KEEP: &str = "nothing to keep";

/// The name the list gives the book of created pipelines.
pub(super) const OWN_BOOK: &str = "book";

/// The longest the process may go without a word.
const HUSH: Duration = Duration::from_secs(300);

/// The extension of the library's numbered files.
const NUMBERED: &str = "bin";

/// Whether the warm keeps what it built in the pipeline library.
pub(super) fn wanted() -> bool {
    KEEP.on()
}

/// The bytes of the pipeline library kept in the pipelines folder
/// `folder`: its newest numbered file's, `<n>.bin`; none without one.
pub(super) fn library_bytes(folder: &Path) -> Option<u64> {
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != NUMBERED {
                return None;
            }
            let number: u64 = path.file_stem()?.to_str()?.parse().ok()?;
            Some((number, path))
        })
        .max_by_key(|(number, _)| *number)
        .and_then(|(_, path)| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
}

/// Whether a library of `bytes` is made again with a cap of `cap` bytes
/// when the last remaking left `last` bytes: past the cap, and past half as
/// much again as that, so a library whose books alone fill the cap is not
/// made again at every warm.
pub(super) const fn again_for(bytes: u64, cap: u64, last: u64) -> bool {
    bytes > cap && bytes > last.saturating_add(last / 2)
}

/// Whether the library kept in the pipelines folder `folder` is made again
/// from the books this warm, as [`again_for`] says of its size, the cap
/// `RAVANA_LIBRARY_CAP_MB` sets and the size its last remaking left.
pub(super) fn over_cap(folder: &Path) -> bool {
    let cap = u64::try_from(CAP_MB.or(CAP_DEFAULT).max(1)).unwrap_or(1) << 20;
    let last = std::fs::read_to_string(folder.join(AGAIN))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    library_bytes(folder).is_some_and(|bytes| again_for(bytes, cap, last))
}

/// A book whose built pipelines the stage keeps: its name in the list, the
/// fingerprint its marks hold for, and the file of its marks of built
/// records.
#[derive(Debug, Clone)]
pub(super) struct Book {
    /// Its name in the list: [`OWN_BOOK`], or its folder's under the
    /// pipelines folder.
    pub(super) name: &'static str,
    /// The fingerprint its marks hold for.
    pub(super) fingerprint: String,
    /// The file of its marks of built records.
    pub(super) marks: PathBuf,
}

/// A pipeline the stage keeps: its book's name in the list, its number
/// there, and its name, as its book's marks hold it.
pub(super) type Pipeline = (&'static str, usize, String);

/// The pipelines of `books` their marks say were built whose names the
/// marks of kept pipelines in the pipelines folder `folder` do not hold
/// under `key`: each one's book's name, number and name, one record a name,
/// in book and number order.
pub(super) fn unkept(folder: &Path, key: &str, books: &[Book]) -> Vec<Pipeline> {
    let kept = kept_in(&folder.join(KEPT), key);
    built_of(books, |name| !kept.contains(name))
}

/// Every pipeline of `books` their marks say was built, kept or not, as a
/// library made again from the books holds them: each one's book's name,
/// number and name, one record a name, in book and number order.
pub(super) fn built(books: &[Book]) -> Vec<Pipeline> {
    built_of(books, |_| true)
}

/// The pipelines of `books` their marks say were built whose names
/// `wanted` takes: each one's book's name, number and name, the first
/// record of each name only, in book and number order.
fn built_of(books: &[Book], wanted: impl Fn(&str) -> bool) -> Vec<Pipeline> {
    let mut seen = HashSet::new();
    let mut left = Vec::new();
    for book in books {
        let mut built = built_in(&book.marks, &book.fingerprint);
        built.sort_unstable();
        for (record, name) in built {
            if wanted(&name) && seen.insert(name.clone()) {
                left.push((book.name, record, name));
            }
        }
    }
    left
}

/// The records the marks file at `path` says were built for
/// `fingerprint`, each with its pipeline's name: each line is the
/// fingerprint, the record, what became of it and, when built, the name;
/// a line without a name gives one of its own, of the fingerprint and the
/// record. A record marked twice counts once.
fn built_in(path: &Path, fingerprint: &str) -> Vec<(usize, String)> {
    let mut seen = HashSet::new();
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == fingerprint).then_some(())?;
            let record: usize = words.next()?.parse().ok()?;
            (words.next()? == "built").then_some(())?;
            let name = words
                .next()
                .map_or_else(|| format!("{fingerprint}:{record}"), str::to_owned);
            seen.insert(record).then_some((record, name))
        })
        .collect()
}

/// The names of the kept pipelines the marks at `path` hold under `key`:
/// each line is a key and a name.
fn kept_in(path: &Path, key: &str) -> HashSet<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == key).then_some(())?;
            let name = words.next()?;
            words.next().is_none().then(|| name.to_owned())
        })
        .collect()
}

/// The book named `word` in the list, as a name that lives as long as the
/// warm.
fn book_name(word: &str) -> Option<&'static str> {
    std::iter::once(OWN_BOOK)
        .chain(super::shipped::SOURCES.iter().map(|source| source.folder))
        .find(|&name| name == word)
}

/// The list's text of `pipelines`: a line each, the book's name and the
/// number.
fn list_of(pipelines: &[Pipeline]) -> String {
    let mut list = String::new();
    for (book, record, _) in pipelines {
        let _ = writeln!(list, "{book} {record}");
    }
    list
}

/// What a process's line says: the count it read, a pipeline it kept by
/// its book's name and number, or the library saved.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    /// The list read, with so many pipelines.
    Read(u64),
    /// One kept.
    Kept(&'static str, usize),
    /// The library saved.
    Saved,
}

/// What `line` tells; none for a line it does not know.
fn told(line: &str) -> Option<Told> {
    let mut words = line.split_whitespace();
    match words.next()? {
        "keep" => Some(Told::Read(words.next()?.parse().ok()?)),
        "kept" => {
            let name = book_name(words.next()?)?;
            Some(Told::Kept(name, words.next()?.parse().ok()?))
        }
        "library" => Some(Told::Saved),
        _ => None,
    }
}

/// Keeps `pipelines` in the pipeline library through a process `start`
/// starts with the request it is given, the list and the marks in the
/// pipelines folder `folder`, counting them on `stage`; how many it kept.
/// Each one told of is marked kept by its name under `key`. With `again`
/// the library is made again from `pipelines` alone: the marks of kept
/// pipelines then name only them, and the library's new size is noted for
/// the next warm's [`over_cap`]. Marks are written once the process saved
/// the library, so a process that ends before leaves every pipeline to keep
/// again.
///
/// # Errors
///
/// When the list or a mark cannot be written, the process cannot be
/// started, or it stops before saving the library.
pub(super) fn keep(
    folder: &Path,
    (key, pipelines): (&str, &[Pipeline]),
    (stage, again): (&Stage, bool),
    start: impl FnOnce(&str) -> Result<std::process::Child>,
) -> Result<u64> {
    if pipelines.is_empty() {
        stage.finish_saying(vec![(Tone::Quiet, String::from(NOTHING_TO_KEEP))]);
        return Ok(0);
    }
    let list = folder.join(LIST);
    std::fs::write(&list, list_of(pipelines))
        .with_context(|| format!("writing {}", list.display()))?;
    stage.begin(pipelines.len() as u64);
    if again {
        stage.show(AGAIN_WORDS);
    }
    let mut child = start(if again { "library again" } else { "library" })?;
    let stdout = child
        .stdout
        .take()
        .context("no output from the game image")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    let names: HashMap<(&'static str, usize), &str> = pipelines
        .iter()
        .map(|(book, record, name)| ((*book, *record), name.as_str()))
        .collect();
    let mut marked = String::new();
    let mut count = 0;
    let mut saved = false;
    while let Ok(line) = receiver.recv_timeout(HUSH) {
        match told(&line) {
            Some(Told::Kept(book, record)) => {
                if let Some(name) = names.get(&(book, record)) {
                    let _ = writeln!(marked, "{key} {name}");
                }
                count += 1;
                stage.advance(1);
            }
            Some(Told::Saved) => saved = true,
            Some(Told::Read(_)) | None => {}
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&list);
    if !saved {
        stage.fail();
        bail!("the game image stopped before it saved the pipeline library");
    }
    write_marks(folder, &marked, again)?;
    stage.finish();
    Ok(count)
}

/// Writes `marked`, the marks of the pipelines a process kept, in the
/// pipelines folder `folder`: after those kept before, or, when the library
/// was made `again`, in their place, with the library's new size noted.
///
/// # Errors
///
/// When the marks cannot be written.
fn write_marks(folder: &Path, marked: &str, again: bool) -> Result<()> {
    let marks = folder.join(KEPT);
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!again)
        .truncate(again)
        .open(&marks)
        .with_context(|| format!("opening {}", marks.display()))?;
    file.write_all(marked.as_bytes())
        .with_context(|| format!("writing {}", marks.display()))?;
    if again {
        let bytes = library_bytes(folder).unwrap_or(0);
        let mark = folder.join(AGAIN);
        std::fs::write(&mark, format!("{bytes}\n"))
            .with_context(|| format!("writing {}", mark.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AGAIN, Book, KEPT, Told, again_for, built, kept_in, library_bytes, list_of, told, unkept,
        write_marks,
    };

    /// A process's lines read as the list's count, a pipeline kept by its
    /// book and number, and the library saved; others do not.
    #[test]
    fn reads_what_the_process_tells() {
        assert_eq!(told("keep 4102"), Some(Told::Read(4_102)));
        assert_eq!(
            told("kept shipped 17 built"),
            Some(Told::Kept("shipped", 17))
        );
        assert_eq!(told("kept book 3 refused"), Some(Told::Kept("book", 3)));
        assert_eq!(told("kept other 3 built"), None);
        assert_eq!(told("library 120 1530"), Some(Told::Saved));
        assert_eq!(told("made 3 1.0 2 built abc"), None);
    }

    /// T8 F1's keep marks by name: the pipelines left to keep are those the
    /// marks say were built, not refused, under their book's fingerprint,
    /// whose names the marks of kept pipelines do not hold under the key, a
    /// record a name, the first of twins and of a record marked twice, in
    /// book and number order; a mark without a name gives one of its own;
    /// the list names each on a line.
    #[test]
    fn keeps_what_was_built_and_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        let marks = folder.path().join("warm-done.txt");
        std::fs::write(
            &marks,
            "f1 5 built a\nf1 2 built b\nf0 9 built c\nf1 7 refused d\nf1 8 built b\nf1 2 built b\nf1 4 built\n",
        )
        .unwrap();
        let shipped = folder.path().join("shipped-done.txt");
        std::fs::write(&shipped, "s1 0 built e\ns1 1 built f\ns1 3 built a\n").unwrap();
        std::fs::write(
            folder.path().join(KEPT),
            "k1 a\nk0 e\nk1 f extra\nf1 book 2\n",
        )
        .unwrap();
        let books = [
            Book {
                name: "book",
                fingerprint: String::from("f1"),
                marks,
            },
            Book {
                name: "shipped",
                fingerprint: String::from("s1"),
                marks: shipped,
            },
        ];
        let named = |book, record, name: &str| (book, record, name.to_owned());
        let left = unkept(folder.path(), "k1", &books);
        assert_eq!(
            left,
            vec![
                named("book", 2, "b"),
                named("book", 4, "f1:4"),
                named("shipped", 0, "e"),
                named("shipped", 1, "f"),
            ]
        );
        assert_eq!(list_of(&left[..2]), "book 2\nbook 4\n");
        assert!(kept_in(&folder.path().join(KEPT), "k1").contains("a"));
        assert!(!kept_in(&folder.path().join(KEPT), "k1").contains("f"));
        assert_eq!(
            built(&books),
            vec![
                named("book", 2, "b"),
                named("book", 4, "f1:4"),
                named("book", 5, "a"),
                named("shipped", 0, "e"),
                named("shipped", 1, "f"),
            ]
        );
    }

    /// T8 F2's cap: a library is made again once past the cap and past
    /// half as much again as its last remaking left, so a library whose
    /// books alone fill the cap is not made again at every warm; never
    /// made again before, the cap alone decides.
    #[test]
    fn the_library_is_made_again_past_its_cap() {
        let mib = |count: u64| count << 20;
        let cap = mib(1_536);
        assert!(!again_for(cap, cap, 0));
        assert!(again_for(cap + 1, cap, 0));
        assert!(!again_for(mib(1_600), cap, mib(1_100)));
        assert!(!again_for(mib(1_650), cap, mib(1_100)));
        assert!(again_for(mib(1_650) + 1, cap, mib(1_100)));
        assert!(!again_for(mib(1_000), cap, mib(100)));
    }

    /// The library's size is its newest numbered file's, files of other
    /// names passed over, none without one; marks of pipelines kept go
    /// after those before, but in their place when the library was made
    /// again, its new size then noted.
    #[test]
    fn marks_follow_the_library() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path();
        assert_eq!(library_bytes(place), None);
        for (file, length) in [
            ("3.bin", 3_usize),
            ("12.bin", 12),
            ("known-pipelines.bin", 99),
            ("x.bin", 7),
            ("13.partial", 13),
        ] {
            std::fs::write(place.join(file), vec![0_u8; length]).unwrap();
        }
        assert_eq!(library_bytes(place), Some(12));
        std::fs::write(place.join(KEPT), "f0 book 1\n").unwrap();
        write_marks(place, "f1 book 2\n", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(place.join(KEPT)).unwrap(),
            "f0 book 1\nf1 book 2\n"
        );
        assert!(!place.join(AGAIN).exists());
        write_marks(place, "f1 pack 3\n", true).unwrap();
        assert_eq!(
            std::fs::read_to_string(place.join(KEPT)).unwrap(),
            "f1 pack 3\n"
        );
        assert_eq!(std::fs::read_to_string(place.join(AGAIN)).unwrap(), "12\n");
    }
}
