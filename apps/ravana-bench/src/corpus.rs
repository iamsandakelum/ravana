//! `ravana-bench corpus <game folder>`: every shader container the game
//! ships, read through the translator's crate. The containers of the
//! shader archive are unpacked once each, their native programs found and
//! their machine code decoded on every core, and the totals printed: the
//! numbers `ravana shaders` gives for the same archive. Each program's
//! form is also rebuilt without early-outs and without skips, and the
//! structure builder's programs, kept in its library rather than the
//! archive, have their user-table loads replaced. Every program form is
//! seen from one lane too, its lane form timed and its store measured, and
//! its resources traced with that lane form, and its stage I/O raised.
//! The program a container is translated from has its console signatures
//! read as the PC program will declare them, and gets the front end's
//! verdict, its errors in the order the translation reports them; where
//! the front end takes it, it is lowered and validated, and its size
//! counted; the pipeline pack's graphics pipelines are then laid out from
//! their stages' translations, as the host lays out their root signatures,
//! and the mesh emissions counted by how each set its counts and how many
//! of their outputs they stored where made; the mesh programs past the
//! PC's 32 KiB are listed with the pixel programs the pack pairs them with,
//! each pair translated as the runtime takes it (`unread`). With `--exact
//! <folder>` the programs the exact forms work follows are listed there
//! too, the pipeline pack's mesh and pixel pairs read first.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use anyhow::{Context, Result};

use crate::exact::{self, Wanted};
use crate::lowering::{self, Lowered};
use crate::pipelines::Pipelines;
use crate::unread;
use ravana_programs::archive::{self, Record};
use ravana_programs::container::{Container, Tag};
use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::console_signature::{self, ConsoleElement};
use ravana_programs::front::{self, FrontError, forms, user_table};
use ravana_programs::isa::effects::{Unusable, effects};
use ravana_programs::isa::fields::fields;
use ravana_programs::isa::{self, Encoding};
use ravana_programs::lanes::form::LaneForm;
use ravana_programs::lower::meshes::MESH_TALLY;
use ravana_programs::native::{self, Stage};
use ravana_programs::picked;
use ravana_programs::stage_io::{self, Interpolation, Io};
use ravana_programs::trace::{self, Trace};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// The switch naming how many threads read the corpus, all of the
/// machine's where unset.
const WORKERS: &str = "RAVANA_BENCH_WORKERS";

/// The stages a container's program is translated from, the first of them
/// in the order its part lists them.
const TRANSLATED: [Stage; 4] = [Stage::Vs, Stage::Ps, Stage::Ms, Stage::Cs];

/// The console's ray-tracing structure builder, in the game's folder: its
/// compute programs keep their root parameters in user tables.
const BUILDER: &str = "XboxBvhBuilder.dll";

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
    /// Wave64 compute programs, the ones the emitter makes forms of.
    formed: u64,
    /// Of them, those with a form without early-outs.
    early_outs: u64,
    /// Programs with a form without skips, shallow and deep.
    without_skips: [u64; 2],
    /// Skips kept because a loop behind them would not end, shallow and
    /// deep.
    stalled: [u64; 2],
    /// Programs with a user table.
    tables: u64,
    /// User-table loads replaced by the parameters they load.
    table_loads: u64,
    /// Scalar loads left in programs with a user table.
    loads_left: u64,
    /// Programs the front end refused or found invalid, by its message's
    /// kind.
    front: BTreeMap<String, u64>,
    /// Program forms seen from one lane.
    lane_forms: u64,
    /// The nodes of their stores, in all.
    lane_nodes: u64,
    /// The most nodes one store held.
    lane_most: u64,
    /// The atoms of their stores, in all.
    lane_atoms: u64,
    /// Program forms with no lane form, by its error's kind.
    lane_errors: BTreeMap<String, u64>,
    /// The time the lane forms took, on every core together.
    lane_seconds: f64,
    /// Program forms traced.
    traced: u64,
    /// What their traces found, in all.
    found: Found,
    /// Program forms with no trace, by its error's kind.
    trace_errors: BTreeMap<String, u64>,
    /// The time the traces took, on every core together.
    trace_seconds: f64,
    /// Program forms whose stage I/O was raised.
    raised: u64,
    /// What their stage I/O holds, in all.
    held: Held,
    /// Program forms with no stage I/O, by its error's kind.
    io_errors: BTreeMap<String, u64>,
    /// The time raising the stage I/O took, on every core together.
    io_seconds: f64,
    /// Translated programs whose console signatures were read.
    signed: u64,
    /// Their inputs, outputs and primitives.
    signature_elements: [u64; 3],
    /// Those of them the console holds in 16 bits a channel.
    halves: u64,
    /// Primitive ids and cull flags dropped from the primitives.
    dropped_primitives: u64,
    /// Vertex outputs the console's validation data gives a mode other
    /// than the default.
    recorded: u64,
    /// Translated programs whose signatures were refused or malformed, by
    /// why.
    signature_errors: BTreeMap<String, u64>,
    /// Containers whose program the front end takes.
    taken: u64,
    /// What lowering those programs came to.
    lowered: Lowered,
    /// The others, by the kind of the error the translation reports first.
    turned: BTreeMap<String, u64>,
    /// Programs the front end panicked on.
    panics: u64,
    /// Programs that store and have the view heap among their parameters.
    heap_stores: u64,
    /// Of them, those that store through buffer views they pick from the
    /// heap, by stage.
    picked: BTreeMap<Stage, u64>,
    /// Records, containers and programs that could not be read.
    failed: u64,
    /// The first of them, and why.
    failures: Vec<String>,
    /// The place among the records of each container read, by the digest
    /// its `HASH` part holds.
    places: HashMap<[u8; 16], usize>,
}

