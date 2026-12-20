//! Programs of Ravana's own in place of the translator's code for title
//! programs, chosen by a program's short hash and stage. Only the code is
//! replaced: the translation is still made, or found among those kept,
//! which never hold a replacement; its root signature and all the host
//! binds for it stay, and the replacement's container takes the place of
//! the translation's. So a replacement binds only what the translation
//! declares, checked against its container's validation data, runs the
//! threads of the translation's group, and is taken only for a translation
//! declaring the interface it was written against; one that binds more,
//! runs another group, was written against another interface or is no
//! program of its stage leaves the translation in place.
//!
//! What a translation declares, and a replacement may bind:
//! - user data: 32-bit constants at `b0` of space 0, as many dwords as
//!   the translation reads, each holding what the interface line names,
//!   `index:kind/root parameter/dword`: one of the title's root constants,
//!   a table's byte offset in its heap in the console's descriptor sizes,
//!   or a word the host works out;
//! - the title's root views at their root parameter in space 1: constant
//!   buffers at `b<n>`, and only raw buffers at `t<n>` and `u<n>`, among
//!   them Ravana's own (`t252`, `t254`, `t255`, `u253`) where the
//!   translation reads them;
//! - the host top levels of its ray queries, `t248` to `t251` of space 1,
//!   as ray-tracing structures and nothing else;
//! - a pixel program's ordered views: the view heap from `u0` of each of
//!   their spaces;
//! - its immediate samplers, `s<n>` of space 0;
//! - both heaps, directly indexed.
//!
//! The programs come built in, from `replace/` beside this crate: each
//! `<short>.<stage>.hlsl`, the 16 hex digits the log names the program by
//! and `compute`, `pixel`, `vertex` or `mesh`, entry `main`, with a line
//! `// interface: <line>` giving [`HostProgram::interface`] of the
//! translation it was written against, compiled for shader model 6.6 by
//! the PC's shader compiler when Ravana is built (the build script). A
//! replacement may name variants of itself, lines `// variant: <define>`:
//! the program compiled again with each define, a host taking the variant
//! its options ask for ([`variant`]) in place of the plain one. They
//! were written for a view heap of a million views without raw twins, the
//! heap a card capping it gives, whose null slot their clamps follow, and
//! for the title slots such a heap keeps by default: a view index of a
//! title slot at or past them reads the null slot, as translations read
//! it there; a host of another heap or another cut-off takes none.

use crate::container::{Container, Tag};
use crate::emit::binding::{FIRST_STRUCTURE, ROOT_SPACE, STRUCTURE_VIEWS, USER_SPACE};
use crate::emit::translate::{HostProgram, Options};
use crate::lower::options::HostFacts;

#[cfg(test)]
pub(crate) mod card;
#[cfg(test)]
mod exact;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod volumetrics;

/// A built-in replacement: the program's short hash, its stage, the
/// interface line of the translation it was written against and its
/// compiled container.
pub type BuiltIn = (&'static str, &'static str, &'static str, &'static [u8]);

/// The replacements built in, from `replace/`.
pub const BUILT_IN: &[BuiltIn] = include!(concat!(env!("OUT_DIR"), "/replacements.rs"));

