//! The warm's marks by what a pipeline is, T8 F1: every host pipeline a
//! warm builds is noted by its own hash, the name the pipeline library
//! keeps it under (its kind, root signature with its samplers' places,
//! programs and state), in `built-pipelines.txt` in the pipelines folder,
//! under a key of the card, its driver, the image the driver keeps what it
//! builds for and whether static samplers are made in one order. Before a
//! warm builds a book's records it has a process of the image tell each
//! one's name, made of its kept translations with nothing compiled
//! (`serve`, `hosts`), and a record whose name was built before counts as
//! built, found identical: a change of the translator, of Ravana or of the
//! ray tracing mode then builds only the pipelines whose bytes changed, and
//! records sharing a name are built once. The driver's own cache is what
//! holds those pipelines, so each warm that finds some identical first
//! builds up to 20 of them, the slowest known first, and when a fifth of
//! them or more build slowly, as a cleared or another driver cache would,
//! the names are dropped and every record is built again.
//! `RAVANA_WARM_NAMES=0` builds every record as before.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_core::switches::{Flag, Rule};

use super::Card;
use crate::run::Prepared;

/// Finds records built before by their pipelines' names unless `0`.
static NAMES: Flag = Flag::new("RAVANA_WARM_NAMES", Rule::OnUnlessZero);

/// The names of the pipelines built, in the pipelines folder.
const FILE: &str = "built-pipelines.txt";

/// The runtime library beside the prepared image.
const RUNTIME: &str = "ravana_runtime.dll";

/// The most records a warm builds to check that the driver still holds
/// those found identical.
pub(super) const PROBES: usize = 20;

/// The fewest milliseconds a probe takes that counts as slow.
const SLOW_PROBE_MS: u32 = 250;

/// Numbers asked for on one request line.
const PER_LINE: usize = 256;

/// The longest a serving process may stay silent.
const HUSH: Duration = Duration::from_secs(180);

/// The longest a serving process may take to say it is ready.
const HELLO: Duration = Duration::from_secs(60);

/// How often a naming looks whether it was asked to stop.
const LOOK: Duration = Duration::from_millis(200);

/// Whether the warm finds records built before by their names.
pub(super) fn wanted() -> bool {
    NAMES.on()
}

/// FNV-1a 64 of `parts`, each followed by a zero byte, as 16 hex digits.
fn hash_of(parts: &[&str]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in parts.iter().flat_map(|part| part.bytes().chain([0])) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The key the names of pipelines built on `card` for `game` are kept
/// under: the card, its driver, the image the driver keeps them for,
/// lowercased, and whether static samplers are made in one order,
/// `ordered`, as their places are in the names only then.
pub(super) fn key_of(game: &Prepared, card: &Card, ordered: bool) -> String {
    let driver = card
        .driver
        .map_or_else(String::new, |driver| driver.to_string());
    let image = game.image.to_string_lossy().to_lowercase();
    let order = if ordered { "samplers in one order" } else { "" };
    hash_of(&[card.name.as_str(), driver.as_str(), image.as_str(), order])
}

/// What the runtime beside `game`'s prepared image is: the first 16 hex
/// digits of its library's BLAKE3 hash, empty when it does not read. A
/// warm's marks of records hold it, as the runtime makes the root
/// signatures and states the names are made of.
pub(super) fn runtime_of(game: &Prepared) -> String {
    game.image
        .parent()
        .map(|folder| folder.join(RUNTIME))
        .and_then(|path| std::fs::read(path).ok())
        .map_or_else(String::new, |bytes| {
            blake3::hash(&bytes).to_hex()[..16].to_owned()
        })
}

/// The names of the pipelines built under one key, as `built-pipelines.txt`
/// keeps them: a line each, the key and the name.
#[derive(Debug)]
pub(super) struct Built {
    /// The file.
    path: PathBuf,
    /// The key.
    key: String,
    /// The names built under the key.
    names: Mutex<HashSet<String>>,
    /// The file opened to add to, once a name was added.
    file: Mutex<Option<File>>,
}

impl Built {
    /// The names kept in the pipelines folder `folder` under `key`.
    pub(super) fn read(folder: &Path, key: &str) -> Self {
        let path = folder.join(FILE);
        let names = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (of, name) = line.split_once(' ')?;
                (of == key).then(|| name.trim().to_owned())
            })
            .collect();
        Self {
            path,
            key: key.to_owned(),
            names: Mutex::new(names),
            file: Mutex::new(None),
        }
    }

    /// Whether `name` was built.
    pub(super) fn holds(&self, name: &str) -> bool {
        self.names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(name)
    }

    /// Notes `name` built, once.
    pub(super) fn add(&self, name: &str) {
        if name.is_empty() || name.contains(char::is_whitespace) {
            return;
        }
        let new = self
            .names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_owned());
        if !new {
            return;
        }
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file.is_none() {
            *file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
        }
        if let Some(file) = file.as_mut() {
            let _ = writeln!(file, "{} {name}", self.key);
        }
    }

    /// Forgets every name kept under the key, in the file too, as when the
    /// driver no longer holds them.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub(super) fn drop_all(&self) -> Result<()> {
        self.names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        *file = None;
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let kept: String = text
            .lines()
            .filter(|line| line.split_once(' ').is_none_or(|(of, _)| of != self.key))
            .flat_map(|line| [line, "\n"])
            .collect();
        std::fs::write(&self.path, kept).with_context(|| format!("writing {}", self.path.display()))
    }
}

