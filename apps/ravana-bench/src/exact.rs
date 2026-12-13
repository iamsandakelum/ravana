//! What the exact forms work follows over the corpus, with `ravana-bench
//! corpus <game folder> --exact <folder>`: every program lowered with a
//! form some lane may see differ from the console's, on a rung of the
//! ladder past the plain one, sampling an image at the level derivatives
//! give outside a pixel program, or widening a mask by quads in compute;
//! and every mesh program past the 32 KiB output cap with the pixel
//! programs the pipeline pack pairs it with, and what its outputs come to
//! kept to the columns each pixel program's own PC module reads. The rows
//! go to files in the folder, the counts after the corpus's report. Each
//! program translated whose key `RAVANA_BENCH_KEYS` names is written to
//! the folder `RAVANA_BENCH_SAVE` names as the runtime saves it: its
//! container as `<key>.<stage>.cdxil`, its translation as
//! `<key>.<stage>.dxil` and what that declares as `<key>.<stage>.txt`, for
//! a replacement to be written against.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};

use ravana_programs::container::{Container, Tag};
use ravana_programs::emit::ladder::Rung;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::native::{self, Stage, StageIo};
use ravana_programs::pack::{self, Pack, Slot};
use ravana_programs::signature::{Signature, SignatureElement};
use ravana_programs::{isa, lift};

/// The bytes of outputs a host's mesh group holds.
const OUTPUT_BYTES: u32 = 32 * 1024;

/// The bytes of an output component.
const COMPONENT_BYTES: u32 = 4;

/// The multiple the validator rounds a mesh program's maxima up to.
const COUNT_STEP: u32 = 32;

/// The file the listed programs go to.
const PROGRAMS: &str = "programs.tsv";

/// The file the mesh programs past the cap and their pairs go to.
const MESH_CAP: &str = "mesh-cap.tsv";

/// The mesh and pixel programs the pipeline pack pairs, by the digests
/// their containers' `HASH` parts hold.
#[derive(Debug, Default)]
pub(crate) struct Wanted {
    /// The pipelines of each pair of a mesh and a pixel program.
    pairs: BTreeMap<([u8; 16], [u8; 16]), u32>,
    /// The pixel programs paired with a mesh program.
    pixels: BTreeSet<[u8; 16]>,
    /// Whether the archive held a pack.
    found: bool,
}

impl Wanted {
    /// The pairs the pipeline pack inside the archive `archive` holds;
    /// none when it holds no pack.
    pub(crate) fn of(archive: &[u8]) -> Self {
        let mut wanted = Self::default();
        let Ok(bytes) = pack::find(archive) else {
            return wanted;
        };
        let Ok(pack) = Pack::parse(&bytes) else {
            return wanted;
        };
        wanted.found = true;
        for graphics in pack.graphics() {
            let digest = |wanted: Slot| {
                Slot::ALL
                    .iter()
                    .zip(&graphics.stages)
                    .find(|&(&slot, _)| slot == wanted)
                    .and_then(|(_, stage)| stage.as_ref())
                    .and_then(|stage| pack::stage_digest(stage.metadata))
            };
            if let (Some(mesh), Some(pixel)) = (digest(Slot::Geometry), digest(Slot::Pixel)) {
                *wanted.pairs.entry((mesh, pixel)).or_default() += 1;
                wanted.pixels.insert(pixel);
            }
        }
        wanted
    }
}

/// An element of a PC program's signature, as its part gives it.
#[derive(Debug, Clone)]
struct Element {
    /// The semantic name.
    name: String,
    /// The semantic index.
    index: u32,
    /// The system value; 0 for none.
    system: u32,
    /// The register; none for a value without one.
    register: Option<u32>,
    /// Its channels.
    mask: u8,
    /// For inputs the channels read.
    used: u8,
}

impl Element {
    /// The element `read` gives.
    fn of(read: &SignatureElement) -> Self {
        Self {
            name: read.name.clone(),
            index: read.index,
            system: read.system_value,
            register: read.register,
            mask: read.mask & 0xF,
            used: read.used & 0xF,
        }
    }

    /// Whether it is the element of `name` and `index`, the name's case
    /// aside.
    fn named(&self, name: &str, index: u32) -> bool {
        self.index == index && self.name.eq_ignore_ascii_case(name)
    }

    /// Its channels.
    fn columns(&self) -> u32 {
        self.mask.count_ones()
    }

