//! `ravana shaders --show`: the shaders whose name holds a text, or whose
//! digest starts with it, found and translated under a live panel, then
//! printed in its place as a sheet each: the program's stage, waves and
//! sizes and what it reads and writes in the header; where its attributes,
//! root parameters and inputs arrive; its machine code; what the game's
//! pipeline pack holds of it; and its translation, built on the card with
//! `--check`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::panel::{self, Mark, Piece};
use ravana_core::progress::{self, Progress, Spec, Unit, bytes, duration, grouped};
use ravana_core::sheet::{Row, Sheet};
use ravana_d3d::Gpu;
use ravana_programs::emit::translate::HostProgram;
use ravana_shader::ShaderError;
use ravana_shader::archive::{self, Record};
use ravana_shader::container::{Container, Tag};
use ravana_shader::isa::{self, IsaError};
use ravana_shader::native::{
    self, PixelInput, Program, RootKind, RootParameter, StageIo, Usage, VertexInput,
};
use ravana_shader::pack::{self, Pack};
use ravana_shader::signature::{Signature, Signatures};
use ravana_sys::console::Stream;

use super::{
    ARCHIVE, FINDING, READING, dot, failing, gap, give_way, label, noun, plain, quiet, read,
    stage_words, stopped, time,
};
use crate::translation::{self, Translator};

/// What the view's title says it is.
const WORDS: &str = "shader code";

/// What the footer says of `--check` when it is not given.
const HINT: &str = "--check builds it on the card";

/// How many shaders it shows at most.
const SHOWN: usize = 4;

/// How a kept program holding a compute stage's parts alone begins.
const PARTS: &[u8] = b"FSPX";

/// The stages of its live panel: reading the archive, finding the
/// shaders, translating them and, with `--check`, building them.
const STAGES: [Spec; 4] = [
    READING,
    FINDING,
    Spec {
        name: "translating",
        unit: Unit::Items,
        did: "translated",
        waits: "after the search",
    },
    Spec {
        name: "building",
        unit: Unit::Items,
        did: "built",
        waits: "after translating",
    },
];

/// Prints the code of the shaders whose name contains `wanted`, or whose
/// digest starts with it, a sheet each, at most [`SHOWN`]: the archive's,
/// else the programs kept by runs with `RAVANA_KEEP_PROGRAMS=1`. Each is
/// translated, and with `check` built on the card. A live panel shows the
/// work unless `plain` asks for lines.
///
/// # Errors
///
/// Returns an error when the archive cannot be read, no shader's name
/// contains `wanted` nor digest starts with it, one of them does not
/// unpack or decode, no Direct3D 12 device can be made for `check`, or a
/// sheet cannot be printed.
pub(crate) fn show(config: &Config, wanted: &str, check: bool, plain: bool) -> Result<()> {
    let path = super::archive_path(config)?;
    let size = std::fs::metadata(&path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    let surface = crate::terminal::live(plain);
    let stages = if check { &STAGES[..] } else { &STAGES[..3] };
    let progress = Progress::start(WORDS, &super::context(size), Vec::new(), stages, 0, surface);
    match sheets(config, &path, wanted, check, &progress) {
        Ok(sheets) => {
            give_way(progress, plain);
            for (index, sheet) in sheets.iter().enumerate() {
                if index > 0 {
                    gap()?;
                }
                crate::terminal::print(sheet, Stream::Output, plain)?;
            }
            Ok(())
        }
        Err(error) => Err(stopped(progress, error, surface)),
    }
}

/// The sheets of the shaders `wanted` names in the archive at `path`, or
/// among the kept programs of `config`, the work counted on `progress`'s
/// stages; each built on the card with `check`.
///
/// # Errors
///
/// Returns an error when the archive cannot be read, nothing matches, a
/// kept program cannot be read, no Direct3D 12 device can be made for
/// `check`, or a match does not unpack or decode.
fn sheets(
    config: &Config,
    path: &Path,
    wanted: &str,
    check: bool,
    progress: &Progress,
) -> Result<Vec<Sheet>> {
    let reading = progress.stage(0);
    let data = failing(&reading, read(path, &reading))?;
    let wanted = wanted.to_ascii_lowercase();
    let records = find(&data, &wanted, &progress.stage(1));
    let kept = if records.is_empty() && digest_like(&wanted) {
        kept_paths(config, &wanted)
    } else {
        Vec::new()
    };
    let matches = (records.len() + kept.len()) as u64;
    if matches == 0 {
        bail!(
            "no shader in {ARCHIVE} or among the kept programs has {wanted} in its name or \
             starting its digest"
        );
    }
    let kept = kept
        .iter()
        .take(SHOWN.saturating_sub(records.len()))
        .map(|path| read_kept(path))
        .collect::<Result<Vec<Kept>>>()?;
    let pack_bytes = pack::find(&data).ok();
    let pack = pack_bytes
        .as_deref()
        .and_then(|bytes| Pack::parse(bytes).ok());
    let gpu = Gpu::new().ok();
    let card = if check {
        Some(gpu.as_ref().context("creating a Direct3D 12 device")?)
    } else {
        None
    };
    let translator = Translator::open(&config.cache_dir(), gpu.as_ref());
    let showing = Showing {
        config,
        pack: pack.as_ref(),
        card,
        translator: &translator,
    };
    let records = &records[..records.len().min(SHOWN)];
    let containers = records.len() + kept.iter().filter(|kept| !kept.parts()).count();
    let mut counts = Counts {
        translating: progress.stage(2),
        building: check.then(|| progress.stage(3)),
        refused: 0,
        unbuilt: 0,
    };
    counts.begin(containers as u64);
    let made = showing.each(records, &kept, &mut counts);
    counts.end(made.is_ok());
    let context = panel::counted(matches, "match", "matches");
    let hint = if check { "" } else { HINT };
    Ok(made?
        .into_iter()
        .zip(1_u64..)
        .map(|(sheet, place)| {
            sheet.context(&context).footer(
                vec![plain(format!(
                    "{} of {} shown",
                    grouped(place),
                    grouped(matches)
                ))],
                hint,
            )
        })
        .collect())
}

/// The records of `data` whose name holds `wanted`, or, when none does
/// and `wanted` reads as the start of a digest, those whose container's
/// digest starts with it; the search counted on `stage`.
fn find<'a>(data: &'a [u8], wanted: &str, stage: &progress::Stage) -> Vec<Record<'a>> {
    let records: Vec<Record<'a>> = archive::records(data).collect();
    let total = records.len() as u64;
    stage.begin(total);
    let mut matching: Vec<Record<'a>> = records
        .iter()
        .filter(|record| {
            record
                .name
                .is_some_and(|name| name.to_ascii_lowercase().contains(wanted))
        })
        .copied()
        .collect();
    if matching.is_empty() && digest_like(wanted) {
        for record in &records {
            stage.show(&label(record));
            if record
                .unpack()
                .is_ok_and(|container| digest_text(&container).starts_with(wanted))
            {
                matching.push(*record);
            }
            stage.advance(1);
        }
    }
    stage.reach(total);
    stage.finish();
    matching
}

