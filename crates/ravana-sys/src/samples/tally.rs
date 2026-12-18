//! Samples counted by class of thread and by function, and ranked. A
//! sample walked counts once for its class, busy or waiting, once for the
//! function it stood in, the innermost, and once for each function on its
//! stack, anywhere, however often it is there; a sample that could not
//! stop or read its thread is counted as missed. A function is told by its
//! first address, or by its frame's place where it has no unwind entry,
//! as a leaf a thread stood in. A tally may also keep the stacks
//! themselves, up to 50,000 different ones, those past them counted, for
//! a run to be studied afterwards.
//!
//! The ranks merge functions that name the same and give each its count,
//! for a share of its class's busy or waiting samples; a function on 99 in
//! a hundred of them or more, a thread's start, is left out of the ranks
//! of functions anywhere on the stack, and counted.
//!
//! [`Tally::write`] writes a tally as lines of fields apart by tabs, which
//! [`Tally::read`] reads back:
//! - `ravana-samples`, the format's number, 1;
//! - `classes` and the classes' names;
//! - `time`, the seconds sampled and the ticks taken;
//! - `image`, the profiled image's file name, path, first and end
//!   addresses in hexadecimal, and the PDB that named it or `-`;
//! - `class`, a class's number, its samples walked, waiting and missed,
//!   the thousandths of ticks its walked and busy samples stand for, and
//!   the nanoseconds its threads stood stopped;
//! - `function`, a function's number, 1 where it is a leaf's place, its
//!   module, its offset there in hexadecimal, its name and 1 where its
//!   debug information or an export named it;
//! - `innermost` and `anywhere`, a class, `busy` or `waiting`, a function
//!   and its samples;
//! - `stack`, a class, `busy` or `waiting`, its samples and its functions
//!   innermost first, apart by commas;
//! - `left_out`, the stacks not kept.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use super::Frames;
use super::names::{Image, Named};

/// The most different stacks a tally keeps.
const STACKS_KEPT: usize = 50_000;

/// The format's number.
const FORMAT: u32 = 1;

/// Whether a sample found its thread busy or waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    /// Running, or ready to run.
    Busy,
    /// In a system call that waits.
    Waiting,
}

impl State {
    /// Its place among a class's counts.
    const fn index(self) -> usize {
        match self {
            Self::Busy => 0,
            Self::Waiting => 1,
        }
    }

    /// Its word in a written tally.
    const fn word(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Waiting => "waiting",
        }
    }

    /// The state `word` names in a written tally.
    fn of_word(word: &str) -> Option<Self> {
        match word {
            "busy" => Some(Self::Busy),
            "waiting" => Some(Self::Waiting),
            _ => None,
        }
    }
}

/// A class's counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Samples walked.
    pub walked: u64,
    /// Of those, the samples that found their thread waiting.
    pub waiting: u64,
    /// Samples that could not stop or read their thread.
    pub missed: u64,
    /// The thousandths of ticks the walked samples stand for: a thread
    /// sampled every third tick stands for three a sample.
    pub weight: u64,
    /// Of those, the busy samples'.
    pub busy_weight: u64,
    /// The nanoseconds the threads stood stopped for their samples.
    pub stopped: u64,
}

impl Counts {
    /// The samples that found their thread busy.
    pub fn busy(&self) -> u64 {
        self.walked.saturating_sub(self.waiting)
    }
}

/// A class's counts and its functions'.
#[derive(Debug, Clone, Default)]
struct Class {
    /// Its counts.
    counts: Counts,
    /// Its samples by the function they stood in, busy and waiting.
    innermost: [HashMap<u32, u64>; 2],
    /// Its samples by each function on their stacks, busy and waiting.
    anywhere: [HashMap<u32, u64>; 2],
}

/// A stack kept: its class, its state and its functions, innermost first.
type Kept = (usize, State, Box<[u32]>);

