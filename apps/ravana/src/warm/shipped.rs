//! The warm's book of the compute pipelines the game ships, built ahead of
//! play with no earlier run: a process of the image asked to ship writes
//! it from the game's shader archive and its own image, in `shipped` under
//! the runtime's pipelines folder, once for each build of the game and
//! archive, as a mark beside it says; its records are then built as the
//! book's are, under marks of their own, with `RAVANA_WARM_SHIPPED=1`.

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ravana_core::panel::Mark;
use ravana_core::progress::{self, Unit};
use ravana_core::sheet::Row;
use ravana_core::switches::{Flag, Rule};

use super::{BOOK_PIPELINES, Card, plain, quiet};
use crate::run::Prepared;

/// Builds the game's compute pipelines ahead of play:
/// `RAVANA_WARM_SHIPPED=1`.
static SHIPPED: Flag = Flag::new("RAVANA_WARM_SHIPPED", Rule::OnlyIfOne);

/// The book's folder under the runtime's pipelines folder, as the image
/// names it in its requests.
pub(super) const FOLDER: &str = "shipped";

/// The mark beside the book saying what it was written from.
const SOURCE: &str = "source.txt";

/// The form of the book; a new one writes it again.
const FORMAT: u32 = 1;

/// The longest the image may take to write the book.
const SHIPPING: Duration = Duration::from_secs(600);

/// Whether the warm builds the game's compute pipelines.
pub(super) fn wanted() -> bool {
    SHIPPED.on()
}

/// What the book is written from: its form, the game's build and the
/// archive's size and time, as its mark holds it.
pub(super) fn source_of(game: &Prepared, archive: &Path) -> String {
    let meta = std::fs::metadata(archive).ok();
    let size = meta.as_ref().map_or(0, std::fs::Metadata::len);
    let time = meta
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs());
    format!("{FORMAT} {} {size} {time}", game.hash)
}

/// The book of the game's compute pipelines as a warm finds it: where it
/// is, whether it was written from the files as they are, what its marks
/// hold for, and the records built or set aside before.
#[derive(Debug)]
pub(super) struct Plan {
    /// Its folder.
    pub(super) folder: PathBuf,
    /// What it is to be written from.
    pub(super) source: String,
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
    /// The book under the runtime's pipelines folder `pipelines` for
    /// `game`, whose shader archive is at `archive`, built on `card` by the
    /// translator of fingerprint `translator`, with the static samplers in
    /// one order when `ordered`; marks not read when `again`.
    pub(super) fn of(
        pipelines: &Path,
        (game, archive): (&Prepared, &Path),
        (translator, card): (&str, &Card),
        (ordered, again): (bool, bool),
    ) -> Self {
        let folder = pipelines.join(FOLDER);
        let source = source_of(game, archive);
        let current = std::fs::read_to_string(folder.join(SOURCE))
            .is_ok_and(|written| written.trim() == source);
        let fingerprint = super::fingerprint(
            game,
            translator,
            &super::samplers_source(&format!("shipped {source}"), pipelines, ordered),
            card,
        );
        let (marks, (done, bad)) = super::marks_of(&folder, &fingerprint, again);
        Self {
            folder,
            source,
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

    /// Whether it was written from the files as they are and every record
    /// of it was built or set aside before.
    pub(super) fn built(&self) -> bool {
        self.current
            && (0..self.total())
                .all(|record| self.done.contains(&record) || self.bad.contains(&record))
    }

    /// What an earlier warm left of it: its records built and set aside
    /// before, of all it holds.
    pub(super) fn found(&self) -> Compute {
        let total = self.total();
        let ready = (0..total)
            .filter(|record| self.done.contains(record))
            .count();
        let set_aside = (0..total)
            .filter(|record| !self.done.contains(record) && self.bad.contains(record))
            .count();
        Compute {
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
        let path = self.folder.join(SOURCE);
        std::fs::write(&path, format!("{}\n", self.source))
            .with_context(|| format!("writing {}", path.display()))
    }
}

/// Has a process of `game`'s image, started by `start`, write the book of
/// the game's compute pipelines; how many it holds.
///
/// # Errors
///
/// When the process cannot be started, or does not say it wrote the book
/// within ten minutes.
pub(super) fn ship(start: impl FnOnce(&str) -> Result<std::process::Child>) -> Result<u64> {
    let mut child = start("ship")?;
    let stdout = child
        .stdout
        .take()
        .context("no output from the game image")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let told = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .find_map(|line| written(&line));
        let _ = sender.send(told);
    });
    if let Some(count) = receiver.recv_timeout(SHIPPING).ok().flatten() {
        let _ = child.wait();
        return Ok(count);
    }
    let _ = child.kill();
    bail!(
        "the game image did not write the book of the game's compute pipelines; its runtime may \
         be older than this launcher"
    )
}

/// The count a process's line says it wrote the book with.
fn written(line: &str) -> Option<u64> {
    line.strip_prefix("shipped ")?.trim().parse().ok()
}

/// What a warm did with the book of the game's compute pipelines.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Compute {
    /// Its records ready for this game, driver and card.
    pub(super) ready: u64,
    /// Its records.
    pub(super) total: u64,
    /// Those set aside, now or before.
    pub(super) set_aside: u64,
}