    /// Its first channel.
    fn first(&self) -> u32 {
        self.mask.trailing_zeros().min(3)
    }
}

/// The elements of the signature part `tag` of the PC container `bytes`;
/// none where it has no such part or the part does not read.
fn elements(bytes: &[u8], tag: Tag) -> Vec<Element> {
    Container::parse(bytes)
        .ok()
        .and_then(|container| container.part(tag))
        .and_then(|part| Signature::parse(part).ok())
        .map_or_default(|signature| signature.elements.iter().map(Element::of).collect())
}

/// A listed program.
#[derive(Debug, Clone)]
struct Row {
    /// Its key, the first 16 hexadecimal digits of its container's hash,
    /// which the runtime's log names it by.
    short: String,
    /// Its container's digest.
    digest: [u8; 16],
    /// The digest its container's header carries, which the translator's
    /// tables of programs go by; zeros for data that is no container.
    header: [u8; 16],
    /// Its record's name.
    name: String,
    /// Its stage.
    stage: &'static str,
    /// Whether it runs 64 lanes to a wave.
    wave64: bool,
    /// The threads of its group: a compute program's dispatch, a mesh
    /// program's group; 1 for the rest.
    threads: u32,
    /// Its VGPRs.
    vgprs: u16,
    /// The bytes of its translation's container.
    bytes: usize,
    /// The rung it was lowered on.
    rung: &'static str,
    /// The forms some lane may see differ from the console's.
    inexact: Vec<&'static str>,
    /// Its image samples at the level derivatives give, outside a pixel
    /// program.
    implicit: u32,
    /// Its masks widened by quads, in compute.
    quads: u32,
    /// Whether its mesh outputs pass the cap.
    capped: bool,
}

/// A mesh program past the output cap.
#[derive(Debug, Clone)]
struct Mesh {
    /// Its record's name.
    name: String,
    /// Its threads.
    threads: u32,
    /// The most vertices it writes.
    vertices: u32,
    /// The most primitives it writes.
    primitives: u32,
    /// Its per-vertex outputs, as its PC module declares them.
    outputs: Vec<Element>,
    /// Its per-primitive outputs.
    per_primitive: Vec<Element>,
    /// The forms some lane may see differ from the console's.
    inexact: Vec<&'static str>,
}

/// A pixel program a mesh program is paired with.
#[derive(Debug, Clone)]
struct Pixel {
    /// Its record's name.
    name: String,
    /// Its inputs, as its PC module declares them.
    inputs: Vec<Element>,
}

/// What the corpus came to for the exact forms work, per worker and then
/// in all.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The programs listed.
    rows: Vec<Row>,
    /// The mesh programs past the cap, by digest.
    meshes: BTreeMap<[u8; 16], Mesh>,
    /// The pixel programs paired with a mesh program, by digest.
    pixels: BTreeMap<[u8; 16], Pixel>,
}

impl Found {
    /// Adds another worker's findings.
    pub(crate) fn merge(&mut self, other: Self) {
        self.rows.extend(other.rows);
        for (digest, mesh) in other.meshes {
            self.meshes.entry(digest).or_insert(mesh);
        }
        for (digest, pixel) in other.pixels {
            self.pixels.entry(digest).or_insert(pixel);
        }
    }

    /// Notes the program `program` of the container `data`, its record
    /// named `name`, translated as `translated` on `rung`, its mesh
    /// outputs past the cap where `capped`; `wanted` names the pixel
    /// programs to keep.
    pub(crate) fn note(
        &mut self,
        (data, name): (&[u8], &str),
        program: &native::Program,
        (translated, rung): (&HostProgram, Option<Rung>),
        capped: bool,
        wanted: &Wanted,
    ) {
        let digest = digest(data);
        let short = format!("{:016x}", lift::key(data));
        save(&short, program.stage, data, translated);
        let header = Container::parse(data).map_or([0; 16], |container| container.digest);
        let finished = &translated.finished;
        let (implicit, quads) = counted(program);
        let rung = rung.map_or("none", Rung::name);
        let listed = !finished.inexact.is_empty()
            || !matches!(rung, "plain" | "none")
            || implicit > 0
            || quads > 0
            || capped;
        if listed {
            self.rows.push(Row {
                short,
                digest,
                header,
                name: name.to_owned(),
                stage: program.stage.name(),
                wave64: program.wave64,
                threads: threads(program),
                vgprs: program.vgprs,
                bytes: finished.container.len(),
                rung,
                inexact: finished.inexact.clone(),
                implicit,
                quads,
                capped,
            });
        }
        if capped && let StageIo::Mesh(mesh) = &program.io {
            self.meshes.entry(digest).or_insert_with(|| Mesh {
                name: name.to_owned(),
                threads: mesh.threads,
                vertices: mesh.most_vertices,
                primitives: mesh.most_primitives,
                outputs: elements(&finished.container, Tag::OSG1),
                per_primitive: elements(&finished.container, Tag::PSG1),
                inexact: finished.inexact.clone(),
            });
        }
        if program.stage == Stage::Ps && wanted.pixels.contains(&digest) {
            self.pixels.entry(digest).or_insert_with(|| Pixel {
                name: name.to_owned(),
                inputs: elements(&finished.container, Tag::ISG1),
            });
        }
    }
}