/// Samples counted by class and by function.
#[derive(Debug, Clone, Default)]
pub struct Tally {
    /// The classes, by number.
    classes: Vec<Class>,
    /// The functions, by number: an address and whether it is a leaf's
    /// place.
    keys: Vec<(u64, bool)>,
    /// The functions' numbers.
    numbers: HashMap<(u64, bool), u32>,
    /// The stacks and their samples, where kept.
    stacks: Option<HashMap<Kept, u64>>,
    /// The samples of stacks not kept.
    left_out: u64,
}

/// A function and its samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    /// Its name.
    pub name: String,
    /// Its samples.
    pub count: u64,
}

/// A class's counts and its functions ranked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The class's number.
    pub class: usize,
    /// Its counts.
    pub counts: Counts,
    /// The modules its busy samples stood in.
    pub modules: Vec<Ranked>,
    /// The functions its busy samples stood in.
    pub innermost: Vec<Ranked>,
    /// The functions anywhere on its busy samples' stacks, those on 99 in
    /// a hundred or more left out.
    pub anywhere: Vec<Ranked>,
    /// The functions anywhere on its waiting samples' stacks, by the same
    /// rule.
    pub waits: Vec<Ranked>,
    /// The functions left out of `anywhere` as on nearly every stack.
    pub on_every_stack: usize,
}

/// What a written tally says besides its counts.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    /// The classes' names, by number.
    pub classes: Vec<String>,
    /// The seconds sampled.
    pub seconds: f64,
    /// The ticks taken.
    pub ticks: u64,
    /// The profiled image.
    pub image: Image,
    /// The PDB that named the image's functions, where one did.
    pub pdb: Option<PathBuf>,
}

/// A tally read back, with what it was written with.
#[derive(Debug, Clone)]
pub struct Written {
    /// The header.
    pub header: Header,
    /// The tally, its functions numbered as written, each one's address
    /// its number.
    pub tally: Tally,
    /// The functions as named when written, by number.
    pub functions: Vec<Named>,
}

impl Tally {
    /// A tally of `classes` classes, keeping its stacks when `stacks`.
    pub fn new(classes: usize, stacks: bool) -> Self {
        Self {
            classes: vec![Class::default(); classes],
            stacks: stacks.then(HashMap::new),
            ..Self::default()
        }
    }

    /// Counts a sample of class `class` walked into `frames`, found in
    /// `state`, standing for `weight` thousandths of ticks, its thread
    /// stopped for `stopped` nanoseconds.
    pub fn add(&mut self, class: usize, state: State, frames: &Frames, weight: u64, stopped: u64) {
        let mut functions: Vec<u32> = Vec::with_capacity(frames.depth);
        for (at, start) in frames.walked() {
            let key = if start == 0 {
                (at, true)
            } else {
                (start, false)
            };
            functions.push(self.number(key));
        }
        let Some(counted) = self.classes.get_mut(class) else {
            return;
        };
        counted.counts.walked += 1;
        counted.counts.weight += weight;
        counted.counts.stopped += stopped;
        match state {
            State::Busy => counted.counts.busy_weight += weight,
            State::Waiting => counted.counts.waiting += 1,
        }
        let at = state.index();
        if let Some(&first) = functions.first() {
            *counted.innermost[at].entry(first).or_default() += 1;
        }
        for (depth, &function) in functions.iter().enumerate() {
            if !functions[..depth].contains(&function) {
                *counted.anywhere[at].entry(function).or_default() += 1;
            }
        }
        if let Some(stacks) = self.stacks.as_mut() {
            let kept = (class, state, functions.into_boxed_slice());
            let room = stacks.len() < STACKS_KEPT;
            match stacks.get_mut(&kept) {
                Some(count) => *count += 1,
                None if room => {
                    stacks.insert(kept, 1);
                }
                None => self.left_out += 1,
            }
        }
    }

    /// Counts a sample of class `class` that could not stop or read its
    /// thread.
    pub fn missed(&mut self, class: usize) {
        if let Some(counted) = self.classes.get_mut(class) {
            counted.counts.missed += 1;
        }
    }

    /// The counts of class `class`.
    pub fn counts(&self, class: usize) -> Counts {
        self.classes
            .get(class)
            .map_or_else(Counts::default, |counted| counted.counts)
    }

