//! `ravana-bench fuzz <game folder>`: the fresh translator's front end on
//! damaged shaders. The first 10,000 unique containers of the game's shader
//! archive are each damaged in ways a seeded generator picks: bytes of the
//! container changed before it is read, and the code of each of its
//! programs with words replaced, bits flipped, cut short or run on into
//! garbage. Every damaged shader must be read or turned away with a
//! reason; one that takes the program form has its user-table loads
//! replaced, its forms made without early-outs and without skips, its lane
//! form made or turned away with a reason, its resources traced with that
//! lane form and without one, and its stage I/O raised. Each program of a
//! damaged container is also prepared whole, as the translation does. A
//! panic is counted and its first messages printed. Run it with
//! `--profile checked`, which also panics at integer overflow: the release
//! build aborts at a panic instead of counting it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};
use ravana_programs::archive;
use ravana_programs::container::{Container, Tag};
use ravana_programs::front::{self, FrontError, forms, user_table};
use ravana_programs::lanes::form::LaneForm;
use ravana_programs::native;
use ravana_programs::prepare;
use ravana_programs::stage_io;
use ravana_programs::trace;

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// How many unique containers are damaged.
const CONTAINERS: usize = 10_000;

/// Damaged copies of each container.
const CONTAINER_MUTANTS: u64 = 4;

/// Damaged copies of each program's code.
const CODE_MUTANTS: u64 = 4;

/// Panic messages kept for the report.
const KEPT: usize = 20;

/// The messages of the panics seen, the first [`KEPT`].
static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A seeded generator: xorshift with a multiplied output.
#[derive(Debug)]
struct Random(u64);

impl Random {
    /// The generator for damage number `index`.
    const fn new(index: u64) -> Self {
        Self(index.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// The next number.
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number below `bound`, which is not 0.
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % (bound.max(1) as u64)).unwrap_or(0)
    }

    /// A random 32-bit word.
    fn word(&mut self) -> u32 {
        u32::try_from(self.next() >> 32).unwrap_or(0)
    }
}

/// What the damaged shaders came to.
#[derive(Debug, Default)]
struct Tally {
    /// Damaged containers.
    containers: u64,
    /// Of them, those still read as a container with native programs.
    readable: u64,
    /// Programs found in damaged containers or damaged directly.
    programs: u64,
    /// Of them, those that took the program form.
    built: u64,
    /// Forms made from them without early-outs or skips.
    forms: u64,
    /// Those turned away, by kind (refused or invalid) and reason.
    turned: BTreeMap<(&'static str, &'static str), u64>,
    /// Lane forms made from the program forms.
    lane_forms: u64,
    /// Program forms with no lane form, by kind and reason.
    lane_turned: BTreeMap<(&'static str, &'static str), u64>,
    /// Traces made, with the lane form and without.
    traces: u64,
    /// Traces turned away, by kind and reason.
    trace_turned: BTreeMap<(&'static str, &'static str), u64>,
    /// Stage I/O raised.
    raised: u64,
    /// Stage I/O turned away, by kind and reason.
    io_turned: BTreeMap<(&'static str, &'static str), u64>,
    /// Programs of damaged containers prepared whole.
    prepared: u64,
    /// Those turned away, by kind and reason.
    prepare_turned: BTreeMap<(&'static str, &'static str), u64>,
    /// Damaged shaders that panicked.
    panics: u64,
    /// Which, by container index and damage.
    panicked: Vec<String>,
}

impl Tally {
    /// Adds another worker's findings.
    fn merge(&mut self, other: Self) {
        self.containers += other.containers;
        self.readable += other.readable;
        self.programs += other.programs;
        self.built += other.built;
        self.forms += other.forms;
        self.panics += other.panics;
        for (reason, count) in other.turned {
            *self.turned.entry(reason).or_default() += count;
        }
        self.lane_forms += other.lane_forms;
        for (reason, count) in other.lane_turned {
            *self.lane_turned.entry(reason).or_default() += count;
        }
        self.traces += other.traces;
        for (reason, count) in other.trace_turned {
            *self.trace_turned.entry(reason).or_default() += count;
        }
        self.raised += other.raised;
        for (reason, count) in other.io_turned {
            *self.io_turned.entry(reason).or_default() += count;
        }
        self.prepared += other.prepared;
        for (reason, count) in other.prepare_turned {
            *self.prepare_turned.entry(reason).or_default() += count;
        }
        self.panicked.extend(other.panicked);
        self.panicked.truncate(KEPT);
    }