impl Tally {
    /// Adds another worker's findings.
    fn merge(&mut self, other: Self) {
        self.containers += other.containers;
        self.heap_stores += other.heap_stores;
        for (stage, count) in other.picked {
            *self.picked.entry(stage).or_default() += count;
        }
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
        self.formed += other.formed;
        self.early_outs += other.early_outs;
        for mode in 0..2 {
            self.without_skips[mode] += other.without_skips[mode];
            self.stalled[mode] += other.stalled[mode];
        }
        self.tables += other.tables;
        self.table_loads += other.table_loads;
        self.loads_left += other.loads_left;
        self.panics += other.panics;
        for (reason, count) in other.front {
            *self.front.entry(reason).or_default() += count;
        }
        self.lane_forms += other.lane_forms;
        self.lane_nodes += other.lane_nodes;
        self.lane_most = self.lane_most.max(other.lane_most);
        self.lane_atoms += other.lane_atoms;
        self.lane_seconds += other.lane_seconds;
        for (reason, count) in other.lane_errors {
            *self.lane_errors.entry(reason).or_default() += count;
        }
        self.traced += other.traced;
        self.found.add(other.found);
        self.trace_seconds += other.trace_seconds;
        for (reason, count) in other.trace_errors {
            *self.trace_errors.entry(reason).or_default() += count;
        }
        self.raised += other.raised;
        self.held.add(other.held);
        self.io_seconds += other.io_seconds;
        for (reason, count) in other.io_errors {
            *self.io_errors.entry(reason).or_default() += count;
        }
        self.signed += other.signed;
        for (count, added) in self
            .signature_elements
            .iter_mut()
            .zip(other.signature_elements)
        {
            *count += added;
        }
        self.halves += other.halves;
        self.dropped_primitives += other.dropped_primitives;
        self.recorded += other.recorded;
        for (reason, count) in other.signature_errors {
            *self.signature_errors.entry(reason).or_default() += count;
        }
        self.taken += other.taken;
        self.lowered.merge(other.lowered);
        self.places.extend(other.places);
        for (reason, count) in other.turned {
            *self.turned.entry(reason).or_default() += count;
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

    /// Reads the console signatures of `container`'s translated program
    /// of `stage`.
    fn sign(&mut self, container: &Container<'_>, stage: Stage) {
        let kind = match stage {
            Stage::Vs => Kind::Vertex,
            Stage::Ps => Kind::Pixel,
            Stage::Ms => Kind::Mesh,
            Stage::Cs => Kind::Compute,
            _ => return,
        };
        let read = match console_signature::read(container, kind) {
            Ok(read) => read,
            Err(error) => {
                *self.signature_errors.entry(error.to_string()).or_default() += 1;
                return;
            }
        };
        self.signed += 1;
        let declared =
            console_signature::elements(container.part(Tag::PSG1)).map_or(0, |list| list.len());
        self.dropped_primitives += declared.saturating_sub(read.primitives.len()) as u64;
        let lists = [&read.inputs, &read.outputs, &read.primitives];
        for (count, list) in self.signature_elements.iter_mut().zip(lists) {
            *count += list.len() as u64;
        }
        self.halves += lists
            .into_iter()
            .flatten()
            .filter(|console| console.half)
            .count() as u64;
        if kind == Kind::Vertex {
            self.recorded += read
                .outputs
                .iter()
                .filter(|console| recorded(console))
                .count() as u64;
        }
    }

    /// Records the front end's verdict on a container's translated
    /// program: taken, or the kind of the error reported first.
    fn judge(&mut self, verdict: Result<(), String>) {
        match verdict {
            Ok(()) => self.taken += 1,
            Err(kind) => *self.turned.entry(kind).or_default() += 1,
        }
    }
}

/// What the traces of programs found.
#[derive(Debug, Default, Clone, Copy)]
struct Found {
    /// Accesses given an address.
    accesses: u64,
    /// Descriptors given a source.
    descriptors: u64,
    /// Table descriptors indexed by a root constant.
    views: u64,
    /// Loads whose descriptors VGPRs keep for each lane.
    lane_copied: u64,
    /// Compares proven to pick a waterfall pass's lanes.
    compares: u64,
    /// Loads at a first-lane offset proven to serve every lane.
    offset_loads: u64,
}

impl Found {
    /// What `trace` found.
    fn of(trace: &Trace) -> Self {
        Self {
            accesses: trace.accesses.len() as u64,
            descriptors: trace.descriptors.len() as u64,
            views: trace.views.len() as u64,
            lane_copied: trace.lane_copied.len() as u64,
            compares: trace.waterfall.compares.len() as u64,
            offset_loads: trace.waterfall.loads.len() as u64,
        }
    }

    /// Adds what other traces found.
    const fn add(&mut self, other: Self) {
        self.accesses += other.accesses;
        self.descriptors += other.descriptors;
        self.views += other.views;
        self.lane_copied += other.lane_copied;
        self.compares += other.compares;
        self.offset_loads += other.offset_loads;
    }
}

/// What the stage I/O of programs holds.
#[derive(Debug, Default, Clone, Copy)]
struct Held {
    /// Input values with a meaning.
    inputs: u64,
    /// Second halves the hardware interpolates.
    interpolated: u64,
    /// Reads of one vertex.
    vertices: u64,
    /// Halves evaluated from weights the program computes.
    weighted: u64,
    /// Exports.
    exports: u64,
}

impl Held {
    /// What `io` holds.
    fn of(io: &Io) -> Self {
        let count = |wanted: fn(&Interpolation) -> bool| {
            io.interpolations
                .values()
                .filter(|record| wanted(record))
                .count() as u64
        };
        Self {
            inputs: io.inputs.len() as u64,
            interpolated: count(|record| matches!(record, Interpolation::Interpolated { .. })),
            vertices: count(|record| matches!(record, Interpolation::Vertex { .. })),
            weighted: count(|record| matches!(record, Interpolation::Weighted { .. })),
            exports: io.exports.len() as u64,
        }
    }

    /// Adds what other programs' stage I/O holds.
    const fn add(&mut self, other: Self) {
        self.inputs += other.inputs;
        self.interpolated += other.interpolated;
        self.vertices += other.vertices;
        self.weighted += other.weighted;
        self.exports += other.exports;
    }
}

/// The threads the corpus is read and translated on: as many as
/// `RAVANA_BENCH_WORKERS` gives, else all of the machine's.
pub(crate) fn workers() -> usize {
    std::env::var(WORKERS)
        .ok()
        .and_then(|text| text.trim().parse::<usize>().ok())
        .filter(|&count| count > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, usize::from))
}

/// Reads the corpus of the game in `game_dir` and prints its totals, the
/// reference's cache in `reference` among them when one is named; with
/// `exact`, lists the programs the exact forms work follows in that
/// folder and prints their counts after; where `RAVANA_BENCH_DIGESTS`
/// names a file, writes each program's own digest there.
///
/// # Errors
///
/// Returns an error when the archive cannot be read, or the listing or
/// the digests written.
pub(crate) fn run(game_dir: &Path, reference: Option<&Path>, exact: Option<&Path>) -> Result<()> {
    let began = Instant::now();
    let path = game_dir.join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    let wanted = exact.map(|_| Wanted::of(&data));
    let pipelines = Pipelines::of(&data);
    let next = AtomicUsize::new(0);
    let seen = Mutex::new(HashSet::new());
    let workers = workers();
    let mut tally = Tally::default();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| scope.spawn(|| work(&records, (&next, &seen), wanted.as_ref())))
            .collect();
        for handle in handles {
            if let Ok(found) = handle.join() {
                tally.merge(found);
            }
        }
    });
    let builder = builder(game_dir);
    let mut out = report(
        &tally,
        &builder,
        records.len(),
        began.elapsed().as_secs_f64(),
        reference,
    );
    pipelines.report(&mut out, &tally.lowered.kept);
    mesh_report(&mut out);
    unread::report(
        &mut out,
        (&records, &tally.places),
        &tally.lowered.meshes,
        &pipelines,
    );
    if let (Some(folder), Some(wanted)) = (exact, &wanted) {
        exact::report(&mut out, folder, &tally.lowered.exact, wanted)?;
    }
    if let Some(file) = std::env::var_os(lowering::DIGESTS) {
        write_digests(Path::new(&file), &tally.lowered, &builder.lowered)?;
    }
    print!("{out}");
    Ok(())
}

