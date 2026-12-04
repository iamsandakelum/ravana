//! `ravana shaders`: reads every shader program the game ships, decodes
//! its machine code and translates each container with the fresh
//! translator, keeping the translations in the cache, under a live panel;
//! then prints the census as a sheet. With `--check` (`--build`) it builds
//! a pipeline of every translated program on this PC's card, see
//! [`check`]; with `--show` it prints the code of the shaders asked for,
//! see [`show`](mod@show). The game's archive is only read.

mod check;
mod show;

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ravana_core::Config;
use ravana_core::panel::{self, Mark, Piece, Surface, Tone};
use ravana_core::progress::{self, Ending, Progress, Spec, Unit, bytes, duration, grouped};
use ravana_core::sheet::{Row, Sheet};
use ravana_programs::emit::translate::HostProgram;
use ravana_shader::archive::{self, Record};
use ravana_shader::container::{Container, Tag};
use ravana_shader::isa::{self, Encoding};
use ravana_shader::kept;
use ravana_shader::native::{self, Program, Stage};
use ravana_sys::console::Stream;

pub(crate) use self::show::show;
use crate::translation::Translator;

/// The archive holding the game's shaders.
const ARCHIVE: &str = "shaders.rpf";

/// How much is read at a time.
const READ_CHUNK: u64 = 8 << 20;

/// What the census's title says it is.
const WORDS: &str = "shader census";

/// What the census's footer says of `--show`.
const HINT: &str = "--show NAME prints one program";

/// The stage reading the archive whole.
const READING: Spec = Spec {
    name: "reading",
    unit: Unit::Bytes,
    did: "read",
    waits: "waiting",
};

/// The stage finding the archive's records.
const FINDING: Spec = Spec {
    name: "finding",
    unit: Unit::Items,
    did: "records",
    waits: "after the archive is read",
};

/// The census's stages, as its live panel shows them.
const STAGES: [Spec; 5] = [
    READING,
    FINDING,
    Spec {
        name: "unpacking",
        unit: Unit::Items,
        did: "",
        waits: "after the records are found",
    },
    Spec {
        name: "decoding",
        unit: Unit::Items,
        did: "decoded",
        waits: "as containers unpack",
    },
    Spec {
        name: "translating",
        unit: Unit::Items,
        did: "translated",
        waits: "as programs decode",
    },
];

/// The stack each worker gets: translation recurses through the blocks.
const WORKER_STACK: usize = 64 << 20;

/// How many unknown opcodes, unread records and reasons of the pipeline
/// check the sheets list; twice as many reasons for refusals.
const LISTED: usize = 12;

/// What the census found, per worker and then in all.
#[derive(Debug, Default)]
struct Tally {
    /// Containers unpacked once.
    containers: u64,
    /// Records repeating a container already seen.
    repeats: u64,
    /// The unpacked size of the unique containers.
    container_bytes: u64,
    /// Unique containers carrying no native program.
    without_native: u64,
    /// Native programs by stage and whether they run 64 lanes to a wave.
    programs: BTreeMap<(Stage, bool), u64>,
    /// Bytes of machine code.
    code_bytes: u64,
    /// Instructions decoded, by encoding.
    encodings: BTreeMap<Encoding, u64>,
    /// Opcodes no table has, with how often they occur and a shader
    /// holding one.
    unknown: BTreeMap<(Encoding, u16), (u64, String)>,
    /// The first records or programs that could not be read, and why.
    failures: Vec<(String, String)>,
    /// How many could not be read.
    failed: u64,
    /// Containers translated.
    translated: u64,
    /// The bytes of their PC containers.
    translated_bytes: u64,
    /// Why containers were not translated, how often, and one of them.
    refusals: BTreeMap<String, (u64, String)>,
    /// Translations an earlier census or run kept, found in the cache.
    cached: u64,
    /// The translated programs kept for checking, by name.
    kept: Vec<(String, HostProgram)>,
}

impl Tally {
    /// Records that `what` could not be read because of `why`.
    fn fail(&mut self, what: &str, why: &impl ToString) {
        self.failed += 1;
        if self.failures.len() < LISTED {
            self.failures.push((what.to_owned(), why.to_string()));
        }
    }

    /// Adds another worker's findings.
    fn merge(&mut self, other: Self) {
        self.containers += other.containers;
        self.repeats += other.repeats;
        self.container_bytes += other.container_bytes;
        self.without_native += other.without_native;
        self.code_bytes += other.code_bytes;
        self.failed += other.failed;
        for (key, count) in other.programs {
            *self.programs.entry(key).or_default() += count;
        }
        for (encoding, count) in other.encodings {
            *self.encodings.entry(encoding).or_default() += count;
        }
        for (key, (count, example)) in other.unknown {
            self.unknown.entry(key).or_insert((0, example)).0 += count;
        }
        let room = LISTED.saturating_sub(self.failures.len());
        self.failures.extend(other.failures.into_iter().take(room));
        self.translated += other.translated;
        self.translated_bytes += other.translated_bytes;
        for (reason, (count, example)) in other.refusals {
            self.refusals.entry(reason).or_insert((0, example)).0 += count;
        }
        self.cached += other.cached;
        self.kept.extend(other.kept);
    }

    /// The containers the translator refused.
    fn refused(&self) -> u64 {
        self.refusals.values().map(|(count, _)| count).sum()
    }
}

/// The game's shader archive.
///
/// # Errors
///
/// Returns an error when no folder holding the game was named or found.
fn archive_path(config: &Config) -> Result<PathBuf> {
    Ok(crate::locate::game_dir(config)?.join(ARCHIVE))
}

