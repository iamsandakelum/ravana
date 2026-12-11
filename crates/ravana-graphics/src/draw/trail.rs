//! What the card was given to run, kept so a lost device can be told by
//! the work it stopped in. Each indirect execution and dispatch recorded
//! takes the next number and a note of what it runs: its kind and
//! numbers, the shaders of its host pipeline by stage and short hash, the
//! host pipeline's own hash and the key of the title's pipeline record.
//! With the removal records following each list's operations
//! (`RAVANA_DRED_LEAN=0`), its list gets a marker before it, and
//! the numbers marked in each PC list's recording are kept in order, so
//! the markers the records count before a stopped operation name its
//! number, as the records keep no marker's text on every card. The
//! clamp before an indirect execution writes what it let run into a trail
//! in memory the processor reads: the number, the title's count, the
//! count kept, the most records, and the first record as asked and as
//! kept, so they can be read after the card is lost. The notes and the
//! trail keep the last 65,536 numbers, some ten frames.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;
use windows::core::Interface;

use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::record::Record;

/// The numbers the notes and the trail keep.
pub const SLOTS: u64 = 1 << 16;

/// The bytes of one number's place in the trail.
pub const SLOT_BYTES: u64 = 64;

/// The words of a place the clamp writes.
const WORDS: usize = 10;

/// What a marker says before the number.
const MARK: &str = "op ";

/// What a numbered operation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// An indirect execution of records of `kind`, as D3D12 numbers the
    /// argument, `stride` bytes apart, `most` at most.
    Indirect {
        /// The records' kind.
        kind: u32,
        /// The bytes from one record to the next.
        stride: u32,
        /// The most records, as cut to those the arguments' copy holds.
        most: u32,
    },
    /// A dispatch of these groups.
    Dispatch {
        /// The groups along X, Y and Z.
        groups: [u32; 3],
    },
}

/// A numbered operation's note.
#[derive(Debug, Clone)]
pub struct Note {
    /// What it is.
    pub what: What,
    /// The host pipeline it runs, when there is one.
    pub pipeline: Option<Arc<HostPipeline>>,
    /// The title's pipeline record, when known.
    pub record: Option<Arc<Record>>,
}

/// What the clamp of an indirect execution let run, as the trail holds
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clamped {
    /// The title's count, or the most records without one.
    pub counted: u32,
    /// The records it let run.
    pub kept: u32,
    /// The most records.
    pub most: u32,
    /// The first record's first three words as the title wrote them.
    pub asked: [u32; 3],
    /// The same as the execution reads them, bounded.
    pub ran: [u32; 3],
}

/// The next number.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A place in the notes: the last number that took it and its note.
type Place = Mutex<Option<(u64, Note)>>;

/// The notes, each place holding the last number that took it.
static NOTES: LazyLock<Vec<Place>> =
    LazyLock::new(|| (0..SLOTS).map(|_| Mutex::new(None)).collect());

/// Each device's trail, by the device's identity.
static TRAILS: Mutex<Vec<(usize, Buffer)>> = Mutex::new(Vec::new());

/// The numbers marked in each PC list's recording, in order, by the
/// list's number.
static MARKED: LazyLock<Mutex<HashMap<u64, Vec<u64>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Locks `mutex`, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The place of `number` in the notes and the trail.
fn place(number: u64) -> usize {
    usize::try_from(number % SLOTS).unwrap_or(0)
}

/// The low 32 bits of `number`, as the clamp writes it in the trail.
pub fn mark_of(number: u64) -> u32 {
    u32::try_from(number % (1 << 32)).unwrap_or(0)
}

/// Keeps `note` under the next number; the number.
pub fn keep(note: Note) -> u64 {
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Some(slot) = NOTES.get(place(number)) {
        *lock(slot) = Some((number, note));
    }
    number
}

/// Keeps `note` under the next number and, with the removal records
/// following each list's operations, marks it on the PC list `list` before
/// what is recorded next, noted as its recording's next marker; the
/// number.
pub fn note(list: &HostList, note: Note) -> u64 {
    let number = keep(note);
    if crate::removal::marked() {
        mark_in(list.number(), number);
        mark(list.marker_list(), number);
    }
    number
}

/// Notes `number` as the next marker of the recording of the PC list
/// numbered `list`.
pub fn mark_in(list: u64, number: u64) {
    lock(&MARKED).entry(list).or_default().push(number);
}

/// Forgets the markers of the PC list numbered `list`, as it is reset for
/// another recording.
pub fn forget(list: u64) {
    lock(&MARKED).remove(&list);
}

/// The number the `nth` marker, from 1, of the recording of the PC list
/// numbered `list` names; none for none.
pub fn marked(list: u64, nth: usize) -> Option<u64> {
    lock(&MARKED).get(&list)?.get(nth.checked_sub(1)?).copied()
}

/// The note of the number the `nth` marker of the PC list numbered `list`
/// names, in words, with what its clamp let run when the trail holds it;
/// none when there is no such marker or the notes no longer keep it.
pub fn told_marker(list: u64, nth: usize) -> Option<String> {
    let number = marked(list, nth)?;
    let note = noted(number)?;
    Some(describe(number, &note, clamped(number)))
}

