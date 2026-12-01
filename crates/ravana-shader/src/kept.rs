//! Programs translated for the PC, kept in Ravana's cache so that each is
//! translated once: one file a program, in 256 folders by the first byte
//! of its container's digest, `shaders/<byte>/<digest>-<stage>.bin`.
//! `translator.txt` beside them names the translator they were made by; a
//! cache made by another is cleared before use, with what was built from
//! its programs, and the game's book of pipelines is kept.
//!
//! ```text
//! "RVTC", u32 version, u8 status (0 translated, 1 refused)
//! refused     u32 length, the reason
//! translated  u8 kind, u8 reads code, u8 the user-data dword spilled
//!             parameters start at (0 for none), u8 0, u32 samplers, 5 words each
//!             (4 sampler words, compare), u32 parameters, 6 words each (root
//!             kind, table offset, dwords, base register, user data, slot),
//!             u32 code bytes, the code, 3 words the console's thread-group
//!             size (zeros but for compute), u32 PC program bytes, the program
//! ```

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::container::{Container, Tag};
use crate::dxil::container::Kind;
use crate::isa;
use crate::native::{Program, RootKind, RootParameter, Stage, StageIo};
use crate::signature::{Signature, Signatures};
use crate::translate::{self, StaticSampler};

/// The first bytes of a kept program's file.
const MAGIC: [u8; 4] = *b"RVTC";

/// The layout version of the files.
const VERSION: u32 = 3;

/// The file naming the translator a cache's programs were made by.
pub const MARK: &str = "translator.txt";

/// The folder of the kept programs, under the cache.
pub const SHADERS: &str = "shaders";

/// A stage's program translated for the PC, as the runtime binds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The PC program's container.
    pub dxil: Vec<u8>,
    /// Its kind.
    pub kind: Kind,
    /// The samplers it builds from constants, in context slot order.
    pub samplers: Vec<StaticSampler>,
    /// Where its root parameters arrive.
    pub layout: Vec<RootParameter>,
    /// Whether it reads its own code's address.
    pub reads_code: bool,
    /// The native code it reads by address; empty unless `reads_code`.
    pub code: Arc<[u8]>,
    /// The user-data dword its spilled root parameters start at, which a
    /// table in title memory holds from its first dword, the table's address
    /// in user-data dwords 0 and 1; 0 when it spills none.
    pub spill_from: u8,
    /// The console's thread-group size of a compute program, which turns a
    /// dispatch counted in threads into groups; zeros for other kinds.
    pub group: [u32; 3],
}

/// `program`, of a container whose signatures are `signatures`, translated
/// and made ready to keep, with the console offsets of its jumps back into
/// loops no branch leaves; why it is not translated otherwise.
///
/// # Errors
///
/// Returns the translator's reason, as text.
pub fn make(program: &Program, signatures: &Signatures) -> Result<(Kept, Vec<u32>), String> {
    let translation =
        translate::translate(program, signatures).map_err(|refusal| refusal.to_string())?;
    let reads_code = reads_code(program);
    let kept = Kept {
        dxil: translation.container,
        kind: translation.kind,
        samplers: translation.samplers,
        layout: program.layout.clone(),
        reads_code,
        code: if reads_code {
            Arc::from(program.code.as_slice())
        } else {
            Arc::from(Vec::new())
        },
        spill_from: spill_from(program),
        group: match &program.io {
            StageIo::Compute(dispatch) => dispatch.threads,
            _ => [0; 3],
        },
    };
    Ok((kept, translation.endless))
}

/// The user-data dword `program`'s spilled root parameters start at: its
/// stage's user-data registers, 16 for compute and 32 for the others, when
/// a parameter lies at or past them and the registers it starts with hold
/// the table's address; 0 otherwise.
fn spill_from(program: &Program) -> u8 {
    let (registers, held) = match &program.io {
        StageIo::Compute(dispatch) => (16, Some(dispatch.user_sgprs())),
        StageIo::Vertex(vertex) => (32, Some(vertex.user_sgprs)),
        StageIo::Mesh(mesh) => (32, Some(mesh.user_sgprs)),
        _ => (32, None),
    };
    let spills = program
        .layout
        .iter()
        .any(|parameter| parameter.dwords > 0 && parameter.user_data >= registers);
    if spills && held.is_none_or(|held| held >= 2) {
        registers
    } else {
        0
    }
}

