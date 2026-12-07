//! The book of the pipelines the title creates, spec 09 3.17, kept with
//! `RAVANA_PIPELINE_BOOK=1`, which the launcher sets, so `ravana warm`
//! makes them ahead of play in processes of their own: two files beside
//! the pipeline library that only grow, `known-shaders.bin` holding each
//! shader container once by its BLAKE3, and `known-pipelines.bin` each
//! pipeline once by its key, with its stages' hashes and its graphics
//! state. A run's notes are appended every 2 s by a thread of their own,
//! shaders first, so a pipeline never names a shader the file does not
//! hold yet; the first note learns what the files hold and cuts a torn
//! tail. A pipeline is read back by its number in the pipelines file, its
//! shaders from the shaders file. A run started to record the book,
//! `RAVANA_RECORD_BOOK=1`, ends itself once the book has taken nothing new
//! for 20 s after the first frame, or after 4 minutes, the book appended
//! first: the title makes nearly all its pipelines as it starts.
//!
//! ```text
//! known-shaders.bin    stage u8, BLAKE3 [u8; 32], bytes u32, the container
//! known-pipelines.bin  bytes u32, then: key [u8; 16], stages u8, each stage
//!                      u8 and BLAKE3 [u8; 32], state u8 (0 or 1), the
//!                      state's canonical bytes
//! ```
//!
//! Stages are numbered vertex 0, pixel 1, domain 2, hull 3, geometry 4,
//! compute 5, amplification 6 and mesh 7.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::record::Record;
use super::state::GraphicsState;
use super::{STAGES, Shader, intern, library, translation};

/// Keeps the book: `RAVANA_PIPELINE_BOOK=1`.
static PIPELINE_BOOK: Flag = Flag::new("RAVANA_PIPELINE_BOOK", Rule::OnlyIfOne);

/// Records the book and ends the run once it is recorded:
/// `RAVANA_RECORD_BOOK=1`, set by the warm that records an empty book by
/// starting the game.
static RECORD_BOOK: Flag = Flag::new("RAVANA_RECORD_BOOK", Rule::OnlyIfOne);

/// How long a recording run's book must take nothing new, after the first
/// frame, before the run ends.
const QUIET: Duration = Duration::from_secs(20);

/// The longest a recording run lasts.
const MOST_RECORDING: Duration = Duration::from_secs(240);

/// How often a recording run looks whether it is done.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// When the run's clocks for the book started.
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// When the book last took a pipeline new to it, in milliseconds since
/// [`STARTED`].
static LAST_NEW: AtomicU64 = AtomicU64::new(0);

/// Pipelines this run added to the book.
static ADDED: AtomicU64 = AtomicU64::new(0);

/// The shaders' file.
pub const SHADERS: &str = "known-shaders.bin";

/// The pipelines' file.
pub const PIPELINES: &str = "known-pipelines.bin";

/// The bytes of a shader record's head: stage, hash and length.
const SHADER_HEAD: usize = 1 + 32 + 4;

/// How often what was noted is appended.
const FLUSH: Duration = Duration::from_secs(2);

/// The book's shaders by hash: each one's stage number, where its
/// container starts in the shaders file and its bytes.
pub type ShaderIndex = HashMap<[u8; 32], (u8, u64, u32)>;

/// A pipeline read back from the book.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its key.
    pub key: [u8; 16],
    /// Its stages: each one's number and container hash.
    pub stages: Vec<(u8, [u8; 32])>,
    /// Its graphics state's canonical bytes; none for compute.
    pub state: Option<Vec<u8>>,
}

/// What the book knows and what waits to be appended.
#[derive(Debug, Default)]
struct Open {
    /// The folder of the files.
    folder: PathBuf,
    /// The keys of the pipelines it holds.
    keys: HashSet<[u8; 16]>,
    /// The hashes of the shaders it holds.
    shaders: HashSet<[u8; 32]>,
    /// Shader records waiting to be appended.
    new_shaders: Vec<u8>,
    /// Pipeline records waiting to be appended.
    new_pipelines: Vec<u8>,
}

