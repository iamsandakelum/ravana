//! The warm's last stage: every pipeline its books' marks say was built and
//! the pipeline library does not hold yet goes into the library, so a
//! start loads each from there rather than leaning on the driver's own
//! cache. One process of the image, asked `library`, makes them all on half
//! the processor's threads through the library, each found in the driver's
//! cache the builds before filled, and saves the library once; each one it
//! tells of is marked kept, by its book's fingerprint, its book's name and
//! its number, so a later warm passes it over. `RAVANA_WARM_KEEP=0` leaves
//! the library to the pipelines play makes.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ravana_core::progress::Stage;
use ravana_core::switches::{Flag, Rule};

/// Keeps every pipeline the warm built in the pipeline library unless `0`.
static KEEP: Flag = Flag::new("RAVANA_WARM_KEEP", Rule::OnUnlessZero);

/// The list of the pipelines to keep, in the pipelines folder, which the
/// process reads.
const LIST: &str = "library-keep.txt";

/// The marks of the pipelines kept, in the pipelines folder.
const KEPT: &str = "library-kept.txt";

/// The name the list gives the book of created pipelines.
pub(super) const OWN_BOOK: &str = "book";

/// The longest the process may go without a word.
const HUSH: Duration = Duration::from_secs(300);

/// Whether the warm keeps what it built in the pipeline library.
pub(super) fn wanted() -> bool {
    KEEP.on()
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

/// The pipelines of `books` their marks say were built and the marks of
/// kept pipelines in the pipelines folder `folder` do not name: each one's
/// book's name and number, in book and number order.
pub(super) fn unkept(folder: &Path, books: &[Book]) -> Vec<(&'static str, usize)> {
    let kept = kept_in(&folder.join(KEPT));
    let mut left = Vec::new();
    for book in books {
        let mut built: Vec<usize> = built_in(&book.marks, &book.fingerprint)
            .into_iter()
            .filter(|&record| !kept.contains(&(book.fingerprint.clone(), book.name, record)))
            .collect();
        built.sort_unstable();
        left.extend(built.into_iter().map(|record| (book.name, record)));
    }
    left
}

/// The records the marks file at `path` says were built for
/// `fingerprint`: each line is the fingerprint, the record and what became
/// of it.
fn built_in(path: &Path, fingerprint: &str) -> HashSet<usize> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == fingerprint).then_some(())?;
            let record = words.next()?.parse().ok()?;
            (words.next()? == "built").then_some(record)
        })
        .collect()
}

/// The kept pipelines the marks at `path` name: each one's fingerprint,
/// book's name and number.
fn kept_in(path: &Path) -> HashSet<(String, &'static str, usize)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let fingerprint = words.next()?.to_owned();
            let name = book_name(words.next()?)?;
            Some((fingerprint, name, words.next()?.parse().ok()?))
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
fn list_of(pipelines: &[(&'static str, usize)]) -> String {
    let mut list = String::new();
    for (name, record) in pipelines {
        let _ = writeln!(list, "{name} {record}");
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

/// Keeps `pipelines` of `books` in the pipeline library through a process
/// `start` starts with the request it is given, the list and the marks in
/// the pipelines folder `folder`, counting them on `stage`; how many it
/// kept.
///
/// # Errors
///
/// When the list or a mark cannot be written, the process cannot be
/// started, or it stops before saving the library.
pub(super) fn keep(
    folder: &Path,
    (books, pipelines): (&[Book], &[(&'static str, usize)]),
    stage: &Stage,
    start: impl FnOnce(&str) -> Result<std::process::Child>,
) -> Result<u64> {
    if pipelines.is_empty() {
        stage.begin(0);
        stage.finish();
        return Ok(0);
    }
    let list = folder.join(LIST);
    std::fs::write(&list, list_of(pipelines))
        .with_context(|| format!("writing {}", list.display()))?;
    let marks = folder.join(KEPT);
    let mut kept = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&marks)
        .with_context(|| format!("opening {}", marks.display()))?;
    stage.begin(pipelines.len() as u64);
    let mut child = start("library")?;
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
    let mut count = 0;
    let mut saved = false;
    while let Ok(line) = receiver.recv_timeout(HUSH) {
        match told(&line) {
            Some(Told::Kept(name, record)) => {
                if let Some(book) = books.iter().find(|book| book.name == name) {
                    let _ = writeln!(kept, "{} {name} {record}", book.fingerprint);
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
    stage.finish();
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::{Book, Told, kept_in, list_of, told, unkept};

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

    /// The pipelines left to keep are those the marks say were built, not
    /// refused, under their book's fingerprint and the marks of kept
    /// pipelines do not name under it, in book and number order; the list
    /// names each on a line.
    #[test]
    fn keeps_what_was_built_and_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        let marks = folder.path().join("warm-done.txt");
        std::fs::write(
            &marks,
            "f1 5 built a\nf1 2 built b\nf0 9 built c\nf1 7 refused d\n",
        )
        .unwrap();
        let shipped = folder.path().join("shipped-done.txt");
        std::fs::write(&shipped, "s1 0 built e\ns1 1 built f\n").unwrap();
        std::fs::write(
            folder.path().join("library-kept.txt"),
            "f1 book 5\ns0 shipped 0\nf1 shipped 1\n",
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
        let left = unkept(folder.path(), &books);
        assert_eq!(left, vec![("book", 2), ("shipped", 0), ("shipped", 1)]);
        assert_eq!(list_of(&left[..2]), "book 2\nshipped 0\n");
        assert!(kept_in(&folder.path().join("library-kept.txt")).contains(&(
            String::from("f1"),
            "book",
            5
        )));
    }
}
