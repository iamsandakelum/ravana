//! Programs of Ravana's own in place of the translator's code for title
//! programs, chosen by a program's short hash and stage. Only the code is
//! replaced: the translation still runs, or comes from the cache, which
//! never holds a replacement; its root signature and all the host binds
//! for it stay, and the replacement's container takes the place of the
//! translation's. So a replacement binds only what the translation
//! declares, checked against its container's validation data when the
//! program is translated, and runs the threads of the translation's group;
//! one that binds more, runs another group or is no program of its stage
//! leaves the translation in place, said with what the translation
//! declares.
//!
//! What a translation declares, and a replacement may bind:
//! - user data: 32-bit constants at `b0` of space 0, as many dwords as
//!   the translation reads, each holding what the line of a replacement
//!   or a refusal names, `index:kind/root parameter/dword`: one of the
//!   title's root constants, a table's byte offset in its heap in the
//!   console's descriptor sizes, or a word the host works out;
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
//! and `compute`, `pixel`, `vertex` or `mesh`, entry `main`, compiled for
//! shader model 6.6 by the PC's shader compiler when Ravana is built
//! (`build.rs`). `RAVANA_SHADER_REPLACE=<folder>` names a folder of
//! compiled containers, `<short>.<stage>.dxil`, read once at the first
//! translation and taken before the built-in ones, to try a program
//! without building Ravana again. `RAVANA_SHADER_SAVE` writes each
//! translation as it came, which a replacement can start from.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use ravana_core::switches::Text;
use ravana_programs::container::{Container, Tag};
use ravana_programs::emit::binding::{FIRST_STRUCTURE, ROOT_SPACE, STRUCTURE_VIEWS, USER_SPACE};
use ravana_programs::emit::translate::HostProgram;

#[cfg(test)]
mod tests;

/// The folder of compiled replacements taken before the built-in ones.
static FOLDER: Text = Text::new("RAVANA_SHADER_REPLACE");

/// The replacements built in: each program's short hash, stage and
/// compiled container, from `replace/`.
const BUILT_IN: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/replacements.rs"));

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
}

/// Replacements by short hash and stage.
type Found = HashMap<(String, &'static str), Replacement>;

/// `program`, the translation of the program of `stage` whose short hash
/// is `short`, with its code replaced where a replacement is found that
/// binds only what it declares; said either way.
pub fn apply(stage: &str, short: &str, program: HostProgram) -> HostProgram {
    let Some(replacement) = find(stage, short) else {
        return program;
    };
    if let Some(bound) = undeclared(&program, replacement) {
        tracing::warn!(target: "pipelines", stage, hash = short, from = %replacement.from, binds = %described(&bound), declared = %program.interface(), "a shader's replacement binds what its translation does not declare: the translation is used");
        return program;
    }
    if let Some((asked, given)) = other_group(&program, replacement) {
        tracing::warn!(target: "pipelines", stage, hash = short, from = %replacement.from, threads = ?given, translation = ?asked, "a shader's replacement runs other threads in a group than its translation: the translation is used");
        return program;
    }
    tracing::info!(target: "pipelines", stage, hash = short, from = %replacement.from, bytes = replacement.container.len(), digest_set = replacement.digest_set, declared = %program.interface(), "a shader's code is a replacement");
    swapped(program, replacement)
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

/// The translation `program` with `replacement`'s code in place of its
/// own, which no form of the translation's is then said of.
pub fn swapped(mut program: HostProgram, replacement: &Replacement) -> HostProgram {
    program
        .finished
        .container
        .clone_from(&replacement.container);
    program.finished.inexact.clear();
    program
}

/// Whether a replacement is found for the program of `stage` whose short
/// hash is `short`, whether or not it binds only what the translation
/// declares.
pub fn replaced(stage: &str, short: &str) -> bool {
    find(stage, short).is_some()
}

/// The replacement for the program of `stage` whose short hash is
/// `short`: the folder's, else the built-in one.
fn find(stage: &str, short: &str) -> Option<&'static Replacement> {
    let key = (short.to_owned(), stage_name(stage)?);
    folder().get(&key).or_else(|| built_in().get(&key))
}

/// The replacements of the folder `RAVANA_SHADER_REPLACE` names, read
/// once; none without one.
fn folder() -> &'static Found {
    static READ: OnceLock<Found> = OnceLock::new();
    READ.get_or_init(|| {
        FOLDER
            .get()
            .map_or_default(|folder| read_folder(Path::new(folder)))
    })
}

/// The built-in replacements, read once.
fn built_in() -> &'static Found {
    static READ: OnceLock<Found> = OnceLock::new();
    READ.get_or_init(|| {
        let mut found = Found::new();
        for &(short, stage, bytes) in BUILT_IN {
            let name = format!("{short}.{stage}.dxil");
            match read(&name, bytes.to_vec(), String::from("built in")) {
                Ok((key, replacement)) => {
                    found.insert(key, replacement);
                }
                Err(why) => refused(&name, &why),
            }
        }
        found
    })
}

/// The replacements in `folder`, every file named `<short>.<stage>.dxil`
/// read and checked; said with those refused.
fn read_folder(folder: &Path) -> Found {
    let mut found = Found::new();
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(target: "pipelines", folder = %folder.display(), %error, "the folder of shader replacements cannot be read: none of it is used");
            return found;
        }
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "dxil")
        })
        .collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let made = std::fs::read(&path)
            .map_err(|error| format!("unreadable: {error}"))
            .and_then(|bytes| read(&name, bytes, path.display().to_string()));
        match made {
            Ok((key, replacement)) => {
                found.insert(key, replacement);
            }
            Err(why) => refused(&name, &why),
        }
    }
    tracing::info!(target: "pipelines", folder = %folder.display(), usable = found.len(), "shader replacements read from a folder");
    found
}

/// Says the replacement file `name` is refused, and why.
fn refused(name: &str, why: &str) {
    tracing::warn!(target: "pipelines", file = name, why, "a shader replacement is refused");
}

/// The replacement file `name` holding `bytes`, from `from`, checked: its
/// key, short hash and stage, and the replacement.
///
/// # Errors
///
/// Returns why it is refused: a name other than `<short>.<stage>.dxil`, a
/// container that does not parse or is cut short, no program part or a
/// program of another stage, a root signature of its own, or validation
/// data that does not list its resources.
pub fn read(
    name: &str,
    mut bytes: Vec<u8>,
    from: String,
) -> Result<((String, &'static str), Replacement), String> {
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
    let digest = ravana_programs::dxil::container::hash(&bytes[20..]);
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
        },
    ))
}

/// The short hash, stage and program kind the file `name` is for:
/// `<16 lower-case hex digits>.<stage>.dxil`.
fn key(name: &str) -> Option<(String, &'static str, u32)> {
    let (short, stage) = name.strip_suffix(".dxil")?.split_once('.')?;
    let hex = short.len() == 16
        && short
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    let &(stage, kind) = STAGES.iter().find(|&&(named, _)| named == stage)?;
    hex.then(|| (short.to_owned(), stage, kind))
}

/// The stage name `stage` as the replacements know it.
fn stage_name(stage: &str) -> Option<&'static str> {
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

/// `bound` as a line of the log: its kind and registers.
fn described(bound: &Bound) -> String {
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