/// The book in this run.
#[derive(Debug)]
enum Book {
    /// Not opened yet: nothing was noted.
    Unopened,
    /// Open.
    Open(Open),
    /// It could not be opened, so nothing is kept.
    Off,
}

/// The book.
static BOOK: Mutex<Book> = Mutex::new(Book::Unopened);

/// The number of the stage `name`.
pub(crate) fn stage_number(name: &str) -> Option<u8> {
    STAGES
        .iter()
        .position(|&(_, known)| known == name)
        .and_then(|at| u8::try_from(at).ok())
}

/// The name of stage `number`.
pub fn stage_name(number: u8) -> Option<&'static str> {
    STAGES.get(usize::from(number)).map(|&(_, name)| name)
}

/// The pipeline entry of `key`, `stages` and `state`, as the pipelines
/// file holds it, its length before it.
pub fn pipeline_record(key: [u8; 16], stages: &[(u8, [u8; 32])], state: Option<&[u8]>) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend(key);
    entry.push(u8::try_from(stages.len()).unwrap_or(u8::MAX));
    for (number, hash) in stages {
        entry.push(*number);
        entry.extend(hash);
    }
    match state {
        Some(bytes) => {
            entry.push(1);
            entry.extend(bytes);
        }
        None => entry.push(0),
    }
    let mut record = u32::try_from(entry.len())
        .unwrap_or(u32::MAX)
        .to_le_bytes()
        .to_vec();
    record.extend(entry);
    record
}

/// The pipeline entry `bytes` hold; none when they do not read whole.
pub fn read_entry(bytes: &[u8]) -> Option<Entry> {
    let key: [u8; 16] = bytes.get(..16)?.try_into().ok()?;
    let count = usize::from(*bytes.get(16)?);
    let mut at = 17;
    let mut stages = Vec::with_capacity(count);
    for _ in 0..count {
        let number = *bytes.get(at)?;
        let hash: [u8; 32] = bytes.get(at + 1..at + 33)?.try_into().ok()?;
        stages.push((number, hash));
        at += 33;
    }
    let state = match *bytes.get(at)? {
        0 => None,
        1 => Some(bytes.get(at + 1..)?.to_vec()),
        _ => return None,
    };
    (state.is_some() || at + 1 == bytes.len()).then_some(Entry { key, stages, state })
}

/// The shader record of a container `bytes` of stage `number` with
/// `hash`.
pub fn shader_record(number: u8, hash: [u8; 32], bytes: &[u8]) -> Vec<u8> {
    let mut record = Vec::with_capacity(SHADER_HEAD + bytes.len());
    record.push(number);
    record.extend(hash);
    record.extend(u32::try_from(bytes.len()).unwrap_or(u32::MAX).to_le_bytes());
    record.extend(bytes);
    record
}

/// The index of the shaders file `file`: each hash with its stage and
/// where its container lies; and where its last whole record ends.
fn shader_index(file: &mut File) -> std::io::Result<(ShaderIndex, u64)> {
    let length = file.metadata()?.len();
    let mut found = HashMap::new();
    let mut at = 0_u64;
    let mut head = [0_u8; SHADER_HEAD];
    while at + SHADER_HEAD as u64 <= length {
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut head)?;
        let mut hash = [0_u8; 32];
        hash.copy_from_slice(&head[1..33]);
        let bytes = u32::from_le_bytes([head[33], head[34], head[35], head[36]]);
        let end = at + SHADER_HEAD as u64 + u64::from(bytes);
        if end > length {
            break;
        }
        found.insert(hash, (head[0], at + SHADER_HEAD as u64, bytes));
        at = end;
    }
    Ok((found, at))
}

/// The entries of the pipelines file `file`, in order, and where its last
/// whole record ends.
fn pipeline_entries(file: &mut File) -> std::io::Result<(Vec<Entry>, u64)> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.read_to_end(&mut bytes)?;
    let mut entries = Vec::new();
    let mut at = 0_usize;
    while let Some(head) = bytes.get(at..at + 4) {
        let length = usize::try_from(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
            .unwrap_or(usize::MAX);
        let Some(entry) = bytes
            .get(at + 4..at.saturating_add(4).saturating_add(length))
            .and_then(read_entry)
        else {
            break;
        };
        entries.push(entry);
        at += 4 + length;
    }
    Ok((entries, u64::try_from(at).unwrap_or(u64::MAX)))
}