/// What a view of the archive works on, `size` bytes of it, as its title
/// says on the right.
fn context(size: u64) -> String {
    format!("{ARCHIVE} · {}", bytes(size))
}

/// Reads `path` whole, showing its progress on `stage`.
///
/// # Errors
///
/// Returns an error when the file cannot be read.
fn read(path: &Path, stage: &progress::Stage) -> Result<Vec<u8>> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let size = file
        .metadata()
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    stage.begin(size);
    let mut data = Vec::with_capacity(usize::try_from(size)?);
    loop {
        let read = (&mut file)
            .take(READ_CHUNK)
            .read_to_end(&mut data)
            .with_context(|| format!("reading {}", path.display()))?;
        if read == 0 {
            break;
        }
        stage.reach(data.len() as u64);
    }
    stage.finish();
    Ok(data)
}

/// Every record in `data`, counted on `stage` as they are found.
fn find<'a>(data: &'a [u8], stage: &progress::Stage) -> Vec<Record<'a>> {
    stage.begin(0);
    stage.open();
    let mut found = Vec::new();
    for record in archive::records(data) {
        found.push(record);
        if found.len() % 256 == 0 {
            stage.reach(found.len() as u64);
        }
    }
    stage.reach(found.len() as u64);
    stage.finish();
    found
}

/// `result`, with `stage` marked failed when it is an error.
fn failing<T>(stage: &progress::Stage, result: Result<T>) -> Result<T> {
    result.inspect_err(|_| stage.fail())
}

/// Leaves a blank line on standard output between two views printed one
/// after the other.
///
/// # Errors
///
/// Returns the error of writing to standard output.
fn gap() -> std::io::Result<()> {
    std::io::stdout().lock().write_all(b"\n")
}

/// Ends `progress` for the sheet that follows on standard output: its
/// frame is erased when the sheet takes its place on the same console, and
/// stays when the sheet goes elsewhere, to a file or a pipe, or comes as
/// lines because `plain` asks for them.
fn give_way(progress: Progress, plain: bool) {
    if matches!(
        crate::terminal::surface(Stream::Output, plain),
        Surface::Console { .. }
    ) {
        progress.clear();
    } else {
        let _ = progress.finish();
    }
}

/// Ends `progress`, stopped by `error`: on a console, `surface`, its last
/// frame stays, with a stopped row and the error counted in place of its
/// lines, saying that a key closes the window when Ravana has its console
/// to itself, and the error comes back shown, so that nothing more is said
/// of it; without one, the error comes back as it is, for the line scripts
/// read.
fn stopped(progress: Progress, error: anyhow::Error, surface: Surface) -> anyhow::Error {
    if !matches!(surface, Surface::Console { .. }) {
        return error;
    }
    progress.error(1);
    let text = panel::clean(&format!("{error:#}").replace('\n', " "));
    let ending = Ending::new(vec![Row::status(
        Mark::Failed,
        "stopped",
        vec![plain(text)],
    )]);
    let ending = if ravana_sys::launch::own_console() {
        ending.hint(crate::stopped::KEY)
    } else {
        ending
    };
    let _ = progress.end(ending);
    crate::stopped::Shown(error).into()
}

/// A record's name for reports: its own, or where it is.
fn label(record: &Record<'_>) -> String {
    record.name.map_or_else(
        || format!("record at {:#x}", record.offset),
        ToOwned::to_owned,
    )
}

