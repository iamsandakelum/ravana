//! The book of the compute pipelines the game ships, which `ravana warm`
//! builds ahead of play with no earlier run: a warm process asked
//! `RAVANA_WARM=ship` reads every container of the game's shader archive,
//! and every container the game's executable and its libraries hold as
//! they are, cuts each to the container's own size, as the title passes a
//! container, keeps those holding a compute program, each once by its
//! BLAKE3, in the archive's order and then the images', and writes them as
//! the book of created
//! pipelines is written, in [`FOLDER`] under the book's folder, each file
//! whole beside its place and then put there, the shaders first. A compute
//! pipeline's record is its one shader, so each is keyed as the title's
//! creation of it keys it. Other books the game's files give, written the
//! same way, sit beside it in [`BOOKS`].

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_programs::archive;
use ravana_programs::container::{Container, Tag};
use ravana_programs::native::{self, Stage};

use super::book;
use super::intern;
use super::record::Record;

/// The folder of the book of the game's compute pipelines, under the
/// book's own.
pub const FOLDER: &str = "shipped";

/// The folders under the book's own of the books the game's files give:
/// its compute pipelines, and the graphics pipelines of its pipeline pack.
pub const BOOKS: [&str; 2] = [FOLDER, super::pack::FOLDER];

/// The game's shader archive, in its folder.
pub const ARCHIVE: &str = "shaders.rpf";

/// The compute stage's number in the book.
const COMPUTE: u8 = 5;

/// The marker a container starts with.
const MAGIC: &[u8] = b"DXBC";

/// Where a container keeps its own size.
const SIZE_AT: usize = 0x18;

/// The extension of a file of the book being written.
const PARTIAL: &str = "partial";

/// `bytes` cut to the container's own size, as the title passes a
/// container; none when they start no container.
fn cut(bytes: &[u8]) -> Option<&[u8]> {
    Container::parse(bytes).ok()?;
    let size = bytes.get(SIZE_AT..SIZE_AT + 4)?;
    let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]);
    bytes.get(..usize::try_from(size).ok()?)
}

/// Whether the container `bytes` holds a compute program.
fn computes(bytes: &[u8]) -> bool {
    let Ok(container) = Container::parse(bytes) else {
        return false;
    };
    [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag))
        .and_then(|part| native::programs(part).ok())
        .is_some_and(|programs| programs.iter().any(|program| program.stage == Stage::Cs))
}

/// The containers `image` holds as they are, in order, each cut to its
/// own size.
fn raw(image: &[u8]) -> Vec<&[u8]> {
    memchr::memmem::find_iter(image, MAGIC)
        .filter_map(|at| image.get(at..).and_then(cut))
        .collect()
}

/// The containers of the archive `data`, unpacked on every core, in its
/// order, each cut to its own size, that `keep` keeps.
fn unpacked(data: &[u8], keep: fn(&[u8]) -> bool) -> Vec<Vec<u8>> {
    let records: Vec<archive::Record<'_>> = archive::records(data).collect();
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..threads.min(records.len()) {
            scope.spawn(|| {
                let mut mine = Vec::new();
                while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(bytes) = record.unpack() else {
                        continue;
                    };
                    if let Some(container) = cut(&bytes).filter(|container| keep(container)) {
                        mine.push((record.offset, container.to_vec()));
                    }
                }
                found
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .extend(mine);
            });
        }
    });
    let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found.sort_unstable_by_key(|(offset, _)| *offset);
    found.into_iter().map(|(_, bytes)| bytes).collect()
}

/// `first` and then `then`, each container once, by its BLAKE3, where it
/// first comes.
fn once(first: Vec<Vec<u8>>, then: Vec<&[u8]>) -> Vec<Vec<u8>> {
    let mut seen = HashSet::new();
    first
        .into_iter()
        .chain(then.into_iter().map(<[u8]>::to_vec))
        .filter(|bytes| seen.insert(*blake3::hash(bytes).as_bytes()))
        .collect()
}

/// The book's files of the compute pipelines of `containers`, in order:
/// the shaders' and the pipelines'.
fn book_of(containers: &[Vec<u8>]) -> (Vec<u8>, Vec<u8>) {
    let mut shaders = Vec::new();
    let mut pipelines = Vec::new();
    for bytes in containers {
        let hash = *blake3::hash(bytes).as_bytes();
        let key = Record::new(vec![intern("compute", bytes)], None).key();
        shaders.extend(book::shader_record(COMPUTE, hash, bytes));
        pipelines.extend(book::pipeline_record(key, &[(COMPUTE, hash)], None));
    }
    (shaders, pipelines)
}

/// Writes `bytes` as the file `name` in `folder`, whole beside its place
/// and then put there.
fn put(folder: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let partial = folder.join(format!("{name}.{PARTIAL}"));
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, folder.join(name))
}

/// Writes the book of the compute pipelines of `containers` in `folder`,
/// made when missing, the shaders first.
///
/// # Errors
///
/// When the folder cannot be made or a file cannot be written.
fn write_book(folder: &Path, containers: &[Vec<u8>]) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let (shaders, pipelines) = book_of(containers);
    put(folder, book::SHADERS, &shaders)?;
    put(folder, book::PIPELINES, &pipelines)
}

/// The executable at `image` and the libraries beside it that are the
/// game's, in name order: every one but Ravana's own.
pub fn images_of(image: &Path) -> Vec<std::path::PathBuf> {
    let mut libraries: Vec<std::path::PathBuf> = image
        .parent()
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let library = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"));
            let ours = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("ravana"));
            library && !ours
        })
        .collect();
    libraries.sort();
    std::iter::once(image.to_path_buf())
        .chain(libraries)
        .collect()
}

/// Writes in `folder` the book of the compute pipelines of the shader
/// archive at `archive` and of the executable and libraries at `images`;
/// how many it holds. An image that cannot be read gives none.
///
/// # Errors
///
/// When the archive cannot be read or the book cannot be written.
pub fn write(
    folder: &Path,
    archive: &Path,
    images: &[std::path::PathBuf],
) -> std::io::Result<usize> {
    let data = std::fs::read(archive)?;
    let from_archive = unpacked(&data, computes);
    drop(data);
    let mut from_images = Vec::new();
    for image in images {
        let Ok(bytes) = std::fs::read(image) else {
            continue;
        };
        from_images.extend(
            raw(&bytes)
                .into_iter()
                .filter(|container| computes(container))
                .map(<[u8]>::to_vec),
        );
    }
    let containers = once(
        from_archive,
        from_images.iter().map(Vec::as_slice).collect(),
    );
    write_book(folder, &containers)?;
    Ok(containers.len())
}

#[cfg(test)]
mod tests;