    /// The function numbered `number`: its address and whether it is a
    /// leaf's place.
    pub fn key(&self, number: u32) -> Option<(u64, bool)> {
        self.keys.get(usize::try_from(number).ok()?).copied()
    }

    /// The stacks kept: each one's class, state, functions innermost
    /// first and samples.
    pub fn stacks(&self) -> impl Iterator<Item = (usize, State, &[u32], u64)> + '_ {
        self.stacks
            .iter()
            .flatten()
            .map(|((class, state, functions), &count)| (*class, *state, &functions[..], count))
    }

    /// The samples of stacks not kept.
    pub fn left_out(&self) -> u64 {
        self.left_out
    }

    /// The number of the function `key` tells, given now where it has
    /// none.
    fn number(&mut self, key: (u64, bool)) -> u32 {
        if let Some(&number) = self.numbers.get(&key) {
            return number;
        }
        let number = u32::try_from(self.keys.len()).unwrap_or(u32::MAX);
        self.keys.push(key);
        self.numbers.insert(key, number);
        number
    }

    /// Each class with a sample walked, its functions named by `name`,
    /// given a function's address and whether it is a leaf's place, and
    /// the `most` of each rank.
    pub fn reports(&self, most: usize, name: &mut dyn FnMut(u64, bool) -> Named) -> Vec<Report> {
        let named: Vec<Named> = self.keys.iter().map(|&(at, leaf)| name(at, leaf)).collect();
        let of = |number: &u32| named.get(usize::try_from(*number).unwrap_or(usize::MAX));
        self.classes
            .iter()
            .enumerate()
            .filter(|(_, counted)| counted.counts.walked > 0)
            .map(|(class, counted)| {
                let busy = State::Busy.index();
                let waiting = State::Waiting.index();
                let by = |counts: &HashMap<u32, u64>, module: bool| {
                    counts
                        .iter()
                        .filter_map(|(number, &count)| {
                            let named = of(number)?;
                            Some((
                                if module {
                                    named.module.clone()
                                } else {
                                    named.name.clone()
                                },
                                count,
                            ))
                        })
                        .collect::<Vec<_>>()
                };
                let (modules, _) = ranked(by(&counted.innermost[busy], true), most, None);
                let (innermost, _) = ranked(by(&counted.innermost[busy], false), most, None);
                let (anywhere, on_every_stack) = ranked(
                    by(&counted.anywhere[busy], false),
                    most,
                    Some(counted.counts.busy()),
                );
                let (waits, _) = ranked(
                    by(&counted.anywhere[waiting], false),
                    most,
                    Some(counted.counts.waiting),
                );
                Report {
                    class,
                    counts: counted.counts,
                    modules,
                    innermost,
                    anywhere,
                    waits,
                    on_every_stack,
                }
            })
            .collect()
    }

    /// The tally written as lines, said with `header`, its functions named
    /// by `name` as in [`Self::reports`].
    pub fn write(&self, header: &Header, name: &mut dyn FnMut(u64, bool) -> Named) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "ravana-samples\t{FORMAT}");
        let _ = writeln!(out, "classes\t{}", header.classes.join("\t"));
        let _ = writeln!(out, "time\t{:.3}\t{}", header.seconds, header.ticks);
        let pdb = header
            .pdb
            .as_ref()
            .map_or_else(|| String::from("-"), |pdb| pdb.display().to_string());
        let _ = writeln!(
            out,
            "image\t{}\t{}\t{:#x}\t{:#x}\t{pdb}",
            header.image.file_name(),
            header.image.path.display(),
            header.image.base,
            header.image.end
        );
        for (class, counted) in self.classes.iter().enumerate() {
            let counts = counted.counts;
            let _ = writeln!(
                out,
                "class\t{class}\t{}\t{}\t{}\t{}\t{}\t{}",
                counts.walked,
                counts.waiting,
                counts.missed,
                counts.weight,
                counts.busy_weight,
                counts.stopped
            );
        }
        for (number, &(at, leaf)) in self.keys.iter().enumerate() {
            let named = name(at, leaf);
            let _ = writeln!(
                out,
                "function\t{number}\t{}\t{}\t{:#x}\t{}\t{}",
                u8::from(leaf),
                named.module,
                named.offset,
                named.name,
                u8::from(named.known)
            );
        }
        for (class, counted) in self.classes.iter().enumerate() {
            for state in [State::Busy, State::Waiting] {
                for (kind, counts) in [
                    ("innermost", &counted.innermost[state.index()]),
                    ("anywhere", &counted.anywhere[state.index()]),
                ] {
                    let mut sorted: Vec<(&u32, &u64)> = counts.iter().collect();
                    sorted.sort_unstable();
                    for (number, count) in sorted {
                        let _ =
                            writeln!(out, "{kind}\t{class}\t{}\t{number}\t{count}", state.word());
                    }
                }
            }
        }
        let mut stacks: Vec<(usize, State, &[u32], u64)> = self.stacks().collect();
        stacks.sort_unstable_by(|a, b| b.3.cmp(&a.3).then_with(|| a.2.cmp(b.2)));
        for (class, state, functions, count) in stacks {
            let joined: Vec<String> = functions.iter().map(u32::to_string).collect();
            let _ = writeln!(
                out,
                "stack\t{class}\t{}\t{count}\t{}",
                state.word(),
                joined.join(",")
            );
        }
        let _ = writeln!(out, "left_out\t{}", self.left_out);
        out
    }

    /// The tally `text` holds as [`Self::write`] wrote it.
    ///
    /// # Errors
    ///
    /// A message naming the first line that does not read.
    pub fn read(text: &str) -> Result<Written, String> {
        let mut reading = Reading::default();
        for (index, line) in text.lines().enumerate() {
            if line.is_empty() {
                continue;
            }
            reading
                .line(line)
                .ok_or_else(|| format!("line {} does not read: {line}", index + 1))?;
        }
        reading.finish()
    }
}