/// A variant of a built-in replacement: the define its source was compiled
/// with again, and the replacement so compiled.
pub type Variant = (&'static str, BuiltIn);

/// The variants built in, from `replace/`: each source compiled again with
/// each define a line `// variant: <define>` of it names.
pub const VARIANTS: &[Variant] = include!(concat!(env!("OUT_DIR"), "/variants.rs"));

/// The raster classification's sort of the sun shadow's tiles into the
/// lists of their classes, whose built-in replacement has a variant giving
/// no tile the paired-pixel class of its pair.
pub const CLASS_LISTS: &str = "b8f3f7979d6bbc50";

/// The define of that variant, taken while the sun shadow's paired pixels
/// are off (`LowerSwitches::shadow_pairs_off`), as the translation of the
/// program's console code then gives no tile that class either.
pub const PAIRS_OFF: &str = "SHADOW_PAIRS_OFF";

/// The null slot of the view heap the built-in replacements were written
/// for: a million views, the most a capping card gives.
pub const NULL_SLOT: u32 = 999_999;

/// The title slots that heap keeps by default, a view of nothing and its
/// scratch past them: the built-in replacements read a title slot at or
/// past them as that view of nothing, as translations do.
pub const TITLE_SLOTS: u32 = 737_855;

/// The stages a replacement can be for, with their programs' kind in a
/// container's program header.
const STAGES: [(&str, u32); 4] = [("pixel", 0), ("vertex", 1), ("compute", 5), ("mesh", 13)];

/// The validation data's class of a sampler.
const SAMPLER: u32 = 1;

/// Its class of a constant buffer.
const CONSTANTS: u32 = 2;

/// Its class of a raw shader resource.
const RAW_SRV: u32 = 4;

/// Its class of a typed unordered view.
const TYPED_UAV: u32 = 6;

/// Its class of a raw unordered view.
const RAW_UAV: u32 = 7;

/// The resource kind of a ray-tracing structure.
const STRUCTURE: u32 = 16;

/// The bytes of a container's header before its part offsets.
const HEADER: usize = 32;

/// A replacement's short hash and stage.
pub type Key = (String, &'static str);

/// A resource a container binds by register, as its validation data
/// lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    /// The validation data's class: 1 sampler, 2 constant buffer, 3 to 5
    /// typed, raw and structured shader resources, 6 to 9 typed, raw,
    /// structured and counted unordered views.
    pub class: u32,
    /// The register space.
    pub space: u32,
    /// The first register.
    pub lower: u32,
    /// The last register.
    pub upper: u32,
    /// Whether it is a ray-tracing structure.
    pub structure: bool,
}

/// A replacement as read: its container and what it binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    /// Where it comes from, for the log.
    pub from: String,
    /// Its container, its digest set where it did not match.
    pub container: Vec<u8>,
    /// Whether its digest was set.
    pub digest_set: bool,
    /// The resources it binds by register.
    pub bindings: Vec<Bound>,
    /// The threads of a group its validation data gives, where it gives
    /// them.
    pub threads: Option<[u32; 3]>,
    /// The interface line of the translation it was written against, where
    /// it names one.
    pub interface: Option<String>,
}

/// Whether a host of `host` takes the built-in replacements: its view
/// heap's null slot and title slots theirs and no raw twins.
pub const fn fits(host: &HostFacts) -> bool {
    host.null_slot == NULL_SLOT && host.title_slots == TITLE_SLOTS && host.raw_twins == 0
}

/// The built-in replacements that read back, after a barrier of their
/// group, what other threads of the group wrote to a view for writing: on
/// an AMD card, whose group's waves may run on two compute units with
/// caches of their own, such a read could find what its own cache held,
/// so each is left to its translation, whose views are made coherent there.
pub const READ_ACROSS_BARRIERS: [&str; 1] = ["a1bf269d5b19f025"];

/// The sun's tiled cascade shadow renderer, whose built-in replacement,
/// a host thread a console lane, is taken only while its switch is on
/// (`LadderSwitches::cascade_lanes`).
pub const CASCADES: &str = "191ecaed66eea3b1";

/// Whether a host told `options` takes the built-in replacement of
/// `short`: on a host of their heap, one of [`READ_ACROSS_BARRIERS`] not
/// on an AMD card, and [`CASCADES`] only while its switch is on.
pub fn takes(options: &Options, short: &str) -> bool {
    let host = &options.host;
    fits(host)
        && !(host.amd && READ_ACROSS_BARRIERS.contains(&short))
        && (options.ladder.cascade_lanes || short != CASCADES)
}

/// Whether a built-in replacement a host told `options` takes is written
/// for the program of short hash `short`, at any stage: such a program is
/// translated to read its tables' constant buffers through views, as the
/// replacements were written against, where the rest read them as root
/// constant views (`HostFacts::lists_by_address`), and in the group of
/// threads the replacement runs.
pub fn built_in_for(options: &Options, short: &str) -> bool {
    takes(options, short) && BUILT_IN.iter().any(|&(named, ..)| named == short)
}

/// The deferred lighting's tile depth program and the sun shadow's tile
/// classifier, by short hash: both read their tables' constant buffers at
/// offsets they work out.
const TILE_PROGRAMS: [&str; 2] = ["2f03a2df10503cef", "9991e29feaa26e3e"];