/// Unpacks, decodes and translates the records `next` hands out until
/// none are left, counting them on `progress`'s stages.
fn work(
    records: &[Record<'_>],
    next: &AtomicUsize,
    seen: &Mutex<HashSet<[u8; 32]>>,
    progress: &Progress,
    (translator, keep): (&Translator, bool),
) -> Tally {
    let unpacking = progress.stage(2);
    let decoding = progress.stage(3);
    let translating = progress.stage(4);
    let mut tally = Tally::default();
    let mut kept = Vec::new();
    while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
        let name = label(record);
        unpacking.show(&name);
        let container = record.unpack();
        unpacking.advance(1);
        let container = match container {
            Ok(container) => container,
            Err(error) => {
                tally.fail(&name, &error);
                progress.warn(1);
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
        tally.container_bytes += container.len() as u64;
        let warnings = examine(
            &container,
            &name,
            &mut tally,
            (&decoding, &translating),
            (translator, keep.then_some(&mut kept)),
        );
        progress.warn(warnings);
    }
    tally.kept = kept;
    tally
}

/// Decodes the native programs of one container and translates it with
/// `translator`, keeping the translation in `kept` when given; the
/// warnings it gives.
fn examine(
    data: &[u8],
    name: &str,
    tally: &mut Tally,
    (decoding, translating): (&progress::Stage, &progress::Stage),
    (translator, kept): (&Translator, Option<&mut Vec<(String, HostProgram)>>),
) -> u64 {
    let container = match Container::parse(data) {
        Ok(container) => container,
        Err(error) => {
            tally.fail(name, &error);
            return 1;
        }
    };
    let part = [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag));
    let programs = match part.map(native::programs).transpose() {
        Ok(programs) => programs.unwrap_or_default(),
        Err(error) => {
            tally.fail(name, &error);
            return 1;
        }
    };
    if programs.is_empty() {
        tally.without_native += 1;
        return 0;
    }
    let mut warnings = 0;
    for program in &programs {
        warnings += decode(program, name, tally);
        decoding.advance(1);
    }
    translating.show(name);
    let (translated, kept_before) = translator.translate(data);
    tally.cached += u64::from(kept_before);
    match translated {
        Ok(program) => {
            tally.translated += 1;
            tally.translated_bytes += program.finished.container.len() as u64;
            if let Some(kept) = kept {
                kept.push((name.to_owned(), program));
            }
        }
        Err(reason) => {
            tally
                .refusals
                .entry(reason)
                .or_insert_with(|| (0, name.to_owned()))
                .0 += 1;
        }
    }
    translating.advance(1);
    warnings
}

/// Decodes one program into the tally; one warning when it does not decode
/// or holds an unknown opcode.
fn decode(program: &Program, name: &str, tally: &mut Tally) -> u64 {
    *tally
        .programs
        .entry((program.stage, program.wave64))
        .or_default() += 1;
    tally.code_bytes += program.code.len() as u64;
    let instructions = match isa::decode(&program.patched_code()) {
        Ok(instructions) => instructions,
        Err(error) => {
            tally.fail(&format!("{name} ({})", stage_words(program.stage)), &error);
            return 1;
        }
    };
    let mut unknown = false;
    for instruction in &instructions {
        *tally.encodings.entry(instruction.encoding).or_default() += 1;
        if instruction.op().is_none() {
            unknown = true;
            tally
                .unknown
                .entry((instruction.encoding, instruction.opcode))
                .or_insert_with(|| (0, name.to_owned()))
                .0 += 1;
        }
    }
    u64::from(unknown)
}

/// `part` of `whole` in percent with one decimal.
fn share(part: u64, whole: u64) -> String {
    let tenths = part * 1000 / whole.max(1);
    format!("{}.{}%", tenths / 10, tenths % 10)
}

/// Reads, decodes and translates every shader the game ships under a live
/// panel, lines when `plain` asks for them, and prints the census as a
/// sheet in its place; with `check`, then builds a pipeline of every
/// translated program and prints the check's sheet.
///
/// # Errors
///
/// Returns an error when no game folder is configured, the archive cannot
/// be read, no Direct3D 12 device can be made for the check, or a sheet
/// cannot be printed.
pub(crate) fn census(config: &Config, check: bool, plain: bool) -> Result<()> {
    let surface = crate::terminal::live(plain);
    let (counted, gpu) = count(config, check, surface, plain)?;
    crate::terminal::print(&census_sheet(&counted), Stream::Output, plain)?;
    if check {
        let gpu = gpu.context("creating a Direct3D 12 device")?;
        gap()?;
        check::check(&gpu, &counted.tally.kept, surface, plain)?;
    }
    Ok(())
}

/// What the census counted: its tally, how many records the archive holds
/// and how large it is, how long the count took and on how many threads.
#[derive(Debug, Default)]
struct Counted {
    /// What it found.
    tally: Tally,
    /// The records in the archive.
    records: usize,
    /// The archive's size, in bytes.
    size: u64,
    /// How long it took.
    taken: Duration,
    /// The threads it ran on.
    threads: usize,
}

/// Reads, decodes and translates every shader the game ships, keeping the
/// translations when `keep` asks, under a live panel on `surface` that
/// gives way to the sheet printed after it, as lines when `plain` asks for
/// them; what was counted, and a device on this PC's card when one could
/// be made.
///
/// # Errors
///
/// Returns an error when no game folder is configured or the archive
/// cannot be read; on a console the panel stays, showing the error.
fn count(
    config: &Config,
    keep: bool,
    surface: Surface,
    plain: bool,
) -> Result<(Counted, Option<ravana_d3d::Gpu>)> {
    let path = archive_path(config)?;
    let size = std::fs::metadata(&path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    let began = Instant::now();
    let progress = Progress::start(WORDS, &context(size), Vec::new(), &STAGES, 0, surface);
    let data = match failing(&progress.stage(0), read(&path, &progress.stage(0))) {
        Ok(data) => data,
        Err(error) => return Err(stopped(progress, error, surface)),
    };
    let records = find(&data, &progress.stage(1));
    let gpu = ravana_d3d::Gpu::new().ok();
    let translator = Translator::open(&config.cache_dir(), gpu.as_ref());
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    let (unpacking, decoding, translating) =
        (progress.stage(2), progress.stage(3), progress.stage(4));
    unpacking.begin(records.len() as u64);
    for stage in [&decoding, &translating] {
        stage.begin(0);
        stage.open();
    }
    let next = AtomicUsize::new(0);
    let seen = Mutex::new(HashSet::with_capacity(records.len()));
    let tally = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(WORKER_STACK)
                    .spawn_scoped(scope, || {
                        work(&records, &next, &seen, &progress, (&translator, keep))
                    })
                    .ok()
            })
            .collect();
        let mut tally = Tally::default();
        for worker in workers {
            if let Ok(found) = worker.join() {
                tally.merge(found);
            }
        }
        tally
    });
    unpacking.finish();
    decoding.finish();
    translating.reach(tally.translated);
    match tally.refused() {
        0 => translating.finish(),
        refused => translating.short(&format!("{} refused", grouped(refused))),
    }
    give_way(progress, plain);
    let counted = Counted {
        tally,
        records: records.len(),
        size,
        taken: began.elapsed(),
        threads,
    };
    Ok((counted, gpu))
}