/// The mesh emissions' row: how many set their counts each way, and how
/// many stored outputs where their values are made, with the channels
/// stored so of those that could be.
fn mesh_report(out: &mut String) {
    let (counts, early, [moved, movable]) = MESH_TALLY.read();
    let emissions: u64 = counts.iter().map(|&(_, count)| count).sum();
    let ways: Vec<String> = counts
        .iter()
        .map(|(name, count)| format!("{name} {count}"))
        .collect();
    let _ = writeln!(
        out,
        "mesh emissions {emissions}, by their counts: {}; {early} storing outputs where made, {moved} of {movable} channels",
        ways.join(", ")
    );
}

/// Writes to `file` each program's own digest by its short hash, with its
/// size in bytes and the rung of the ladder that gave it, a line each in
/// order of the short hashes: the corpus's programs, then the structure
/// builder's, each line naming which.
///
/// # Errors
///
/// Returns an error when the file cannot be written.
fn write_digests(file: &Path, corpus: &Lowered, builder: &Lowered) -> Result<()> {
    let mut text = String::new();
    for (side, lowered) in [("corpus", corpus), ("builder", builder)] {
        let mut digests = lowered.digests.clone();
        digests.sort();
        for (short, digest, size, rung) in digests {
            let _ = writeln!(text, "{side} {short} {digest} {size} {rung}");
        }
    }
    std::fs::write(file, text).with_context(|| format!("writing {}", file.display()))
}