/// Whether the program of short hash `short` is translated, for a host
/// told `options`, to read its tables' constant buffers through views,
/// where the rest read them as root constant views
/// (`HostFacts::lists_by_address`): one a built-in replacement the host
/// takes is written for, as the replacements were written against, and on
/// an NVIDIA GPU, with `tiles`, each of `TILE_PROGRAMS`, its constants
/// then read through views of the size the game's descriptors give them
/// rather than root views that read on past them.
pub fn through_views(options: &Options, short: &str, tiles: bool) -> bool {
    built_in_for(options, short) || (tiles && options.host.nvidia && TILE_PROGRAMS.contains(&short))
}

/// What the translation of the program of short hash `short` is told on a
/// host told `options`: a program a built-in replacement the host takes is
/// written for is translated as the replacements were written against,
/// reading its tables' constant buffers through views and its buffers and
/// textures through its tables' lists rather than their records, so the
/// replacement takes its place; on an NVIDIA GPU, with `tiles`, each of
/// the tile programs reads its constant buffers through views too.
pub fn options_for(options: &Options, short: &str, tiles: bool) -> Options {
    let mut told = *options;
    if told.host.lists_by_address && through_views(options, short, tiles) {
        told.host.lists_by_address = false;
    }
    if built_in_for(options, short) {
        told.host.buffer_records = false;
        told.host.buffer_handles = false;
        told.host.image_records = false;
    }
    told
}

/// The define of the variant of the built-in replacement of `short` a host
/// told `options` takes: [`PAIRS_OFF`] for [`CLASS_LISTS`] while the sun
/// shadow's paired pixels are off; none for any other program, or while
/// they are on.
pub fn variant(options: &Options, short: &str) -> Option<&'static str> {
    (options.switches.shadow_pairs_off && short == CLASS_LISTS).then_some(PAIRS_OFF)
}

/// The built-in replacement of the program of short hash `short` at
/// `stage` a host told `options` takes: the variant of the define
/// [`variant`] gives where it gives one, else the plain one; none where the
/// host takes none for it.
pub fn built_in(options: &Options, short: &str, stage: &str) -> Option<&'static BuiltIn> {
    if !takes(options, short) {
        return None;
    }
    let named = |entry: &&BuiltIn| entry.0 == short && entry.1 == stage;
    match variant(options, short) {
        Some(define) => VARIANTS
            .iter()
            .filter(|(made_with, _)| *made_with == define)
            .map(|(_, entry)| entry)
            .find(named),
        None => BUILT_IN.iter().find(named),
    }
}

