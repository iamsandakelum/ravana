//! `ravana shaders`: reads every shader program the game ships and decodes
//! its machine code, the first step of translating it for the PC. The
//! game's archive is only read.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read as _;
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::logging::banner;
use ravana_core::progress::{self, Progress, Surface, Unit, bytes, duration, grouped};
use ravana_shader::archive::{self, Record};
use ravana_shader::container::{Container, Tag};
use ravana_shader::dxil::container::Kind;
use ravana_shader::isa::{self, Encoding};
use ravana_shader::kept;
use ravana_shader::native::{self, Program, Stage, StageIo};
use ravana_shader::pack::{self, Pack};
use ravana_shader::signature::{Signature, SignatureElement, Signatures};
use ravana_shader::translate;

/// The archive holding the game's shaders.
const ARCHIVE: &str = "shaders.rpf";

/// How much is read at a time.
const READ_CHUNK: u64 = 8 << 20;

/// The census's stages, as the progress panel shows them.
const STAGES: [(&str, Unit); 5] = [
    ("Reading", Unit::Bytes),
    ("Finding", Unit::Bytes),
    ("Unpacking", Unit::Items),
    ("Decoding", Unit::Items),
    ("Translating", Unit::Items),
];

/// The stack each worker gets: translation recurses through the blocks.
const WORKER_STACK: usize = 64 << 20;

/// How many unknown opcodes and failures the report lists.
const LISTED: usize = 12;

/// How many shaders `--show` prints at most.
const SHOWN: usize = 4;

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
    /// Programs translated.
    translated: u64,
    /// The bytes of their PC containers.
    translated_bytes: u64,
    /// Why programs were not translated, how often, and one of them.
    refusals: BTreeMap<String, (u64, String)>,
    /// Compute programs in waves of 64 translated with each half of a wave
    /// on a PC wave of its own.
    split: u64,
    /// Why the others run both halves on one PC wave, how often, and one
    /// of them.
    tied: BTreeMap<String, (u64, String)>,
    /// The translated programs kept for checking: name, kind, container.
    kept: Vec<(String, Kind, Vec<u8>)>,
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
        self.split += other.split;
        for (reason, (count, example)) in other.tied {
            self.tied.entry(reason).or_insert((0, example)).0 += count;
        }
        self.kept.extend(other.kept);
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

/// The live panel on standard error, when it is a console.
fn surface() -> Option<Surface> {
    crate::terminal::surface()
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

/// Every record in `data`, showing the scan on `stage`.
fn find<'a>(data: &'a [u8], stage: &progress::Stage) -> Vec<Record<'a>> {
    stage.begin(data.len() as u64);
    let mut found = Vec::new();
    for record in archive::records(data) {
        if found.len() % 256 == 0 {
            stage.reach(record.offset as u64);
        }
        found.push(record);
    }
    stage.reach(data.len() as u64);
    stage.finish();
    found
}

/// A record's name for reports: its own, or where it is.
fn label(record: &Record<'_>) -> String {
    record.name.map_or_else(
        || format!("record at {:#x}", record.offset),
        ToOwned::to_owned,
    )
}

/// Unpacks and decodes the records `next` hands out until none are left.
fn work(
    records: &[Record<'_>],
    next: &AtomicUsize,
    seen: &Mutex<HashSet<[u8; 32]>>,
    progress: &Progress,
    keep: bool,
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
            &decoding,
            &translating,
            keep.then_some(&mut kept),
        );
        progress.warn(warnings);
    }
    tally.kept = kept;
    tally
}