impl Compute {
    /// Its row: how many of the game's compute pipelines are ready, and how
    /// many were set aside.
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
        Row::status(mark, "compute", text)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Compute, FOLDER, Plan, SOURCE, written};
    use crate::run::Prepared;
    use crate::warm::{BOOK_PIPELINES, Card};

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

    /// The plan of the book under `pipelines` for `game`, whose archive is
    /// `archive`.
    fn plan(pipelines: &Path, game: &Prepared, archive: &Path) -> Plan {
        let card = Card {
            name: String::from("a card"),
            driver: None,
        };
        Plan::of(
            pipelines,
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
        assert!(!fresh.current && !fresh.built());
        assert_eq!(fresh.total(), 0);
        written_book(&pipelines.join(FOLDER), 3);
        fresh.mark_written().unwrap();
        let marked = plan(&pipelines, &first, &archive);
        assert!(marked.current && !marked.built());
        assert_eq!(marked.total(), 3);
        let marks: Vec<String> = (0..3)
            .map(|record| format!("{} {record} built 0123", marked.fingerprint))
            .collect();
        std::fs::write(&marked.marks.0, marks.join("\n")).unwrap();
        let built = plan(&pipelines, &first, &archive);
        assert!(built.built());
        assert_eq!(
            built.found(),
            Compute {
                ready: 3,
                total: 3,
                set_aside: 0,
            }
        );
        let next = plan(&pipelines, &game(home.path(), "build-two"), &archive);
        assert!(!next.current && !next.built());
        assert_ne!(next.fingerprint, built.fingerprint);
        std::fs::write(&archive, [0; 65]).unwrap();
        assert!(!plan(&pipelines, &first, &archive).current);
        assert!(pipelines.join(FOLDER).join(SOURCE).is_file());
    }

    /// A process's line of the book written reads as its count; others do
    /// not.
    #[test]
    fn reads_the_book_written() {
        assert_eq!(written("shipped 4102"), Some(4_102));
        assert_eq!(written("shipped 0\r"), Some(0));
        assert_eq!(written("warm 12"), None);
        assert_eq!(written("shipped many"), None);
    }

    /// The row says how many of the game's compute pipelines are ready and
    /// how many were set aside.
    #[test]
    fn the_row_counts_the_compute_pipelines() {
        let all = Compute {
            ready: 4_102,
            total: 4_102,
            set_aside: 0,
        };
        assert_eq!(
            all.row().lines(),
            ["√ compute     4,102 of 4,102 ready for this game, driver and card"]
        );
        let some = Compute {
            ready: 4_000,
            total: 4_102,
            set_aside: 2,
        };
        assert_eq!(
            some.row().lines(),
            ["» compute     4,000 of 4,102 ready for this game, driver and card · 2 set aside"]
        );
    }
}