/// What a warm knows of the pipelines built by their names: those built
/// under its key, and whether its probes found the driver still holding
/// them.
#[derive(Debug)]
pub(super) struct Naming {
    /// The names built under the key.
    pub(super) built: Built,
    /// None before the probes, else whether the names stand.
    checked: Mutex<Option<bool>>,
}

impl Naming {
    /// The names kept in the pipelines folder `folder` under `key`.
    pub(super) fn read(folder: &Path, key: &str) -> Self {
        Self {
            built: Built::read(folder, key),
            checked: Mutex::new(None),
        }
    }

    /// Whether the names stand; none before the probes.
    pub(super) fn checked(&self) -> Option<bool> {
        *self.checked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what the probes found: the names stand, or are dropped.
    pub(super) fn check(&self, stand: bool) {
        *self.checked.lock().unwrap_or_else(PoisonError::into_inner) = Some(stand);
        if !stand {
            let _ = self.built.drop_all();
        }
    }

    /// Whether a record named `name` counts as built: its name was built
    /// and the names stand.
    pub(super) fn found(&self, name: &str) -> bool {
        self.checked() != Some(false) && self.built.holds(name)
    }
}

/// What a serving process told of a record's host pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Named {
    /// Its own hash, and the bytes of its programs, 0 when not told.
    Name(String, u64),
    /// Why the PC has none.
    Refused(String),
}

/// What a serving process's line says of a record of the book `book`:
/// `host <book> <n> <hash> [<bytes>]` or `host <book> <n> refused <why>`.
pub(super) fn host_of(line: &str, book: &str) -> Option<(usize, Named)> {
    let rest = line
        .strip_prefix("host ")?
        .strip_prefix(book)?
        .strip_prefix(' ')?;
    let (number, told) = rest.split_once(' ')?;
    let number = number.parse().ok()?;
    let told = told.trim();
    if let Some(why) = told.strip_prefix("refused") {
        return Some((number, Named::Refused(why.trim().to_owned())));
    }
    let mut words = told.split(' ');
    let name = words.next().filter(|name| !name.is_empty())?;
    let bytes = match words.next() {
        Some(bytes) => bytes.parse().ok()?,
        None => 0,
    };
    if words.next().is_some() {
        return None;
    }
    Some((number, Named::Name(name.to_owned(), bytes)))
}

/// What a serving process's line says of a build of a record of the book
/// `book`: `made <book> <n> <ms> <mib> built <hash>|refused <why>`, as its
/// number, milliseconds, MiB, outcome and the rest.
pub(super) fn made_of<'a>(
    line: &'a str,
    book: &str,
) -> Option<(usize, u32, u32, &'a str, &'a str)> {
    let rest = line
        .strip_prefix("made ")?
        .strip_prefix(book)?
        .strip_prefix(' ')?;
    let mut words = rest.splitn(4, ' ');
    let number = words.next()?.parse().ok()?;
    let ms = words.next()?.split('.').next()?.parse().ok()?;
    let mib = words.next()?.parse().ok()?;
    let tail = words.next()?;
    let (outcome, rest) = tail.split_once(' ').unwrap_or((tail, ""));
    Some((number, ms, mib, outcome, rest))
}