/// The elements of `signature` as one line: each name and index, register
/// and channels.
fn elements_text(signature: &Signature) -> String {
    let channels = |mask: u8| -> String {
        ['x', 'y', 'z', 'w']
            .into_iter()
            .zip(0..4)
            .filter(|&(_, bit)| mask & 1 << bit != 0)
            .map(|(name, _)| name)
            .collect()
    };
    signature
        .elements
        .iter()
        .map(|element| {
            let register = element
                .register
                .map_or_else(|| String::from("-"), |register| format!("r{register}"));
            format!(
                "{}{} {register}.{}",
                element.name,
                element.index,
                channels(element.mask)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The signatures a container's parts hold, empty where it has none.
///
/// # Errors
///
/// Returns an error when a signature part is damaged.
fn signatures_of(container: &Container<'_>) -> Result<Signatures, ravana_shader::ShaderError> {
    let read = |tag: Tag| container.part(tag).map(Signature::parse).transpose();
    Ok(Signatures {
        input: read(Tag::ISG1)?.unwrap_or_default(),
        output: read(Tag::OSG1)?.unwrap_or_default(),
        primitive: read(Tag::PSG1)?.unwrap_or_default(),
    })
}

/// Decodes the native programs of one container; the warnings it gives.
fn examine(
    data: &[u8],
    name: &str,
    tally: &mut Tally,
    decoding: &progress::Stage,
    translating: &progress::Stage,
    mut kept: Option<&mut Vec<(String, Kind, Vec<u8>)>>,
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
    let signatures = match signatures_of(&container) {
        Ok(signatures) => signatures,
        Err(error) => {
            tally.fail(name, &error);
            return 1;
        }
    };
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
    decoding.grow(programs.len() as u64);
    translating.grow(programs.len() as u64);
    let mut warnings = 0;
    for program in &programs {
        warnings += decode(program, name, tally);
        decoding.advance(1);
        translating.show(name);
        match translate::translate(program, &signatures) {
            Ok(translation) => {
                tally.translated += 1;
                tally.translated_bytes += translation.container.len() as u64;
                if translation.split {
                    tally.split += 1;
                } else if program.wave64
                    && program.stage == Stage::Cs
                    && let Some(reason) = translate::halves_tied(program, &signatures)
                {
                    tally
                        .tied
                        .entry(reason)
                        .or_insert_with(|| (0, name.to_owned()))
                        .0 += 1;
                }
                if let Some(kept) = kept.as_deref_mut() {
                    kept.push((name.to_owned(), translation.kind, translation.container));
                }
            }
            Err(refusal) => {
                tally
                    .refusals
                    .entry(refusal.to_string())
                    .or_insert_with(|| (0, name.to_owned()))
                    .0 += 1;
            }
        }
        translating.advance(1);
    }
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
            tally.fail(&format!("{name} ({})", program.stage.name()), &error);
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

/// Reads and decodes every shader the game ships; the report.
///
/// # Errors
///
/// Returns an error when no game folder is configured or the archive
/// cannot be read.
pub(crate) fn census(config: &Config, check: bool) -> Result<String> {
    let path = archive_path(config)?;
    let size = std::fs::metadata(&path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    let progress = Progress::start(
        "Shader census",
        format!("{ARCHIVE} · {}", bytes(size)),
        &STAGES,
        surface(),
    );
    let data = read(&path, &progress.stage(0))?;
    let records = find(&data, &progress.stage(1));
    let threads = std::thread::available_parallelism().map_or(1, NonZero::get);
    let (unpacking, decoding, translating) =
        (progress.stage(2), progress.stage(3), progress.stage(4));
    unpacking.begin(records.len() as u64);
    decoding.begin(0);
    translating.begin(0);
    let next = AtomicUsize::new(0);
    let seen = Mutex::new(HashSet::with_capacity(records.len()));
    let tally = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(WORKER_STACK)
                    .spawn_scoped(scope, || work(&records, &next, &seen, &progress, check))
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
    translating.finish();
    let taken = progress.finish();
    let mut out = report(&tally, records.len(), size, taken, threads);
    if check {
        out.push_str(&check_pipelines(&tally.kept)?);
    }
    Ok(out)
}

/// The file among the kept programs saying every program of the archive
/// is kept, and how many.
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
/// mark says so and later calls only read it.
///
/// # Errors
///
/// Returns an error when the archive cannot be read or the mark written.
pub(crate) fn keep_all(archive: &Path, cache: &Path, stage: &progress::Stage) -> Result<Ahead> {
    let mark = cache.join(kept::SHADERS).join(ALL_KEPT);
    if mark.is_file() {
        stage.begin(1);
        stage.finish();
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
        .and_then(|()| {
            std::fs::write(
                &mark,
                format!(
                    "{}
",
                    ahead.made + ahead.kept
                ),
            )
        })
        .with_context(|| format!("writing {}", mark.display()))?;
    Ok(ahead)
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

/// A pixel program writing zero to render target 0, translated from
/// console code, to draw with the vertex and mesh programs checked.
///
/// # Errors
///
/// Returns an error when it does not translate.
fn plain_pixel() -> Result<Vec<u8>> {
    let code: Vec<u8> = [0xF800_180F_u32, 0, 0xBF81_0000]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let program = Program {
        stage: Stage::Ps,
        wave64: false,
        vgprs: 4,
        sgprs: 4,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs: Vec::new(),
            input_address: 0,
            shader_control: 0,
            patches: Vec::new(),
        },
        code,
    };
    let target = SignatureElement {
        stream: 0,
        name: String::from("SV_Target"),
        index: 0,
        system_value: 64,
        component: 3,
        register: Some(0),
        mask: 0xF,
        used: 0,
        precision: 0,
    };
    let signatures = Signatures {
        output: Signature {
            elements: vec![target],
        },
        ..Signatures::default()
    };
    Ok(translate::translate(&program, &signatures)?.container)
}

/// The values the input assembler gives the vertex program `container`:
/// its input signature's elements other than system values.
///
/// # Errors
///
/// Returns an error when its input signature does not read.
fn vertex_inputs(container: &[u8]) -> Result<Vec<ravana_d3d::VertexInput>> {
    let parsed = Container::parse(container)?;
    let signature = parsed
        .part(Tag::ISG1)
        .map(Signature::parse)
        .transpose()?
        .unwrap_or_default();
    Ok(signature
        .elements
        .into_iter()
        .filter(|element| element.system_value == 0)
        .map(|element| ravana_d3d::VertexInput {
            kind: match element.component {
                1 => ravana_d3d::InputKind::Unsigned,
                2 => ravana_d3d::InputKind::Signed,
                _ => ravana_d3d::InputKind::Float,
            },
            columns: u8::try_from(8 - element.mask.leading_zeros()).unwrap_or(4),
            name: element.name,
            index: element.index,
        })
        .collect())
}

/// Builds the pipeline of the translated program `container` of `kind`,
/// graphics programs drawing with `pixel`; whether it is one built.
///
/// # Errors
///
/// Returns why the runtime or driver refused it.
fn build_pipeline(
    gpu: &ravana_d3d::Gpu,
    kind: Kind,
    container: &[u8],
    pixel: &[u8],
) -> Result<bool> {
    let parameters = [ravana_d3d::RootParameter::Cbv(0)];
    match kind {
        Kind::Compute => {
            ravana_d3d::ComputeProgram::from_dxil(gpu, container, &parameters, true)?;
        }
        Kind::Vertex => {
            let inputs = vertex_inputs(container)?;
            ravana_d3d::GraphicsProgram::vertex(gpu, container, pixel, &inputs, &parameters, true)?;
        }
        Kind::Mesh => {
            ravana_d3d::GraphicsProgram::mesh(gpu, container, pixel, &parameters, true)?;
        }
        Kind::Pixel | Kind::Geometry => return Ok(false),
    }
    Ok(true)
}

/// The most threads the pipeline check uses: compiles of the largest
/// programs take hundreds of megabytes each in the driver.
const CHECK_WORKERS: usize = 16;

/// Validates and builds a pipeline of every program in `kept` on this PC's
/// graphics card, on several threads sharing one device, vertex and mesh
/// programs with a plain pixel program; a report of those refused.
///
/// # Errors
///
/// Returns an error when there is no Direct3D 12 device.
fn check_pipelines(kept: &[(String, Kind, Vec<u8>)]) -> Result<String> {
    let pixel = plain_pixel().context("translating the plain pixel program")?;
    let next = AtomicUsize::new(0);
    let refused: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let invalid: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let validated = AtomicUsize::new(0);
    let built = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(4, NonZero::get)
        .div_ceil(2)
        .clamp(1, CHECK_WORKERS);
    let gpu = ravana_d3d::Gpu::new().context("creating a Direct3D 12 device")?;
    let check = || -> Result<()> {
        while let Some((name, kind, container)) = kept.get(next.fetch_add(1, Ordering::Relaxed)) {
            match ravana_d3d::validate_dxil(container) {
                Some(Ok(())) => {
                    validated.fetch_add(1, Ordering::Relaxed);
                }
                Some(Err(messages)) => invalid
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((name.clone(), messages.replace('\n', " "))),
                None => {}
            }
            match build_pipeline(&gpu, *kind, container, &pixel) {
                Ok(true) => {
                    built.fetch_add(1, Ordering::Relaxed);
                }
                Ok(false) => {}
                Err(error) => {
                    built.fetch_add(1, Ordering::Relaxed);
                    refused
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((name.clone(), format!("{error:#}")));
                }
            }
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(check)).collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("a pipeline check thread panicked")))
            })
            .collect::<Result<Vec<()>>>()
    })?;
    let mut refused = refused.into_inner().unwrap_or_else(PoisonError::into_inner);
    let mut invalid = invalid.into_inner().unwrap_or_else(PoisonError::into_inner);
    refused.sort();
    invalid.sort();
    let validated = validated.into_inner() as u64;
    let built = built.into_inner();
    let accepted = built - refused.len();
    let mut rows = vec![
        (
            "pipelines",
            format!(
                "{} built · {} refused",
                grouped(accepted as u64),
                grouped(refused.len() as u64)
            ),
        ),
        (
            "validator",
            format!(
                "{} passed · {} failed",
                grouped(validated),
                grouped(invalid.len() as u64)
            ),
        ),
    ];
    rows.extend(
        invalid
            .iter()
            .take(LISTED)
            .map(|(name, error)| ("invalid", format!("{name}: {error}"))),
    );
    rows.extend(
        refused
            .iter()
            .take(LISTED)
            .map(|(name, error)| ("refused", format!("{name}: {error}"))),
    );
    Ok(banner("Pipeline check", &rows))
}

/// The census as text.
fn report(tally: &Tally, records: usize, size: u64, taken: Duration, threads: usize) -> String {
    let mut rows = totals(tally, records, size, taken, threads);
    for stage in Stage::ALL {
        let count = |wave64: bool| tally.programs.get(&(stage, wave64)).copied().unwrap_or(0);
        let (wide, narrow) = (count(true), count(false));
        if wide + narrow > 0 {
            rows.push((
                stage.name(),
                format!(
                    "{:>7} wave64 · {:>7} wave32",
                    grouped(wide),
                    grouped(narrow)
                ),
            ));
        }
    }
    rows.push(("mix", mix(tally)));
    let programs: u64 = tally.programs.values().sum();
    rows.push((
        "translated",
        format!(
            "{} of {} programs · {} of PC programs",
            grouped(tally.translated),
            grouped(programs),
            bytes(tally.translated_bytes)
        ),
    ));
    let compute = tally.programs.get(&(Stage::Cs, true)).copied().unwrap_or(0);
    if compute > 0 {
        rows.push((
            "halves apart",
            format!(
                "{} of {} compute programs in waves of 64",
                grouped(tally.split),
                grouped(compute)
            ),
        ));
    }
    let mut out = banner("Shader census", &rows);
    if !tally.refusals.is_empty() {
        out.push_str(&refusals(tally));
    }
    if !tally.tied.is_empty() {
        out.push_str(&listing(
            &tally.tied,
            &format!(
                "Waves of 64 kept on one PC wave ({} reasons)",
                grouped(tally.tied.len() as u64)
            ),
        ));
    }
    if !tally.unknown.is_empty() {
        out.push_str(&unknown_opcodes(tally));
    }
    if !tally.failures.is_empty() {
        let rows: Vec<(&str, String)> = tally
            .failures
            .iter()
            .map(|(what, why)| (what.as_str(), why.clone()))
            .collect();
        out.push_str(&banner(
            &format!("Not read ({})", grouped(tally.failed)),
            &rows,
        ));
    }
    out
}

/// The census's totals, one row each.
fn totals(
    tally: &Tally,
    records: usize,
    size: u64,
    taken: Duration,
    threads: usize,
) -> Vec<(&'static str, String)> {
    let programs: u64 = tally.programs.values().sum();
    let wave64: u64 = tally
        .programs
        .iter()
        .filter(|((_, wave64), _)| *wave64)
        .map(|(_, count)| count)
        .sum();
    let instructions: u64 = tally.encodings.values().sum();
    let unknown: u64 = tally.unknown.values().map(|(count, _)| count).sum();
    vec![
        (
            "archive",
            format!(
                "{ARCHIVE} · {} · {} records",
                bytes(size),
                grouped(records as u64)
            ),
        ),
        (
            "containers",
            format!(
                "{} unique · {} repeated · {} unpacked",
                grouped(tally.containers),
                grouped(tally.repeats),
                bytes(tally.container_bytes)
            ),
        ),
        (
            "programs",
            format!(
                "{} native · {} wave64 · {} of machine code",
                grouped(programs),
                share(wave64, programs),
                bytes(tally.code_bytes)
            ),
        ),
        (
            "instructions",
            format!(
                "{} decoded · {} of unknown opcodes",
                grouped(instructions),
                grouped(unknown)
            ),
        ),
        (
            "unread",
            format!(
                "{} failed · {} without native code",
                grouped(tally.failed),
                grouped(tally.without_native)
            ),
        ),
        ("time", format!("{} on {threads} threads", duration(taken))),
    ]
}

/// The most common encodings and their shares of all instructions.
fn mix(tally: &Tally) -> String {
    let instructions: u64 = tally.encodings.values().sum();
    let mut mix: Vec<(Encoding, u64)> = tally
        .encodings
        .iter()
        .map(|(&encoding, &count)| (encoding, count))
        .collect();
    mix.sort_by_key(|&(_, count)| Reverse(count));
    let shares: Vec<String> = mix
        .iter()
        .take(6)
        .map(|(encoding, count)| format!("{} {}", encoding.name(), share(*count, instructions)))
        .collect();
    shares.join(" · ")
}

/// Why programs were not translated, most common first.
fn refusals(tally: &Tally) -> String {
    listing(
        &tally.refusals,
        &format!(
            "Not translated yet ({} reasons)",
            grouped(tally.refusals.len() as u64)
        ),
    )
}

/// The reasons of `reasons` under `title`, most common first, each with
/// how often and an example.
fn listing(reasons: &BTreeMap<String, (u64, String)>, title: &str) -> String {
    let mut listed: Vec<_> = reasons.iter().collect();
    listed.sort_by_key(|&(_, &(count, _))| Reverse(count));
    let lines: Vec<(String, String)> = listed
        .iter()
        .take(LISTED * 2)
        .map(|(reason, (count, example))| {
            (
                (*reason).clone(),
                format!("{} × · {example}", grouped(*count)),
            )
        })
        .collect();
    let rows: Vec<(&str, String)> = lines
        .iter()
        .map(|(label, value)| (label.as_str(), value.clone()))
        .collect();
    banner(title, &rows)
}

/// The opcodes no table has, most common first.
fn unknown_opcodes(tally: &Tally) -> String {
    let mut listed: Vec<_> = tally.unknown.iter().collect();
    listed.sort_by_key(|&(_, &(count, _))| Reverse(count));
    let lines: Vec<(String, String)> = listed
        .iter()
        .take(LISTED)
        .map(|((encoding, opcode), (count, example))| {
            (
                format!("{} {opcode:#x}", encoding.name()),
                format!("{} × · {example}", grouped(*count)),
            )
        })
        .collect();
    let rows: Vec<(&str, String)> = lines
        .iter()
        .map(|(label, value)| (label.as_str(), value.clone()))
        .collect();
    banner(
        &format!("Unknown opcodes ({})", grouped(tally.unknown.len() as u64)),
        &rows,
    )
}

/// The machine code of the shaders whose name contains `wanted`, or whose
/// digest starts with it, as text: the archive's, else the programs kept
/// from runs with `RAVANA_KEEP_PROGRAMS=1`.
///
/// # Errors
///
/// Returns an error when the archive cannot be read, no shader's name
/// contains `wanted` nor digest starts with it, or one of them does not
/// unpack or decode.
pub(crate) fn show(config: &Config, wanted: &str, check: bool) -> Result<String> {
    let path = archive_path(config)?;
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let wanted = wanted.to_ascii_lowercase();
    let mut matching: Vec<Record<'_>> = archive::records(&data)
        .filter(|record| {
            record
                .name
                .is_some_and(|name| name.to_ascii_lowercase().contains(&wanted))
        })
        .take(SHOWN)
        .collect();
    let digest = wanted.len() >= 8 && wanted.bytes().all(|byte| byte.is_ascii_hexdigit());
    if matching.is_empty() && digest {
        matching = archive::records(&data)
            .filter(|record| {
                record
                    .unpack()
                    .is_ok_and(|container| digest_text(&container).starts_with(&wanted))
            })
            .take(SHOWN)
            .collect();
    }
    let kept = if matching.is_empty() && digest {
        kept_programs(config, &wanted)?
    } else {
        Vec::new()
    };
    if matching.is_empty() && kept.is_empty() {
        bail!(
            "no shader in {ARCHIVE} or among the kept programs has `{wanted}` in its name or starting its digest"
        );
    }
    let pack_bytes = pack::find(&data).ok();
    let pack = pack_bytes
        .as_deref()
        .and_then(|bytes| Pack::parse(bytes).ok());
    let card = if check {
        let gpu = ravana_d3d::Gpu::new().context("creating a Direct3D 12 device")?;
        let pixel = plain_pixel().context("translating the plain pixel program")?;
        Some((gpu, pixel))
    } else {
        None
    };
    let shown = Shown {
        config,
        pack: pack.as_ref(),
        card: card.as_ref(),
    };
    let mut out = String::new();
    for record in &matching {
        let name = label(record);
        let container = record
            .unpack()
            .with_context(|| format!("unpacking {name}"))?;
        shown.container(&mut out, &name, &container)?;
    }
    for kept in &kept {
        let name = &kept.name;
        if kept.bytes.starts_with(b"FSPX") {
            let programs = native::programs(&kept.bytes)
                .with_context(|| format!("reading the programs of {name}"))?;
            for program in &programs {
                shown.program(
                    &mut out,
                    name,
                    &kept.digest,
                    program,
                    &Signatures::default(),
                )?;
            }
        } else {
            shown.container(&mut out, name, &kept.bytes)?;
        }
    }
    Ok(out)
}

/// A program a run with `RAVANA_KEEP_PROGRAMS=1` kept.
#[derive(Debug)]
struct Kept {
    /// Its name in the report.
    name: String,
    /// The digest of its container.
    digest: [u8; 16],
    /// A container, or a compute stage's parts as an `FSPX` part.
    bytes: Vec<u8>,
}

/// The programs kept by runs with `RAVANA_KEEP_PROGRAMS=1` whose digest
/// starts with `wanted`, at most [`SHOWN`].
///
/// # Errors
///
/// Returns an error when a kept program cannot be read.
fn kept_programs(config: &Config, wanted: &str) -> Result<Vec<Kept>> {
    let Ok(entries) = std::fs::read_dir(config.cache_dir().join("programs")) else {
        return Ok(Vec::new());
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|extension| extension == "bin")
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem.starts_with(wanted))
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .take(SHOWN)
        .map(|path| {
            let bytes =
                std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            let stem = path
                .file_stem()
                .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
            let mut digest = [0_u8; 16];
            for (at, byte) in digest.iter_mut().enumerate() {
                *byte = stem
                    .get(2 * at..2 * at + 2)
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                    .unwrap_or(0);
            }
            Ok(Kept {
                name: format!("kept {stem}"),
                digest,
                bytes,
            })
        })
        .collect()
}

/// What `--show` writes each program with.
#[derive(Debug, Clone, Copy)]
struct Shown<'a> {
    /// Ravana's configuration.
    config: &'a Config,
    /// The game's pipeline pack, when found.
    pack: Option<&'a Pack<'a>>,
    /// The graphics card each translation is built on, with the plain pixel
    /// program vertex and mesh programs are built with, when asked.
    card: Option<&'a (ravana_d3d::Gpu, Vec<u8>)>,
}

