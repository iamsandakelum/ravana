//! The book of the graphics pipelines the title ships in its pipeline
//! pack, for a warm to build before the title first asks: each record made
//! into the creation stream the title hands the device for it, its
//! containers found in the shader archive by their digests, read by the
//! same walk as the title's own streams, so its shaders, state and key are
//! what a run makes, and written as the book writes, into the pack's folder
//! beside the pipeline library, each file whole beside its place and then
//! renamed in.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ravana_programs::archive::{self, Record as Packed};
use ravana_programs::pack::states::Named;
use ravana_programs::pack::{self, Pack, effects, stream};

use super::book::{PIPELINES, SHADERS, pipeline_record, shader_record, stage_number};
use super::record::Record;
use super::{library, translation, walk};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// The pack's folder under the pipeline library's.
pub const FOLDER: &str = "pack";

/// The pack's folder: the cache's pipeline library's, then [`FOLDER`].
pub fn folder() -> Option<PathBuf> {
    translation::cache_root().map(|root| root.join(library::FOLDER).join(FOLDER))
}

/// The container a digest names, unpacked; none where the archive has
/// none or it does not unpack.
fn container(containers: &HashMap<[u8; 16], Packed<'_>>, digest: [u8; 16]) -> Option<Vec<u8>> {
    containers.get(&digest)?.unpack().ok()
}

/// The book of a pack: the shaders' file, the pipelines' file, and how
/// many pipelines the second holds.
#[derive(Debug, Default)]
pub struct Book {
    /// The shaders' file.
    pub shaders: Vec<u8>,
    /// The pipelines' file.
    pub pipelines: Vec<u8>,
    /// The pipelines it holds.
    pub count: usize,
}

/// Writes the book of the pipeline pack in the shader archive of the game
/// in `game_dir` into the pack's folder: how many pipelines it holds.
///
/// # Errors
///
/// Why the archive, its pack or the folder could not be had.
pub fn write(game_dir: &Path) -> Result<usize, String> {
    let made = book(game_dir)?;
    let folder = folder().ok_or("no cache folder")?;
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    put(&folder.join(SHADERS), &made.shaders)?;
    put(&folder.join(PIPELINES), &made.pipelines)?;
    Ok(made.count)
}

/// The book of the pipeline pack in the shader archive of the game in
/// `game_dir`: each record its containers and states have, made into the
/// title's stream and read by its walk.
///
/// # Errors
///
/// Why the archive or its pack could not be read.
pub fn book(game_dir: &Path) -> Result<Book, String> {
    let path = game_dir.join(ARCHIVE);
    let data = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let bytes = pack::find(&data).map_err(|error| format!("no pipeline pack: {error}"))?;
    let pack = Pack::parse(&bytes).map_err(|error| format!("the pipeline pack: {error}"))?;
    let named = Named::find(&pack, &effects::states(&data));
    let containers: HashMap<[u8; 16], Packed<'_>> = archive::records(&data)
        .filter_map(|record| record.hash_digest().map(|digest| (digest, record)))
        .collect();
    let mut known: HashSet<[u8; 32]> = HashSet::new();
    let mut made = Book::default();
    for record in pack.graphics() {
        let digests = stream::digests(&record);
        let Some(first) = digests
            .first
            .and_then(|digest| container(&containers, digest))
        else {
            continue;
        };
        let pixel = match digests.pixel {
            Some(digest) => match container(&containers, digest) {
                Some(bytes) => Some(bytes),
                None => continue,
            },
            None => None,
        };
        let Ok(stream) = stream::stream(&record, &named, &first, digests.mesh, pixel.as_deref())
        else {
            continue;
        };
        let (_, stages, state) = unsafe { walk(stream.bytes().as_ptr(), stream.bytes().len()) };
        let mut canonical = Vec::new();
        state.canonical(&mut canonical);
        let key = Record::new(stages.clone(), Some(state)).key();
        let mut numbered = Vec::with_capacity(stages.len());
        for shader in &stages {
            let Some(number) = stage_number(shader.stage) else {
                continue;
            };
            let hash = *blake3::hash(&shader.bytes).as_bytes();
            if known.insert(hash) {
                made.shaders
                    .extend(shader_record(number, hash, &shader.bytes));
            }
            numbered.push((number, hash));
        }
        made.pipelines
            .extend(pipeline_record(key, &numbered, Some(&canonical)));
        made.count += 1;
    }
    Ok(made)
}

/// Writes `bytes` whole beside `path`, then renames them in.
fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let beside = path.with_extension("new");
    let mut out =
        std::fs::File::create(&beside).map_err(|error| format!("{}: {error}", beside.display()))?;
    out.write_all(bytes)
        .and_then(|()| out.sync_all())
        .map_err(|error| format!("{}: {error}", beside.display()))?;
    drop(out);
    std::fs::rename(&beside, path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The request a warm process answers by writing the pack's book.
pub const REQUEST: &str = "pack";

/// The exit code of a request whose game or pack could not be read.
const UNREAD: u32 = 4;

/// Answers a warm process's `pack` request: writes the book of the pack in
/// the game folder `RAVANA_GAME_DIR` names and tells standard output
/// `pack <count>`, or `pack refused <why>`; the process's exit code.
pub fn request() -> u32 {
    let made = std::env::var_os("RAVANA_GAME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| String::from("RAVANA_GAME_DIR names no game folder"))
        .and_then(|game| write(&game));
    let mut out = std::io::stdout().lock();
    let line = match &made {
        Ok(count) => format!("pack {count}"),
        Err(why) => format!("pack refused {why}"),
    };
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        return 1;
    }
    if made.is_ok() { 0 } else { UNREAD }
}

#[cfg(test)]
mod tests {
    use super::super::book::read_entry;

    /// With the game named, the pack's book holds most of its graphics
    /// records, every pipeline entry reading back whole with its stages.
    #[test]
    fn the_pack_makes_a_book() {
        let Some(game) = std::env::var_os("RAVANA_GAME_DIR") else {
            return;
        };
        let made = super::book(std::path::Path::new(&game)).unwrap();
        assert!(made.count > 20_000, "{}", made.count);
        let (mut at, mut entries) = (0, 0);
        while at + 4 <= made.pipelines.len() {
            let len = u32::from_le_bytes(made.pipelines[at..at + 4].try_into().unwrap());
            let len = usize::try_from(len).unwrap();
            let entry = read_entry(&made.pipelines[at + 4..at + 4 + len]).unwrap();
            assert!(!entry.stages.is_empty() && entry.state.is_some());
            entries += 1;
            at += 4 + len;
        }
        assert_eq!((entries, at), (made.count, made.pipelines.len()));
    }
}