/// Whether `wanted` reads as the start of a digest: eight hexadecimal
/// digits or more.
fn digest_like(wanted: &str) -> bool {
    wanted.len() >= 8 && wanted.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A program a run with `RAVANA_KEEP_PROGRAMS=1` kept.
#[derive(Debug)]
struct Kept {
    /// Its name on its sheet.
    name: String,
    /// The digest of its container.
    digest: [u8; 16],
    /// A container, or a compute stage's parts as an `FSPX` part.
    bytes: Vec<u8>,
}

impl Kept {
    /// Whether it holds a compute stage's parts rather than a container.
    fn parts(&self) -> bool {
        self.bytes.starts_with(PARTS)
    }
}

/// The files of the programs runs with `RAVANA_KEEP_PROGRAMS=1` kept in
/// the cache of `config` whose digest starts with `wanted`, sorted.
fn kept_paths(config: &Config, wanted: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(config.cache_dir().join("programs")) else {
        return Vec::new();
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
}

/// The kept program in the file at `path`, its digest read from the file's
/// name.
///
/// # Errors
///
/// Returns an error when the file cannot be read.
fn read_kept(path: &Path) -> Result<Kept> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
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
}

/// The stages counting the containers translated and the pipelines built,
/// and what was refused.
#[derive(Debug)]
struct Counts {
    /// The stage counting the containers translated.
    translating: Arc<progress::Stage>,
    /// The stage counting the pipelines built, when asked.
    building: Option<Arc<progress::Stage>>,
    /// The containers the translator refused.
    refused: u64,
    /// The pipelines the card refused.
    unbuilt: u64,
}

impl Counts {
    /// Begins both stages with `containers` to do.
    fn begin(&self, containers: u64) {
        self.translating.begin(containers);
        if let Some(building) = &self.building {
            building.begin(containers);
        }
    }

    /// Counts what became of a container, `made`.
    fn count(&mut self, made: Made) {
        if made.translated {
            self.translating.advance(1);
        } else {
            self.refused += 1;
        }
        match (made.built, &self.building) {
            (Some(true), Some(building)) => building.advance(1),
            (Some(false), _) => self.unbuilt += 1,
            _ => {}
        }
    }

    /// Ends both stages: well, or short by what was refused, when the work
    /// is `done`; failed when it is not.
    fn end(&self, done: bool) {
        let stages = std::iter::once((&self.translating, self.refused)).chain(
            self.building
                .iter()
                .map(|building| (building, self.unbuilt)),
        );
        for (stage, refused) in stages {
            match (done, refused) {
                (false, _) => stage.fail(),
                (true, 0) => stage.finish(),
                (true, refused) => stage.short(&format!("{} refused", grouped(refused))),
            }
        }
    }
}

/// What became of a container shown: whether it was translated, and when
/// asked whether its pipeline was built; none for a geometry program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Made {
    /// Whether it was translated.
    translated: bool,
    /// Whether the card built its pipeline, when asked.
    built: Option<bool>,
}

/// What the sheets are made with.
#[derive(Debug, Clone, Copy)]
struct Showing<'a> {
    /// Ravana's configuration.
    config: &'a Config,
    /// The game's pipeline pack, when found.
    pack: Option<&'a Pack<'a>>,
    /// The graphics card each translation is built on, when asked.
    card: Option<&'a Gpu>,
    /// The fresh translator each container is translated with.
    translator: &'a Translator,
}

