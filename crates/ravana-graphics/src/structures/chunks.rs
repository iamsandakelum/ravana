//! The structure work the card is given, chunk by chunk, so a lost card
//! can be told by the chunk and the item it stopped in. Every chunk of
//! passes, builds, copies or compactions takes the next number; with the
//! removal records kept its list gets an event around it, whose text names
//! the number, what the chunk holds and its place among its level's, its
//! items, their triangles or instances, their scratch and the first and
//! last title addresses, and the records keep that text as the context of
//! any operation inside it. The manifest of each, item by item, is kept for
//! the last [`KEPT`] chunks: a loss's report names the item the card
//! stopped at from the builds and copies the records count after the
//! event's start, gives the manifest of the chunk it named, and tells the
//! last [`TOLD`] chunks recorded.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

#[cfg(test)]
mod tests;

/// The chunks whose manifests are kept.
const KEPT: usize = 1024;

/// The chunks a loss's report tells.
const TOLD: usize = 32;

/// What a chunk's event text says before its number.
const MARK: &str = "structures chunk ";

/// What a chunk holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The passes writing what a level's builds read.
    Passes,
    /// Bottom levels built or updated.
    Bottoms,
    /// Top levels built or updated.
    Tops,
    /// The title's copies.
    Copies,
    /// Compactions of Ravana's own.
    Compactions,
}

impl Kind {
    /// Its name in words.
    const fn name(self) -> &'static str {
        match self {
            Self::Passes => "passes",
            Self::Bottoms => "bottom levels",
            Self::Tops => "top levels",
            Self::Copies => "copies",
            Self::Compactions => "compactions",
        }
    }

    /// What its items count: triangles, instances, threads or bytes.
    const fn counted(self) -> &'static str {
        match self {
            Self::Passes => "threads",
            Self::Bottoms => "triangles",
            Self::Tops => "instances",
            Self::Copies | Self::Compactions => "bytes",
        }
    }
}

/// An item of a chunk: a build, an update, a copy, a compaction or a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Item {
    /// The title address it writes, or a pass's card address.
    pub(super) destination: u64,
    /// The title address it reads: an update's or a copy's source; 0 for
    /// none.
    pub(super) source: u64,
    /// Whether it is an update.
    pub(super) update: bool,
    /// A bottom level's triangles, a top level's instances, a pass's
    /// threads, a copy's bytes.
    pub(super) count: u64,
    /// A bottom level's geometries.
    pub(super) geometries: u32,
    /// Its host build flags.
    pub(super) flags: u32,
    /// The bytes of scratch it takes.
    pub(super) scratch: u64,
}

/// A chunk recorded.
#[derive(Debug, Clone)]
struct Chunk {
    /// Its number.
    number: u64,
    /// The number of the PC list it is recorded on.
    list: u64,
    /// What it holds.
    kind: Kind,
    /// Its place among its level's chunks, from 1, and their count.
    place: (usize, usize),
    /// Its items, in the order they are recorded.
    items: Vec<Item>,
    /// When it was recorded.
    at: Instant,
}

/// The next chunk's number.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The manifests of the last [`KEPT`] chunks, the newest last.
static RING: Mutex<VecDeque<Chunk>> = Mutex::new(VecDeque::new());

/// The chunk a loss's report named last, 0 for none.
static NAMED: AtomicU64 = AtomicU64::new(0);