/// Marks `number` on `list`, a marker the removal records keep.
fn mark(list: &ID3D12GraphicsCommandList, number: u64) {
    let text: Vec<u16> = format!("{MARK}{number}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let bytes = u32::try_from(text.len() * 2).unwrap_or(0);
    unsafe { list.SetMarker(0, Some(text.as_ptr().cast()), bytes) };
}

/// The card address of the trail on `host`'s device, made at first ask
/// and cleared; none when the device refuses it.
pub fn trail(host: &Host) -> Option<u64> {
    let device = host.device().as_raw().addr();
    let mut made = lock(&TRAILS);
    if let Some((_, buffer)) = made.iter().find(|(made_on, _)| *made_on == device) {
        return Some(buffer.gpu);
    }
    let buffer = factory::make(host, Kind::Shared, SLOTS * SLOT_BYTES)?;
    if buffer.cpu == 0 {
        return None;
    }
    let bytes = usize::try_from(SLOTS * SLOT_BYTES).ok()?;
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu).write_bytes(0, bytes) };
    let gpu = buffer.gpu;
    made.push((device, buffer));
    Some(gpu)
}

/// The words the trails hold at `number`'s place, the first trail's whose
/// number is `number`'s; none when no trail holds it there.
fn words_of(number: u64) -> Option<[u32; WORDS]> {
    let offset = usize::try_from(u64::try_from(place(number)).ok()? * SLOT_BYTES).ok()?;
    let made = lock(&TRAILS);
    made.iter().find_map(|(_, buffer)| {
        let at = buffer.cpu.checked_add(offset)?;
        let mut words = [0_u32; WORDS];
        for (index, word) in words.iter_mut().enumerate() {
            let pointer = std::ptr::with_exposed_provenance::<u32>(at + index * 4);
            *word = unsafe { pointer.read_volatile() };
        }
        (words[0] == mark_of(number)).then_some(words)
    })
}

/// What the trail says the clamp let run for `number`; none when it holds
/// another number there, as the clamp of `number` never ran or a later
/// one took its place.
pub fn clamped(number: u64) -> Option<Clamped> {
    words_of(number).map(|words| Clamped {
        counted: words[1],
        kept: words[2],
        most: words[3],
        asked: [words[4], words[5], words[6]],
        ran: [words[7], words[8], words[9]],
    })
}

/// The note of `number`, while the notes keep it.
fn noted(number: u64) -> Option<Note> {
    let slot = NOTES.get(place(number))?;
    lock(slot)
        .as_ref()
        .filter(|(kept, _)| *kept == number)
        .map(|(_, note)| note.clone())
}

/// The kind of records `kind` numbers, in words.
const fn records_of(kind: u32) -> &'static str {
    match kind {
        0 => "draws",
        1 => "indexed draws",
        2 => "dispatches",
        10 => "mesh dispatches",
        _ => "records",
    }
}

/// `note` of `number`, with what its clamp let run when `clamped`, in
/// words.
pub fn describe(number: u64, note: &Note, clamped: Option<Clamped>) -> String {
    let mut text = match note.what {
        What::Indirect { kind, stride, most } => format!(
            "{MARK}{number}, an indirect execution of {}, stride {stride}, most {most}",
            records_of(kind)
        ),
        What::Dispatch { groups: [x, y, z] } => {
            format!("{MARK}{number}, a dispatch of {x} x {y} x {z} groups")
        }
    };
    match &note.pipeline {
        Some(pipeline) => {
            let _ = write!(text, ", pipeline {} (host {})", pipeline.name, pipeline.key);
        }
        None => text.push_str(", no host pipeline noted"),
    }
    if let Some(record) = &note.record {
        let _ = write!(text, ", record {}", record.key_hex());
    }
    if let Some(clamped) = clamped {
        let [ax, ay, az] = clamped.asked;
        let [rx, ry, rz] = clamped.ran;
        let _ = write!(
            text,
            "; the clamp let {} of {} run, the title counting {}, the first record asked {ax} {ay} {az} and ran {rx} {ry} {rz}",
            clamped.kept, clamped.most, clamped.counted
        );
    }
    text
}

/// `context`, a marker's text the removal records kept, with the note of
/// the number it names when it names one the notes keep.
pub fn told(context: &str) -> String {
    let number = context
        .strip_prefix(MARK)
        .and_then(|number| number.trim().parse::<u64>().ok());
    match number.and_then(|number| Some((number, noted(number)?))) {
        Some((number, note)) => describe(number, &note, clamped(number)),
        None => context.to_owned(),
    }
}

/// The line naming the last indirect execution whose clamp the card ran,
/// as the trail and the notes still hold it; none when there is none.
pub fn last_clamped() -> Option<String> {
    let last = NOTES
        .iter()
        .filter_map(|slot| {
            let kept = lock(slot);
            let (number, note) = kept.as_ref()?;
            matches!(note.what, What::Indirect { .. }).then_some(())?;
            clamped(*number).map(|clamped| (*number, note.clone(), clamped))
        })
        .max_by_key(|(number, _, _)| *number)?;
    let (number, note, clamped) = last;
    Some(format!(
        "the last indirect execution the card clamped: {}",
        describe(number, &note, Some(clamped))
    ))
}

#[cfg(test)]
mod tests;