/// The word the runtime names programs of `stage` by in the files it
/// saves; none for a stage it keeps no programs of.
const fn stage_word(stage: Stage) -> Option<&'static str> {
    match stage {
        Stage::Cs => Some("compute"),
        Stage::Ps => Some("pixel"),
        Stage::Vs => Some("vertex"),
        Stage::Ms => Some("mesh"),
        _ => None,
    }
}

/// Writes the container `data` of the program whose key is `short`, its
/// translation `translated` and what that declares to the folder
/// `RAVANA_BENCH_SAVE` names, when `RAVANA_BENCH_KEYS` names the program:
/// as the runtime saves them, `<short>.<stage>.cdxil`, `.dxil` and `.txt`.
/// A write that fails is said.
fn save(short: &str, stage: Stage, data: &[u8], translated: &HostProgram) {
    let (Some(folder), Ok(keys)) = (
        std::env::var_os("RAVANA_BENCH_SAVE"),
        std::env::var("RAVANA_BENCH_KEYS"),
    ) else {
        return;
    };
    let Some(word) = stage_word(stage) else {
        return;
    };
    if !keys
        .split(',')
        .any(|key| key.trim().eq_ignore_ascii_case(short))
    {
        return;
    }
    let folder = Path::new(&folder);
    let written = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(folder.join(format!("{short}.{word}.cdxil")), data))
        .and_then(|()| {
            std::fs::write(
                folder.join(format!("{short}.{word}.dxil")),
                &translated.finished.container,
            )
        })
        .and_then(|()| {
            std::fs::write(
                folder.join(format!("{short}.{word}.txt")),
                translated.interface() + "\n",
            )
        });
    if let Err(error) = written {
        eprintln!("{short}: not saved: {error}");
    }
}

/// The digest of the container `data`: its `HASH` part's, else the first
/// 16 bytes of its BLAKE3.
pub(crate) fn digest(data: &[u8]) -> [u8; 16] {
    Container::parse(data)
        .ok()
        .and_then(|container| container.hash())
        .unwrap_or_else(|| {
            let mut digest = [0_u8; 16];
            digest.copy_from_slice(&blake3::hash(data).as_bytes()[..16]);
            digest
        })
}

/// The threads of `program`'s group: a compute program's dispatch, a mesh
/// program's group, 1 for the rest.
fn threads(program: &native::Program) -> u32 {
    match &program.io {
        StageIo::Compute(dispatch) => dispatch.threads.iter().map(|&count| count.max(1)).product(),
        StageIo::Mesh(mesh) => mesh.threads,
        _ => 1,
    }
}

/// Whether the instruction `name` samples an image at the level
/// derivatives give: an `image_sample` with no level, level 0 or
/// gradients.
fn implicit_level(name: &str) -> bool {
    name.strip_prefix("image_sample").is_some_and(|rest| {
        !rest
            .split('_')
            .any(|part| matches!(part, "l" | "lz" | "d" | "cd"))
    })
}

/// The image samples at the level derivatives give of `program` outside a
/// pixel program, and its masks widened by quads in compute.
fn counted(program: &native::Program) -> (u32, u32) {
    let Ok(instructions) = isa::decode(&program.patched_code()) else {
        return (0, 0);
    };
    let mut implicit = 0;
    let mut quads = 0;
    for instruction in &instructions {
        let name = instruction.name();
        if program.stage != Stage::Ps && implicit_level(name) {
            implicit += 1;
        }
        if program.stage == Stage::Cs && name.starts_with("s_wqm") {
            quads += 1;
        }
    }
    (implicit, quads)
}