/// The containers of the structure builder's library, read like the
/// archive's; none when the library is not there.
fn builder(game_dir: &Path) -> Tally {
    let mut tally = Tally::default();
    let Ok(library) = std::fs::read(game_dir.join(BUILDER)) else {
        return tally;
    };
    let mut from = 0;
    while let Some(start) = library.get(from..).and_then(|rest| {
        rest.windows(4)
            .position(|window| window == b"DXBC")
            .map(|found| from + found)
    }) {
        tally.containers += 1;
        if let Some(container) = library.get(start..) {
            examine(
                container,
                &format!("{BUILDER} at {start:#x}"),
                &mut tally,
                None,
            );
        }
        from = start + 4;
    }
    tally
}

/// Unpacks and decodes the records `next` hands out until none are left,
/// `seen` holding the containers met; `wanted` gives the pack's pairs
/// where the exact forms work is followed.
fn work(
    records: &[Record<'_>],
    (next, seen): (&AtomicUsize, &Mutex<HashSet<[u8; 32]>>),
    wanted: Option<&Wanted>,
) -> Tally {
    let mut tally = Tally::default();
    loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some(record) = records.get(at) else {
            break;
        };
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
        tally.places.insert(exact::digest(&container), at);
        examine(&container, &name, &mut tally, wanted);
    }
    tally
}