/// `counts` merged by name, ranked by count and then name, the `most`
/// first; with `of` those on 99 in a hundred of `of` samples or more left
/// out, how many said beside.
fn ranked(counts: Vec<(String, u64)>, most: usize, of: Option<u64>) -> (Vec<Ranked>, usize) {
    let mut merged: HashMap<String, u64> = HashMap::new();
    for (name, count) in counts {
        *merged.entry(name).or_default() += count;
    }
    let mut left = 0;
    let mut sorted: Vec<Ranked> = merged
        .into_iter()
        .filter(|(_, count)| {
            let everywhere = of.is_some_and(|of| of > 0 && count * 100 >= of * 99);
            left += usize::from(everywhere);
            !everywhere
        })
        .map(|(name, count)| Ranked { name, count })
        .collect();
    sorted.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    sorted.truncate(most);
    (sorted, left)
}

/// A written tally as its lines are read.
#[derive(Debug, Default)]
struct Reading {
    /// Whether its first line was read.
    begun: bool,
    /// The classes' names.
    classes: Vec<String>,
    /// The seconds sampled and the ticks taken.
    time: (f64, u64),
    /// The profiled image and the PDB that named it.
    image: Option<(Image, Option<PathBuf>)>,
    /// The tally so far.
    tally: Tally,
    /// The functions so far, by number.
    functions: Vec<Named>,
}