/// Whether `program` reads its own code's address: through
/// `s_getpc_b64`, or the fetch call that leaves it in `s[4:5]`.
fn reads_code(program: &Program) -> bool {
    isa::decode(&program.patched_code()).is_ok_and(|instructions| {
        instructions.iter().any(|instruction| {
            instruction
                .op()
                .is_some_and(|op| matches!(op.name, "s_getpc_b64" | "s_swappc_b64"))
        })
    })
}

/// The signatures `container`'s parts hold, empty where it has none.
///
/// # Errors
///
/// Returns why a signature part does not read.
pub fn signatures_of(container: &Container<'_>) -> Result<Signatures, String> {
    let read = |tag: Tag| -> Result<Signature, String> {
        container
            .part(tag)
            .map(Signature::parse)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|error| error.to_string())
    };
    Ok(Signatures {
        input: read(Tag::ISG1)?,
        output: read(Tag::OSG1)?,
        primitive: read(Tag::PSG1)?,
    })
}

/// The digest a container is kept by: its `HASH` part's, or for one
/// without that part the first 16 bytes of its BLAKE3 hash.
#[must_use]
pub fn digest_of(bytes: &[u8]) -> [u8; 16] {
    if let Some(Ok(digest)) = crate::container::hash_in_prefix(bytes) {
        return digest;
    }
    let hash = blake3::hash(bytes);
    let mut digest = [0; 16];
    digest.copy_from_slice(&hash.as_bytes()[..16]);
    digest
}

/// `bytes` in lowercase hexadecimal.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The file the program of `stage` in the container of `digest` is kept
/// in, under `cache`.
#[must_use]
pub fn file(cache: &Path, digest: &[u8; 16], stage: Stage) -> PathBuf {
    cache
        .join(SHADERS)
        .join(format!("{:02x}", digest[0]))
        .join(format!("{}-{}.bin", hex(digest), stage.name()))
}

/// The kept translation of the program of `stage` in the container of
/// `digest`, or its refusal; `None` when none is kept under `cache`.
#[must_use]
pub fn load(cache: &Path, digest: &[u8; 16], stage: Stage) -> Option<Result<Kept, String>> {
    decode(&std::fs::read(file(cache, digest, stage)).ok()?)
}

/// Keeps `result` under `cache` as the translation of the program of
/// `stage` in the container of `digest`, written whole or not at all.
///
/// # Errors
///
/// Returns the file system's error.
pub fn store(
    cache: &Path,
    digest: &[u8; 16],
    stage: Stage,
    result: &Result<Kept, String>,
) -> std::io::Result<()> {
    let path = file(cache, digest, stage);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension(format!(
        "{}-{:?}.part",
        std::process::id(),
        std::thread::current().id()
    ));
    let written = std::fs::write(&temporary, encode(result))
        .and_then(|()| std::fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// The suffix of folders set aside to be deleted.
const ASIDE: &str = ".aside-";

/// Makes `cache` hold only what this build's translator made: when its
/// mark names another translator, or there is none, the kept programs and
/// the paths in `built` (made from them) go, and the mark names this one.
/// Folders are renamed aside at once and deleted on a thread of their own,
/// as tens of thousands of files take minutes to go; folders an earlier
/// start set aside and did not finish deleting go the same way. Whether
/// anything went.
///
/// # Errors
///
/// Returns the file system's error.
pub fn renew(cache: &Path, built: &[&str]) -> std::io::Result<bool> {
    let set_aside: Vec<PathBuf> = std::iter::once(cache.to_path_buf())
        .chain(
            built
                .iter()
                .filter_map(|path| cache.join(path).parent().map(Path::to_path_buf)),
        )
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(ASIDE))
        })
        .collect();
    delete_later(set_aside);
    let mark = cache.join(MARK);
    let named = std::fs::read_to_string(&mark).ok();
    let fingerprint = crate::fingerprint();
    if named.as_deref().map(str::trim) == Some(fingerprint.as_str()) {
        return Ok(false);
    }
    let mut removed = false;
    let mut aside = Vec::new();
    for (path, step) in std::iter::once(SHADERS)
        .chain(built.iter().copied())
        .zip(0_u32..)
    {
        let path = cache.join(path);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        removed = true;
        if !metadata.is_dir() {
            std::fs::remove_file(&path)?;
            continue;
        }
        let renamed = path.with_extension(format!("{}{}-{step}", &ASIDE[1..], std::process::id()));
        if std::fs::rename(&path, &renamed).is_ok() {
            aside.push(renamed);
        } else {
            std::fs::remove_dir_all(&path)?;
        }
    }
    delete_later(aside);
    std::fs::create_dir_all(cache)?;
    std::fs::write(&mark, fingerprint)?;
    Ok(removed)
}