/// The digest of the built-in replacements a host told `options` takes,
/// each the variant [`built_in`] gives where it gives one: 32 hex digits
/// of the BLAKE3 hash of each one's short hash, stage, interface and
/// container, each framed by its length; none when it takes none.
pub fn digest(options: &Options) -> Option<String> {
    if !fits(&options.host) || BUILT_IN.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    for &(short, stage, ..) in BUILT_IN {
        let Some(&(short, stage, interface, container)) = built_in(options, short, stage) else {
            continue;
        };
        for part in [
            short.as_bytes(),
            stage.as_bytes(),
            interface.as_bytes(),
            container,
        ] {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
    }
    Some(hasher.finalize().to_hex()[..32].to_string())
}

/// The built-in replacement `entry`, read and checked as [`read`] does,
/// with the interface it names.
///
/// # Errors
///
/// Returns why it is refused, as [`read`] does.
pub fn read_built_in(entry: &BuiltIn) -> Result<(Key, Replacement), String> {
    let &(short, stage, interface, bytes) = entry;
    let (key, mut replacement) = read(
        &format!("{short}.{stage}.dxil"),
        bytes.to_vec(),
        String::from("built in"),
    )?;
    replacement.interface = Some(interface.to_owned());
    Ok((key, replacement))
}

/// The built-in variant `variant`, read and checked as [`read_built_in`]
/// reads the plain one, said to come from its define.
///
/// # Errors
///
/// Returns why it is refused, as [`read`] does.
pub fn read_variant(variant: &Variant) -> Result<(Key, Replacement), String> {
    let (define, entry) = variant;
    let (key, mut replacement) = read_built_in(entry)?;
    replacement.from = format!("built in, {define}");
    Ok((key, replacement))
}

/// The first resource `replacement` binds that the translation `program`
/// does not declare; none when it binds only what that declares.
pub fn undeclared(program: &HostProgram, replacement: &Replacement) -> Option<Bound> {
    replacement
        .bindings
        .iter()
        .find(|bound| !declared(program, bound))
        .copied()
}

/// The threads of a group the translation `program` runs and those
/// `replacement` runs, where both say and they differ; none otherwise.
pub fn other_group(
    program: &HostProgram,
    replacement: &Replacement,
) -> Option<([u32; 3], [u32; 3])> {
    let asked = Container::parse(&program.finished.container)
        .ok()
        .and_then(|container| container.part(Tag::PSV0).and_then(threads))?;
    let given = replacement.threads?;
    (asked != given).then_some((asked, given))
}

/// The interface line of the translation `program` where `replacement`
/// was written against another; none where it names none or that one.
pub fn other_interface(program: &HostProgram, replacement: &Replacement) -> Option<String> {
    let written = replacement.interface.as_deref()?;
    let declared = program.interface();
    (declared != written).then_some(declared)
}

/// The translation `program` with `replacement`'s code in place of its
/// own, which no form of the translation's is then said of, no entry of
/// its tables read as a root constant view or through its record, as a
/// replacement reads views, and no list word known read, as a replacement
/// reads the words it was written to, so its lists hold every word.
pub fn swapped(mut program: HostProgram, replacement: &Replacement) -> HostProgram {
    program
        .finished
        .container
        .clone_from(&replacement.container);
    program.finished.inexact.clear();
    program.listed.clear();
    program.list_reads = None;
    program.record_reads.clear();
    program.image_reads.clear();
    program
}

/// The replacement file `name` holding `bytes`, from `from`, checked: its
/// key, short hash and stage, and the replacement, naming no interface.
///
/// # Errors
///
/// Returns why it is refused: a name other than `<short>.<stage>.dxil`, a
/// container that does not parse or is cut short, no program part or a
/// program of another stage, a root signature of its own, or validation
/// data that does not list its resources.
pub fn read(name: &str, mut bytes: Vec<u8>, from: String) -> Result<(Key, Replacement), String> {
    let (short, stage, kind) =
        key(name).ok_or("not named <16 lower-case hex digits>.<compute|pixel|vertex|mesh>.dxil")?;
    let container = Container::parse(&bytes).map_err(|error| format!("no container: {error}"))?;
    let size = bytes
        .get(24..28)
        .map_or_default(|size| u32::from_le_bytes([size[0], size[1], size[2], size[3]]));
    if usize::try_from(size).ok() != Some(bytes.len()) || bytes.len() < HEADER {
        return Err(format!("{} bytes, its container {size}", bytes.len()));
    }
    let program = container
        .part(Tag::DXIL)
        .ok_or("a container without a program")?;
    let header = program
        .get(..4)
        .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
        .ok_or("a program part cut short")?;
    if header >> 16 != kind {
        return Err(format!("a program of kind {} named {stage}", header >> 16));
    }
    if container.part(Tag::RTS0).is_some() {
        return Err(String::from(
            "a root signature of its own: the host's comes from the translation",
        ));
    }
    let psv = container
        .part(Tag::PSV0)
        .ok_or("no validation data: what it binds cannot be checked")?;
    let bindings = bindings(psv)?;
    let threads = threads(psv);
    let digest = crate::dxil::container::hash(&bytes[20..]);
    let digest_set = bytes[4..20] != digest;
    if digest_set {
        bytes[4..20].copy_from_slice(&digest);
    }
    Ok((
        (short, stage),
        Replacement {
            from,
            container: bytes,
            digest_set,
            bindings,
            threads,
            interface: None,
        },
    ))
}

/// The short hash, stage and program kind the file `name` is for:
/// `<16 lower-case hex digits>.<stage>.dxil`.
pub fn key(name: &str) -> Option<(String, &'static str, u32)> {
    let (short, stage) = name.strip_suffix(".dxil")?.split_once('.')?;
    let hex = short.len() == 16
        && short
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    let &(stage, kind) = STAGES.iter().find(|&&(named, _)| named == stage)?;
    hex.then(|| (short.to_owned(), stage, kind))
}

/// The stage name `stage` as the replacements know it.
pub fn stage_name(stage: &str) -> Option<&'static str> {
    STAGES
        .iter()
        .find(|&&(named, _)| named == stage)
        .map(|&(named, _)| named)
}