/// Opens the files in `folder`, made when missing, learning what they hold
/// and cutting each back to its last whole record.
fn open_in(folder: &Path) -> std::io::Result<Open> {
    std::fs::create_dir_all(folder)?;
    let options = || {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        options
    };
    let mut shaders = options().open(folder.join(SHADERS))?;
    let (found, end) = shader_index(&mut shaders)?;
    if end < shaders.metadata()?.len() {
        shaders.set_len(end)?;
    }
    let mut pipelines = options().open(folder.join(PIPELINES))?;
    let (entries, end) = pipeline_entries(&mut pipelines)?;
    if end < pipelines.metadata()?.len() {
        pipelines.set_len(end)?;
    }
    tracing::info!(target: "pipelines", pipelines = entries.len(), shaders = found.len(), "the book of created pipelines is open");
    Ok(Open {
        folder: folder.to_path_buf(),
        keys: entries.iter().map(|entry| entry.key).collect(),
        shaders: found.into_keys().collect(),
        new_shaders: Vec::new(),
        new_pipelines: Vec::new(),
    })
}

/// Appends what `open` noted to its files, shaders first; false when a
/// write fails, which loses those notes.
fn flush(open: &mut Open) -> bool {
    let append = |name: &str, bytes: &[u8]| {
        if bytes.is_empty() {
            return Ok(());
        }
        OpenOptions::new()
            .append(true)
            .open(open.folder.join(name))
            .and_then(|mut file| file.write_all(bytes))
    };
    let shaders = std::mem::take(&mut open.new_shaders);
    let pipelines = std::mem::take(&mut open.new_pipelines);
    let written = append(SHADERS, &shaders).and_then(|()| append(PIPELINES, &pipelines));
    if let Err(error) = &written {
        tracing::warn!(target: "pipelines", %error, "the book of created pipelines could not be written: what was noted is lost");
    }
    written.is_ok()
}