/// The census `counted` as a sheet: the archive, its size and records,
/// and the time taken on how many threads in the header; what was
/// unpacked, decoded, read and translated; the programs of each stage and
/// the encodings most used; then why containers were refused, the opcodes
/// no table has and what could not be read, each the commonest first.
fn census_sheet(counted: &Counted) -> Sheet {
    let Counted {
        tally,
        records,
        size,
        taken,
        threads,
    } = counted;
    let (size, taken) = (*size, *taken);
    let records = *records as u64;
    let threads = *threads as u64;
    let mut footer = vec![plain(format!(
        "{} on {}",
        duration(taken),
        panel::counted(threads, "thread", "threads")
    ))];
    let refused = tally.refused();
    let unknown = tally.unknown.len() as u64;
    for (count, words) in [
        (refused, format!("{} refused", grouped(refused))),
        (
            unknown,
            panel::counted(unknown, "unknown opcode", "unknown opcodes"),
        ),
        (tally.failed, format!("{} not read", grouped(tally.failed))),
    ] {
        if count > 0 {
            footer.push((Tone::Warning, format!(" · {words}")));
        }
    }
    Sheet::new(WORDS)
        .context(&context(size))
        .label(
            "archive",
            vec![
                plain(ARCHIVE),
                dot(),
                plain(bytes(size)),
                dot(),
                plain(grouped(records)),
                quiet(format!(" {}", noun(records, "record", "records"))),
            ],
        )
        .label(
            "time",
            vec![
                plain(duration(taken)),
                quiet(" on "),
                plain(grouped(threads)),
                quiet(format!(" {}", noun(threads, "thread", "threads"))),
            ],
        )
        .block(totals(tally))
        .block(stage_rows(tally))
        .block(refusal_rows(tally))
        .block(unknown_rows(tally))
        .block(unread_rows(tally))
        .footer(footer, HINT)
}

/// What the census unpacked, decoded, read and translated, a row each,
/// marked with a warning where something was left out.
fn totals(tally: &Tally) -> Vec<Row> {
    let programs: u64 = tally.programs.values().sum();
    let wave64: u64 = tally
        .programs
        .iter()
        .filter(|((_, wave64), _)| *wave64)
        .map(|(_, count)| count)
        .sum();
    let instructions: u64 = tally.encodings.values().sum();
    let unknown: u64 = tally.unknown.values().map(|(count, _)| count).sum();
    let refused = tally.refused();
    let read = if tally.failed == 0 {
        vec![plain("every"), quiet(" record")]
    } else {
        vec![plain(grouped(tally.failed)), quiet(" not read")]
    };
    vec![
        Row::status(
            Mark::Done,
            "containers",
            vec![
                plain(grouped(tally.containers)),
                quiet(" unique · "),
                plain(grouped(tally.repeats)),
                quiet(" repeated · "),
                plain(bytes(tally.container_bytes)),
                quiet(" unpacked"),
            ],
        ),
        Row::status(
            Mark::Done,
            "programs",
            vec![
                plain(grouped(programs)),
                quiet(" native · "),
                plain(share(wave64, programs)),
                quiet(" wave64 · "),
                plain(bytes(tally.code_bytes)),
                quiet(" of machine code"),
            ],
        ),
        Row::status(
            warned(unknown),
            "decoded",
            vec![
                plain(grouped(instructions)),
                quiet(" instructions · "),
                plain(none_or(unknown)),
                quiet(" of unknown opcodes"),
            ],
        ),
        Row::status(
            warned(tally.failed),
            "read",
            [
                read,
                vec![
                    dot(),
                    plain(none_or(tally.without_native)),
                    quiet(" without native code"),
                ],
            ]
            .concat(),
        ),
        Row::status(
            warned(refused),
            "translated",
            vec![
                plain(format!(
                    "{} of {}",
                    grouped(tally.translated),
                    grouped(tally.translated + refused)
                )),
                quiet(" containers · "),
                plain(bytes(tally.translated_bytes)),
                quiet(" of PC programs"),
            ],
        ),
    ]
}

/// The programs of each stage the archive has, a row each, then the
/// encodings most used.
fn stage_rows(tally: &Tally) -> Vec<Row> {
    let mut rows: Vec<Row> = Stage::ALL
        .into_iter()
        .filter_map(|stage| {
            let count = |wave64: bool| tally.programs.get(&(stage, wave64)).copied().unwrap_or(0);
            let (wide, narrow) = (count(true), count(false));
            (wide + narrow > 0).then(|| {
                Row::status(
                    Mark::Info,
                    stage_words(stage),
                    vec![
                        plain(grouped(wide)),
                        quiet(" wave64 · "),
                        plain(grouped(narrow)),
                        quiet(" wave32"),
                    ],
                )
            })
        })
        .collect();
    if !tally.encodings.is_empty() {
        rows.push(Row::status(Mark::Info, "mix", mix(tally)));
    }
    rows
}

/// The most common encodings and their shares of all instructions.
fn mix(tally: &Tally) -> Vec<Piece> {
    let instructions: u64 = tally.encodings.values().sum();
    let mut mix: Vec<(Encoding, u64)> = tally
        .encodings
        .iter()
        .map(|(&encoding, &count)| (encoding, count))
        .collect();
    mix.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let mut pieces = Vec::new();
    for (index, (encoding, count)) in mix.iter().take(6).enumerate() {
        if index > 0 {
            pieces.push(dot());
        }
        pieces.push(plain(format!(
            "{} {}",
            encoding.name(),
            share(*count, instructions)
        )));
    }
    pieces
}