/// What naming a book's records found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Sorted {
    /// Records whose pipelines were built before, with their names.
    pub(super) identical: Vec<(usize, String)>,
    /// Records the PC has no pipeline for, with why.
    pub(super) refused: Vec<(usize, String)>,
    /// Records sharing a name with one given out, by that one.
    pub(super) twins: HashMap<usize, Vec<usize>>,
    /// The names of the records given out that were named.
    pub(super) names: HashMap<usize, String>,
    /// The bytes of the programs of the records given out that were named.
    pub(super) sizes: HashMap<usize, u64>,
    /// The records to give out, in order.
    pub(super) left: Vec<usize>,
    /// How many of them are earlier play's.
    pub(super) asked: usize,
}

/// Sorts `order`, records whose first `asked` are earlier play's, by what
/// `named` says of each: a name `built` holds is identical, a refusal is
/// refused, a name met before in `order` is a twin of the first record
/// that had it, and the rest, those not named among them, are left to give
/// out in order. Records in `done` are passed over.
pub(super) fn sort(
    (order, asked): (&[usize], usize),
    named: &HashMap<usize, Named>,
    built: impl Fn(&str) -> bool,
    done: &HashSet<usize>,
) -> Sorted {
    let mut sorted = Sorted::default();
    let mut first_of: HashMap<&str, usize> = HashMap::new();
    for (place, &record) in order.iter().enumerate() {
        if done.contains(&record) {
            continue;
        }
        match named.get(&record) {
            Some(Named::Refused(why)) => sorted.refused.push((record, why.clone())),
            Some(Named::Name(name, _)) if built(name) => {
                sorted.identical.push((record, name.clone()));
            }
            Some(Named::Name(name, bytes)) => {
                if let Some(&first) = first_of.get(name.as_str()) {
                    sorted.twins.entry(first).or_default().push(record);
                    continue;
                }
                first_of.insert(name, record);
                sorted.names.insert(record, name.clone());
                sorted.sizes.insert(record, *bytes);
                sorted.left.push(record);
                sorted.asked += usize::from(place < asked);
            }
            None => {
                sorted.left.push(record);
                sorted.asked += usize::from(place < asked);
            }
        }
    }
    sorted
}

/// Of `candidates`, records whose names were built, those to build again
/// to check the driver still holds them: the slowest an earlier warm took
/// to build first, by `slow` of each, then in order, [`PROBES`] at most.
pub(super) fn probes(candidates: &[usize], slow: impl Fn(usize) -> u32) -> Vec<usize> {
    let mut ranked: Vec<(u32, usize)> = candidates
        .iter()
        .map(|&record| (slow(record), record))
        .collect();
    ranked.sort_by_key(|&(ms, record)| (std::cmp::Reverse(ms), record));
    ranked
        .into_iter()
        .take(PROBES)
        .map(|(_, record)| record)
        .collect()
}

/// Whether a probe that took `ms` built slowly, as the driver building it
/// anew does: 250 ms or more, and a quarter or more of the `recorded`
/// milliseconds an earlier warm took, when it took any.
pub(super) const fn slow_probe(ms: u32, recorded: u32) -> bool {
    let floor = if recorded / 4 > SLOW_PROBE_MS {
        recorded / 4
    } else {
        SLOW_PROBE_MS
    };
    ms >= floor
}

/// Whether the names are dropped after `slow` of `probes` probes built
/// slowly: a fifth of them or more, rounded up, at least one.
pub(super) const fn drops_names(slow: usize, probes: usize) -> bool {
    probes > 0 && slow * 5 >= probes && slow > 0
}

/// A process of the image serving requests from its standard input.
pub(super) struct Server {
    /// The process.
    child: Child,
    /// Its standard input, until it is closed.
    input: Option<ChildStdin>,
    /// Its lines.
    lines: Receiver<String>,
}

impl Server {
    /// Takes `child`, started serving with its standard input and output
    /// piped, once it says it is ready.
    ///
    /// # Errors
    ///
    /// When it has no output or says nothing within a minute.
    pub(super) fn of(mut child: Child) -> Result<Self> {
        let input = child.stdin.take();
        let output = child
            .stdout
            .take()
            .context("no output from the game image")?;
        let (sender, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        let ready = lines.recv_timeout(HELLO).unwrap_or_default();
        if !ready.starts_with("serve ") {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "the game image did not answer as a pipeline builder; its runtime may be older than this launcher"
            );
        }
        Ok(Self {
            child,
            input,
            lines,
        })
    }