impl Shown<'_> {
    /// Writes to `out` the signatures of the container `bytes`, of the
    /// shader `name`, and each of its programs.
    ///
    /// # Errors
    ///
    /// Returns an error when the container or a program does not read or
    /// decode, or a PC program cannot be written.
    fn container(&self, out: &mut String, name: &str, bytes: &[u8]) -> Result<()> {
        let digest = digest_of(bytes);
        let parsed = Container::parse(bytes).with_context(|| format!("reading {name}"))?;
        let signatures =
            signatures_of(&parsed).with_context(|| format!("reading the signatures of {name}"))?;
        for (title, signature) in [
            ("reads", &signatures.input),
            ("writes", &signatures.output),
            ("writes per primitive", &signatures.primitive),
        ] {
            if !signature.elements.is_empty() {
                let _ = writeln!(out, "{name} {title}: {}", elements_text(signature));
            }
        }
        let part = [Tag::DXIL, Tag::STAT, Tag::ACCC]
            .into_iter()
            .find_map(|tag| parsed.part(tag));
        let programs = part
            .map(native::programs)
            .transpose()
            .with_context(|| format!("reading the programs of {name}"))?
            .unwrap_or_default();
        for program in &programs {
            self.program(out, name, &digest, program, &signatures)?;
        }
        Ok(())
    }

    /// Writes to `out` the program `program` of the shader `name`, whose
    /// container has digest `digest`: its stage and sizes, what it reads,
    /// its machine code, what the pipeline pack compiled from it, and its
    /// translation.
    ///
    /// # Errors
    ///
    /// Returns an error when the code does not decode or the PC program
    /// cannot be written.
    fn program(
        &self,
        out: &mut String,
        name: &str,
        digest: &[u8; 16],
        program: &Program,
        signatures: &Signatures,
    ) -> Result<()> {
        let _ = writeln!(
            out,
            "{name} · {} · wave{} · {} VGPRs · {} SGPRs · {} of code",
            program.stage.name(),
            if program.wave64 { 64 } else { 32 },
            program.vgprs,
            program.sgprs,
            bytes(program.code.len() as u64)
        );
        describe(out, program);
        let listing = isa::listing(&program.patched_code(), program.wave64)
            .with_context(|| format!("decoding {name}"))?;
        let _ = writeln!(out, "{listing}");
        out.push_str(&pack_compiles(self.pack, digest, program)?);
        out.push_str(&translated(
            self.config,
            name,
            program,
            signatures,
            self.card,
        )?);
        Ok(())
    }
}