/// Notes in `open` the pipeline of `key` with `stages` and `state`: its
/// shaders the book does not hold yet first. Nothing for a known key or no
/// shaders.
fn note_in(open: &mut Open, key: [u8; 16], stages: &[Arc<Shader>], state: Option<&GraphicsState>) {
    if stages.is_empty() || open.keys.contains(&key) {
        return;
    }
    let mut numbered = Vec::with_capacity(stages.len());
    for shader in stages {
        let Some(number) = stage_number(shader.stage) else {
            return;
        };
        let hash = *blake3::hash(&shader.bytes).as_bytes();
        if open.shaders.insert(hash) {
            open.new_shaders
                .extend(shader_record(number, hash, &shader.bytes));
        }
        numbered.push((number, hash));
    }
    let state = state.map(|state| {
        let mut bytes = Vec::new();
        state.canonical(&mut bytes);
        bytes
    });
    open.new_pipelines
        .extend(pipeline_record(key, &numbered, state.as_deref()));
    open.keys.insert(key);
    ADDED.fetch_add(1, Ordering::Relaxed);
    LAST_NEW.store(
        u64::try_from(STARTED.elapsed().as_millis()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

/// The book's folder: the pipeline library's, under the cache.
pub fn folder() -> Option<PathBuf> {
    translation::cache_root().map(|root| root.join(library::FOLDER))
}

/// Notes the pipeline of `record` in the book when it is kept, opening
/// the book and starting its writer at the first note.
pub fn note(record: &Record) {
    if !PIPELINE_BOOK.on() {
        return;
    }
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(*book, Book::Unopened) {
        let opened = folder().and_then(|folder| {
            open_in(&folder)
                .inspect_err(|error| {
                    tracing::warn!(target: "pipelines", %error, "the book of created pipelines cannot be opened");
                })
                .ok()
        });
        *book = opened.map_or(Book::Off, |open| {
            let _ = std::thread::Builder::new()
                .name(String::from("ravana pipeline book"))
                .spawn(writer);
            Book::Open(open)
        });
    }
    if let Book::Open(open) = &mut *book {
        note_in(open, record.key(), record.stages(), record.state());
    }
}

/// Appends what the book noted so far now, where the writer would every
/// 2 s.
pub fn flush_now() {
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Book::Open(open) = &mut *book {
        flush(open);
    }
}

/// Whether a recording run is recorded `elapsed` into it: it has run 4
/// minutes, or its book has taken nothing new for 20 s since the later of
/// its first frame, `first_frame` into it, and its last new pipeline,
/// `last_new` into it.
pub fn recorded(elapsed: Duration, first_frame: Option<Duration>, last_new: Duration) -> bool {
    elapsed >= MOST_RECORDING
        || first_frame.is_some_and(|first| elapsed.saturating_sub(first.max(last_new)) >= QUIET)
}

/// Watches a recording run, `RAVANA_RECORD_BOOK=1`: once it is recorded,
/// the book is appended to, said, and the run handed to `end`, which ends
/// the process. Nothing without the switch.
pub fn end_when_recorded(end: fn()) {
    if !RECORD_BOOK.on() {
        return;
    }
    LazyLock::force(&STARTED);
    tracing::info!(target: "pipelines", "a run recording the book: it ends itself once the book has taken nothing new for 20 s after the first frame, or after 4 minutes");
    let _ = std::thread::Builder::new()
        .name(String::from("ravana book recording"))
        .spawn(move || {
            let mut first_frame = None;
            loop {
                std::thread::sleep(LOOK_EVERY);
                let elapsed = STARTED.elapsed();
                if first_frame.is_none() && crate::frames_begun() > 0 {
                    first_frame = Some(elapsed);
                }
                let last_new = Duration::from_millis(LAST_NEW.load(Ordering::Relaxed));
                if recorded(elapsed, first_frame, last_new) {
                    flush_now();
                    tracing::info!(target: "pipelines", added = ADDED.load(Ordering::Relaxed), seconds = elapsed.as_secs(), "the book is recorded: the run ends itself");
                    end();
                    return;
                }
            }
        });
}

/// The book's writer: appends what was noted every 2 s.
fn writer() {
    loop {
        std::thread::sleep(FLUSH);
        let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        if let Book::Open(open) = &mut *book {
            flush(open);
        }
    }
}

/// The pipelines the book in `folder` holds, in order, and its shaders by
/// hash with their stage and where their containers lie.
///
/// # Errors
///
/// When a file cannot be opened or read.
pub fn read_book(folder: &Path) -> std::io::Result<(Vec<Entry>, ShaderIndex)> {
    let mut pipelines = File::open(folder.join(PIPELINES))?;
    let (entries, _) = pipeline_entries(&mut pipelines)?;
    let mut shaders = File::open(folder.join(SHADERS))?;
    let (found, _) = shader_index(&mut shaders)?;
    Ok((entries, found))
}

/// The container of hash `hash` from the book's shaders `file`, found by
/// the `shaders` index; none when it is not there or does not read.
pub fn container(file: &mut File, shaders: &ShaderIndex, hash: &[u8; 32]) -> Option<Vec<u8>> {
    let &(_, at, bytes) = shaders.get(hash)?;
    let mut container = vec![0_u8; usize::try_from(bytes).ok()?];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut container).ok()?;
    Some(container)
}

/// The record of the pipeline `entry` read back from the book in
/// `folder`, its shaders interned from their containers there, given the
/// `shaders` index; none when a shader or the state does not read.
pub fn record_of(folder: &Path, entry: &Entry, shaders: &ShaderIndex) -> Option<Record> {
    let mut file = File::open(folder.join(SHADERS)).ok()?;
    let mut stages = Vec::with_capacity(entry.stages.len());
    for (number, hash) in &entry.stages {
        let container = container(&mut file, shaders, hash)?;
        stages.push(intern(stage_name(*number)?, &container));
    }
    let state = match &entry.state {
        Some(bytes) => Some(GraphicsState::from_canonical(bytes)?),
        None => None,
    };
    let record = Record::new(stages, state);
    (record.key() == entry.key).then_some(record)
}

#[cfg(test)]
mod tests;