/// Deletes the folders `aside` on a thread of its own, when there are any.
fn delete_later(aside: Vec<PathBuf>) {
    if aside.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name(String::from("ravana cache clearing"))
        .spawn(move || {
            for folder in aside {
                let _ = std::fs::remove_dir_all(folder);
            }
        });
}

/// The raw value of root kind `kind`, as the console's records number it.
const fn root_kind_raw(kind: RootKind) -> u32 {
    match kind {
        RootKind::Constants => 0,
        RootKind::Descriptor => 1,
        RootKind::Table => 3,
        RootKind::StaticSampler => 4,
        RootKind::ResourceHeap => 5,
        RootKind::SamplerHeap => 6,
        RootKind::Other(raw) => raw,
    }
}

/// The root kind of raw value `raw`.
const fn root_kind(raw: u32) -> RootKind {
    match raw {
        0 => RootKind::Constants,
        1 => RootKind::Descriptor,
        3 => RootKind::Table,
        4 => RootKind::StaticSampler,
        5 => RootKind::ResourceHeap,
        6 => RootKind::SamplerHeap,
        other => RootKind::Other(other),
    }
}

/// The code of program kind `kind`.
const fn kind_code(kind: Kind) -> u8 {
    match kind {
        Kind::Pixel => 0,
        Kind::Vertex => 1,
        Kind::Geometry => 2,
        Kind::Compute => 3,
        Kind::Mesh => 4,
    }
}

/// The program kind of code `code`.
const fn kind_of(code: u8) -> Option<Kind> {
    Some(match code {
        0 => Kind::Pixel,
        1 => Kind::Vertex,
        2 => Kind::Geometry,
        3 => Kind::Compute,
        4 => Kind::Mesh,
        _ => return None,
    })
}

/// `result` as a kept file's bytes.
pub fn encode(result: &Result<Kept, String>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend(VERSION.to_le_bytes());
    let length = |len: usize| u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes();
    match result {
        Err(reason) => {
            out.push(1);
            out.extend(length(reason.len()));
            out.extend(reason.as_bytes());
        }
        Ok(translated) => {
            out.push(0);
            out.extend([
                kind_code(translated.kind),
                u8::from(translated.reads_code),
                translated.spill_from,
                0,
            ]);
            out.extend(length(translated.samplers.len()));
            for sampler in &translated.samplers {
                for word in sampler.words {
                    out.extend(word.to_le_bytes());
                }
                out.extend(u32::from(sampler.compare).to_le_bytes());
            }
            out.extend(length(translated.layout.len()));
            for parameter in &translated.layout {
                for word in [
                    root_kind_raw(parameter.kind),
                    parameter.table_offset,
                    parameter.dwords,
                    parameter.base_register,
                    u32::from(parameter.user_data),
                    u32::from(parameter.slot),
                ] {
                    out.extend(word.to_le_bytes());
                }
            }
            out.extend(length(translated.code.len()));
            out.extend(translated.code.iter());
            for size in translated.group {
                out.extend(size.to_le_bytes());
            }
            out.extend(length(translated.dxil.len()));
            out.extend(&translated.dxil);
        }
    }
    out
}

/// A cursor over a kept file's bytes.
#[derive(Debug)]
struct Reader<'a> {
    /// The bytes.
    bytes: &'a [u8],
    /// Where the next read starts.
    at: usize,
}

impl<'a> Reader<'a> {
    /// The next `len` bytes.
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(taken)
    }

    /// The next `u32`.
    fn word(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }

    /// The next `u32` as a length.
    fn length(&mut self) -> Option<usize> {
        usize::try_from(self.word()?).ok()
    }
}