/// What the pipeline pack's records compiled from the container of
/// `digest` hold for `program`'s stage: how many records carry each
/// compile, whether it is the container's own code, and the code of each
/// that is not, which is what the game passes when it makes those
/// pipelines.
///
/// # Errors
///
/// Returns an error when a different compile does not decode.
fn pack_compiles(pack: Option<&Pack<'_>>, digest: &[u8; 16], program: &Program) -> Result<String> {
    let Some(pack) = pack else {
        return Ok(String::from("  pipeline pack: not found\n"));
    };
    let mut compiles: Vec<(&[u8], usize)> = Vec::new();
    let stages = pack
        .graphics()
        .flat_map(|graphics| graphics.stages.into_iter().flatten())
        .chain(pack.compute().map(|compute| compute.stage));
    for stage in stages.filter(|stage| pack::stage_digest(stage.metadata).as_ref() == Some(digest))
    {
        match compiles.iter_mut().find(|(code, _)| *code == stage.code) {
            Some((_, count)) => *count += 1,
            None => compiles.push((stage.code, 1)),
        }
    }
    if compiles.is_empty() {
        return Ok(String::from("  pipeline pack: no record compiles it\n"));
    }
    let mut out = String::new();
    for (code, count) in compiles {
        if code == program.code.as_slice() {
            let _ = writeln!(
                out,
                "  pipeline pack: {count} records, the container's own code"
            );
            continue;
        }
        let _ = writeln!(out, "  pipeline pack: {count} records with other code:");
        let listing = isa::listing(code, program.wave64).context("decoding a pack compile")?;
        let _ = writeln!(out, "{listing}");
    }
    Ok(out)
}