impl Showing<'_> {
    /// The sheet of each of `records` and `kept`, what became of each
    /// counted in `counts`.
    ///
    /// # Errors
    ///
    /// Returns an error when one of them does not unpack, read or decode,
    /// or a PC program cannot be written.
    fn each(
        &self,
        records: &[Record<'_>],
        kept: &[Kept],
        counts: &mut Counts,
    ) -> Result<Vec<Sheet>> {
        let mut sheets = Vec::new();
        for record in records {
            let name = label(record);
            counts.translating.show(&name);
            let container = record
                .unpack()
                .with_context(|| format!("unpacking {name}"))?;
            let (sheet, made) = self.container(&name, &container)?;
            counts.count(made);
            sheets.push(sheet);
        }
        for kept in kept {
            if kept.parts() {
                let programs = native::programs(&kept.bytes)
                    .with_context(|| format!("reading the programs of {}", kept.name))?;
                sheets.push(parts(&kept.name, &kept.digest, &programs, self.pack)?.sheet());
            } else {
                counts.translating.show(&kept.name);
                let (sheet, made) = self.container(&kept.name, &kept.bytes)?;
                counts.count(made);
                sheets.push(sheet);
            }
        }
        Ok(sheets)
    }

    /// The sheet of the container `bytes` of the shader `name`: each of its
    /// programs, what it reads and writes, and its translation; and what
    /// became of it.
    ///
    /// # Errors
    ///
    /// Returns an error when the container or a program does not read or
    /// decode, or the PC program cannot be written.
    fn container(&self, name: &str, bytes: &[u8]) -> Result<(Sheet, Made)> {
        let digest = digest_of(bytes);
        let parsed = Container::parse(bytes).with_context(|| format!("reading {name}"))?;
        let signatures =
            signatures_of(&parsed).with_context(|| format!("reading the signatures of {name}"))?;
        let programs = [Tag::DXIL, Tag::STAT, Tag::ACCC]
            .into_iter()
            .find_map(|tag| parsed.part(tag))
            .map(native::programs)
            .transpose()
            .with_context(|| format!("reading the programs of {name}"))?
            .unwrap_or_default();
        let mut parts = parts(name, &digest, &programs, self.pack)?;
        parts.signatures = signature_rows(&signatures);
        let (rows, made) = self.translated(name, bytes)?;
        parts.last.extend(rows);
        Ok((parts.sheet(), made))
    }

    /// The rows of translating the container `container`, of the shader
    /// `name`: where its PC program went, its size and whether the cache
    /// kept it before, and on the card, when asked, how its pipeline was
    /// built; or why it is not translated. What became of it.
    ///
    /// # Errors
    ///
    /// Returns an error when the PC program cannot be written.
    fn translated(&self, name: &str, container: &[u8]) -> Result<(Vec<Row>, Made)> {
        let (result, kept_before) = self.translator.translate(container);
        let program = match result {
            Ok(program) => program,
            Err(reason) => return Ok((vec![refused_row(&reason)], Made::default())),
        };
        let folder = self.config.cache_dir().join("translated");
        self.config.create_dir(&folder)?;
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
        let path = folder.join(format!("{file}_{}.dxil", program.kind.model_name()));
        std::fs::write(&path, &program.finished.container)
            .with_context(|| format!("writing {}", path.display()))?;
        let mut rows = vec![translated_row(
            &path,
            program.finished.container.len() as u64,
            kept_before,
        )];
        let mut made = Made {
            translated: true,
            built: None,
        };
        if let Some(gpu) = self.card {
            let (row, built) = build(gpu, &program);
            rows.push(row);
            made.built = built;
        }
        Ok((rows, made))
    }
}

/// Builds the pipeline of `program` on `gpu`: the row saying how long it
/// took and how much of it creating the pipeline took, that a geometry
/// program is not built alone, or why the card refused it; and whether it
/// was built, none for a geometry program.
fn build(gpu: &Gpu, program: &HostProgram) -> (Row, Option<bool>) {
    let started = Instant::now();
    let built = translation::build(gpu, program);
    let took = started.elapsed();
    let made = match &built {
        Ok(Some(_)) => Some(true),
        Ok(None) => None,
        Err(_) => Some(false),
    };
    (
        built_row(built.map_err(|error| translation::reason(&error)), took),
        made,
    )
}

/// The row of a build that took `took`: how much of it creating the
/// pipeline took, that a geometry program is not built alone, or why the
/// card refused it.
fn built_row(built: Result<Option<Duration>, String>, took: Duration) -> Row {
    match built {
        Ok(Some(created_in)) => Row::status(
            Mark::Done,
            "built",
            vec![
                quiet("on the card in "),
                plain(build_time(took)),
                quiet(", "),
                plain(created(created_in)),
                quiet(" of it creating the pipeline"),
            ],
        ),
        Ok(None) => Row::status(
            Mark::Info,
            "built",
            vec![plain("not built"), quiet(": a geometry program")],
        ),
        Err(reason) => Row::status(
            Mark::Failed,
            "built",
            vec![plain(format!(
                "the card refused it after {}: {}",
                duration(took),
                panel::clean(&reason.replace('\n', " "))
            ))],
        ),
    }
}

/// How long a build on the card took, as people read a time, rounded up
/// to what it shows so that the part of it creating the pipeline is never
/// more: 0.4 s, 3.6 s, 34 s.
fn build_time(took: Duration) -> String {
    let millis = took.as_micros().div_ceil(1_000);
    let step = if millis < 10_000 { 100 } else { 1_000 };
    duration(Duration::from_millis(
        u64::try_from(millis.div_ceil(step) * step).unwrap_or(u64::MAX),
    ))
}

/// How long creating one pipeline took: to the nearest tenth of a
/// millisecond under a second, 52.1 ms, else as [`time`] gives it.
fn created(value: Duration) -> String {
    let tenths = (value.as_micros() + 50) / 100;
    if tenths < 10_000 {
        format!("{}.{} ms", tenths / 10, tenths % 10)
    } else {
        time(value)
    }
}

/// The row of a container the translator refused for `reason`.
fn refused_row(reason: &str) -> Row {
    Row::status(
        Mark::Failed,
        "translated",
        vec![plain(format!(
            "not translated: {}",
            panel::clean(&reason.replace('\n', " "))
        ))],
    )
}