/// The containers the translator refused, by reason: how many for how
/// many reasons, then the commonest reasons, each with how often and an
/// example, and how many reasons more.
fn refusal_rows(tally: &Tally) -> Vec<Row> {
    let refused = tally.refused();
    if refused == 0 {
        return Vec::new();
    }
    let reasons = tally.refusals.len() as u64;
    let head = Row::status(
        Mark::Warning,
        "refused",
        vec![
            plain(grouped(refused)),
            quiet(format!(
                " {} not translated yet, for ",
                noun(refused, "container", "containers")
            )),
            plain(grouped(reasons)),
            quiet(format!(
                " {}; the commonest first",
                noun(reasons, "reason", "reasons")
            )),
        ],
    );
    let counts = tally
        .refusals
        .iter()
        .map(|(reason, (count, example))| (*count, reason.clone(), example.clone()))
        .collect();
    problems(
        head,
        counts,
        LISTED * 2,
        "more reasons, fewer containers each",
    )
}

/// The opcodes no table has: how many, then the commonest, each with how
/// many instructions hold it and an example, and how many more.
fn unknown_rows(tally: &Tally) -> Vec<Row> {
    let kinds = tally.unknown.len() as u64;
    if kinds == 0 {
        return Vec::new();
    }
    let head = Row::status(
        Mark::Warning,
        "unknown",
        vec![
            plain(grouped(kinds)),
            quiet(format!(
                " {} no table has; the commonest first",
                noun(kinds, "opcode", "opcodes")
            )),
        ],
    );
    let counts = tally
        .unknown
        .iter()
        .map(|((encoding, opcode), (count, example))| {
            (
                *count,
                format!("{} opcode {opcode:#x}", encoding.name()),
                example.clone(),
            )
        })
        .collect();
    problems(
        head,
        counts,
        LISTED,
        "more opcodes, fewer instructions each",
    )
}

/// What could not be read: how many, then the first of them, each with
/// why.
fn unread_rows(tally: &Tally) -> Vec<Row> {
    if tally.failed == 0 {
        return Vec::new();
    }
    let mut text = vec![
        plain(grouped(tally.failed)),
        quiet(format!(
            " {} could not be read",
            noun(tally.failed, "record or program", "records or programs")
        )),
    ];
    let listed = tally.failures.len() as u64;
    if listed < tally.failed {
        text.push(quiet(format!("; the first {}", grouped(listed))));
    }
    let mut rows = vec![Row::status(Mark::Warning, "not read", text)];
    rows.extend(tally.failures.iter().map(|(what, why)| {
        Row::item(
            Mark::Warning,
            &panel::clean(&format!("{what}: {why}").replace('\n', " ")),
            "",
        )
    }));
    rows
}

/// A block of problems: `head`, naming them, then a row for each of the
/// `listed` commonest of `counts`, how often in its field, what it is,
/// and an example quietly under it, and a row counting the others, `rest`
/// saying what they are.
fn problems(
    head: Row,
    mut counts: Vec<(u64, String, String)>,
    listed: usize,
    rest: &str,
) -> Vec<Row> {
    counts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let more = counts.len().saturating_sub(listed);
    let mut rows = vec![head];
    rows.extend(
        counts
            .into_iter()
            .take(listed)
            .map(|(count, what, example)| {
                Row::timed(
                    Mark::Warning,
                    &grouped(count),
                    &panel::clean(&what.replace('\n', " ")),
                    "",
                )
                .more(vec![vec![quiet(panel::clean(&example))]])
            }),
    );
    if more > 0 {
        rows.push(Row::timed(Mark::Info, &grouped(more as u64), rest, ""));
    }
    rows
}

/// The warning mark when `count` things went amiss, else the done one.
const fn warned(count: u64) -> Mark {
    if count == 0 {
        Mark::Done
    } else {
        Mark::Warning
    }
}

/// `count` grouped, or none.
fn none_or(count: u64) -> String {
    if count == 0 {
        String::from("none")
    } else {
        grouped(count)
    }
}

/// `one` or `many`, as `count` agrees with it.
const fn noun<'a>(count: u64, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

/// What `stage` is, in words.
const fn stage_words(stage: Stage) -> &'static str {
    match stage {
        Stage::Ls => "local",
        Stage::Hs => "hull",
        Stage::Es => "export",
        Stage::Gs => "geometry",
        Stage::Vs => "vertex",
        Stage::Ps => "pixel",
        Stage::Ms => "mesh",
        Stage::Cs => "compute",
    }
}

/// A time as the reports give it, to the nearest of what it shows: the
/// whole millisecond under a second, the tenth of a second under ten
/// seconds and the second from there: 50 ms, 119 ms, 1.9 s, 33 s, 3:07.
fn time(value: Duration) -> String {
    shown_time(value, |amount, step| (amount + step / 2) / step * step)
}

/// A time as [`time`] gives it, rounded up rather than to the nearest, so
/// that what is said to be under it is: 1.9 s for 1.81 s.
fn time_up(value: Duration) -> String {
    shown_time(value, |amount, step| amount.div_ceil(step) * step)
}