    /// Notes the front end's verdict on one program of `native`; a program
    /// form has its user-table loads replaced, its forms and lane form
    /// made, its resources traced and its stage I/O raised.
    fn verdict(
        &mut self,
        outcome: Result<front::ir::Program, FrontError>,
        native: &native::Program,
    ) {
        self.programs += 1;
        match outcome {
            Ok(mut form) => {
                self.built += 1;
                user_table::replace_loads(&mut form, native);
                self.forms += u64::from(forms::without_early_outs(&form).is_some());
                for deep in [false, true] {
                    self.forms += u64::from(forms::without_skips(&form, deep).0.is_some());
                }
                let lanes = LaneForm::of(&form, &BTreeSet::new(), &BTreeSet::new());
                match &lanes {
                    Ok(_) => self.lane_forms += 1,
                    Err(error) => *self.lane_turned.entry(reason(error)).or_default() += 1,
                }
                self.trace(&form, native, lanes.as_ref().ok());
                if lanes.is_ok() {
                    self.trace(&form, native, None);
                }
                match stage_io::raise(&form, native) {
                    Ok(_) => self.raised += 1,
                    Err(error) => *self.io_turned.entry(reason(&error)).or_default() += 1,
                }
            }
            Err(error) => *self.turned.entry(reason(&error)).or_default() += 1,
        }
    }

    /// Notes the trace of `form`, the program form of `native`, through
    /// `lanes` when given.
    fn trace(
        &mut self,
        form: &front::ir::Program,
        native: &native::Program,
        lanes: Option<&LaneForm>,
    ) {
        match trace::trace(form, &native.layout, native.stage, lanes) {
            Ok(_) => self.traces += 1,
            Err(error) => *self.trace_turned.entry(reason(&error)).or_default() += 1,
        }
    }

    /// Notes what preparing `native` whole comes to.
    fn prepare_whole(&mut self, native: &native::Program) {
        match prepare::prepare(native) {
            Ok(_) => self.prepared += 1,
            Err(error) => *self.prepare_turned.entry(reason(&error)).or_default() += 1,
        }
    }

    /// Runs `check` on the damaged shader `label`, counting a panic.
    fn guard(&mut self, label: impl FnOnce() -> String, check: impl FnOnce(&mut Self)) {
        if panic::catch_unwind(AssertUnwindSafe(|| check(self))).is_err() {
            self.panics += 1;
            if self.panicked.len() < KEPT {
                self.panicked.push(label());
            }
        }
    }
}

/// Damages the first unique containers of the game in `game_dir` and
/// prints what came of them.
///
/// # Errors
///
/// Returns an error when the archive cannot be read.
pub(crate) fn run(game_dir: &Path) -> Result<()> {
    let began = Instant::now();
    let path = game_dir.join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let containers = unique(&data);
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    panic::set_hook(Box::new(|info| {
        let mut kept = PANICS.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() < KEPT {
            kept.push(info.to_string());
        }
    }));
    let mut tally = Tally::default();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| scope.spawn(|| work(&containers, &next)))
            .collect();
        for handle in handles {
            if let Ok(found) = handle.join() {
                tally.merge(found);
            }
        }
    });
    drop(panic::take_hook());
    print!(
        "{}",
        report(&tally, containers.len(), began.elapsed().as_secs_f64())
    );
    Ok(())
}

/// The first [`CONTAINERS`] unique containers of the archive `data`, in
/// record order.
fn unique(data: &[u8]) -> Vec<Vec<u8>> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for record in archive::records(data) {
        if found.len() == CONTAINERS {
            break;
        }
        if let Ok(container) = record.unpack()
            && seen.insert(*blake3::hash(&container).as_bytes())
        {
            found.push(container);
        }
    }
    found
}

/// Damages the containers `next` hands out until none are left.
fn work(containers: &[Vec<u8>], next: &AtomicUsize) -> Tally {
    let mut tally = Tally::default();
    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(container) = containers.get(index) else {
            return tally;
        };
        let seed = index as u64 * (CONTAINER_MUTANTS + 1);
        for mutant in 0..CONTAINER_MUTANTS {
            let damaged = damage_bytes(container, &mut Random::new(seed + mutant));
            tally.containers += 1;
            tally.guard(
                || format!("container {index}, damage {mutant}"),
                |tally| read_container(&damaged, tally),
            );
        }
        let mut random = Random::new(seed + CONTAINER_MUTANTS);
        for (number, program) in programs(container).iter().enumerate() {
            let code = program.patched_code();
            for mutant in 0..CODE_MUTANTS {
                let (damaged, wave64, vgprs) = damage_code(&code, program, &mut random);
                tally.guard(
                    || format!("container {index}, program {number}, code damage {mutant}"),
                    |tally| tally.verdict(front::build(&damaged, wave64, vgprs), program),
                );
            }
        }
    }
}

/// The native programs of `container`; none when it cannot be read.
fn programs(container: &[u8]) -> Vec<native::Program> {
    let Ok(container) = Container::parse(container) else {
        return Vec::new();
    };
    [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag))
        .and_then(|part| native::programs(part).ok())
        .unwrap_or_default()
}

