//! `ravana-bench corpus <game folder>`: every shader container the game
//! ships, read through the fresh translator's crate. The containers of the
//! shader archive are unpacked once each, their native programs found and
//! their machine code decoded on every core, and the totals printed: the
//! numbers `ravana shaders` gives for the same archive.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use anyhow::{Context, Result};
use ravana_programs::archive::{self, Record};
use ravana_programs::container::{Container, Tag};
use ravana_programs::front::{self, FrontError};
use ravana_programs::isa::effects::{Unusable, effects};
use ravana_programs::isa::fields::fields;
use ravana_programs::isa::{self, Encoding};
use ravana_programs::native::{self, Stage};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// The instructions that save a scalar in a VGPR lane or restore it.
const LANE: [&str; 2] = ["v_writelane_b32", "v_readlane_b32"];

/// What the corpus holds, per worker and then in all.
#[derive(Debug, Default)]
struct Tally {
    /// Containers unpacked once.
    containers: u64,
    /// Records repeating a container already seen.
    repeats: u64,
    /// Unique containers carrying no native program.
    without_native: u64,
    /// Native programs by stage and whether they run 64 lanes to a wave.
    programs: BTreeMap<(Stage, bool), u64>,
    /// Bytes of machine code.
    code_bytes: u64,
    /// Instructions decoded, by encoding.
    encodings: BTreeMap<Encoding, u64>,
    /// Instructions with an opcode no table has.
    unknown: u64,
    /// Instructions dropped as changing no result.
    dropped: u64,
    /// Programs holding an instruction the translation refuses, by the
    /// first such opcode.
    refused: BTreeMap<&'static str, u64>,
    /// Programs whose operands contradict the code, by reason.
    invalid: BTreeMap<&'static str, u64>,
    /// Programs in the program form.
    built: u64,
    /// Their blocks, loop copies included.
    blocks: u64,
    /// Their values.
    values: u64,
    /// Lane saves and restores in their code.
    lanes: u64,
    /// Lane saves and restores left in their program form.
    lanes_left: u64,
    /// Programs with scalars parked in lanes taken back to scalar moves.
    parked: u64,
    /// Programs the front end refused or found invalid, by its message's
    /// kind.
    front: BTreeMap<String, u64>,
    /// Programs the front end panicked on.
    panics: u64,
    /// Records, containers and programs that could not be read.
    failed: u64,
    /// The first of them, and why.
    failures: Vec<String>,
}

impl Tally {
    /// Adds another worker's findings.
    fn merge(&mut self, other: Self) {
        self.containers += other.containers;
        self.repeats += other.repeats;
        self.without_native += other.without_native;
        self.code_bytes += other.code_bytes;
        self.unknown += other.unknown;
        self.dropped += other.dropped;
        self.failed += other.failed;
        for (name, count) in other.refused {
            *self.refused.entry(name).or_default() += count;
        }
        for (reason, count) in other.invalid {
            *self.invalid.entry(reason).or_default() += count;
        }
        self.built += other.built;
        self.blocks += other.blocks;
        self.values += other.values;
        self.lanes += other.lanes;
        self.lanes_left += other.lanes_left;
        self.parked += other.parked;
        self.panics += other.panics;
        for (reason, count) in other.front {
            *self.front.entry(reason).or_default() += count;
        }
        for (key, count) in other.programs {
            *self.programs.entry(key).or_default() += count;
        }
        for (encoding, count) in other.encodings {
            *self.encodings.entry(encoding).or_default() += count;
        }
        self.failures.extend(other.failures);
        self.failures.truncate(12);
    }

    /// Records that `what` could not be read because of `why`.
    fn fail(&mut self, what: &str, why: &impl ToString) {
        self.failed += 1;
        if self.failures.len() < 12 {
            self.failures.push(format!("{what}: {}", why.to_string()));
        }
    }
}

/// Reads the corpus of the game in `game_dir` and prints its totals.
///
/// # Errors
///
/// Returns an error when the archive cannot be read.
pub(crate) fn run(game_dir: &Path) -> Result<()> {
    let began = Instant::now();
    let path = game_dir.join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    let next = AtomicUsize::new(0);
    let seen = Mutex::new(HashSet::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    let mut tally = Tally::default();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| scope.spawn(|| work(&records, &next, &seen)))
            .collect();
        for handle in handles {
            if let Ok(found) = handle.join() {
                tally.merge(found);
            }
        }
    });
    print!(
        "{}",
        report(&tally, records.len(), began.elapsed().as_secs_f64())
    );
    Ok(())
}

/// Unpacks and decodes the records `next` hands out until none are left.
fn work(records: &[Record<'_>], next: &AtomicUsize, seen: &Mutex<HashSet<[u8; 32]>>) -> Tally {
    let mut tally = Tally::default();
    while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
        let name = record.name.map_or_else(
            || format!("record at {:#x}", record.offset),
            ToOwned::to_owned,
        );
        let container = match record.unpack() {
            Ok(container) => container,
            Err(error) => {
                tally.fail(&name, &error);
                continue;
            }
        };
        let digest = *blake3::hash(&container).as_bytes();
        if !seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(digest)
        {
            tally.repeats += 1;
            continue;
        }
        tally.containers += 1;
        examine(&container, &name, &mut tally);
    }
    tally
}