/// `value` in whole milliseconds under a second, else as people read a
/// time, each figure rounded to a whole number of its step by `round`.
fn shown_time(value: Duration, round: fn(u128, u128) -> u128) -> String {
    let millis = round(value.as_micros(), 1_000) / 1_000;
    if millis < 1_000 {
        return format!("{millis} ms");
    }
    let step = if millis < 10_000 { 100 } else { 1_000 };
    duration(Duration::from_millis(
        u64::try_from(round(millis, step)).unwrap_or(u64::MAX),
    ))
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// `text`, quiet.
fn quiet(text: impl Into<String>) -> Piece {
    (Tone::Quiet, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    quiet(" · ")
}

/// `text`, facts joined by dots, as pieces: the facts plain, the dots
/// quiet.
fn dotted(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (index, fact) in text.split(" · ").enumerate() {
        if index > 0 {
            pieces.push(dot());
        }
        pieces.push(plain(fact));
    }
    pieces
}

/// The file among the kept programs saying every program of the archive
/// is kept, and how many records hold them.
const ALL_KEPT: &str = "all-kept.txt";

/// What translating the archive's programs ahead of play did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ahead {
    /// Programs translated now.
    pub(crate) made: u64,
    /// Programs kept before.
    pub(crate) kept: u64,
    /// Programs the translator does not take, now or before.
    pub(crate) refused: u64,
}

/// Translates every program of the archive at `archive` that is not kept
/// under `cache` yet, on every core, and keeps it where the runtime reads
/// it, counting its containers on `stage`. Once every program is kept, a
/// mark says so with the count of containers, and later calls only read
/// it and show that count kept.
///
/// # Errors
///
/// Returns an error when the archive cannot be read or the mark written.
pub(crate) fn keep_all(archive: &Path, cache: &Path, stage: &progress::Stage) -> Result<Ahead> {
    let mark = cache.join(kept::SHADERS).join(ALL_KEPT);
    if mark.is_file() {
        let count = std::fs::read_to_string(&mark)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        stage.kept(count);
        return Ok(Ahead::default());
    }
    let data = std::fs::read(archive).with_context(|| format!("reading {}", archive.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    stage.begin(records.len() as u64);
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    let ahead = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(WORKER_STACK)
                    .spawn_scoped(scope, || keep_some(&records, &next, cache, stage))
                    .ok()
            })
            .collect();
        workers
            .into_iter()
            .filter_map(|worker| worker.join().ok())
            .fold(Ahead::default(), |all, one| Ahead {
                made: all.made + one.made,
                kept: all.kept + one.kept,
                refused: all.refused + one.refused,
            })
    });
    stage.finish();
    std::fs::create_dir_all(cache.join(kept::SHADERS))
        .and_then(|()| std::fs::write(&mark, format!("{}\n", records.len())))
        .with_context(|| format!("writing {}", mark.display()))?;
    Ok(ahead)
}

/// The mark among the new runtime's kept translations saying every
/// container of the archive is kept, with their count.
const ALL_KEPT_FRESH: &str = "all-kept.txt";

/// Translates with the new runtime's translator, for this PC's card, every
/// container of the archive at `archive` not kept under `cache` yet, on
/// every core, counting them on `stage`. Once every one is kept, a mark
/// among the kept translations says so with their count, and later calls
/// only read it and show that count kept; a new translator keeps its
/// translations afresh, and the mark goes with the old ones. With no card
/// to translate for nothing is translated, so the translations kept for
/// the card stay where they are.
///
/// # Errors
///
/// Returns an error when the archive cannot be read or the mark written.
pub(crate) fn keep_all_fresh(archive: &Path, cache: &Path, stage: &progress::Stage) -> Result<()> {
    let Ok(gpu) = ravana_d3d::Gpu::new() else {
        stage.short("no graphics card to translate for");
        return Ok(());
    };
    let translator = Translator::open(cache, Some(&gpu));
    let mark = cache
        .join(ravana_programs::cache::FOLDER)
        .join(ALL_KEPT_FRESH);
    if mark.is_file() {
        let count = std::fs::read_to_string(&mark)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        stage.kept(count);
        return Ok(());
    }
    let data = std::fs::read(archive).with_context(|| format!("reading {}", archive.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    stage.begin(records.len() as u64);
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(WORKER_STACK)
                    .spawn_scoped(scope, || {
                        while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
                            if let Ok(container) = record.unpack() {
                                let _ = translator.translate(&container);
                            }
                            stage.advance(1);
                        }
                    })
                    .ok()
            })
            .collect();
        for worker in workers {
            let _ = worker.join();
        }
    });
    stage.finish();
    std::fs::write(&mark, format!("{}\n", records.len()))
        .with_context(|| format!("writing {}", mark.display()))?;
    Ok(())
}

/// Translates and keeps the programs of the records `next` hands out until
/// none are left, as [`keep_all`] does; what it did.
fn keep_some(
    records: &[Record<'_>],
    next: &AtomicUsize,
    cache: &Path,
    stage: &progress::Stage,
) -> Ahead {
    let mut ahead = Ahead::default();
    while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
        if let Ok(container) = record.unpack() {
            keep_container(&container, cache, &mut ahead);
        }
        stage.advance(1);
    }
    ahead
}