/// Reads the damaged container `data` as far as it goes, builds the
/// program form of each program found and prepares each whole.
fn read_container(data: &[u8], tally: &mut Tally) {
    let found = programs(data);
    if found.is_empty() {
        return;
    }
    tally.readable += 1;
    for program in &found {
        tally.verdict(
            front::build(&program.patched_code(), program.wave64, program.vgprs),
            program,
        );
        tally.prepare_whole(program);
    }
}

/// `container` with one to eight bytes changed, a run zeroed, or cut
/// short.
fn damage_bytes(container: &[u8], random: &mut Random) -> Vec<u8> {
    let mut damaged = container.to_vec();
    if damaged.is_empty() {
        return damaged;
    }
    match random.below(4) {
        0 => damaged.truncate(random.below(damaged.len())),
        1 => {
            let start = random.below(damaged.len());
            let end = (start + 1 + random.below(64)).min(damaged.len());
            damaged[start..end].fill(0);
        }
        _ => {
            for _ in 0..=random.below(8) {
                let at = random.below(damaged.len());
                damaged[at] =
                    damaged[at].wrapping_add(1 + u8::try_from(random.below(255)).unwrap_or(0));
            }
        }
    }
    damaged
}

/// `code` damaged: words replaced, bits flipped, cut short at a word, or
/// run on into random words; sometimes with the wave width or VGPR count
/// changed too.
fn damage_code(
    code: &[u8],
    program: &native::Program,
    random: &mut Random,
) -> (Vec<u8>, bool, u16) {
    let mut words: Vec<u32> = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect();
    let count = words.len();
    match random.below(4) {
        0 if count > 0 => {
            for _ in 0..=random.below(4) {
                let at = random.below(count);
                words[at] = random.word();
            }
        }
        1 if count > 0 => {
            for _ in 0..=random.below(4) {
                let at = random.below(count);
                words[at] ^= 1 << random.below(32);
            }
        }
        2 => words.truncate(random.below(count + 1)),
        _ => {
            for _ in 0..=random.below(8) {
                words.push(random.word());
            }
        }
    }
    let wave64 = if random.below(8) == 0 {
        !program.wave64
    } else {
        program.wave64
    };
    let vgprs = if random.below(8) == 0 {
        u16::try_from(random.below(257)).unwrap_or(0)
    } else {
        program.vgprs
    };
    let damaged = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    (damaged, wave64, vgprs)
}

/// The kind (refused or invalid) and reason of `error`.
const fn reason(error: &FrontError) -> (&'static str, &'static str) {
    match error {
        FrontError::Refusal { what, .. } => ("refused", what),
        FrontError::Isa { reason, .. } => ("invalid", reason),
    }
}

/// The totals as text.
fn report(tally: &Tally, containers: usize, seconds: f64) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "fuzz {containers} unique containers, {} damaged copies, {} still read",
        tally.containers, tally.readable
    );
    let _ = writeln!(
        out,
        "programs {} (from damaged containers and damaged code), {} took the program form, {} forms made from them",
        tally.programs, tally.built, tally.forms
    );
    for ((kind, reason), count) in &tally.turned {
        let _ = writeln!(out, "  {kind}: {reason} {count}");
    }
    let lane_turned: u64 = tally.lane_turned.values().sum();
    let _ = writeln!(
        out,
        "lane forms {} made, {lane_turned} turned away",
        tally.lane_forms
    );
    for ((kind, reason), count) in &tally.lane_turned {
        let _ = writeln!(out, "  {kind}: {reason} {count}");
    }
    let trace_turned: u64 = tally.trace_turned.values().sum();
    let _ = writeln!(
        out,
        "traces {} made, {trace_turned} turned away",
        tally.traces
    );
    for ((kind, reason), count) in &tally.trace_turned {
        let _ = writeln!(out, "  {kind}: {reason} {count}");
    }
    let io_turned: u64 = tally.io_turned.values().sum();
    let _ = writeln!(
        out,
        "stage I/O {} raised, {io_turned} turned away",
        tally.raised
    );
    for ((kind, reason), count) in &tally.io_turned {
        let _ = writeln!(out, "  {kind}: {reason} {count}");
    }
    let prepare_turned: u64 = tally.prepare_turned.values().sum();
    let _ = writeln!(
        out,
        "prepared whole {} programs of damaged containers, {prepare_turned} turned away",
        tally.prepared
    );
    for ((kind, reason), count) in &tally.prepare_turned {
        let _ = writeln!(out, "  {kind}: {reason} {count}");
    }
    let _ = writeln!(out, "panics {}", tally.panics);
    for label in &tally.panicked {
        let _ = writeln!(out, "  {label}");
    }
    for message in PANICS.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        let _ = writeln!(out, "  {message}");
    }
    let _ = writeln!(out, "taken {seconds:.1} s");
    out
}