/// The text of a chunk numbered `number` of `kind`, at `place` among its
/// level's, of `items`: what its event says and its report's line tells.
pub(super) fn text(number: u64, kind: Kind, place: (usize, usize), items: &[Item]) -> String {
    let mut text = format!(
        "{MARK}{number}: {} {} of {}, {} items",
        kind.name(),
        place.0,
        place.1,
        items.len()
    );
    let updates = items.iter().filter(|item| item.update).count();
    if updates > 0 {
        let _ = write!(text, " ({updates} updates)");
    }
    let counted: u64 = items.iter().map(|item| item.count).sum();
    let _ = write!(text, ", {counted} {}", kind.counted());
    let geometries: u64 = items.iter().map(|item| u64::from(item.geometries)).sum();
    if geometries > 0 {
        let _ = write!(text, " in {geometries} geometries");
    }
    let scratch: u64 = items.iter().map(|item| item.scratch).sum();
    if scratch > 0 {
        let _ = write!(text, ", {} KiB scratch", scratch.div_ceil(1024));
    }
    if let (Some(first), Some(last)) = (items.first(), items.last()) {
        let _ = write!(
            text,
            ", first {:#x}, last {:#x}",
            first.destination, last.destination
        );
    }
    text
}

/// The words for `item`, the `index`th from 0 of a chunk of `kind`.
pub(super) fn item_text(kind: Kind, index: usize, item: &Item) -> String {
    let what = match (kind, item.update) {
        (Kind::Bottoms, false) => "a bottom-level build",
        (Kind::Bottoms, true) => "a bottom-level update",
        (Kind::Tops, false) => "a top-level build",
        (Kind::Tops, true) => "a top-level update",
        (Kind::Copies, _) => "a copy",
        (Kind::Compactions, _) => "a compaction",
        (Kind::Passes, _) => "a pass",
    };
    let mut text = format!("item {} {what} of {:#x}", index + 1, item.destination);
    if item.source != 0 {
        let _ = write!(text, " from {:#x}", item.source);
    }
    let _ = write!(text, ", {} {}", item.count, kind.counted());
    if item.geometries > 0 {
        let _ = write!(text, " in {} geometries", item.geometries);
    }
    if matches!(kind, Kind::Bottoms | Kind::Tops) {
        let _ = write!(text, ", flags {:#x}", item.flags);
    }
    if item.scratch > 0 {
        let _ = write!(text, ", {} KiB scratch", item.scratch.div_ceil(1024));
    }
    text
}

/// What the chunk numbered `number` held, as its event told it, from the
/// manifests kept; none once it is no longer kept.
pub(super) fn manifest(number: u64) -> Option<String> {
    let ring = RING.lock().unwrap_or_else(PoisonError::into_inner);
    let chunk = ring.iter().find(|chunk| chunk.number == number)?;
    Some(text(chunk.number, chunk.kind, chunk.place, &chunk.items))
}

/// The number of the chunk an event's `context` text names; none for
/// text that names none.
pub(super) fn number_of(context: &str) -> Option<u64> {
    let rest = context.strip_prefix(MARK)?;
    let digits = rest.split(':').next()?;
    digits.trim().parse().ok()
}

/// Keeps `chunk` as the newest, the oldest let go past [`KEPT`].
fn keep(chunk: Chunk) {
    let mut ring = RING.lock().unwrap_or_else(PoisonError::into_inner);
    if ring.len() >= KEPT {
        ring.pop_front();
    }
    ring.push_back(chunk);
}

/// `text` as the wide string with its end an event is given.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Takes the next number for a chunk of `items` of `kind`, at `place`
/// among its level's, recorded on the PC list numbered `list`, keeps its
/// manifest and, with the removal records following each list's
/// operations, begins its event on `recording`, which [`end`] ends; the
/// number.
pub(super) fn begin(
    recording: &ID3D12GraphicsCommandList,
    list: u64,
    (kind, place): (Kind, (usize, usize)),
    items: Vec<Item>,
) -> u64 {
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    if crate::removal::marked() {
        let said = wide(&text(number, kind, place, &items));
        let bytes = u32::try_from(said.len() * 2).unwrap_or(0);
        unsafe { recording.BeginEvent(0, Some(said.as_ptr().cast()), bytes) };
    }
    keep(Chunk {
        number,
        list,
        kind,
        place,
        items,
        at: Instant::now(),
    });
    number
}