/// Finds and decodes the native programs of one container, and judges the
/// one it is translated from; `wanted` gives the pack's pairs where the
/// exact forms work is followed.
fn examine(data: &[u8], name: &str, tally: &mut Tally, wanted: Option<&Wanted>) {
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
    let translated = [Tag::DXIL, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag));
    let chosen = programs
        .iter()
        .position(|program| TRANSLATED.contains(&program.stage));
    let verdict = match (part, translated) {
        (_, None) => Some("invalid: no DXIL or ACCC part"),
        (Some(read), Some(taken)) if !std::ptr::eq(read, taken) => {
            Some("not judged: translated from another part")
        }
        _ if chosen.is_none() => Some("refused: no vertex, pixel, compute or mesh program"),
        _ => None,
    };
    if let Some(kind) = verdict {
        tally.judge(Err(kind.to_owned()));
    }
    if programs.is_empty() {
        tally.without_native += 1;
        return;
    }
    let judged = chosen.filter(|_| verdict.is_none());
    if let Some(program) = judged.and_then(|index| programs.get(index)) {
        tally.sign(&container, program.stage);
    }
    for (index, program) in programs.iter().enumerate() {
        *tally
            .programs
            .entry((program.stage, program.wave64))
            .or_default() += 1;
        if picked::has_view_heap(program) && picked::stores(program).any {
            tally.heap_stores += 1;
            if picked::stores_through_picked_views(program) {
                *tally.picked.entry(program.stage).or_default() += 1;
            }
        }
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
                let verdict = build(program, lanes, tally);
                if judged == Some(index) {
                    if verdict.is_ok() {
                        tally.lowered.lower(data, program, name, wanted);
                    }
                    tally.judge(verdict);
                }
            }
            Err(error) => {
                if judged == Some(index) {
                    tally.judge(Err(format!("invalid: {}", error.reason())));
                }
                tally.fail(&format!("{name} ({})", program.stage.name()), &error);
            }
        }
    }
}

/// What the forms of one program came to.
#[derive(Debug, Default)]
struct Forms {
    /// Whether it has a form without early-outs.
    early_outs: bool,
    /// Whether it has a form without skips, shallow and deep.
    without_skips: [bool; 2],
    /// The skips kept because a loop behind them would not end, shallow
    /// and deep.
    stalled: [usize; 2],
}

impl Forms {
    /// The forms of `program`.
    fn of(program: &front::ir::Program) -> Self {
        let mut made = Self {
            early_outs: forms::without_early_outs(program).is_some(),
            ..Self::default()
        };
        for (mode, deep) in [false, true].into_iter().enumerate() {
            let (form, stalled) = forms::without_skips(program, deep);
            made.without_skips[mode] = form.is_some();
            made.stalled[mode] = stalled.len();
        }
        made
    }
}

/// The kind of `error`, as the report counts it.
fn kind(error: &FrontError) -> String {
    match error {
        FrontError::Refusal { what, .. } => format!("refused: {what}"),
        FrontError::Isa { reason, .. } => format!("invalid: {reason}"),
    }
}

/// What a stage of one program came to, and the seconds it took.
type Timed<T> = (Result<T, FrontError>, f64);

/// The plain lane form of `built`, measured.
fn lanes(built: &front::ir::Program) -> Timed<LaneForm> {
    let began = Instant::now();
    let form = LaneForm::of(built, &BTreeSet::new(), &BTreeSet::new());
    (form, began.elapsed().as_secs_f64())
}

/// The trace of `built`, the program form of `program`, through the lane
/// form `lanes` when there is one, measured.
fn traced(
    built: &front::ir::Program,
    program: &native::Program,
    lanes: Option<&LaneForm>,
) -> Timed<Found> {
    let began = Instant::now();
    let found =
        trace::trace(built, &program.layout, program.stage, lanes).map(|trace| Found::of(&trace));
    (found, began.elapsed().as_secs_f64())
}

/// The stage I/O of `built`, the program form of `program`, measured.
fn raised(built: &front::ir::Program, program: &native::Program) -> Timed<Held> {
    let began = Instant::now();
    let held = stage_io::raise(built, program).map(|io| Held::of(&io));
    (held, began.elapsed().as_secs_f64())
}

