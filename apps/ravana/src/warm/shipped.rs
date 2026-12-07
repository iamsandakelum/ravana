//! The warm's books of the pipelines the game ships, built ahead of play
//! with no earlier run: the compute pipelines of its shader archive and
//! executable, and the graphics pipelines of its pipeline pack. A process
//! of the image asked writes each in a folder of its own under the
//! runtime's pipelines folder, once for each build of the game and
//! archive, as a mark beside it says; its records are then built as the
//! book's are, under marks of their own, unless `RAVANA_WARM_SHIPPED=0`. A
//! book the image cannot write is passed over, the warm going on without
//! it.

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result};
use ravana_core::panel::Mark;
use ravana_core::progress::{self, Spec, Unit};
use ravana_core::sheet::Row;
use ravana_core::switches::{Flag, Rule};

use super::{BOOK_PIPELINES, Card, plain, quiet};
use crate::run::Prepared;

/// Builds the pipelines the game ships ahead of play:
/// `RAVANA_WARM_SHIPPED`, on unless 0.
static SHIPPED: Flag = Flag::new("RAVANA_WARM_SHIPPED", Rule::OnUnlessZero);

/// A book the game's files give, as the warm has the image write it and
/// shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Source {
    /// Its folder under the runtime's pipelines folder, which names it in
    /// the image's requests.
    pub(super) folder: &'static str,
    /// The request that has the image write it.
    request: &'static str,
    /// The word the image's line of it written starts with.
    answer: &'static str,
    /// Its stage on the warm's panel, and its row's label.
    pub(super) stage: Spec,
    /// Whether a warm before play builds only those of its pipelines
    /// play asks for first.
    pub(super) asked_before_play: bool,
}

/// The book of the game's compute pipelines, of its shader archive and its
/// executable.
pub(super) const COMPUTE: Source = Source {
    folder: "shipped",
    request: "ship",
    answer: "shipped",
    stage: Spec {
        name: super::COMPUTE,
        unit: Unit::Items,
        did: "built",
        waits: "after the shaders",
    },
    asked_before_play: false,
};

/// The book of the graphics pipelines of the game's pipeline pack, whose
/// many are built before play only where play asks for them first: what
/// earlier play asked for, and what a new game's first minutes ask for.
pub(super) const PACK: Source = Source {
    folder: "pack",
    request: "pack",
    answer: "pack",
    stage: Spec {
        name: super::GRAPHICS,
        unit: Unit::Items,
        did: "built",
        waits: "after the compute pipelines",
    },
    asked_before_play: true,
};

/// The books the game's files give, in the order the warm builds them.
pub(super) const SOURCES: [Source; 2] = [COMPUTE, PACK];

/// The mark beside a book saying what it was written from.
const MARK: &str = "source.txt";

/// The form of the books; a new one writes them again.
const FORMAT: u32 = 2;

/// The longest the image may take to write a book.
const WRITING: Duration = Duration::from_secs(600);

/// Whether the warm builds the pipelines the game ships.
pub(super) fn wanted() -> bool {
    SHIPPED.on()
}

/// What a book of `source` is written from: its form, its name, the
/// game's build and the archive's size and time, as its mark holds it.
fn written_from(source: Source, game: &Prepared, archive: &Path) -> String {
    let meta = std::fs::metadata(archive).ok();
    let size = meta.as_ref().map_or(0, std::fs::Metadata::len);
    let time = meta
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs());
    format!("{FORMAT} {} {} {size} {time}", source.folder, game.hash)
}

/// A book the game's files give as a warm finds it: which, where it is,
/// whether it was written from the files as they are, what its marks hold
/// for, and the records built or set aside before.
#[derive(Debug)]
pub(super) struct Plan {
    /// Which book.
    pub(super) source: Source,
    /// Its folder.
    pub(super) folder: PathBuf,
    /// What it is to be written from.
    from: String,
    /// Whether it was written from that.
    pub(super) current: bool,
    /// What its marks hold for.
    pub(super) fingerprint: String,
    /// The files its marks go in.
    pub(super) marks: (PathBuf, PathBuf),
    /// Its records built before.
    pub(super) done: HashSet<usize>,
    /// Its records set aside before.
    pub(super) bad: HashSet<usize>,
}

