//! The pipelines the driver built while the game loaded, which the pipeline
//! library did not hold: from the run's start, where the making of the
//! game's render phases is taken over before the game runs, and from the
//! start of each making, to the end of the hold after it, every build is
//! noted. A pipeline the library gave is counted; one the driver made is
//! counted and kept, the first few named, and the hold's line tells how
//! many and why each was missing from the library, by what the warm left
//! beside it: its record in no book the warm built, as one new since, or
//! left by a warm not done; built by the warm under another name, so made
//! otherwise than the warm made it; built but never kept in the library;
//! or kept, the library not giving it back. One made around the library,
//! its static samplers not placed alike in every process, or with no
//! library at all, says so. The names are looked for in the warm's files
//! under any card, driver and image, and only where the driver made a
//! pipeline. A warm that built what the load asks for leaves none, so one
//! game run shows it.

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::built::Warmed;
use super::library::Word;
use super::record::{Made, Record};

/// The most pipelines the hold's line names.
const NAMED: usize = 8;

/// The most pipelines a window keeps for their reasons; those past them
/// are only counted.
const KEPT_MOST: usize = 20_000;

/// The warm's file beside the library of the names of the pipelines it
/// built: a line each, the key of the card, driver and image, then the
/// name.
const BUILT_NAMES: &str = "built-pipelines.txt";

/// The warm's file beside the library of the names of the pipelines it
/// kept in the library, a line each as [`BUILT_NAMES`].
const KEPT_NAMES: &str = "library-kept.txt";

/// Whether builds are noted now: from the making's taking over before the
/// game runs, and from each making's start, to the end of the hold after
/// it.
static OPEN: AtomicBool = AtomicBool::new(false);

/// What was noted since the window opened.
static WINDOW: Mutex<Window> = Mutex::new(Window::new());

/// Why a pipeline the driver made was missing from the pipeline library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The run has no library.
    NoLibrary,
    /// Made around the library, its static samplers not placed alike in
    /// every process.
    Around,
    /// No warm has built for this run's translator and way of ray tracing.
    NoWarm,
    /// Its record is in no book the warm built: new since a warm that
    /// built every record.
    NotInAnyBook,
    /// Its record is not among those a warm not done built.
    LeftByWarm,
    /// The warm built its record under another name: the run made the
    /// pipeline otherwise.
    OtherName,
    /// The warm built it and never kept it in the library.
    NeverKept,
    /// The warm kept it in the library, which did not give it back.
    Refused,
}

/// The reasons, in the order the hold's line counts them.
const REASONS: [Why; 8] = [
    Why::NotInAnyBook,
    Why::LeftByWarm,
    Why::OtherName,
    Why::NeverKept,
    Why::Refused,
    Why::Around,
    Why::NoWarm,
    Why::NoLibrary,
];

impl Why {
    /// What the hold's line says of it.
    pub const fn words(self) -> &'static str {
        match self {
            Self::NoLibrary => "no library",
            Self::Around => "around the library",
            Self::NoWarm => "no warm for this translator",
            Self::NotInAnyBook => "not in any book",
            Self::LeftByWarm => "left by the warm",
            Self::OtherName => "a name the warm never built",
            Self::NeverKept => "never kept in the library",
            Self::Refused => "refused by the library",
        }
    }
}

/// A pipeline the driver made while the window was open.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Noted {
    /// Its record's key, in hex.
    key: String,
    /// Its name, as the library keeps it.
    name: String,
    /// The library's word on it; none where there was no library.
    word: Option<Word>,
    /// Whether it is a quad-mask variant.
    quad: bool,
    /// Its shaders, by stage and short hash, for the first few.
    shaders: Option<String>,
}

/// What a window noted.
#[derive(Debug, Default)]
struct Window {
    /// Pipelines the library gave.
    loaded: u64,
    /// Pipelines the driver made.
    built: u64,
    /// Those made, up to [`KEPT_MOST`].
    noted: Vec<Noted>,
}

impl Window {
    /// Nothing noted.
    const fn new() -> Self {
        Self {
            loaded: 0,
            built: 0,
            noted: Vec::new(),
        }
    }

    /// Notes a build of `record` that made the pipeline of `name`, none for
    /// a refusal, the library's `word` on it: one it gave counted; one the
    /// driver made counted and kept, the first few with their shaders; a
    /// refusal not noted, as nothing was made.
    fn note(&mut self, record: &Record, name: Option<&str>, word: Option<Word>) {
        let Some(name) = name else {
            return;
        };
        if word == Some(Word::Held) {
            self.loaded += 1;
            return;
        }
        self.built += 1;
        if self.noted.len() >= KEPT_MOST {
            return;
        }
        let shaders = (self.noted.len() < NAMED).then(|| super::host_build::shaders(record));
        self.noted.push(Noted {
            key: record.key_hex(),
            name: name.to_owned(),
            word,
            quad: record.quad_mask(),
            shaders,
        });
    }
}