/// The row of a translation kept at `path`, `size` bytes of PC program,
/// which the cache kept before when `kept_before`.
fn translated_row(path: &Path, size: u64, kept_before: bool) -> Row {
    Row::status(
        Mark::Done,
        "translated",
        vec![
            plain(crate::words::shown_path(path)),
            dot(),
            plain(bytes(size)),
            quiet(" of PC program · "),
            plain(if kept_before {
                "kept before"
            } else {
                "made now"
            }),
        ],
    )
}

/// A shader's sheet in the making.
#[derive(Debug, Default)]
struct Parts {
    /// A header row for each program: the shader's name, the program's
    /// stage and its waves.
    programs: Vec<Vec<Piece>>,
    /// The header rows of what the container reads and writes.
    signatures: Vec<(&'static str, Vec<Piece>)>,
    /// A header row for each program: its registers and the size of its
    /// code.
    sizes: Vec<Vec<Piece>>,
    /// Each program's blocks: where its inputs arrive, its code, and each
    /// code the pack holds in its place.
    blocks: Vec<Vec<Row>>,
    /// The last block: what the pack holds of each program, and the
    /// translation.
    last: Vec<Row>,
}

impl Parts {
    /// The sheet the parts make.
    fn sheet(self) -> Sheet {
        let mut sheet = Sheet::new(WORDS);
        for value in self.programs {
            sheet = sheet.label("program", value);
        }
        for (label, value) in self.signatures {
            sheet = sheet.label(label, value);
        }
        for value in self.sizes {
            sheet = sheet.label("size", value);
        }
        for block in self.blocks {
            sheet = sheet.block(block);
        }
        sheet.block(self.last)
    }
}

/// The parts of the sheet of `programs`, of the shader `name`, whose
/// container has digest `digest`: each program's header rows, where its
/// inputs arrive, its code, and what `pack` holds of it; each named by its
/// stage where there are several.
///
/// # Errors
///
/// Returns an error when a program's code, or code the pack holds in its
/// place, does not decode.
fn parts(
    name: &str,
    digest: &[u8; 16],
    programs: &[Program],
    pack: Option<&Pack<'_>>,
) -> Result<Parts> {
    let several = programs.len() > 1;
    let mut parts = Parts::default();
    for program in programs {
        let stage = stage_words(program.stage);
        parts.programs.push(vec![
            plain(panel::clean(name)),
            dot(),
            plain(stage),
            dot(),
            plain(format!("wave{}", if program.wave64 { 64 } else { 32 })),
        ]);
        let mut size = if several {
            vec![plain(stage), dot()]
        } else {
            Vec::new()
        };
        size.extend([
            plain(program.vgprs.to_string()),
            quiet(" VGPRs · "),
            plain(program.sgprs.to_string()),
            quiet(" SGPRs · "),
            plain(bytes(program.code.len() as u64)),
            quiet(" of code"),
        ]);
        parts.sizes.push(size);
        parts.blocks.push(arrivals(program));
        let mut code = Vec::new();
        if several {
            code.push(Row::text(vec![quiet(format!("the {stage} program"))]));
        }
        code.extend(
            listing(&program.patched_code(), program.wave64)
                .with_context(|| format!("decoding {name}"))?,
        );
        parts.blocks.push(code);
        let (row, others) = pack_rows(pack, digest, program, several)?;
        parts.blocks.extend(others);
        parts.last.push(row);
    }
    Ok(parts)
}

/// What the pipeline pack's records compiled from the container of
/// `digest` hold for `program`'s stage: a row saying how many carry the
/// container's own code and how many other code, the stage first when the
/// container has `several` programs, and a block for each other code with
/// how many records hold it and its listing.
///
/// # Errors
///
/// Returns an error when another code does not decode.
fn pack_rows(
    pack: Option<&Pack<'_>>,
    digest: &[u8; 16],
    program: &Program,
    several: bool,
) -> Result<(Row, Vec<Vec<Row>>)> {
    let mut text = if several {
        vec![plain(stage_words(program.stage)), quiet(": ")]
    } else {
        Vec::new()
    };
    let Some(pack) = pack else {
        text.extend([plain("not found"), quiet(format!(" in {ARCHIVE}"))]);
        return Ok((Row::status(Mark::Info, "pack", text), Vec::new()));
    };
    let mut compiles: Vec<(&[u8], u64)> = Vec::new();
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
    let own: u64 = compiles
        .iter()
        .filter(|(code, _)| *code == program.code.as_slice())
        .map(|(_, count)| count)
        .sum();
    let mut blocks = Vec::new();
    let mut other = 0;
    for &(code, count) in compiles
        .iter()
        .filter(|(code, _)| *code != program.code.as_slice())
    {
        other += count;
        let mut rows = vec![Row::timed(
            Mark::Info,
            &grouped(count),
            &format!(
                "{} of the pack {} other code in place of the container's",
                noun(count, "record", "records"),
                noun(count, "holds", "hold")
            ),
            "",
        )];
        rows.extend(listing(code, program.wave64).context("decoding a pack compile")?);
        blocks.push(rows);
    }
    let (mark, words) = pack_words(own, other);
    text.extend(words);
    Ok((Row::status(mark, "pack", text), blocks))
}

/// What a pack row says of `own` records holding the container's own code
/// and `other` records holding other code, leaving out a part that counts
/// none, and its mark: done when every record holds the container's own
/// code.
fn pack_words(own: u64, other: u64) -> (Mark, Vec<Piece>) {
    let records = |count: u64| noun(count, "record", "records");
    if own == 0 && other == 0 {
        return (Mark::Info, vec![plain("no record"), quiet(" compiles it")]);
    }
    if other == 0 {
        return (
            Mark::Done,
            vec![
                plain(grouped(own)),
                quiet(format!(" {} · the container's own code", records(own))),
            ],
        );
    }
    let mut text = Vec::new();
    if own > 0 {
        text.extend([
            plain(grouped(own)),
            quiet(format!(
                " {} with the container's own code · ",
                records(own)
            )),
        ]);
    }
    text.extend([
        plain(grouped(other)),
        quiet(format!(" {} with other code", records(other))),
    ]);
    (Mark::Info, text)
}

/// Where `program`'s inputs and root parameters arrive, a row each: its
/// pixel attributes, its root parameters and the user-data dwords each
/// takes, and its vertex inputs.
fn arrivals(program: &Program) -> Vec<Row> {
    let mut rows = Vec::new();
    if let StageIo::Pixel { inputs, .. } = &program.io {
        rows.extend(inputs.iter().map(attribute_row));
    }
    rows.extend(program.layout.iter().map(root_row));
    if let StageIo::Vertex(vertex) = &program.io {
        rows.extend(vertex.inputs.iter().copied().map(input_row));
    }
    rows
}

/// The row of the pixel attribute `input`: the rows it reads, its
/// channels and how it is read.
fn attribute_row(input: &PixelInput) -> Row {
    let rows = if input.packed {
        format!("{} and {}", input.row, input.second_row)
    } else {
        input.row.to_string()
    };
    let mut text = vec![
        plain(format!("attribute {} to row {rows}", input.attribute)),
        dot(),
        plain(format!("mask {:#x}", input.mask)),
    ];
    for (on, words) in [
        (input.half, "16-bit"),
        (input.packed, "packed"),
        (input.flat, "flat"),
    ] {
        if on {
            text.extend([dot(), plain(words)]);
        }
    }
    Row::text(text)
}

/// The row of the root parameter `parameter`: its kind, slot and the
/// user-data dwords it takes, its offset in its table and its register.
fn root_row(parameter: &RootParameter) -> Row {
    Row::text(vec![
        plain(format!(
            "root {} slot {} to user dwords {}..{}",
            root_words(parameter.kind),
            parameter.slot,
            parameter.user_data,
            u32::from(parameter.user_data) + parameter.dwords
        )),
        dot(),
        plain(format!("table offset {}", parameter.table_offset)),
        dot(),
        plain(format!("register {}", parameter.base_register)),
    ])
}

/// The row of the vertex input `input`: what it is, its row, the register
/// it arrives in and its channels.
fn input_row(input: VertexInput) -> Row {
    Row::text(vec![
        plain(format!(
            "input {} row {} to v{}",
            usage_words(input.usage),
            input.row,
            input.vgpr
        )),
        dot(),
        plain(format!("mask {:#x}", input.mask)),
    ])
}

/// How a root parameter of `kind` reaches the program, in words.
fn root_words(kind: RootKind) -> String {
    match kind {
        RootKind::Constants => String::from("constants"),
        RootKind::Descriptor => String::from("descriptor"),
        RootKind::Table => String::from("table"),
        RootKind::StaticSampler => String::from("static sampler"),
        RootKind::ResourceHeap => String::from("resource heap"),
        RootKind::SamplerHeap => String::from("sampler heap"),
        RootKind::Other(raw) => format!("kind {raw}"),
    }
}

/// What an input of `usage` is, in words.
fn usage_words(usage: Usage) -> String {
    match usage {
        Usage::Generic => String::from("generic"),
        Usage::ClipDistance => String::from("clip distance"),
        Usage::CullDistance => String::from("cull distance"),
        Usage::Other(raw) => format!("usage {raw}"),
    }
}

/// The header rows of what `signatures` say a container reads, writes,
/// and writes per primitive.
fn signature_rows(signatures: &Signatures) -> Vec<(&'static str, Vec<Piece>)> {
    let mut rows = Vec::new();
    if !signatures.input.elements.is_empty() {
        rows.push(("reads", elements(&signatures.input)));
    }
    if !signatures.output.elements.is_empty() {
        rows.push(("writes", elements(&signatures.output)));
    }
    if !signatures.primitive.elements.is_empty() {
        let mut value = vec![quiet("per primitive: ")];
        value.extend(elements(&signatures.primitive));
        rows.push(("writes", value));
    }
    rows
}

/// The elements of `signature`, each its name and index, register and
/// channels, between quiet dots.
fn elements(signature: &Signature) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (index, element) in signature.elements.iter().enumerate() {
        if index > 0 {
            pieces.push(dot());
        }
        let channels: String = ['x', 'y', 'z', 'w']
            .into_iter()
            .zip(0..4)
            .filter(|&(_, bit)| element.mask & 1 << bit != 0)
            .map(|(name, _)| name)
            .collect();
        let place = match element.register {
            Some(register) if channels.is_empty() => format!("r{register}"),
            Some(register) => format!("r{register}.{channels}"),
            None => channels,
        };
        pieces.push(plain(panel::clean(
            format!("{}{} {place}", element.name, element.index).trim_end(),
        )));
    }
    pieces
}