/// What a mesh program's outputs come to kept to the columns a pixel
/// program reads.
#[derive(Debug, Clone, Copy, Default)]
struct Fit {
    /// The per-vertex components kept.
    kept: u32,
    /// The elements left with no column read, dropped.
    dropped: u32,
    /// The elements losing trailing columns not read.
    trimmed: u32,
    /// The vertices the maxima come to.
    vertices: u32,
    /// The output bytes.
    bytes: u32,
    /// Whether every kept element has the pixel input's register and first
    /// column.
    linked: bool,
    /// The pixel program's inputs read that no output gives.
    unmatched: u32,
}

impl Fit {
    /// What `mesh`'s outputs come to kept to the columns `pixel` reads: a
    /// system value whole, another element to its last column read,
    /// dropped where none is; the maxima the console's where that fits,
    /// else at most the thread count.
    fn of(mesh: &Mesh, pixel: &Pixel) -> Self {
        let mut fit = Self {
            linked: true,
            ..Self::default()
        };
        for output in &mesh.outputs {
            if output.system != 0 {
                fit.kept += output.columns();
                continue;
            }
            let input = pixel
                .inputs
                .iter()
                .find(|input| input.named(&output.name, output.index));
            let read = input.map_or(0, |input| input.used & output.mask);
            let Some(input) = input.filter(|_| read != 0) else {
                fit.dropped += 1;
                continue;
            };
            let last = u8::BITS - 1 - read.leading_zeros();
            let kept = (last + 1).saturating_sub(output.first());
            fit.kept += kept;
            fit.trimmed += u32::from(kept < output.columns());
            fit.linked &= input.register == output.register && input.first() == output.first();
        }
        fit.unmatched = pixel
            .inputs
            .iter()
            .filter(|input| input.system == 0 && input.used != 0)
            .filter(|input| {
                !mesh
                    .outputs
                    .iter()
                    .any(|output| output.named(&input.name, input.index))
            })
            .count()
            .try_into()
            .unwrap_or(u32::MAX);
        let primitive: u32 = mesh.per_primitive.iter().map(Element::columns).sum();
        let size = |vertices: u32, primitives: u32| {
            COMPONENT_BYTES
                * (fit.kept * vertices.next_multiple_of(COUNT_STEP)
                    + primitive * primitives.next_multiple_of(COUNT_STEP))
        };
        let (mut vertices, mut primitives) = (mesh.vertices, mesh.primitives);
        if size(vertices, primitives) > OUTPUT_BYTES {
            vertices = vertices.min(mesh.threads);
            primitives = primitives.min(mesh.threads);
        }
        fit.vertices = vertices;
        fit.bytes = size(vertices, primitives);
        fit
    }

    /// Whether the outputs fit the cap.
    const fn fits(self) -> bool {
        self.bytes <= OUTPUT_BYTES
    }
}