/// Ends on `recording` the event [`begin`] began, with the removal records
/// following each list's operations.
pub(super) fn end(recording: &ID3D12GraphicsCommandList) {
    if crate::removal::marked() {
        unsafe { recording.EndEvent() };
    }
}

/// The number the removal records give a dispatch.
const DISPATCH: i32 = 6;

/// The numbers the removal records give a build and a copy of a
/// ray-tracing structure.
const STRUCTURE_WORK: [i32; 2] = [31, 33];

/// The items of a chunk of `kind` the removal records' operations `done`,
/// finished since its event began, finished: its passes' dispatches, or
/// its builds and copies.
fn items_done(kind: Kind, done: &[i32]) -> usize {
    done.iter()
        .filter(|&&operation| match kind {
            Kind::Passes => operation == DISPATCH,
            _ => STRUCTURE_WORK.contains(&operation),
        })
        .count()
}

/// The words for the chunk an event's `context` names, with the item the
/// card stopped at where `done` holds the removal records' operations
/// finished inside it since the event began: none where the context names
/// no chunk. The chunk is noted for the report's manifest; the ring is not
/// waited for.
pub(crate) fn told(context: &str, done: Option<&[i32]>) -> Option<String> {
    let number = number_of(context)?;
    NAMED.store(number, Ordering::Relaxed);
    let ring = RING.try_lock().ok();
    told_of(ring.as_deref(), context, done)
}

/// [`told`]'s words, the chunks `ring` keeps looked through for the one
/// `context` names; with no ring, or the chunk not in it, the text alone.
fn told_of(ring: Option<&VecDeque<Chunk>>, context: &str, done: Option<&[i32]>) -> Option<String> {
    let number = number_of(context)?;
    let found = ring.and_then(|ring| ring.iter().find(|chunk| chunk.number == number));
    let Some(chunk) = found else {
        return Some(format!("{context} (its manifest no longer kept)"));
    };
    let mut told = format!("{context} on host list {}", chunk.list);
    if let Some(done) = done.map(|done| items_done(chunk.kind, done)) {
        match chunk.items.get(done) {
            Some(item) => {
                let _ = write!(
                    told,
                    "; the first item not done: {}",
                    item_text(chunk.kind, done, item)
                );
            }
            None => told.push_str("; every item done"),
        }
    }
    Some(told)
}

/// The lines a loss's report found at `now` gives the structure work: the
/// manifest of the chunk the records named, item by item, then the last
/// [`TOLD`] chunks recorded, oldest first, each with its list and how long
/// before; none while no chunk was recorded, and a line saying so when a
/// thread holds the ring.
pub(crate) fn report(now: Instant) -> Vec<String> {
    let Ok(ring) = RING.try_lock() else {
        return vec![String::from(
            "the manifests of the structure work were being written and are not told",
        )];
    };
    lines_of(&ring, NAMED.load(Ordering::Relaxed), now)
}

/// [`report`]'s lines of the chunks `ring` keeps, the newest last, the
/// chunk numbered `named` the one the records named, as of `now`.
fn lines_of(ring: &VecDeque<Chunk>, named: u64, now: Instant) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(chunk) = ring.iter().find(|chunk| chunk.number == named) {
        lines.push(format!(
            "the chunk the records named, item by item: {}",
            text(chunk.number, chunk.kind, chunk.place, &chunk.items)
        ));
        lines.extend(
            chunk
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| item_text(chunk.kind, index, item)),
        );
    }
    let skip = ring.len().saturating_sub(TOLD);
    let last: Vec<String> = ring
        .iter()
        .skip(skip)
        .map(|chunk| {
            let before = now.saturating_duration_since(chunk.at).as_millis();
            format!(
                "{} ms before, host list {}: {}",
                before,
                chunk.list,
                text(chunk.number, chunk.kind, chunk.place, &chunk.items)
            )
        })
        .collect();
    if !last.is_empty() {
        lines.push(format!(
            "the last {} chunks of structure work recorded, oldest first:",
            last.len()
        ));
        lines.extend(last);
    }
    lines
}