/// Writes to `out` what `program` reads: its pixel attributes, its root
/// parameters and the user-data dwords each takes, and its vertex inputs.
fn describe(out: &mut String, program: &Program) {
    if let StageIo::Pixel { inputs, .. } = &program.io {
        for input in inputs {
            let _ = writeln!(
                out,
                "  attribute {} → row {}{} · mask {:#x}{}{}{}",
                input.attribute,
                input.row,
                if input.packed {
                    format!(" and {}", input.second_row)
                } else {
                    String::new()
                },
                input.mask,
                if input.half { " · 16-bit" } else { "" },
                if input.packed { " · packed" } else { "" },
                if input.flat { " · flat" } else { "" },
            );
        }
    }
    for parameter in &program.layout {
        let _ = writeln!(
            out,
            "  root {:?} slot {} → user dwords {}..{} · table offset {} · register {}",
            parameter.kind,
            parameter.slot,
            parameter.user_data,
            u32::from(parameter.user_data) + parameter.dwords,
            parameter.table_offset,
            parameter.base_register
        );
    }
    if let StageIo::Vertex(vertex) = &program.io {
        for input in &vertex.inputs {
            let _ = writeln!(
                out,
                "  input {:?} row {} → v{} · mask {:#x}",
                input.usage, input.row, input.vgpr, input.mask
            );
        }
    }
}