/// Translates and keeps each program of `bytes`, a container, not kept
/// under `cache` yet, counting what it did in `ahead`.
fn keep_container(bytes: &[u8], cache: &Path, ahead: &mut Ahead) {
    let digest = kept::digest_of(bytes);
    let Ok(container) = Container::parse(bytes) else {
        return;
    };
    let Ok(signatures) = kept::signatures_of(&container) else {
        return;
    };
    let programs = [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag))
        .map(native::programs)
        .transpose()
        .unwrap_or_default()
        .unwrap_or_default();
    for program in &programs {
        if kept::file(cache, &digest, program.stage).is_file() {
            ahead.kept += 1;
            continue;
        }
        let result = kept::make(program, &signatures).map(|(made, _)| made);
        if result.is_err() {
            ahead.refused += 1;
        } else {
            ahead.made += 1;
        }
        let _ = kept::store(cache, &digest, program.stage, &result);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use ravana_core::panel::{
        self, COLOURED, Glyphs, Mark, NARROWEST, PLAIN, Palette, square_glyph, stray_glyphs,
        visible_width,
    };
    use ravana_core::sheet::Sheet;
    use ravana_shader::isa::Encoding;
    use ravana_shader::native::Stage;

    use super::{Counted, Tally, time, time_up};
    use crate::guard::WIDEST;

    /// The census's top, down to the commonest reason a container was
    /// refused, as the mockup draws it: 80 columns wide, without colour,
    /// in the square set.
    const HEAD: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 1.0.0 · shader census                         shaders.rpf · 392.6 MiB │
├──────────────────────────────────────────────────────────────────────────────┤
│ archive   shaders.rpf · 392.6 MiB · 26,503 records                           │
│ time      2:13 on 32 threads                                                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ containers  25,889 unique · 614 repeated · 230.4 MiB unpacked              │
│ √ programs    26,084 native · 89.8% wave64 · 233.0 MiB of machine code       │
│ √ decoded     43,952,121 instructions · none of unknown opcodes              │
│ √ read        every record · none without native code                        │
│ ! translated  25,571 of 25,889 containers · 911.3 MiB of PC programs         │
├──────────────────────────────────────────────────────────────────────────────┤
│ » export      195 wave64 · 0 wave32                                          │
│ » geometry    195 wave64 · 0 wave32                                          │
│ » vertex      2,191 wave64 · 0 wave32                                        │
│ » pixel       10,933 wave64 · 1,123 wave32                                   │
│ » mesh        8,765 wave64 · 0 wave32                                        │
│ » compute     1,151 wave64 · 1,531 wave32                                    │
│ » mix         VOP2 33.9% · VOP3 16.3% · VOP1 11.6% · SOPP 10.4% · SOP2       │
│               6.9% · SMEM 6.0%                                               │
├──────────────────────────────────────────────────────────────────────────────┤
│ ! refused     318 containers not translated yet, for 92 reasons; the         │
│               commonest first                                                │
│ !   195  refused at byte 0x0: a container without a vertex, pixel, compute   │
│          or mesh program                                                     │
│          GS_VoxelizeGeneric_225d1bd4_Wrapped                                 │";

    /// The rest of the reasons and the footer, as the mockup draws them,
    /// above the frame's bottom.
    const FOOT: &str = "\
│ »    68  more reasons, fewer containers each                                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ 2:13 on 32 threads · 318 refused              --show NAME prints one program │";

    /// The reference census: the game's 26,503 records in 392.6 MiB, read
    /// in 2:13 on 32 threads, 318 containers refused for 92 reasons.
    fn reference() -> Counted {
        let programs = BTreeMap::from([
            ((Stage::Es, true), 195),
            ((Stage::Gs, true), 195),
            ((Stage::Vs, true), 2_191),
            ((Stage::Ps, true), 10_933),
            ((Stage::Ps, false), 1_123),
            ((Stage::Ms, true), 8_765),
            ((Stage::Cs, true), 1_151),
            ((Stage::Cs, false), 1_531),
        ]);
        let encodings = BTreeMap::from([
            (Encoding::Vop2, 14_900_000),
            (Encoding::Vop3, 7_170_000),
            (Encoding::Vop1, 5_100_000),
            (Encoding::Sopp, 4_580_000),
            (Encoding::Sop2, 3_040_000),
            (Encoding::Smem, 2_640_000),
            (Encoding::Vopc, 2_500_000),
            (Encoding::Mimg, 2_000_000),
            (Encoding::Mubuf, 1_500_000),
            (Encoding::Exp, 522_121),
        ]);
        let mut refusals = BTreeMap::from([(
            String::from(
                "refused at byte 0x0: a container without a vertex, pixel, compute or mesh \
                 program",
            ),
            (195, String::from("GS_VoxelizeGeneric_225d1bd4_Wrapped")),
        )]);
        for reason in 0..91 {
            let count = if reason < 32 { 2 } else { 1 };
            refusals.insert(
                format!("refused for reason {reason:02}"),
                (count, format!("PS_Refused_{reason:02}_Wrapped")),
            );
        }
        Counted {
            tally: Tally {
                containers: 25_889,
                repeats: 614,
                container_bytes: 241_591_910,
                programs,
                code_bytes: 244_318_208,
                encodings,
                translated: 25_571,
                translated_bytes: 955_567_309,
                refusals,
                ..Tally::default()
            },
            records: 26_503,
            size: 411_671_142,
            taken: Duration::from_secs(133),
            threads: 32,
        }
    }

    /// The reference census with a record that could not be read and an
    /// opcode no table has.
    fn troubled() -> Counted {
        let mut troubled = reference();
        troubled
            .tally
            .fail("record at 0x40", &"the stream ends early");
        troubled
            .tally
            .unknown
            .insert((Encoding::Vop3, 0x1ab), (7, String::from("CS_Odd_Wrapped")));
        troubled
    }

    /// The census `counted` drawn for a console `columns` wide in
    /// `palette`.
    fn drawn(counted: &Counted, columns: usize, palette: &Palette) -> Vec<String> {
        super::census_sheet(counted).framed(columns, palette)
    }

    /// The census is the sheet the mockup draws: the archive and the time
    /// in the header, the totals with a warning where containers were
    /// refused, the programs of each stage and the mix, then the commonest
    /// reasons with an example each and how many more; every line is the
    /// frame's width at every width a frame takes, coloured or not, the
    /// compact form never reaches the last column, nothing is cut, even
    /// with problems in the footer, and the glyphs are those of the sets.
    /// One thread is one in the header and the footer.
    #[test]
    fn census_sheet() {
        let counted = reference();
        let square: Vec<String> = drawn(&counted, 81, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect();
        let text = square.join("\n");
        let bottom = panel::bottom(80, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.starts_with(HEAD), "{text}");
        assert!(text.ends_with(&format!("{FOOT}\n{bottom}")), "{text}");
        for line in &square {
            assert!(line.chars().all(square_glyph), "{line}");
        }
        for census in [&counted, &troubled()] {
            for width in NARROWEST..=WIDEST {
                for palette in [&COLOURED, &PLAIN] {
                    for line in drawn(census, width + 1, palette) {
                        assert_eq!(visible_width(&line), width, "{width}: {line}");
                        assert!(!line.contains('…'), "{width}: {line}");
                    }
                }
            }
            let sheet = super::census_sheet(census);
            for columns in 40..=64 {
                for line in sheet.compact(columns, &COLOURED) {
                    assert!(visible_width(&line) < columns, "{columns}: {line}");
                    assert!(!line.contains('…'), "{columns}: {line}");
                }
            }
            for line in sheet.compact(20, &COLOURED) {
                assert!(visible_width(&line) < 20, "{line}");
            }
        }
        let sheet = super::census_sheet(&counted);
        assert_eq!(sheet.worst(), Mark::Warning);
        let alone = super::census_sheet(&Counted {
            threads: 1,
            ..reference()
        })
        .lines();
        assert!(alone.contains(&String::from("time      2:13 on 1 thread")));
        assert!(
            alone
                .last()
                .is_some_and(|line| line.starts_with("2:13 on 1 thread · 318 refused  ")),
            "{alone:#?}"
        );
        let lines = sheet.lines();
        assert_eq!(
            lines[0],
            "RAVANA 1.0.0 · shader census · shaders.rpf · 392.6 MiB"
        );
        let counted = lines
            .iter()
            .filter(|line| {
                line.starts_with("! ")
                    && line
                        .chars()
                        .nth(2)
                        .is_some_and(|glyph| glyph == ' ' || glyph.is_ascii_digit())
            })
            .count();
        assert_eq!(counted, 24, "{lines:#?}");
        assert!(lines.contains(&String::from(
            "!   195  refused at byte 0x0: a container without a vertex, pixel, compute or mesh \
             program"
        )));
        assert!(lines.contains(&String::from(
            "         GS_VoxelizeGeneric_225d1bd4_Wrapped"
        )));
        assert_eq!(stray_glyphs(include_str!("shaders.rs")), Vec::<char>::new());
    }

    /// Records that could not be read and opcodes no table has warn on
    /// their rows, add a block each and are counted in the footer.
    #[test]
    fn problems_add_blocks() {
        let lines = super::census_sheet(&troubled()).lines();
        assert!(lines.contains(&String::from(
            "! decoded     43,952,121 instructions · 7 of unknown opcodes"
        )));
        assert!(lines.contains(&String::from(
            "! read        1 not read · none without native code"
        )));
        assert!(lines.contains(&String::from("!     7  VOP3 opcode 0x1ab")));
        assert!(lines.contains(&String::from("! record at 0x40: the stream ends early")));
        assert_eq!(
            lines.last().map(String::as_str),
            Some(
                "2:13 on 32 threads · 318 refused · 1 unknown opcode · 1 not read  --show NAME \
                 prints one program"
            )
        );
        assert!(lines.contains(&String::from(
            "! not read    1 record or program could not be read"
        )));
        assert!(lines.contains(&String::from(
            "! unknown     1 opcode no table has; the commonest first"
        )));
    }

    /// Times read in the nearest whole millisecond under a second and as
    /// people read them from there, rounded to what they show; rounded
    /// up, a time is never below the one it stands for.
    #[test]
    fn words_times() {
        assert_eq!(time(Duration::from_micros(50_400)), "50 ms");
        assert_eq!(time(Duration::from_micros(118_600)), "119 ms");
        assert_eq!(time(Duration::from_micros(999_600)), "1.0 s");
        assert_eq!(time(Duration::from_millis(1_890)), "1.9 s");
        assert_eq!(time(Duration::from_millis(1_840)), "1.8 s");
        assert_eq!(time(Duration::from_millis(4_570)), "4.6 s");
        assert_eq!(time(Duration::from_millis(9_960)), "10 s");
        assert_eq!(time(Duration::from_millis(33_160)), "33 s");
        assert_eq!(time(Duration::from_millis(59_600)), "1:00");
        assert_eq!(time(Duration::from_secs(187)), "3:07");
        assert_eq!(time_up(Duration::from_micros(118_200)), "119 ms");
        assert_eq!(time_up(Duration::from_millis(1_810)), "1.9 s");
        assert_eq!(time_up(Duration::from_millis(1_800)), "1.8 s");
        assert_eq!(time_up(Duration::from_millis(33_010)), "34 s");
    }

    /// The census of the reference archive, then the sheets of the
    /// pipeline check and of the shader code, for the guard over every
    /// view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let mut sheets = vec![super::census_sheet(&reference())];
        sheets.extend(super::check::tests::samples());
        sheets.extend(super::show::tests::samples());
        sheets
    }
}