    /// Asks for `verb` of each of `records` of the book `book`, a line of
    /// up to 256 numbers each for `hosts`, one a line for `build`.
    fn ask(&mut self, verb: &str, book: &str, records: &[usize]) -> bool {
        let Some(input) = self.input.as_mut() else {
            return false;
        };
        let per_line = if verb == "build" { 1 } else { PER_LINE };
        let mut text = String::new();
        for chunk in records.chunks(per_line) {
            let numbers: Vec<String> = chunk.iter().map(usize::to_string).collect();
            let _ = writeln!(text, "{verb} {book} {}", numbers.join(","));
        }
        input
            .write_all(text.as_bytes())
            .and_then(|()| input.flush())
            .is_ok()
    }

    /// Its next line, or none once it ended, went silent for three minutes
    /// since `heard`, which each line moves on, or `stopped` says the warm
    /// was ended.
    fn next_line(&self, heard: &mut Instant, stopped: &impl Fn() -> bool) -> Option<String> {
        while !stopped() {
            match self.lines.recv_timeout(LOOK) {
                Ok(line) => {
                    *heard = Instant::now();
                    return Some(line);
                }
                Err(RecvTimeoutError::Timeout) if heard.elapsed() < HUSH => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// The names of `records` of the book `book`, as many as the process
    /// tells before it ends, goes silent for three minutes, or `stopped`
    /// says the warm was ended.
    pub(super) fn names(
        &mut self,
        book: &str,
        records: &[usize],
        stopped: impl Fn() -> bool,
    ) -> HashMap<usize, Named> {
        let mut named = HashMap::with_capacity(records.len());
        if records.is_empty() || !self.ask("hosts", book, records) {
            return named;
        }
        let mut heard = Instant::now();
        while named.len() < records.len() {
            let Some(line) = self.next_line(&mut heard, &stopped) else {
                break;
            };
            if let Some((number, told)) = host_of(&line, book) {
                named.insert(number, told);
            }
        }
        named
    }

    /// Builds `records` of the book `book`, handing `told` each one's
    /// number, milliseconds, MiB, outcome and the rest of its line as the
    /// process tells of it; how many it told of before it ended, went
    /// silent for three minutes, or `stopped` said the warm was ended.
    pub(super) fn build(
        &mut self,
        book: &str,
        records: &[usize],
        stopped: impl Fn() -> bool,
        mut told: impl FnMut(usize, u32, u32, &str, &str),
    ) -> usize {
        if records.is_empty() || !self.ask("build", book, records) {
            return 0;
        }
        let mut count = 0;
        let mut heard = Instant::now();
        while count < records.len() {
            let Some(line) = self.next_line(&mut heard, &stopped) else {
                break;
            };
            if let Some((number, ms, mib, outcome, rest)) = made_of(&line, book) {
                told(number, ms, mib, outcome, rest);
                count += 1;
            }
        }
        count
    }

    /// Closes its standard input and waits for it to end, ending it when
    /// it does not within ten seconds.
    pub(super) fn end(mut self) {
        drop(self.input.take());
        for _ in 0..100 {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Ends it at once, what it was asked left unanswered.
    pub(super) fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::time::{Duration, Instant};

    use super::{
        Built, Named, Server, drops_names, hash_of, host_of, made_of, probes, slow_probe, sort,
    };
    use crate::warm::tests::silent_server;

    /// Naming and probes asked of a process that tells nothing end once the
    /// warm is ended, not after three minutes of silence, and the process is
    /// then ended at once.
    #[test]
    fn naming_ends_with_the_warm() {
        let group = ravana_sys::process::Group::new().unwrap();
        let mut server = Server::of(silent_server(&group).unwrap()).unwrap();
        let began = Instant::now();
        let until = began + Duration::from_millis(600);
        let stopped = || Instant::now() >= until;
        assert!(server.names("pack", &[1, 2, 3], stopped).is_empty());
        assert!(began.elapsed() >= Duration::from_millis(600));
        assert_eq!(
            server.build("pack", &[4, 5], stopped, |_, _, _, _, _| {}),
            0
        );
        server.kill();
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    /// T8 F1: names are kept by key, each once, a line each; dropped, a
    /// key's names leave the file and the others stay.
    #[test]
    fn names_are_kept_by_key() {
        let folder = tempfile::tempdir().unwrap();
        let first = Built::read(folder.path(), "k1");
        assert!(!first.holds("aa"));
        first.add("aa");
        first.add("aa");
        first.add("bb");
        first.add("");
        first.add("c c");
        let other = Built::read(folder.path(), "k2");
        other.add("aa");
        let again = Built::read(folder.path(), "k1");
        assert!(again.holds("aa") && again.holds("bb"));
        assert!(!again.holds("c c") && !again.holds(""));
        let lines = std::fs::read_to_string(folder.path().join(super::FILE)).unwrap();
        assert_eq!(lines, "k1 aa\nk1 bb\nk2 aa\n");
        again.drop_all().unwrap();
        assert!(!again.holds("aa"));
        assert!(!Built::read(folder.path(), "k1").holds("bb"));
        assert!(Built::read(folder.path(), "k2").holds("aa"));
        again.add("dd");
        assert!(Built::read(folder.path(), "k1").holds("dd"));
    }

    /// A serving process's lines read as a record's name or why it has
    /// none, and as a build's outcome, only of the book asked about.
    #[test]
    fn reads_the_servers_lines() {
        assert_eq!(
            host_of("host pack 12 0123abcd", "pack"),
            Some((12, Named::Name(String::from("0123abcd"), 0)))
        );
        assert_eq!(
            host_of("host pack 13 0123abcd 265000", "pack"),
            Some((13, Named::Name(String::from("0123abcd"), 265_000)))
        );
        assert_eq!(
            host_of("host book 3 refused never built, by choice", "book"),
            Some((3, Named::Refused(String::from("never built, by choice"))))
        );
        assert_eq!(host_of("host pack 12 0123abcd", "book"), None);
        assert_eq!(host_of("host pack x 0123", "pack"), None);
        assert_eq!(host_of("host pack 4 two words", "pack"), None);
        assert_eq!(
            made_of("made shipped 7 1234.5 80 built 0abc", "shipped"),
            Some((7, 1234, 80, "built", "0abc"))
        );
        assert_eq!(
            made_of(
                "made shipped 8 2.0 0 refused the device refuses it",
                "shipped"
            ),
            Some((8, 2, 0, "refused", "the device refuses it"))
        );
        assert_eq!(made_of("made pack 8 2.0 0 built a", "shipped"), None);
    }

    /// T8 F1: records whose names were built are identical, refusals are
    /// refused, a name met again is a twin of the first record that had it,
    /// and the rest go out in order, those not named too, counted among
    /// earlier play's by their places; records already done are passed
    /// over.
    #[test]
    fn sorts_named_records() {
        let name = |text: &str| Named::Name(text.to_owned(), 10);
        let named: HashMap<usize, Named> = [
            (10, name("aa")),
            (11, name("bb")),
            (12, Named::Refused(String::from("left out"))),
            (13, name("bb")),
            (14, name("cc")),
            (16, name("dd")),
            (17, name("aa")),
        ]
        .into_iter()
        .collect();
        let order = [11, 10, 15, 12, 13, 14, 16, 17];
        let sorted = sort(
            (&order, 4),
            &named,
            |name| name == "aa",
            &HashSet::from([16]),
        );
        assert_eq!(
            sorted.identical,
            vec![(10, String::from("aa")), (17, String::from("aa"))]
        );
        assert_eq!(sorted.refused, vec![(12, String::from("left out"))]);
        assert_eq!(sorted.twins, HashMap::from([(11, vec![13])]));
        assert_eq!(sorted.left, vec![11, 15, 14]);
        assert_eq!(sorted.asked, 2);
        assert_eq!(
            sorted.names,
            HashMap::from([(11, String::from("bb")), (14, String::from("cc"))])
        );
        assert_eq!(sorted.sizes, HashMap::from([(11, 10), (14, 10)]));
    }

    /// T8 F1's sample check: probes are the slowest an earlier warm built
    /// first, 20 at most; a probe is slow at 250 ms or a quarter of its
    /// recorded time, whichever is more; a fifth of the probes slow, or
    /// one of fewer than five, drops the names.
    #[test]
    fn probes_check_the_drivers_cache() {
        let candidates: Vec<usize> = (0..30).collect();
        let slow = |record: usize| {
            if record % 10 == 3 {
                5_000 + u32::try_from(record).unwrap()
            } else {
                0
            }
        };
        let chosen = probes(&candidates, slow);
        assert_eq!(chosen.len(), 20);
        assert_eq!(&chosen[..3], &[23, 13, 3]);
        assert_eq!(&chosen[3..6], &[0, 1, 2]);
        assert!(!slow_probe(249, 0));
        assert!(slow_probe(250, 0));
        assert!(!slow_probe(999, 4_000));
        assert!(slow_probe(1_000, 4_000));
        assert!(!drops_names(3, 20));
        assert!(drops_names(4, 20));
        assert!(drops_names(1, 3));
        assert!(!drops_names(0, 3));
        assert!(!drops_names(0, 0));
        assert_ne!(hash_of(&["a", "b"]), hash_of(&["ab", ""]));
    }
}