/// The digest the GPU's logs name the container `bytes` by: its `HASH`
/// part's, or for a container without one the first 16 bytes of its BLAKE3
/// hash.
fn digest_of(bytes: &[u8]) -> [u8; 16] {
    let mut digest = [0_u8; 16];
    if let Some(Ok(found)) = ravana_shader::container::hash_in_prefix(bytes) {
        digest = found;
    } else {
        digest.copy_from_slice(&blake3::hash(bytes).as_bytes()[..16]);
    }
    digest
}

/// [`digest_of`] `bytes`, in hexadecimal.
fn digest_text(bytes: &[u8]) -> String {
    digest_of(bytes)
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// What translating `program`, of the shader `name`, gives: where its PC
/// program went, and whether its waves of 64 run their halves apart; or
/// why it is not translated.
///
/// # Errors
///
/// Returns an error when the PC program cannot be written.
fn translated(
    config: &Config,
    name: &str,
    program: &Program,
    signatures: &Signatures,
    card: Option<&(ravana_d3d::Gpu, Vec<u8>)>,
) -> Result<String> {
    let (translated, tally) = translate::translate_tallied(program, signatures);
    let translation = match translated {
        Ok(translation) => translation,
        Err(refusal) => return Ok(format!("  not translated: {refusal}\n\n")),
    };
    let folder = config.cache_dir().join("translated");
    config.create_dir(&folder)?;
    let file: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '_'
            }
        })
        .collect();
    let path = folder.join(format!("{file}_{}.dxil", program.stage.name()));
    std::fs::write(&path, &translation.container)
        .with_context(|| format!("writing {}", path.display()))?;
    let mut out = format!(
        "  translated: {} · {} of PC program\n",
        path.display(),
        bytes(translation.container.len() as u64)
    );
    let emitted: usize = tally.iter().map(|&(_, _, pc)| pc).sum();
    let _ = writeln!(
        out,
        "  PC instructions emitted by console opcode, {emitted} in all, before folding:"
    );
    for &(opcode, count, pc) in tally.iter().take(16) {
        let _ = writeln!(
            out,
            "    {pc:>7}  {opcode} x{count} ({} each)",
            pc / count.max(1)
        );
    }
    if let Some((gpu, pixel)) = card {
        let started = std::time::Instant::now();
        let built = build_pipeline(gpu, translation.kind, &translation.container, pixel);
        let took = started.elapsed().as_secs_f64();
        let _ = match built {
            Ok(true) => writeln!(out, "  built on the card in {took:.1} s"),
            Ok(false) => writeln!(out, "  not built alone: a pixel or geometry program"),
            Err(error) => writeln!(out, "  the card refused it after {took:.1} s: {error:#}"),
        };
    }
    if program.wave64 && program.stage == Stage::Cs {
        let halves = translate::halves_tied(program, signatures)
            .map_or_else(|| String::from("apart"), |why| format!("together: {why}"));
        let _ = writeln!(out, "  halves of a wave: {halves}");
    }
    out.push('\n');
    Ok(out)
}