impl Plan {
    /// The book of `source` under the runtime's pipelines folder
    /// `pipelines` for `game`, whose shader archive is at `archive`, built
    /// on `card` by the translator of fingerprint `translator`, with the
    /// static samplers in one order when `ordered`; marks not read when
    /// `again`.
    pub(super) fn of(
        (source, pipelines): (Source, &Path),
        (game, archive): (&Prepared, &Path),
        (translator, card): (&str, &Card),
        (ordered, again): (bool, bool),
    ) -> Self {
        let folder = pipelines.join(source.folder);
        let from = written_from(source, game, archive);
        let current =
            std::fs::read_to_string(folder.join(MARK)).is_ok_and(|written| written.trim() == from);
        let fingerprint = super::fingerprint(
            game,
            translator,
            &super::samplers_source(&format!("shipped {from}"), ordered),
            card,
        );
        let (marks, (done, bad)) = super::marks_of(&folder, &fingerprint, again);
        Self {
            source,
            folder,
            from,
            current,
            fingerprint,
            marks,
            done,
            bad,
        }
    }

    /// Its records, as its pipelines file counts them; none before it is
    /// written.
    pub(super) fn total(&self) -> usize {
        super::book_records(&self.folder.join(BOOK_PIPELINES)).unwrap_or(0)
    }

    /// What an earlier warm left of it: its records built and set aside
    /// before, of all it holds.
    pub(super) fn found(&self) -> Built {
        let total = self.total();
        let ready = (0..total)
            .filter(|record| self.done.contains(record))
            .count();
        let set_aside = (0..total)
            .filter(|record| !self.done.contains(record) && self.bad.contains(record))
            .count();
        Built {
            label: self.source.stage.name,
            ready: ready as u64,
            total: total as u64,
            set_aside: set_aside as u64,
        }
    }

    /// Notes beside it that it was written from what it is to be.
    ///
    /// # Errors
    ///
    /// When the mark cannot be written.
    pub(super) fn mark_written(&self) -> Result<()> {
        let path = self.folder.join(MARK);
        std::fs::write(&path, format!("{}\n", self.from))
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Has a process of the image, started by `start` with the request it
    /// is given, write the book; how many it holds, or why it was not
    /// written: the process said so, ended without a word, or took more
    /// than ten minutes.
    pub(super) fn write(
        &self,
        start: impl FnOnce(&str) -> Result<std::process::Child>,
    ) -> Result<u64, String> {
        let mut child = start(self.source.request).map_err(|error| format!("{error:#}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| String::from("no output from the game image"))?;
        let answer = self.source.answer;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let told = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .find_map(|line| written(answer, &line));
            let _ = sender.send(told);
        });
        let told = receiver.recv_timeout(WRITING).ok().flatten();
        if told.is_none() {
            let _ = child.kill();
        }
        let _ = child.wait();
        told.unwrap_or_else(|| Err(String::from("the game image did not write it")))
    }
}

/// What a process's `line` says of the book it writes, whose lines start
/// with `answer`: how many it holds, or why it was not written; none for
/// another line.
fn written(answer: &str, line: &str) -> Option<Result<u64, String>> {
    let rest = line.strip_prefix(answer)?.strip_prefix(' ')?.trim();
    if let Some(why) = rest.strip_prefix("refused") {
        return Some(Err(why.trim().to_owned()));
    }
    rest.parse().ok().map(Ok)
}

/// What a warm did with a book the game's files give.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Built {
    /// Its row's label: its stage's name.
    pub(super) label: &'static str,
    /// Its records ready for this game, driver and card.
    pub(super) ready: u64,
    /// Its records.
    pub(super) total: u64,
    /// Those set aside, now or before.
    pub(super) set_aside: u64,
}

impl Built {
    /// Its row: how many of the book's pipelines are ready, and how many
    /// were set aside.
    pub(super) fn row(&self) -> Row {
        let mark = if self.ready >= self.total {
            Mark::Done
        } else {
            Mark::Info
        };
        let mut text = vec![
            plain(progress::part(Unit::Items, self.ready, self.total)),
            quiet(" ready for this game, driver and card"),
        ];
        if self.set_aside > 0 {
            text.push(quiet(" · "));
            text.push(plain(progress::grouped(self.set_aside)));
            text.push(quiet(" set aside"));
        }
        Row::status(mark, self.label, text)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Built, COMPUTE, MARK, Plan, SOURCES, written};
    use crate::run::Prepared;
    use crate::warm::{BOOK_PIPELINES, Card, pending_of};

    /// A game of build `hash` in `folder`.
    fn game(folder: &Path, hash: &str) -> Prepared {
        Prepared {
            game_dir: folder.to_path_buf(),
            image: folder.join("game.exe"),
            build: String::from("a build"),
            hash: String::from(hash),
            known: true,
            libraries: Vec::new(),
        }
    }

