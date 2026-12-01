//! Translations kept on disk, one file per container stage, under the
//! translator's fingerprint: a build whose translator differs never reads
//! another's. Refusals are kept too, so a program the translator does not
//! take is not tried again every run.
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
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ravana_shader::dxil::container::Kind;
use ravana_shader::native::{RootKind, RootParameter, Stage};
use ravana_shader::translate::StaticSampler;

use crate::pipeline::program::Translated;

/// The first bytes of a cache file.
const MAGIC: [u8; 4] = *b"RVTC";

/// The layout version of cache files.
const VERSION: u32 = 3;

/// The folder translations of this translator are kept in, made the first
/// time; `None` when Ravana has no home to write to.
fn folder() -> Option<&'static PathBuf> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let (config, root) = root()?;
            let folder = root.join("shaders").join(ravana_shader::FINGERPRINT);
            config
                .create_dir(&folder)
                .inspect_err(|error| {
                    tracing::warn!(target: "pipelines", %error, "translations are not kept on disk");
                })
                .ok()?;
            Some(folder)
        })
        .as_ref()
}

/// Ravana's configuration and the folder its caches go in.
#[cfg(not(test))]
pub(super) fn root() -> Option<(ravana_core::Config, PathBuf)> {
    let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
    let root = config.cache_dir();
    Some((config, root))
}

/// Ravana's configuration and, for tests, a folder of their own outside
/// the user's caches.
#[cfg(test)]
pub(super) fn root() -> Option<(ravana_core::Config, PathBuf)> {
    let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
    let root = std::env::temp_dir().join(format!("ravana-tests-{}", std::process::id()));
    Some((config, root))
}

/// `bytes` in lowercase hexadecimal.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The file of the program of `stage` in the container of `digest`.
fn file(digest: &[u8; 16], stage: Stage) -> Option<PathBuf> {
    Some(folder()?.join(format!("{}-{}.bin", hex(digest), stage.name())))
}

/// The kept translation of the program of `stage` in the container of
/// `digest`, or its refusal; `None` when none is kept.
pub(crate) fn load(digest: &[u8; 16], stage: Stage) -> Option<Result<Translated, String>> {
    let bytes = std::fs::read(file(digest, stage)?).ok()?;
    decode(&bytes)
}

/// Keeps `result` as the translation of the program of `stage` in the
/// container of `digest`. Failures to write are only logged.
pub(crate) fn store(digest: &[u8; 16], stage: Stage, result: &Result<Translated, String>) {
    let Some(path) = file(digest, stage) else {
        return;
    };
    let temporary = path.with_extension(format!(
        "{}-{:?}.part",
        std::process::id(),
        std::thread::current().id()
    ));
    let written = std::fs::write(&temporary, encode(result))
        .and_then(|()| std::fs::rename(&temporary, &path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        tracing::debug!(target: "pipelines", %error, path = %path.display(), "a translation was not kept");
    }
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

/// `result` as a cache file's bytes.
fn encode(result: &Result<Translated, String>) -> Vec<u8> {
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

/// A cursor over a cache file's bytes.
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

/// The translation or refusal a cache file's `bytes` hold.
fn decode(bytes: &[u8]) -> Option<Result<Translated, String>> {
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
    (reader.at == bytes.len()).then_some(Ok(Translated {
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

    use ravana_shader::dxil::container::Kind;
    use ravana_shader::native::{RootKind, RootParameter};
    use ravana_shader::translate::StaticSampler;

    use super::{decode, encode};
    use crate::pipeline::program::Translated;

    /// Translations and refusals read back as they were kept; damaged
    /// files read as nothing.
    #[test]
    fn round_trips() {
        let translated = Translated {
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
        let refused: Result<Translated, String> = Err(String::from("v_foo is not translated yet"));
        assert_eq!(decode(&encode(&refused)), Some(refused));
    }
}