/// What a window found, for the hold's line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Missed {
    /// Pipelines the library gave.
    pub loaded: u64,
    /// Pipelines the driver made, the library not giving them.
    pub built: u64,
    /// How many of those kept for their reasons were missing for each,
    /// those with any, in the order `REASONS` gives.
    pub reasons: Vec<(Why, u64)>,
    /// The first few made, each its key and name, why, whether it is a
    /// quad-mask variant, and its shaders.
    pub named: Vec<String>,
}

impl Missed {
    /// The reasons as the line says them, each with its count, apart by
    /// commas; `none` without any.
    pub fn reasons_text(&self) -> String {
        if self.reasons.is_empty() {
            return String::from("none");
        }
        self.reasons
            .iter()
            .map(|(why, count)| format!("{} {count}", why.words()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The pipelines named as the line says them, apart by semicolons;
    /// `none` without any.
    pub fn named_text(&self) -> String {
        if self.named.is_empty() {
            return String::from("none");
        }
        self.named.join("; ")
    }
}

/// The names of the pipelines made that the warm built and kept, as its
/// files beside the library hold them.
#[derive(Debug, Default)]
struct Found {
    /// Those it built.
    built: HashSet<String>,
    /// Those it kept in the library.
    kept: HashSet<String>,
}

impl Found {
    /// The names of `noted` the warm's files in the pipelines folder
    /// `folder` hold.
    fn read(folder: &Path, noted: &[Noted]) -> Self {
        let wanted: HashSet<&str> = noted.iter().map(|made| made.name.as_str()).collect();
        Self {
            built: named_in(&folder.join(BUILT_NAMES), &wanted),
            kept: named_in(&folder.join(KEPT_NAMES), &wanted),
        }
    }
}

/// The names of `wanted` the file at `path` holds, each after a key on a
/// line of its own; none where it does not read.
fn named_in(path: &Path, wanted: &HashSet<&str>) -> HashSet<String> {
    let Ok(file) = std::fs::File::open(path) else {
        return HashSet::new();
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| {
            line.split_whitespace()
                .nth(1)
                .filter(|name| wanted.contains(name))
                .map(str::to_owned)
        })
        .collect()
}

/// The window, locked.
fn locked() -> MutexGuard<'static, Window> {
    WINDOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes what a build of `record` came to, `made`, with the library's
/// `word` on it, while the window is open.
pub fn note(record: &Record, made: &Made, word: Option<Word>) {
    if OPEN.load(Ordering::Acquire) {
        let name = made.as_ref().ok().map(|pipeline| pipeline.key.as_str());
        locked().note(record, name, word);
    }
}

/// Opens the window: as the making of the render phases is taken over
/// before the game runs, and as each making starts, what was noted before
/// staying, so the first making's line tells the run's start too.
pub fn open() {
    OPEN.store(true, Ordering::Release);
}

/// Closes the window and takes what it noted, each pipeline's reason
/// worked out from what the warm left in the pipelines folder: the keys it
/// built for this run's translator, and the names it built and kept, read
/// only where the driver made any.
pub fn take() -> Missed {
    OPEN.store(false, Ordering::Release);
    let window = std::mem::take(&mut *locked());
    let found = super::book::folder()
        .filter(|_| !window.noted.is_empty())
        .map_or_else(Found::default, |folder| Found::read(&folder, &window.noted));
    summed(&window, super::built::warmed(), &found)
}

/// Why `noted` was missing from the library, given what the warm built
/// for this translator, `warmed`, and the names of those made that it
/// built and kept, `found`: the pipeline's own name first, as any book's
/// record may have built it, then its record's key.
fn why_of(noted: &Noted, warmed: Option<&Warmed>, found: &Found) -> Why {
    match (noted.word, warmed) {
        (None, _) => Why::NoLibrary,
        (Some(Word::Around), _) => Why::Around,
        _ if found.kept.contains(&noted.name) => Why::Refused,
        _ if found.built.contains(&noted.name) => Why::NeverKept,
        (_, None) => Why::NoWarm,
        (_, Some(warmed)) if !warmed.keys.contains(&noted.key) => {
            if warmed.complete {
                Why::NotInAnyBook
            } else {
                Why::LeftByWarm
            }
        }
        _ => Why::OtherName,
    }
}

/// What `window` noted, summed with each pipeline's reason, as [`why_of`]
/// gives it from `warmed` and `found`.
fn summed(window: &Window, warmed: Option<&Warmed>, found: &Found) -> Missed {
    let mut counts = [0_u64; REASONS.len()];
    let mut named = Vec::new();
    for noted in &window.noted {
        let why = why_of(noted, warmed, found);
        if let Some(at) = REASONS.iter().position(|&reason| reason == why) {
            counts[at] += 1;
        }
        if let Some(shaders) = &noted.shaders {
            let quad = if noted.quad {
                ", quad-mask variant"
            } else {
                ""
            };
            named.push(format!(
                "{} {} ({}{quad}) {shaders}",
                noted.key,
                noted.name,
                why.words()
            ));
        }
    }
    Missed {
        loaded: window.loaded,
        built: window.built,
        reasons: REASONS
            .iter()
            .zip(counts)
            .filter(|&(_, count)| count > 0)
            .map(|(&why, count)| (why, count))
            .collect(),
        named,
    }
}

#[cfg(test)]
mod tests;