/// The machine code `code`, run `wave64` wide, as rows: each
/// instruction's offset quietly, then its dwords and its text; where code
/// is not reached, how many bytes.
///
/// # Errors
///
/// Returns an error when the code does not decode.
fn listing(code: &[u8], wave64: bool) -> Result<Vec<Row>, IsaError> {
    let mut rows = Vec::new();
    let mut expected = 0;
    for instruction in isa::decode(code)? {
        let offset = instruction.offset as usize;
        if offset > expected {
            rows.push(Row::text(vec![quiet(format!(
                "{} bytes not reached",
                grouped((offset - expected) as u64)
            ))]));
        }
        let words: Vec<String> = instruction
            .words()
            .iter()
            .map(|word| format!("{word:08x}"))
            .collect();
        rows.push(Row::text(vec![
            quiet(format!("{offset:06x}  ")),
            plain(format!("{}  {}", words.join(" "), instruction.text(wave64))),
        ]));
        expected = instruction.next();
    }
    Ok(rows)
}

/// The signatures a container's parts hold, empty where it has none.
///
/// # Errors
///
/// Returns an error when a signature part is damaged.
fn signatures_of(container: &Container<'_>) -> Result<Signatures, ShaderError> {
    let read = |tag: Tag| container.part(tag).map(Signature::parse).transpose();
    Ok(Signatures {
        input: read(Tag::ISG1)?.unwrap_or_default(),
        output: read(Tag::OSG1)?.unwrap_or_default(),
        primitive: read(Tag::PSG1)?.unwrap_or_default(),
    })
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

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::time::Duration;

    use ravana_core::panel::{
        self, COLOURED, Glyphs, Mark, NARROWEST, PLAIN, frame_width, square_glyph, stray_glyphs,
        visible_width,
    };
    use ravana_core::sheet::Sheet;
    use ravana_shader::native::{
        PixelInput, Program, RootKind, RootParameter, Stage, StageIo, Usage, Vertex, VertexInput,
    };
    use ravana_shader::signature::{Signature, SignatureElement, Signatures};

    use super::{
        HINT, Parts, WORDS, arrivals, built_row, created, listing, pack_words, parts, refused_row,
        root_row, signature_rows, translated_row,
    };
    use crate::guard::WIDEST;
    use crate::shaders::plain;

    /// The header of the mockup's pixel program, and where its attribute
    /// and root parameters arrive: 80 columns wide, without colour, in the
    /// square set.
    const DRAWN: &str = "\
┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 1.0.0 · shader code                                           1 match │
├──────────────────────────────────────────────────────────────────────────────┤
│ program   PS_Example_0123abcd_Wrapped · pixel · wave64                       │
│ reads     TEXCOORD0 r0.xy · TEXCOORD1 r1.xyzw                                │
│ writes    SV_Target0 r0.xyzw                                                 │
│ size      48 VGPRs · 24 SGPRs · 12.3 KiB of code                             │
├──────────────────────────────────────────────────────────────────────────────┤
│ attribute 0 to row 0 · mask 0x3                                              │
│ root table slot 0 to user dwords 0..1 · table offset 0 · register 0          │
│ root static sampler slot 1 to user dwords 2..6 · table offset 0 · register 0 │
├──────────────────────────────────────────────────────────────────────────────┤
│ 000000  bf8c0070  s_waitcnt vmcnt(0) lgkmcnt(0)                              │
│ 000004  bf800000  s_nop                                                      │";

    /// The last block of the mockup and its footer, above the frame's
    /// bottom.
    const TAIL: &str = "\
├──────────────────────────────────────────────────────────────────────────────┤
│ » pack        not found in shaders.rpf                                       │
│ √ translated  %LOCALAPPDATA%\\Ravana\\cache\\translated\\                        │
│               PS_Example_0123abcd_Wrapped_ps.dxil · 18.2 KiB of PC program · │
│               made now                                                       │
│ √ built       on the card in 0.4 s, 52.1 ms of it creating the pipeline      │
├──────────────────────────────────────────────────────────────────────────────┤
│ 1 of 1 shown                                   --check builds it on the card │";

    /// `words` as the little-endian bytes of machine code.
    fn code(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// A signature of `elements`, each a name, an index, a register and a
    /// mask.
    fn signature(elements: &[(&str, u32, u32, u8)]) -> Signature {
        Signature {
            elements: elements
                .iter()
                .map(|&(name, index, register, mask)| SignatureElement {
                    stream: 0,
                    name: name.to_owned(),
                    index,
                    system_value: 0,
                    component: 3,
                    register: Some(register),
                    mask,
                    used: mask,
                    precision: 0,
                })
                .collect(),
        }
    }

    /// A root parameter of `kind` in `slot`, taking `dwords` user-data
    /// dwords from `user_data`.
    fn root(kind: RootKind, slot: u8, user_data: u8, dwords: u32) -> RootParameter {
        RootParameter {
            kind,
            table_offset: 0,
            dwords,
            base_register: 0,
            user_data,
            slot,
        }
    }

    /// The mockup's pixel program: an attribute, a table and a static
    /// sampler, and 12.3 KiB of code that waits and then idles.
    fn pixel() -> Program {
        let mut words = vec![0xBF8C_0070];
        words.resize(3_149, 0xBF80_0000);
        Program {
            stage: Stage::Ps,
            wave64: true,
            vgprs: 48,
            sgprs: 24,
            lds_bytes: 0,
            layout: vec![
                root(RootKind::Table, 0, 0, 1),
                root(RootKind::StaticSampler, 1, 2, 4),
            ],
            bindings: Vec::new(),
            io: StageIo::Pixel {
                inputs: vec![PixelInput {
                    usage: Usage::Generic,
                    row: 0,
                    mask: 3,
                    attribute: 0,
                    flat: false,
                    half: false,
                    packed: false,
                    second_row: 0,
                }],
                input_address: 0,
                shader_control: 0,
                patches: Vec::new(),
            },
            code: code(&words),
        }
    }

    /// The lines `rows` show for scripts, one a row.
    fn shown(rows: &[ravana_core::sheet::Row]) -> Vec<String> {
        rows.iter()
            .flat_map(ravana_core::sheet::Row::lines)
            .collect()
    }

    /// The sheet of `parts` as the one match there is, a translation and
    /// a build on the card added to its last block.
    fn finished(mut parts: Parts) -> Sheet {
        parts.last.push(translated_row(
            Path::new(
                r"%LOCALAPPDATA%\Ravana\cache\translated\PS_Example_0123abcd_Wrapped_ps.dxil",
            ),
            18_637,
            false,
        ));
        parts.last.push(built_row(
            Ok(Some(Duration::from_micros(52_100))),
            Duration::from_millis(400),
        ));
        parts
            .sheet()
            .context("1 match")
            .footer(vec![plain("1 of 1 shown")], HINT)
    }

    /// The sheet of the mockup's pixel program: what it reads and writes,
    /// translated and built on the card.
    fn example() -> Sheet {
        let mut made = parts("PS_Example_0123abcd_Wrapped", &[0; 16], &[pixel()], None).unwrap();
        made.signatures = signature_rows(&Signatures {
            input: signature(&[("TEXCOORD", 0, 0, 0x3), ("TEXCOORD", 1, 1, 0xf)]),
            output: signature(&[("SV_Target", 0, 0, 0xf)]),
            primitive: Signature::default(),
        });
        finished(made)
    }

    /// A vertex program with root parameters of every kind the pixel
    /// program lacks and inputs of every usage.
    fn vertex() -> Program {
        Program {
            stage: Stage::Vs,
            io: StageIo::Vertex(Vertex {
                inputs: [
                    Usage::Generic,
                    Usage::ClipDistance,
                    Usage::CullDistance,
                    Usage::Other(9),
                ]
                .into_iter()
                .zip(0..)
                .map(|(usage, row)| VertexInput {
                    usage,
                    row,
                    mask: 0xf,
                    vgpr: 4 * row,
                })
                .collect(),
                outputs: Vec::new(),
                user_sgprs: 0,
                fetch: false,
                vgpr_components: 0,
                clip_control: 0,
            }),
            layout: [
                RootKind::Constants,
                RootKind::Descriptor,
                RootKind::ResourceHeap,
                RootKind::SamplerHeap,
                RootKind::Other(7),
            ]
            .into_iter()
            .zip(0..)
            .map(|(kind, slot)| root(kind, slot, 2 * slot, 2))
            .collect(),
            ..pixel()
        }
    }

    /// The code's sheet is drawn in words as the mockup has it: the
    /// program's stage and waves, what it reads and writes and its sizes
    /// in the header, where its attribute and root parameters arrive, its
    /// listing with offsets, dwords and text, what the pack holds, the
    /// translation and the build; every line the frame's width at every
    /// width a frame takes, coloured or not, in glyphs of the sets, and no
    /// name the code gives its kinds in sight.
    #[test]
    fn show_words() {
        let sheet = example();
        let square: Vec<String> = sheet
            .framed(81, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect();
        let text = square.join("\n");
        let bottom = panel::bottom(80, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.starts_with(DRAWN), "{text}");
        assert!(text.ends_with(&format!("{TAIL}\n{bottom}")), "{text}");
        for line in &square {
            assert!(line.chars().all(square_glyph), "{line}");
        }
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in sheet.framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                    assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{line}");
                }
            }
        }
        let said = format!(
            "{}\n{}",
            sheet.lines().join("\n"),
            shown(&arrivals(&vertex())).join("\n")
        );
        for name in [
            "StaticSampler",
            "Other(",
            "ClipDistance",
            "Generic",
            "Table",
            " PS ",
        ] {
            assert!(!said.contains(name), "{name}: {said}");
        }
        assert_eq!(stray_glyphs(include_str!("show.rs")), Vec::<char>::new());
    }

    /// A root parameter and an instruction of three dwords too long for
    /// their line wrap under the text of status rows, framed without the
    /// credits at every width from the narrowest frame to 104 columns and
    /// compact from 40 columns, so that no line but a row's first starts at
    /// the row's start.
    #[test]
    fn long_rows_hang() {
        let mut rows = vec![root_row(&RootParameter {
            base_register: 28,
            ..root(RootKind::StaticSampler, 12, 0, 0)
        })];
        rows.extend(listing(&code(&[0xF090_070A, 0x0101_6B6D, 0x0000_6C6B]), true).unwrap());
        assert_eq!(
            shown(&rows),
            [
                "root static sampler slot 12 to user dwords 0..0 · table offset 0 · register 28",
                "000000  f090070a 01016b6d 00006c6b  image_sample_l v[107:109], [v109, v107, \
                 v108], s[4:11], s[32:35] dmask:0x7 dim:SQ_RSRC_IMG_2D",
            ]
        );
        let count = rows.len();
        let sheet = Sheet::new(WORDS).block(rows).credits(false);
        for columns in 40..=105 {
            let lines: Vec<String> = if frame_width(columns).is_some() {
                sheet
                    .framed(columns, &PLAIN)
                    .iter()
                    .filter(|line| line.starts_with('│'))
                    .map(|line| line.chars().skip(2).collect())
                    .collect()
            } else {
                sheet.compact(columns, &PLAIN)
            };
            let starts = lines[1..]
                .iter()
                .filter(|line| !line.starts_with(' '))
                .count();
            assert_eq!(starts, count, "{columns}: {lines:#?}");
            assert!(lines.len() > count + 1, "{columns}: {lines:#?}");
        }
    }

    /// The pack row counts records in words and leaves out a part that
    /// counts none; creating a pipeline is timed in tenths of a millisecond
    /// under a second, and the build it is part of rounded up, so that the
    /// part is never said to be more than the whole.
    #[test]
    fn pack_and_build_words() {
        let said = |own, other| {
            let (mark, text) = pack_words(own, other);
            let text: String = text.iter().map(|(_, text)| text.as_str()).collect();
            (mark, text)
        };
        for (own, other, mark, text) in [
            (0, 0, Mark::Info, "no record compiles it"),
            (12, 0, Mark::Done, "12 records · the container's own code"),
            (0, 1, Mark::Info, "1 record with other code"),
            (
                3,
                1,
                Mark::Info,
                "3 records with the container's own code · 1 record with other code",
            ),
            (
                1,
                2,
                Mark::Info,
                "1 record with the container's own code · 2 records with other code",
            ),
        ] {
            assert_eq!(said(own, other), (mark, String::from(text)));
        }
        assert_eq!(created(Duration::from_micros(52_100)), "52.1 ms");
        assert_eq!(created(Duration::from_micros(999_940)), "999.9 ms");
        assert_eq!(created(Duration::from_micros(999_960)), "1.0 s");
        assert_eq!(created(Duration::from_millis(1_890)), "1.9 s");
        for (took, part, said) in [
            (440, 430, "0.5 s, 430.0 ms"),
            (3_580, 3_560, "3.6 s, 3.6 s"),
            (33_600, 33_550, "34 s, 34 s"),
        ] {
            assert_eq!(
                shown(&[built_row(
                    Ok(Some(Duration::from_millis(part))),
                    Duration::from_millis(took),
                )]),
                [format!(
                    "√ built       on the card in {said} of it creating the pipeline"
                )]
            );
        }
    }

    /// Root parameters and inputs of every kind arrive in words, and a
    /// pixel attribute says how it is read.
    #[test]
    fn arrivals_in_words() {
        let mut lines = shown(&arrivals(&vertex()));
        lines.extend(shown(&arrivals(&Program {
            io: StageIo::Pixel {
                inputs: vec![PixelInput {
                    usage: Usage::Generic,
                    row: 2,
                    mask: 0xf,
                    attribute: 1,
                    flat: true,
                    half: true,
                    packed: true,
                    second_row: 3,
                }],
                input_address: 0,
                shader_control: 0,
                patches: Vec::new(),
            },
            layout: Vec::new(),
            ..pixel()
        })));
        assert_eq!(
            lines,
            [
                "root constants slot 0 to user dwords 0..2 · table offset 0 · register 0",
                "root descriptor slot 1 to user dwords 2..4 · table offset 0 · register 0",
                "root resource heap slot 2 to user dwords 4..6 · table offset 0 · register 0",
                "root sampler heap slot 3 to user dwords 6..8 · table offset 0 · register 0",
                "root kind 7 slot 4 to user dwords 8..10 · table offset 0 · register 0",
                "input generic row 0 to v0 · mask 0xf",
                "input clip distance row 1 to v4 · mask 0xf",
                "input cull distance row 2 to v8 · mask 0xf",
                "input usage 9 row 3 to v12 · mask 0xf",
                "attribute 1 to row 2 and 3 · mask 0xf · 16-bit · packed · flat",
            ]
        );
    }

    /// A container of two programs names each by its stage: a program
    /// and a size row each, its code opened by its stage, and its pack
    /// row.
    #[test]
    fn names_several_programs() {
        let lines = parts(
            "GS_Pair_Wrapped",
            &[0; 16],
            &[
                Program {
                    stage: Stage::Es,
                    ..pixel()
                },
                Program {
                    stage: Stage::Gs,
                    ..pixel()
                },
            ],
            None,
        )
        .unwrap()
        .sheet()
        .lines();
        for line in [
            "program   GS_Pair_Wrapped · export · wave64",
            "program   GS_Pair_Wrapped · geometry · wave64",
            "size      geometry · 48 VGPRs · 24 SGPRs · 12.3 KiB of code",
            "the export program",
            "» pack        geometry: not found in shaders.rpf",
        ] {
            assert!(lines.contains(&String::from(line)), "{line}: {lines:#?}");
        }
    }

    /// A refusal says why, the card's with how long it tried, a geometry
    /// program says it is not built alone, and code past its end is a
    /// listing row like any other.
    #[test]
    fn refusals_in_words() {
        assert_eq!(
            shown(&[refused_row(
                "refused at byte 0x0: a container without a vertex program"
            )]),
            [
                "× translated  not translated: refused at byte 0x0: a container without a vertex \
              program"
            ]
        );
        assert_eq!(
            shown(&[built_row(
                Err(String::from("CreateGraphicsPipelineState: E_INVALIDARG")),
                Duration::from_millis(1_250),
            )]),
            [
                "× built       the card refused it after 1.2 s: CreateGraphicsPipelineState: \
              E_INVALIDARG"
            ]
        );
        assert_eq!(
            shown(&[built_row(Ok(None), Duration::ZERO)]),
            ["» built       not built: a geometry program"]
        );
        assert_eq!(
            shown(&listing(&code(&[0xBF81_0000]), false).unwrap()),
            ["000000  bf810000  s_endpgm"]
        );
    }

    /// The code of the mockup's pixel program, for the guard over every
    /// view.
    pub(crate) fn samples() -> Vec<Sheet> {
        vec![example()]
    }
}