impl Reading {
    /// Reads `line`; none where it does not read.
    fn line(&mut self, line: &str) -> Option<()> {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["ravana-samples", format] => {
                self.begun = format.parse::<u32>().ok()? == FORMAT;
                self.begun.then_some(())
            }
            ["classes", names @ ..] => {
                self.classes = names.iter().map(|name| (*name).to_owned()).collect();
                self.tally = Tally::new(self.classes.len(), true);
                Some(())
            }
            ["time", seconds, ticks] => {
                self.time = (seconds.parse().ok()?, ticks.parse().ok()?);
                Some(())
            }
            ["image", _, path, base, end, pdb] => {
                let image = Image {
                    base: hex(base)?,
                    end: hex(end)?,
                    path: PathBuf::from(path),
                };
                let pdb = (*pdb != "-").then(|| PathBuf::from(pdb));
                self.image = Some((image, pdb));
                Some(())
            }
            ["class", class, counts @ ..] => self.class(class, counts),
            ["function", number, leaf, module, offset, name, known] => {
                let number: u32 = number.parse().ok()?;
                let leaf = *leaf == "1";
                if usize::try_from(number).ok()? != self.functions.len() {
                    return None;
                }
                self.tally.keys.push((u64::from(number), leaf));
                self.tally.numbers.insert((u64::from(number), leaf), number);
                self.functions.push(Named {
                    name: (*name).to_owned(),
                    module: (*module).to_owned(),
                    offset: hex(offset)?,
                    known: *known == "1",
                });
                Some(())
            }
            [
                kind @ ("innermost" | "anywhere"),
                class,
                state,
                number,
                count,
            ] => {
                let state = State::of_word(state)?;
                let counted = self.tally.classes.get_mut(class.parse::<usize>().ok()?)?;
                let counts = if *kind == "innermost" {
                    &mut counted.innermost[state.index()]
                } else {
                    &mut counted.anywhere[state.index()]
                };
                counts.insert(number.parse().ok()?, count.parse().ok()?);
                Some(())
            }
            ["stack", class, state, count, functions] => {
                let functions: Option<Vec<u32>> = functions
                    .split(',')
                    .filter(|number| !number.is_empty())
                    .map(|number| number.parse().ok())
                    .collect();
                let kept = (
                    class.parse::<usize>().ok()?,
                    State::of_word(state)?,
                    functions?.into_boxed_slice(),
                );
                self.tally
                    .stacks
                    .get_or_insert_with(HashMap::new)
                    .insert(kept, count.parse().ok()?);
                Some(())
            }
            ["left_out", count] => {
                self.tally.left_out = count.parse().ok()?;
                Some(())
            }
            _ => None,
        }
    }

    /// Reads a `class` line's counts for class `class`.
    fn class(&mut self, class: &str, counts: &[&str]) -> Option<()> {
        let values: Option<Vec<u64>> = counts.iter().map(|count| count.parse().ok()).collect();
        let [walked, waiting, missed, weight, busy_weight, stopped] = values?[..] else {
            return None;
        };
        let counted = self.tally.classes.get_mut(class.parse::<usize>().ok()?)?;
        counted.counts = Counts {
            walked,
            waiting,
            missed,
            weight,
            busy_weight,
            stopped,
        };
        Some(())
    }

    /// The tally read.
    ///
    /// # Errors
    ///
    /// A message where its first line or its image is missing.
    fn finish(self) -> Result<Written, String> {
        if !self.begun {
            return Err(String::from("not a tally of samples Ravana wrote"));
        }
        let (image, pdb) = self
            .image
            .ok_or_else(|| String::from("the tally names no image"))?;
        Ok(Written {
            header: Header {
                classes: self.classes,
                seconds: self.time.0,
                ticks: self.time.1,
                image,
                pdb,
            },
            tally: self.tally,
            functions: self.functions,
        })
    }
}

/// `part` of `whole` in percent, one decimal.
#[expect(
    clippy::cast_precision_loss,
    reason = "a run's samples are far below 2^52"
)]
pub fn percent(part: u64, whole: u64) -> String {
    format!("{:.1}", part as f64 * 100.0 / whole.max(1) as f64)
}

/// `ranked` as a line tells it: `name:share` apart by commas, each name
/// shortened ([`short`]) and each share of `of` samples in percent.
pub fn told(ranked: &[Ranked], of: u64) -> String {
    let told: Vec<String> = ranked
        .iter()
        .map(|ranked| format!("{}:{}", short(&ranked.name), percent(ranked.count, of)))
        .collect();
    told.join(",")
}

/// `name` as a line tells it: without its generic arguments, and of its
/// path its last three parts at most.
pub(super) fn short(name: &str) -> String {
    let mut plain = String::with_capacity(name.len());
    let mut depth = 0_usize;
    for character in name.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(character),
            _ => {}
        }
    }
    let parts: Vec<&str> = plain.split("::").collect();
    parts[parts.len().saturating_sub(3)..].join("::")
}

/// The number `text` gives in hexadecimal, `0x` first.
fn hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}
