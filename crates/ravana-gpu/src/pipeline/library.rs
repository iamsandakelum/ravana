//! The game's shader containers, found by the digest in their `HASH` part:
//! the digest a deserialized pipeline's stages name. The archive is mapped
//! once, high above the game's own address ranges, and indexed on a thread
//! of its own while the game starts.

use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use ravana_shader::ShaderError;
use ravana_shader::archive;
use ravana_sys::file::MappedFile;
use ravana_sys::vm::Placement;

/// The archive holding the game's shaders.
const ARCHIVE: &str = "shaders.rpf";

/// Where the archive's view may go: above anything the game reserves.
const VIEW_PLACEMENT: Placement = Placement {
    lowest: 1 << 41,
    highest: 0,
    alignment: 0,
    top_down: false,
};

/// Where one container's packed stream lies in the archive.
#[derive(Debug, Clone)]
struct Entry {
    /// The stream's offset in the file.
    stream: usize,
    /// The stream's size.
    packed: usize,
    /// The container's size.
    size: usize,
    /// The record's name, when it has one.
    name: Option<Box<str>>,
}

/// The game's containers by digest.
#[derive(Debug)]
pub(crate) struct Library {
    /// The archive, mapped.
    file: MappedFile,
    /// Where each container lies, by its digest.
    entries: HashMap<[u8; 16], Entry>,
}

impl Library {
    /// Maps and indexes the archive at `path`.
    fn open(path: &Path) -> Option<Self> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let file = MappedFile::open(&wide, VIEW_PLACEMENT)
            .inspect_err(|error| {
                tracing::warn!(target: "pipelines", %error, path = %path.display(), "the game's shader archive does not open");
            })
            .ok()?;
        let mut entries = HashMap::new();
        for record in archive::records(file.bytes()) {
            let Some(digest) = record.hash_digest() else {
                continue;
            };
            entries.entry(digest).or_insert_with(|| Entry {
                stream: record.stream_offset(),
                packed: record.packed_size(),
                size: record.size(),
                name: record.name.map(Box::from),
            });
        }
        Some(Self { file, entries })
    }

    /// Whether the archive holds the container of `digest`.
    pub(crate) fn contains(&self, digest: &[u8; 16]) -> bool {
        self.entries.contains_key(digest)
    }

    /// The name of the container of `digest`, when its record has one.
    pub(crate) fn name(&self, digest: &[u8; 16]) -> Option<&str> {
        self.entries.get(digest)?.name.as_deref()
    }

    /// The container of `digest`, unpacked; `None` when the archive has
    /// none.
    pub(crate) fn container(&self, digest: &[u8; 16]) -> Option<Result<Vec<u8>, ShaderError>> {
        let entry = self.entries.get(digest)?;
        let stream = self
            .file
            .bytes()
            .get(entry.stream..entry.stream.checked_add(entry.packed)?)?;
        Some(archive::unpack_stream(stream, entry.size))
    }

    /// How many containers it indexes.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// The index, once made; `None` inside when there is no archive.
static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();

/// The game's shader archive, from the folder the launcher named.
fn archive_path() -> Option<PathBuf> {
    let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
    Some(config.game_dir?.join(ARCHIVE))
}

/// Starts indexing the game's archive on a thread of its own.
pub(crate) fn start() {
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana shaders"))
        .spawn(|| {
            let started = Instant::now();
            let library =
                LIBRARY.get_or_init(|| archive_path().and_then(|path| Library::open(&path)));
            if let Some(library) = library {
                tracing::info!(
                    target: "pipelines",
                    containers = library.len(),
                    ms = started.elapsed().as_millis(),
                    "the game's shader containers are indexed"
                );
            }
        });
    if let Err(error) = spawned {
        tracing::error!(target: "pipelines", %error, "no thread to index the game's shaders");
        let _ = LIBRARY.set(None);
    }
}

/// The index if it is made already.
pub(crate) fn ready() -> Option<&'static Library> {
    LIBRARY.get().and_then(Option::as_ref)
}

/// The index, waiting for it to be made; made here when nothing started
/// it.
pub(crate) fn wait() -> Option<&'static Library> {
    LIBRARY
        .get_or_init(|| archive_path().and_then(|path| Library::open(&path)))
        .as_ref()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::Library;

    /// The game's archive, when `RAVANA_GAME_DIR` names the dump.
    pub(crate) fn game_library() -> Option<Library> {
        let directory = std::env::var_os("RAVANA_GAME_DIR")?;
        Library::open(&PathBuf::from(directory).join(super::ARCHIVE))
    }

    /// The game's archive indexes its containers, each found and unpacked
    /// by its digest.
    #[test]
    fn indexes_the_game_archive() {
        let Some(library) = game_library() else {
            return;
        };
        assert!(library.len() > 20_000, "{}", library.len());
        let (digest, _) = library.entries.iter().next().unwrap();
        let container = library.container(digest).unwrap().unwrap();
        let parsed = ravana_shader::container::Container::parse(&container).unwrap();
        assert_eq!(parsed.hash(), Some(*digest));
        assert!(library.container(&[0xEE; 16]).is_none());
    }
}