/// `bytes` in lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Writes the listed programs of `found` to `folder`.
///
/// # Errors
///
/// Returns why the file cannot be written.
fn write_programs(folder: &Path, found: &Found) -> Result<()> {
    let mut rows = found.rows.clone();
    rows.sort_by(|a, b| (a.stage, &a.name).cmp(&(b.stage, &b.name)));
    let mut text = String::from(
        "short\tdigest\theader digest\tname\tstage\twave\tthreads\tvgprs\tbytes\trung\timplicit level samples\tquad masks\tpast the mesh cap\tinexact\n",
    );
    for row in &rows {
        let _ = writeln!(
            text,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            row.short,
            hex(&row.digest),
            hex(&row.header),
            row.name,
            row.stage,
            if row.wave64 { 64 } else { 32 },
            row.threads,
            row.vgprs,
            row.bytes,
            row.rung,
            row.implicit,
            row.quads,
            row.capped,
            row.inexact.join("; ")
        );
    }
    let path = folder.join(PROGRAMS);
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

/// The counts of the listed programs of `found`, as rows of the report.
fn program_counts(out: &mut String, found: &Found) {
    let mut implicit: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    let mut quads = (0_u32, 0_u32);
    for row in &found.rows {
        if row.implicit > 0 {
            let count = implicit.entry(row.stage).or_default();
            count.0 += 1;
            count.1 += row.implicit;
        }
        if row.quads > 0 {
            quads.0 += 1;
            quads.1 += row.quads;
        }
    }
    let stages: Vec<String> = implicit
        .iter()
        .map(|(stage, (programs, samples))| {
            format!("{stage} {programs} programs, {samples} samples")
        })
        .collect();
    let _ = writeln!(
        out,
        "  samples at the level derivatives give outside pixel programs: {}",
        if stages.is_empty() {
            "none".to_owned()
        } else {
            stages.join("; ")
        }
    );
    let _ = writeln!(
        out,
        "  masks widened by quads in compute: {} programs, {} instructions",
        quads.0, quads.1
    );
}

/// Writes the mesh programs past the cap of `found` with their pairs in
/// `wanted` to `folder`, and their counts as rows of the report.
///
/// # Errors
///
/// Returns why the file cannot be written.
fn write_meshes(out: &mut String, folder: &Path, found: &Found, wanted: &Wanted) -> Result<()> {
    let mut text = String::from(
        "mesh digest\tmesh\tcomponents\tpipelines\tpixel digest\tpixel\tkept\tdropped\ttrimmed\tvertices\tbytes\tfits\tlinked\tpixel reads no output gives\tmesh inexact\n",
    );
    let mut paired = 0_u32;
    let mut pipelines = 0_u32;
    let mut pairs = 0_u32;
    let mut fitting = 0_u32;
    let mut linked = 0_u32;
    let mut missing = 0_u32;
    let mut kept: Vec<u32> = Vec::new();
    let mut pixels: BTreeSet<[u8; 16]> = BTreeSet::new();
    let mut alone: Vec<&str> = Vec::new();
    for (mesh_digest, mesh) in &found.meshes {
        let components: u32 = mesh.outputs.iter().map(Element::columns).sum();
        let mine: Vec<(&[u8; 16], u32)> = wanted
            .pairs
            .range((*mesh_digest, [0; 16])..=(*mesh_digest, [0xFF; 16]))
            .map(|((_, pixel), &count)| (pixel, count))
            .collect();
        let inexact = mesh.inexact.join("; ");
        if mine.is_empty() {
            alone.push(&mesh.name);
            let _ = writeln!(
                text,
                "{}\t{}\t{components}\t0\t\t\t\t\t\t\t\t\t\t\t{inexact}",
                hex(mesh_digest),
                mesh.name
            );
            continue;
        }
        paired += 1;
        for (pixel_digest, count) in mine {
            pairs += 1;
            pipelines += count;
            pixels.insert(*pixel_digest);
            let Some(pixel) = found.pixels.get(pixel_digest) else {
                missing += 1;
                let _ = writeln!(
                    text,
                    "{}\t{}\t{components}\t{count}\t{}\tnot translated\t\t\t\t\t\t\t\t\t{inexact}",
                    hex(mesh_digest),
                    mesh.name,
                    hex(pixel_digest)
                );
                continue;
            };
            let fit = Fit::of(mesh, pixel);
            kept.push(fit.kept);
            fitting += u32::from(fit.fits());
            linked += u32::from(fit.linked);
            let _ = writeln!(
                text,
                "{}\t{}\t{components}\t{count}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{inexact}",
                hex(mesh_digest),
                mesh.name,
                hex(pixel_digest),
                pixel.name,
                fit.kept,
                fit.dropped,
                fit.trimmed,
                fit.vertices,
                fit.bytes,
                fit.fits(),
                fit.linked,
                fit.unmatched
            );
        }
    }
    let path = folder.join(MESH_CAP);
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    kept.sort_unstable();
    let _ = writeln!(
        out,
        "  mesh programs past the output cap {}: {paired} paired by {pipelines} pipelines into {pairs} pairs with {} pixel programs, {} in no pipeline{}",
        found.meshes.len(),
        pixels.len(),
        alone.len(),
        if wanted.found { "" } else { " (no pack found)" }
    );
    let _ = writeln!(
        out,
        "  kept to the columns each pixel program reads: {fitting} of {} pairs fit, components {} to {}, the linkage equal in {linked}; {missing} pixel programs not translated",
        kept.len(),
        kept.first().copied().unwrap_or(0),
        kept.last().copied().unwrap_or(0)
    );
    Ok(())
}

/// Writes what `found` holds to `folder`, with `wanted` the pack's pairs,
/// and its counts as rows of the report.
///
/// # Errors
///
/// Returns why the folder or a file cannot be written.
pub(crate) fn report(
    out: &mut String,
    folder: &Path,
    found: &Found,
    wanted: &Wanted,
) -> Result<()> {
    std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    write_programs(folder, found)?;
    let _ = writeln!(
        out,
        "exact forms: {} programs listed in {}",
        found.rows.len(),
        folder.join(PROGRAMS).display()
    );
    program_counts(out, found);
    write_meshes(out, folder, found, wanted)
}

#[cfg(test)]
mod tests {
    use super::{Element, Fit, Mesh, Pixel, implicit_level};

    /// An element `name` of `index` at `register` over `mask`, `used`
    /// read, a system value where `system` is not 0.
    fn element(
        name: &str,
        index: u32,
        (register, mask, used): (u32, u8, u8),
        system: u32,
    ) -> Element {
        Element {
            name: name.to_owned(),
            index,
            system,
            register: Some(register),
            mask,
            used,
        }
    }

    /// Samples at the level derivatives give are told from those at a
    /// level, at level 0 or by gradients.
    #[test]
    fn tells_implicit_level_samples() {
        for name in [
            "image_sample",
            "image_sample_b",
            "image_sample_o",
            "image_sample_b_cl",
        ] {
            assert!(implicit_level(name), "{name}");
        }
        for name in [
            "image_sample_l",
            "image_sample_lz_o",
            "image_sample_d",
            "image_sample_cd",
            "image_load",
            "image_gather4_lz",
        ] {
            assert!(!implicit_level(name), "{name}");
        }
    }

    /// Outputs kept to the columns read: a system value whole, an element
    /// read in its first two of four columns trimmed to two, one read in
    /// its third column kept to three, one not read dropped; 128 vertices
    /// of 9 components come to 4,608 bytes, and an input no output gives
    /// is counted.
    #[test]
    fn keeps_outputs_to_the_columns_read() {
        let mesh = Mesh {
            name: "mesh".to_owned(),
            threads: 128,
            vertices: 128,
            primitives: 128,
            outputs: vec![
                element("SV_Position", 0, (0, 0xF, 0), 1),
                element("TEXCOORD", 0, (1, 0xF, 0), 0),
                element("TEXCOORD", 1, (2, 0xF, 0), 0),
                element("TEXCOORD", 2, (3, 0xF, 0), 0),
            ],
            per_primitive: Vec::new(),
            inexact: Vec::new(),
        };
        let pixel = Pixel {
            name: "pixel".to_owned(),
            inputs: vec![
                element("SV_Position", 0, (0, 0xF, 0x3), 1),
                element("TEXCOORD", 0, (1, 0xF, 0x3), 0),
                element("texcoord", 1, (2, 0xF, 0x4), 0),
                element("TEXCOORD", 2, (3, 0xF, 0), 0),
                element("COLOR", 0, (4, 0xF, 0xF), 0),
            ],
        };
        let fit = Fit::of(&mesh, &pixel);
        assert_eq!((fit.kept, fit.dropped, fit.trimmed), (4 + 2 + 3, 1, 2));
        assert_eq!((fit.vertices, fit.bytes), (128, 4 * 9 * 128));
        assert!(fit.fits() && fit.linked);
        assert_eq!(fit.unmatched, 1);
    }

    /// A pair whose kept outputs still pass the cap keeps the thread
    /// count's maxima and does not fit; one whose input sits at another
    /// register is not linked.
    #[test]
    fn tells_pairs_past_the_cap_and_unlinked() {
        let outputs: Vec<Element> = (0..17)
            .map(|row| element("TEXCOORD", row, (row, 0xF, 0), 0))
            .collect();
        let mut inputs: Vec<Element> = (0..17)
            .map(|row| element("TEXCOORD", row, (row, 0xF, 0xF), 0))
            .collect();
        inputs[3].register = Some(9);
        let mesh = Mesh {
            name: "mesh".to_owned(),
            threads: 128,
            vertices: 256,
            primitives: 128,
            outputs,
            per_primitive: Vec::new(),
            inexact: Vec::new(),
        };
        let fit = Fit::of(
            &mesh,
            &Pixel {
                name: "pixel".to_owned(),
                inputs,
            },
        );
        assert_eq!((fit.kept, fit.vertices), (68, 128));
        assert!(!fit.fits());
        assert!(!fit.linked);
    }
}