/// Builds the program form of `program`, whose code holds `lanes` lane
/// saves and restores, replaces its user-table loads, makes its forms when
/// it is a wave64 compute program, its lane form, its trace and its stage
/// I/O, and adds what came of them to the tally. Returns the front end's
/// verdict: the kind of the error the translation reports first, the
/// trace's, then the stage I/O's, then the lane form's.
fn build(program: &native::Program, lanes: u64, tally: &mut Tally) -> Result<(), String> {
    let code = program.patched_code();
    let outcome = std::panic::catch_unwind(|| {
        front::build(&code, program.wave64, program.vgprs).map(|mut built| {
            let table = user_table::has_table(program)
                .then(|| user_table::replace_loads(&mut built, program));
            let made = (program.stage == Stage::Cs && program.wave64).then(|| Forms::of(&built));
            let (form, seconds) = self::lanes(&built);
            let traced = traced(&built, program, form.as_ref().ok());
            let raised = raised(&built, program);
            let seen = form.map(|form| (form.nodes(), form.atoms()));
            (built, table, made, (seen, seconds), traced, raised)
        })
    });
    match outcome {
        Ok(Ok((
            built,
            table,
            made,
            (seen, seconds),
            (traced, trace_seconds),
            (raised, io_seconds),
        ))) => {
            tally.built += 1;
            tally.lane_seconds += seconds;
            tally.trace_seconds += trace_seconds;
            tally.io_seconds += io_seconds;
            let verdict = match (&traced, &raised, &seen) {
                (Err(error), _, _) | (Ok(_), Err(error), _) | (Ok(_), Ok(_), Err(error)) => {
                    Err(kind(error))
                }
                (Ok(_), Ok(_), Ok(_)) => Ok(()),
            };
            match traced {
                Ok(found) => {
                    tally.traced += 1;
                    tally.found.add(found);
                }
                Err(error) => *tally.trace_errors.entry(kind(&error)).or_default() += 1,
            }
            match raised {
                Ok(held) => {
                    tally.raised += 1;
                    tally.held.add(held);
                }
                Err(error) => *tally.io_errors.entry(kind(&error)).or_default() += 1,
            }
            match seen {
                Ok((nodes, atoms)) => {
                    tally.lane_forms += 1;
                    tally.lane_nodes += nodes as u64;
                    tally.lane_most = tally.lane_most.max(nodes as u64);
                    tally.lane_atoms += atoms as u64;
                }
                Err(error) => *tally.lane_errors.entry(kind(&error)).or_default() += 1,
            }
            tally.blocks += built.blocks.len() as u64;
            tally.values += u64::from(built.values);
            let ops = || built.blocks.iter().flat_map(|block| &block.ops);
            let left = ops().filter(|op| LANE.contains(&op.machine.name())).count() as u64;
            tally.lanes += lanes;
            tally.lanes_left += left;
            tally.parked += u64::from(left < lanes);
            if let Some(made) = made {
                tally.formed += 1;
                tally.early_outs += u64::from(made.early_outs);
                for mode in 0..2 {
                    tally.without_skips[mode] += u64::from(made.without_skips[mode]);
                    tally.stalled[mode] += made.stalled[mode] as u64;
                }
            }
            if let Some(loads) = table {
                tally.tables += 1;
                tally.table_loads += loads as u64;
                tally.loads_left += ops()
                    .filter(|op| op.machine.name().starts_with("s_load_"))
                    .count() as u64;
            }
            verdict
        }
        Ok(Err(error)) => {
            let kind = kind(&error);
            *tally.front.entry(kind.clone()).or_default() += 1;
            Err(kind)
        }
        Err(_) => {
            tally.panics += 1;
            Err("panicked".to_owned())
        }
    }
}

/// The rows of the forms and user tables of `tally`'s programs.
fn forms_report(out: &mut String, tally: &Tally) {
    let _ = writeln!(
        out,
        "forms of {} wave64 compute programs: {} without early-outs, {} without skips, {} without skips deep; skips kept for a loop that would not end: {} shallow, {} deep",
        tally.formed,
        tally.early_outs,
        tally.without_skips[0],
        tally.without_skips[1],
        tally.stalled[0],
        tally.stalled[1]
    );
    let _ = writeln!(
        out,
        "user tables {} programs, {} loads replaced, {} scalar loads left",
        tally.tables, tally.table_loads, tally.loads_left
    );
}

/// The rows of the lane forms of `tally`'s programs.
fn lanes_report(out: &mut String, tally: &Tally) {
    let _ = writeln!(
        out,
        "lane forms {} programs, {} nodes ({} at most), {} atoms, {:.1} s on all cores",
        tally.lane_forms, tally.lane_nodes, tally.lane_most, tally.lane_atoms, tally.lane_seconds
    );
    for (reason, count) in &tally.lane_errors {
        let _ = writeln!(out, "  {reason} {count}");
    }
}