/// The translation or refusal a kept file's `bytes` hold.
pub fn decode(bytes: &[u8]) -> Option<Result<Kept, String>> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(4)? != MAGIC || reader.word()? != VERSION {
        return None;
    }
    let status = *reader.take(1)?.first()?;
    if status == 1 {
        let length = reader.length()?;
        let reason = std::str::from_utf8(reader.take(length)?).ok()?;
        return Some(Err(reason.to_owned()));
    }
    let head = reader.take(4)?;
    let kind = kind_of(*head.first()?)?;
    let reads_code = *head.get(1)? != 0;
    let spill_from = *head.get(2)?;
    let samplers = (0..reader.length()?)
        .map(|_| {
            Some(StaticSampler {
                words: [
                    reader.word()?,
                    reader.word()?,
                    reader.word()?,
                    reader.word()?,
                ],
                compare: reader.word()? != 0,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let layout = (0..reader.length()?)
        .map(|_| {
            Some(RootParameter {
                kind: root_kind(reader.word()?),
                table_offset: reader.word()?,
                dwords: reader.word()?,
                base_register: reader.word()?,
                user_data: u8::try_from(reader.word()?).ok()?,
                slot: u8::try_from(reader.word()?).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let code_length = reader.length()?;
    let code: Arc<[u8]> = Arc::from(reader.take(code_length)?);
    let group = [reader.word()?, reader.word()?, reader.word()?];
    let dxil_length = reader.length()?;
    let dxil = reader.take(dxil_length)?.to_vec();
    (reader.at == bytes.len()).then_some(Ok(Kept {
        dxil,
        kind,
        samplers,
        layout,
        reads_code,
        code,
        spill_from,
        group,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::dxil::container::Kind;
    use crate::native::{RootKind, RootParameter};
    use crate::translate::StaticSampler;

    use super::{Kept, decode, encode};

    /// A cache another translator made is cleared: its programs and what
    /// was built from them go, the book of pipelines stays and the mark
    /// names this translator; a second look clears nothing.
    #[test]
    fn renews_a_cache_of_another_translator() {
        let cache = std::env::temp_dir().join(format!("ravana-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(cache.join("shaders").join("ab")).unwrap();
        std::fs::write(cache.join("shaders").join("ab").join("x.bin"), b"old").unwrap();
        std::fs::create_dir_all(cache.join("pipelines")).unwrap();
        std::fs::write(cache.join("pipelines").join("warm-done.txt"), b"old").unwrap();
        std::fs::write(cache.join("pipelines").join("used.txt"), b"book").unwrap();
        std::fs::write(cache.join(super::MARK), b"another").unwrap();
        let built = ["pipelines/warm-done.txt"];
        assert!(super::renew(&cache, &built).unwrap());
        assert!(!cache.join("shaders").exists());
        assert!(!cache.join("pipelines").join("warm-done.txt").exists());
        assert!(cache.join("pipelines").join("used.txt").exists());
        assert_eq!(
            std::fs::read_to_string(cache.join(super::MARK)).unwrap(),
            crate::fingerprint()
        );
        assert!(!super::renew(&cache, &built).unwrap());
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// Translations and refusals read back as they were kept; damaged
    /// files read as nothing.
    #[test]
    fn round_trips() {
        let translated = Kept {
            dxil: vec![1, 2, 3, 4, 5],
            kind: Kind::Mesh,
            samplers: vec![StaticSampler {
                words: [9, 8, 7, 6],
                compare: true,
            }],
            layout: vec![RootParameter {
                kind: RootKind::Other(9),
                table_offset: 3,
                dwords: 2,
                base_register: 5,
                user_data: 4,
                slot: 7,
            }],
            reads_code: true,
            code: Arc::from(vec![0xAA_u8; 12]),
            spill_from: 16,
            group: [64, 2, 1],
        };
        let kept = Ok(translated);
        let bytes = encode(&kept);
        assert_eq!(decode(&bytes), Some(kept));
        for len in 0..bytes.len() {
            assert_eq!(decode(&bytes[..len]), None);
        }
        let refused: Result<Kept, String> = Err(String::from("v_foo is not translated yet"));
        assert_eq!(decode(&encode(&refused)), Some(refused));
    }
}