    /// The plan of the compute book under `pipelines` for `game`, whose
    /// archive is `archive`.
    fn plan(pipelines: &Path, game: &Prepared, archive: &Path) -> Plan {
        let card = Card {
            name: String::from("a card"),
            driver: None,
        };
        Plan::of(
            (COMPUTE, pipelines),
            (game, archive),
            ("translator", &card),
            (true, false),
        )
    }

    /// A book of `records` pipelines written in `folder`.
    fn written_book(folder: &PathBuf, records: u8) {
        std::fs::create_dir_all(folder).unwrap();
        let mut bytes = Vec::new();
        for record in 0..records {
            bytes.extend(1_u32.to_le_bytes());
            bytes.push(record);
        }
        std::fs::write(folder.join(BOOK_PIPELINES), bytes).unwrap();
    }

    /// A book is written again once the game's build or archive changes
    /// since its mark; marked written from them, it holds its records, and
    /// it is built once each of them is built or set aside under the marks'
    /// fingerprint, which the build and the archive key.
    #[test]
    fn the_book_follows_the_games_files() {
        let home = tempfile::tempdir().unwrap();
        let pipelines = home.path().join("pipelines");
        let archive = home.path().join("shaders.rpf");
        std::fs::write(&archive, [0; 64]).unwrap();
        let first = game(home.path(), "build-one");
        let fresh = plan(&pipelines, &first, &archive);
        assert!(!fresh.current);
        assert_eq!(fresh.total(), 0);
        written_book(&pipelines.join(COMPUTE.folder), 3);
        fresh.mark_written().unwrap();
        let marked = plan(&pipelines, &first, &archive);
        assert!(marked.current);
        assert_eq!(pending_of(&marked, None), [0, 1, 2]);
        let marks: Vec<String> = (0..3)
            .map(|record| format!("{} {record} built 0123", marked.fingerprint))
            .collect();
        std::fs::write(&marked.marks.0, marks.join("\n")).unwrap();
        let built = plan(&pipelines, &first, &archive);
        assert_eq!(pending_of(&built, None), []);
        assert_eq!(
            built.found(),
            Built {
                label: "compute",
                ready: 3,
                total: 3,
                set_aside: 0,
            }
        );
        let next = plan(&pipelines, &game(home.path(), "build-two"), &archive);
        assert!(!next.current);
        assert_eq!(pending_of(&next, None), [0, 1, 2]);
        assert_ne!(next.fingerprint, built.fingerprint);
        std::fs::write(&archive, [0; 65]).unwrap();
        assert!(!plan(&pipelines, &first, &archive).current);
        assert!(pipelines.join(COMPUTE.folder).join(MARK).is_file());
    }

    /// A process's line of the book written reads as its count, or as why
    /// it was not written; a line of another book, or another line, does
    /// not.
    #[test]
    fn reads_the_book_written() {
        assert_eq!(written("shipped", "shipped 4102"), Some(Ok(4_102)));
        assert_eq!(written("shipped", "shipped 0\r"), Some(Ok(0)));
        assert_eq!(written("pack", "pack 25471"), Some(Ok(25_471)));
        assert_eq!(
            written("pack", "pack refused no pack in the game's files"),
            Some(Err(String::from("no pack in the game's files")))
        );
        assert_eq!(written("shipped", "pack 12"), None);
        assert_eq!(written("pack", "packing 12"), None);
        assert_eq!(written("shipped", "warm 12"), None);
        assert_eq!(written("shipped", "shipped many"), None);
    }

    /// A row says how many of a book's pipelines are ready and how many
    /// were set aside, under the book's label.
    #[test]
    fn the_rows_count_the_books() {
        let all = Built {
            label: "compute",
            ready: 4_102,
            total: 4_102,
            set_aside: 0,
        };
        assert_eq!(
            all.row().lines(),
            ["√ compute     4,102 of 4,102 ready for this game, driver and card"]
        );
        let some = Built {
            label: "graphics",
            ready: 2_000,
            total: 25_471,
            set_aside: 2,
        };
        assert_eq!(
            some.row().lines(),
            ["» graphics    2,000 of 25,471 ready for this game, driver and card · 2 set aside"]
        );
    }

    /// The compute book is built whole before play; the pack, of many,
    /// only where earlier play asked; each has a folder of its own.
    #[test]
    fn the_pack_waits_for_earlier_play_before_play() {
        let asked: Vec<(&str, bool)> = SOURCES
            .iter()
            .map(|source| (source.folder, source.asked_before_play))
            .collect();
        assert_eq!(asked, [("shipped", false), ("pack", true)]);
    }
}