/// The rows of the traces of `tally`'s programs.
fn trace_report(out: &mut String, tally: &Tally) {
    let found = &tally.found;
    let _ = writeln!(
        out,
        "traces {} programs, {} accesses, {} descriptors, {} views, {} loads kept per lane, {} waterfall compares, {} first-lane offset loads, {:.1} s on all cores",
        tally.traced,
        found.accesses,
        found.descriptors,
        found.views,
        found.lane_copied,
        found.compares,
        found.offset_loads,
        tally.trace_seconds
    );
    for (reason, count) in &tally.trace_errors {
        let _ = writeln!(out, "  {reason} {count}");
    }
    let picked: u64 = tally.picked.values().sum();
    let stages: Vec<String> = tally
        .picked
        .iter()
        .map(|(stage, count)| format!("{} {count}", stage.name()))
        .collect();
    let _ = writeln!(
        out,
        "picked writes: {} programs store with the view heap among their parameters, {picked} of them through buffer views they pick from it ({})",
        tally.heap_stores,
        stages.join(", ")
    );
}

/// The rows of the stage I/O of `tally`'s programs.
fn io_report(out: &mut String, tally: &Tally) {
    let held = &tally.held;
    let _ = writeln!(
        out,
        "stage I/O {} programs, {} inputs with a meaning, {} interpolated pairs, {} vertex reads, {} weighted halves, {} exports, {:.1} s on all cores",
        tally.raised,
        held.inputs,
        held.interpolated,
        held.vertices,
        held.weighted,
        held.exports,
        tally.io_seconds
    );
    for (reason, count) in &tally.io_errors {
        let _ = writeln!(out, "  {reason} {count}");
    }
}

/// Whether the console's validation data gave the vertex output
/// `console` a mode other than its default.
fn recorded(console: &ConsoleElement) -> bool {
    let element = &console.element;
    element.interpolation
        != console_signature::default_interpolation(element.semantic, element.component)
}

/// The rows of the console signatures of `tally`'s translated programs.
fn signature_report(out: &mut String, tally: &Tally) {
    let [inputs, outputs, primitives] = tally.signature_elements;
    let _ = writeln!(
        out,
        "console signatures {} programs, {inputs} inputs, {outputs} outputs, {primitives} primitives ({} ids and cull flags dropped), {} in 16 bits, {} vertex outputs given another mode",
        tally.signed, tally.dropped_primitives, tally.halves, tally.recorded
    );
    for (reason, count) in &tally.signature_errors {
        let _ = writeln!(out, "  {reason} {count}");
    }
}

/// The rows of the front end's verdicts on `tally`'s containers.
fn verdict_report(out: &mut String, tally: &Tally) {
    let turned: u64 = tally.turned.values().sum();
    let _ = writeln!(
        out,
        "front end takes {} containers, turns away {turned}",
        tally.taken
    );
    for (reason, count) in &tally.turned {
        let _ = writeln!(out, "  {reason} {count}");
    }
}

/// The totals as text, one row each: the archive's, with the reference's
/// cache in `reference` when one is named, then the structure builder's
/// library's.
fn report(
    tally: &Tally,
    builder: &Tally,
    records: usize,
    seconds: f64,
    reference: Option<&Path>,
) -> String {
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
    forms_report(&mut out, tally);
    lanes_report(&mut out, tally);
    trace_report(&mut out, tally);
    io_report(&mut out, tally);
    signature_report(&mut out, tally);
    verdict_report(&mut out, tally);
    lowering::report(&mut out, &tally.lowered, reference);
    let _ = writeln!(out, "not read {}", tally.failed);
    for failure in &tally.failures {
        let _ = writeln!(out, "  {failure}");
    }
    let built: u64 = builder.programs.values().sum();
    let _ = writeln!(
        out,
        "structure builder {} containers, {built} programs, {} in the program form; {} panics, {} not read",
        builder.containers, builder.built, builder.panics, builder.failed
    );
    forms_report(&mut out, builder);
    lanes_report(&mut out, builder);
    trace_report(&mut out, builder);
    io_report(&mut out, builder);
    verdict_report(&mut out, builder);
    lowering::report(&mut out, &builder.lowered, None);
    for (reason, count) in &builder.front {
        let _ = writeln!(out, "  {reason} {count}");
    }
    let _ = writeln!(out, "taken {seconds:.1} s");
    out
}