/// The resources the validation data `psv` lists: the runtime facts'
/// bytes and the facts, the count of resources, the bytes of a record and
/// the records, each its class, space, first and last register, and from
/// records of 24 bytes its resource kind.
///
/// # Errors
///
/// Returns why the data cannot be read.
pub fn bindings(psv: &[u8]) -> Result<Vec<Bound>, String> {
    let word = |at: usize| {
        psv.get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            .ok_or_else(|| String::from("validation data cut short"))
    };
    let facts = usize::try_from(word(0)?).map_err(|error| error.to_string())?;
    let count = usize::try_from(word(4 + facts)?).map_err(|error| error.to_string())?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let stride = usize::try_from(word(8 + facts)?).map_err(|error| error.to_string())?;
    if stride < 16 {
        return Err(format!("validation records of {stride} bytes"));
    }
    (0..count)
        .map(|place| {
            let at = 12 + facts + place * stride;
            Ok(Bound {
                class: word(at)?,
                space: word(at + 4)?,
                lower: word(at + 8)?,
                upper: word(at + 12)?,
                structure: stride >= 24 && word(at + 16)? == STRUCTURE,
            })
        })
        .collect()
}

/// The threads of a group the validation data `psv` gives: from runtime
/// facts of at least 48 bytes, their dwords at 36, 40 and 44; none from
/// shorter ones.
pub fn threads(psv: &[u8]) -> Option<[u32; 3]> {
    let word = |at: usize| {
        psv.get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let facts = usize::try_from(word(0)?).ok()?;
    if facts < 48 {
        return None;
    }
    Some([word(40)?, word(44)?, word(48)?])
}

/// Whether the translation `program` declares every register `bound`
/// binds, as a resource of its class.
pub fn declared(program: &HostProgram, bound: &Bound) -> bool {
    let finished = &program.finished;
    if finished
        .ordered
        .iter()
        .any(|table| table.space == bound.space)
    {
        return matches!(bound.class, TYPED_UAV | RAW_UAV);
    }
    if bound.upper < bound.lower || bound.upper - bound.lower >= 256 {
        return false;
    }
    let structures = FIRST_STRUCTURE..FIRST_STRUCTURE + STRUCTURE_VIEWS;
    (bound.lower..=bound.upper).all(|register| match (bound.class, bound.space) {
        (SAMPLER, USER_SPACE) => register < finished.samplers,
        (CONSTANTS, USER_SPACE) => register == 0 && finished.user_dwords > 0,
        (CONSTANTS, ROOT_SPACE) => finished.root_cbvs.contains(&register),
        (RAW_SRV, ROOT_SPACE) if structures.contains(&register) => {
            bound.structure && finished.structures.contains(&register)
        }
        (RAW_SRV, ROOT_SPACE) => !bound.structure && finished.root_srvs.contains(&register),
        (RAW_UAV, ROOT_SPACE) => finished.root_uavs.contains(&register),
        _ => false,
    })
}

/// `bound` as words of the log: its kind and registers.
pub fn described(bound: &Bound) -> String {
    let (what, letter) = match bound.class {
        SAMPLER => ("sampler", 's'),
        CONSTANTS => ("constant buffer", 'b'),
        3 => ("typed shader resource", 't'),
        RAW_SRV if bound.structure => ("ray-tracing structure", 't'),
        RAW_SRV => ("raw shader resource", 't'),
        5 => ("structured shader resource", 't'),
        TYPED_UAV => ("typed unordered view", 'u'),
        RAW_UAV => ("raw unordered view", 'u'),
        8 | 9 => ("structured unordered view", 'u'),
        _ => ("resource of an unknown class", '?'),
    };
    if bound.upper == bound.lower {
        format!("{what} {letter}{} space{}", bound.lower, bound.space)
    } else {
        format!(
            "{what} {letter}{} to {letter}{} space{}",
            bound.lower, bound.upper, bound.space
        )
    }
}