/// Finds and decodes the native programs of one container.
fn examine(data: &[u8], name: &str, tally: &mut Tally) {
    let container = match Container::parse(data) {
        Ok(container) => container,
        Err(error) => return tally.fail(name, &error),
    };
    let part = [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag));
    let programs = match part.map(native::programs).transpose() {
        Ok(programs) => programs.unwrap_or_default(),
        Err(error) => return tally.fail(name, &error),
    };
    if programs.is_empty() {
        tally.without_native += 1;
        return;
    }
    for program in &programs {
        *tally
            .programs
            .entry((program.stage, program.wave64))
            .or_default() += 1;
        tally.code_bytes += program.code.len() as u64;
        match isa::decode(&program.patched_code()) {
            Ok(instructions) => {
                let lanes = instructions
                    .iter()
                    .filter(|instruction| LANE.contains(&instruction.name()))
                    .count() as u64;
                let mut problem = None;
                for instruction in &instructions {
                    *tally.encodings.entry(instruction.encoding).or_default() += 1;
                    if instruction.op().is_none() {
                        tally.unknown += 1;
                        continue;
                    }
                    let read = fields(instruction, program.wave64);
                    match effects(instruction, &read, program.wave64, program.vgprs) {
                        Ok(None) => tally.dropped += 1,
                        Ok(Some(_)) => {}
                        Err(unusable) => {
                            problem.get_or_insert(unusable);
                        }
                    }
                }
                match problem {
                    Some(Unusable::Refused(name)) => *tally.refused.entry(name).or_default() += 1,
                    Some(Unusable::Invalid(reason)) => {
                        *tally.invalid.entry(reason).or_default() += 1;
                    }
                    None => {}
                }
                build(program, lanes, tally);
            }
            Err(error) => tally.fail(&format!("{name} ({})", program.stage.name()), &error),
        }
    }
}

/// Builds the program form of `program`, whose code holds `lanes` lane
/// saves and restores, into the tally.
fn build(program: &native::Program, lanes: u64, tally: &mut Tally) {
    let code = program.patched_code();
    let outcome = std::panic::catch_unwind(|| front::build(&code, program.wave64, program.vgprs));
    match outcome {
        Ok(Ok(built)) => {
            tally.built += 1;
            tally.blocks += built.blocks.len() as u64;
            tally.values += u64::from(built.values);
            let left = built
                .blocks
                .iter()
                .flat_map(|block| &block.ops)
                .filter(|op| LANE.contains(&op.machine.name()))
                .count() as u64;
            tally.lanes += lanes;
            tally.lanes_left += left;
            tally.parked += u64::from(left < lanes);
        }
        Ok(Err(error)) => {
            let reason = match error {
                FrontError::Refusal { what, .. } => format!("refused: {what}"),
                FrontError::Isa { reason, .. } => format!("invalid: {reason}"),
            };
            *tally.front.entry(reason).or_default() += 1;
        }
        Err(_) => tally.panics += 1,
    }
}

/// The totals as text, one row each.
fn report(tally: &Tally, records: usize, seconds: f64) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "records {records}");
    let _ = writeln!(
        out,
        "containers {} unique, {} repeats, {} without a native program",
        tally.containers, tally.repeats, tally.without_native
    );
    let programs: u64 = tally.programs.values().sum();
    let _ = writeln!(
        out,
        "programs {programs}, {} bytes of machine code",
        tally.code_bytes
    );
    for stage in Stage::ALL {
        let count = |wave64: bool| tally.programs.get(&(stage, wave64)).copied().unwrap_or(0);
        if count(true) + count(false) > 0 {
            let _ = writeln!(
                out,
                "  {:<4} {} wave64, {} wave32",
                stage.name(),
                count(true),
                count(false)
            );
        }
    }
    let instructions: u64 = tally.encodings.values().sum();
    let _ = writeln!(
        out,
        "instructions {instructions}, {} with an unknown opcode",
        tally.unknown
    );
    for (encoding, count) in &tally.encodings {
        let _ = writeln!(out, "  {encoding:?} {count}");
    }
    let _ = writeln!(
        out,
        "dropped {} instructions that change no result",
        tally.dropped
    );
    let refused: u64 = tally.refused.values().sum();
    let _ = writeln!(
        out,
        "refused {refused} programs, by the first opcode refused"
    );
    for (name, count) in &tally.refused {
        let _ = writeln!(out, "  {name} {count}");
    }
    let invalid: u64 = tally.invalid.values().sum();
    let _ = writeln!(out, "invalid {invalid} programs");
    for (reason, count) in &tally.invalid {
        let _ = writeln!(out, "  {reason} {count}");
    }
    let _ = writeln!(
        out,
        "program form {} programs, {} blocks, {} values; {} panics",
        tally.built, tally.blocks, tally.values, tally.panics
    );
    for (reason, count) in &tally.front {
        let _ = writeln!(out, "  {reason} {count}");
    }
    let _ = writeln!(
        out,
        "lane saves and restores {} in the code, {} left; {} programs parked",
        tally.lanes, tally.lanes_left, tally.parked
    );
    let _ = writeln!(out, "not read {}", tally.failed);
    for failure in &tally.failures {
        let _ = writeln!(out, "  {failure}");
    }
    let _ = writeln!(out, "taken {seconds:.1} s");
    out
}
