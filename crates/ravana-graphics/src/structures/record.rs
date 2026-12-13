//! A trace of every call of the title's structure work, with
//! `RAVANA_RT_RECORD=1`, off by default, for a replay to read back
//! (`replay`): each call's frame and list, the builds asked with their
//! inputs' shapes, the top levels with the bottom levels their instances
//! named as the processor read them, the copies, the blocks of structure
//! memory made and given back, the streamed memory released, and each
//! list's sending in order. Records
//! go into a buffer that a thread of their own writes to
//! `rt-record-<process>.bin` in the logs folder every half second, and at
//! once when the card is lost; at 256 MiB the file is put aside as
//! `.old.bin`, replacing the one before, and another begun, so a run keeps
//! at most 512 MiB and its last part whole. Off, each call asks one switch
//! read once.
//!
//! Each record is its kind's byte, its payload's length in four bytes and
//! its payload, every number little-endian: a call's frame and list number
//! in eight bytes each, then the kind's fields ([`Kind`]).

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};

use super::{Inputs, Job};

/// Whether calls are recorded: `RAVANA_RT_RECORD`, on only at 1.
static RECORD: Flag = Flag::new("RAVANA_RT_RECORD", Rule::OnlyIfOne);

/// The bytes a file holds before it is put aside.
const FILE_BYTES: u64 = 256 << 20;

/// The bytes the buffer holds before records wait for the writer, which
/// then drops them, counted.
const BUFFER_BYTES: usize = 64 << 20;

/// How often the writer empties the buffer.
const EVERY: Duration = Duration::from_millis(500);

/// The most bottom-level names a top level's record keeps.
const MOST_NAMES: usize = 4096;

/// The kinds of record, by their byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The trace's start: the format's version in four bytes.
    Start = 0,
    /// A call asking builds, rehydrates when its byte is 1: the jobs' count
    /// in four bytes, then each job: destination, span, source in eight
    /// bytes each, flags in four, then a bottom level's geometries or a
    /// top level's instances ([`job_bytes`]).
    Builds = 1,
    /// A copy: to and from in eight bytes each, then a byte, 1 for a
    /// compaction.
    Copy = 2,
    /// A block of structure memory made: its address and its bytes.
    Block = 3,
    /// Structure memory given back at the address.
    GivenBack = 4,
    /// A list sent, its structure work made the book's: its number and the
    /// sending's place in order, eight bytes each.
    Sent = 5,
    /// Streamed memory released: its address and its bytes, eight bytes
    /// each.
    Released = 6,
}

/// The buffer of records not yet written, and the records dropped for
/// want of room.
struct Buffer {
    /// The bytes.
    bytes: Vec<u8>,
    /// Records dropped.
    dropped: u64,
}

/// The buffer, made the first time a record is put.
static BUFFER: Mutex<Buffer> = Mutex::new(Buffer {
    bytes: Vec::new(),
    dropped: 0,
});

/// The sendings noted so far.
static SENDINGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The file records go to, found the first time they are written.
static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread records calls whatever the switch
    /// says, and the file its records go to.
    pub(super) static TESTED: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether calls are recorded, as `RAVANA_RT_RECORD` says.
pub(super) fn on() -> bool {
    #[cfg(test)]
    if TESTED.with(|tested| tested.borrow().is_some()) {
        return true;
    }
    RECORD.on()
}

/// Puts a record of `kind` with the frame and list number `(frame, list)`
/// and `payload`, the writer started the first time.
fn put(kind: Kind, (frame, list): (u64, u64), payload: &[u8]) {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        put_start();
        if !cfg!(test) {
            start();
        }
    });
    let mut buffer = BUFFER.lock().unwrap_or_else(PoisonError::into_inner);
    if buffer.bytes.len() + 21 + payload.len() > BUFFER_BYTES {
        buffer.dropped += 1;
        return;
    }
    encode(&mut buffer.bytes, kind, (frame, list), payload);
}

/// Appends to `bytes` a record of `kind` with the frame and list number
/// `(frame, list)` and `payload`: its kind's byte, its length in four
/// bytes, the frame and the list in eight each, then the payload.
fn encode(bytes: &mut Vec<u8>, kind: Kind, (frame, list): (u64, u64), payload: &[u8]) {
    let length = u32::try_from(16 + payload.len()).unwrap_or(u32::MAX);
    bytes.push(kind as u8);
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(&frame.to_le_bytes());
    bytes.extend_from_slice(&list.to_le_bytes());
    bytes.extend_from_slice(payload);
}

/// Notes a call asking `jobs` on the list numbered `list`, rehydrates when
/// `rehydrate`, the bottom levels the top levels' instances name read now.
pub(super) fn builds(list: u64, jobs: &[Job], rehydrate: bool) {
    put(
        Kind::Builds,
        (crate::frames_begun(), list),
        &builds_payload(jobs, rehydrate),
    );
}

/// The payload of a call asking `jobs`, rehydrates when `rehydrate`: a
/// byte, 1 for rehydrates, the jobs' count in four bytes, then each job
/// ([`job_bytes`]).
fn builds_payload(jobs: &[Job], rehydrate: bool) -> Vec<u8> {
    let mut payload = vec![u8::from(rehydrate)];
    payload.extend_from_slice(&u32::try_from(jobs.len()).unwrap_or(0).to_le_bytes());
    for job in jobs {
        job_bytes(job, &mut payload);
    }
    payload
}

/// Appends `job` to `payload`: destination, span and source in eight
/// bytes each and flags in four; then a byte, 0 for a bottom level, 1 for
/// a top level, 2 for one refused at the call; a bottom level's geometry
/// count in four bytes, then each geometry's flags, index format, vertex
/// format, indices and vertices in four bytes each, stride, index buffer
/// and vertex buffer in eight each, and a byte, 1 where it has a transform;
/// a top level's instance count in four bytes, where they lie in eight, and
/// the distinct bottom levels they name as the processor reads them now, at
/// most 4,096, their count in four bytes and each in eight.
fn job_bytes(job: &Job, payload: &mut Vec<u8>) {
    for word in [job.destination, job.span, job.source] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    payload.extend_from_slice(&job.flags.to_le_bytes());
    match &job.inputs {
        Ok(Inputs::Bottom(geometries)) => {
            payload.push(0);
            payload.extend_from_slice(&u32::try_from(geometries.len()).unwrap_or(0).to_le_bytes());
            for triangles in geometries {
                for word in [
                    triangles.flags,
                    triangles.index_format,
                    triangles.vertex_format,
                    triangles.indices,
                    triangles.vertices,
                ] {
                    payload.extend_from_slice(&word.to_le_bytes());
                }
                for word in [
                    triangles.stride,
                    triangles.index_buffer,
                    triangles.vertex_buffer,
                ] {
                    payload.extend_from_slice(&word.to_le_bytes());
                }
                payload.push(u8::from(triangles.transform.is_some()));
            }
        }
        Ok(Inputs::Top(instances)) => {
            payload.push(1);
            payload.extend_from_slice(&instances.count.to_le_bytes());
            payload.extend_from_slice(&instances.at.to_le_bytes());
            let names = named(instances);
            payload.extend_from_slice(&u32::try_from(names.len()).unwrap_or(0).to_le_bytes());
            for name in names {
                payload.extend_from_slice(&name.to_le_bytes());
            }
        }
        Err(_) => payload.push(2),
    }
}

/// The distinct bottom levels `instances` name, as the processor reads
/// them now: from where they lie one after another, or as read at the call;
/// at most [`MOST_NAMES`], none where they cannot be read.
fn named(instances: &super::Instances) -> Vec<u64> {
    let read: Vec<[u8; 64]> = if instances.at == 0 {
        instances.read.clone()
    } else {
        super::read_instances(instances.at, instances.count).unwrap_or_default()
    };
    let mut names: Vec<u64> = read
        .iter()
        .map(|instance| {
            let mut name = [0_u8; 8];
            name.copy_from_slice(&instance[56..64]);
            u64::from_le_bytes(name)
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    names.truncate(MOST_NAMES);
    names
}

/// Notes a copy on the list numbered `list` to `to` from `from`, a
/// compaction when `compact`.
pub(super) fn copy(list: u64, (to, from): (u64, u64), compact: bool) {
    let mut payload = Vec::with_capacity(17);
    payload.extend_from_slice(&to.to_le_bytes());
    payload.extend_from_slice(&from.to_le_bytes());
    payload.push(u8::from(compact));
    put(Kind::Copy, (crate::frames_begun(), list), &payload);
}

/// Notes a block of structure memory of `size` bytes made at `memory`.
pub(super) fn block(memory: u64, size: u64) {
    let mut payload = Vec::with_capacity(16);
    payload.extend_from_slice(&memory.to_le_bytes());
    payload.extend_from_slice(&size.to_le_bytes());
    put(Kind::Block, (crate::frames_begun(), 0), &payload);
}

/// Notes structure memory given back at `memory`.
pub(super) fn given_back(memory: u64) {
    put(
        Kind::GivenBack,
        (crate::frames_begun(), 0),
        &memory.to_le_bytes(),
    );
}

/// Notes the `bytes` of streamed memory at `start` released.
pub(super) fn released(start: u64, bytes: u64) {
    let mut payload = Vec::with_capacity(16);
    payload.extend_from_slice(&start.to_le_bytes());
    payload.extend_from_slice(&bytes.to_le_bytes());
    put(Kind::Released, (crate::frames_begun(), 0), &payload);
}

/// Notes the list numbered `list` sent, its structure work made the
/// book's, in its place among the sendings.
pub(super) fn sent(list: u64) {
    let place = SENDINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    put(
        Kind::Sent,
        (crate::frames_begun(), list),
        &place.to_le_bytes(),
    );
}

/// The file records go to, in the logs folder, found once; none where the
/// folder is not known. A test's own where it asked one.
fn file() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(tested) = TESTED.with(|tested| tested.borrow().clone()) {
        return Some(tested);
    }
    FILE.get_or_init(|| {
        let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
        Some(
            config
                .logs_dir()
                .join(format!("rt-record-{}.bin", std::process::id())),
        )
    })
    .clone()
}

/// Starts the thread that writes the buffer every half second; said once.
fn start() {
    let started = std::thread::Builder::new()
        .name(String::from("ravana-rt-record"))
        .spawn(|| {
            loop {
                std::thread::sleep(EVERY);
                flush();
            }
        });
    match started {
        Ok(_) => {
            tracing::info!(target: "d3d12", "ray-tracing structure calls are recorded (RAVANA_RT_RECORD)");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the thread writing the record of structure calls could not start");
        }
    }
}

/// Puts the trace's start record: the format's version.
fn put_start() {
    let mut buffer = BUFFER.lock().unwrap_or_else(PoisonError::into_inner);
    buffer.bytes.push(Kind::Start as u8);
    buffer.bytes.extend_from_slice(&20_u32.to_le_bytes());
    buffer.bytes.extend_from_slice(&[0; 16]);
    buffer.bytes.extend_from_slice(&1_u32.to_le_bytes());
}

/// Writes what the buffer holds to the file, putting the file aside first
/// where it has grown past [`FILE_BYTES`]; told once where it cannot.
pub(super) fn flush() {
    static WRITING: Mutex<()> = Mutex::new(());
    let _turn = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let (bytes, dropped) = {
        let mut buffer = BUFFER.lock().unwrap_or_else(PoisonError::into_inner);
        (std::mem::take(&mut buffer.bytes), buffer.dropped)
    };
    if bytes.is_empty() {
        return;
    }
    let Some(path) = file() else {
        return;
    };
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > FILE_BYTES) {
        let _ = std::fs::rename(&path, path.with_extension("old.bin"));
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut out| out.write_all(&bytes));
    if let Err(error) = written {
        static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !TOLD.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", %error, dropped, "the record of structure calls could not be written");
        }
    }
}

/// A record read back, for the replay of a trace (`replay`).
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Record {
    /// A call asking builds on a list, rehydrates when the flag says so.
    Builds(u64, u64, bool, Vec<Traced>),
    /// A copy on a list to the first address from the second, a compaction
    /// when the flag says so.
    Copy(u64, u64, u64, u64, bool),
    /// A block of structure memory made at the address, of the bytes.
    Block(u64, u64, u64),
    /// Structure memory given back at the address.
    GivenBack(u64, u64),
    /// A list sent, in its place among the sendings.
    Sent(u64, u64, u64),
    /// Streamed memory released at the address, of the bytes.
    Released(u64, u64, u64),
}

/// A job read back: destination, span, source, the console's flags, and
/// its inputs as recorded.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Traced {
    /// The title address it builds at.
    pub(super) destination: u64,
    /// The bytes the title gave it there.
    pub(super) span: u64,
    /// An update's source.
    pub(super) source: u64,
    /// The console's flags.
    pub(super) flags: u32,
    /// A bottom level's geometries, each its flags, index and vertex
    /// formats, indices and vertices, stride, index and vertex buffers and
    /// whether it has a transform; or a top level's instance count, where
    /// they lay and the bottom levels they named; or none, refused.
    pub(super) inputs: Option<Result<Vec<Geometry>, Named>>,
}

/// A geometry read back: its flags, index and vertex formats, indices and
/// vertices, stride, index and vertex buffers, and whether it has a
/// transform.
#[cfg(test)]
pub(super) type Geometry = (u32, u32, u32, u32, u32, u64, u64, u64, bool);

/// A top level's instances read back: their count, where they lay, and the
/// bottom levels they named.
#[cfg(test)]
pub(super) type Named = (u32, u64, Vec<u64>);

/// The little-endian numbers of a record's bytes, read in turn.
#[cfg(test)]
struct Cursor<'a>(&'a [u8]);

#[cfg(test)]
impl Cursor<'_> {
    /// The next `N` bytes.
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    /// The next byte.
    fn byte(&mut self) -> Option<u8> {
        self.take::<1>().map(|[byte]| byte)
    }

    /// The next four bytes as a number.
    fn word(&mut self) -> Option<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }

    /// The next eight bytes as a number.
    fn long(&mut self) -> Option<u64> {
        self.take::<8>().map(u64::from_le_bytes)
    }
}

/// The records of a trace's `bytes`, in order, up to the first that cannot
/// be read whole.
#[cfg(test)]
pub(super) fn read(bytes: &[u8]) -> Vec<Record> {
    let mut records = Vec::new();
    let mut cursor = Cursor(bytes);
    while let (Some(kind), Some(length)) = (cursor.byte(), cursor.word()) {
        let Some(body) = cursor
            .0
            .get(..usize::try_from(length).unwrap_or(usize::MAX))
        else {
            break;
        };
        cursor.0 = &cursor.0[body.len()..];
        let mut fields = Cursor(body);
        let (Some(frame), Some(list)) = (fields.long(), fields.long()) else {
            break;
        };
        let record = match kind {
            1 => builds_of(frame, list, &mut fields),
            2 => copy_of(frame, list, &mut fields),
            3 => fields
                .long()
                .zip(fields.long())
                .map(|(memory, size)| Record::Block(frame, memory, size)),
            4 => fields.long().map(|memory| Record::GivenBack(frame, memory)),
            5 => fields.long().map(|place| Record::Sent(frame, list, place)),
            6 => fields
                .long()
                .zip(fields.long())
                .map(|(start, bytes)| Record::Released(frame, start, bytes)),
            _ => continue,
        };
        match record {
            Some(record) => records.push(record),
            None => break,
        }
    }
    records
}

/// A copy at `frame` on the list numbered `list`, read from `fields`.
#[cfg(test)]
fn copy_of(frame: u64, list: u64, fields: &mut Cursor<'_>) -> Option<Record> {
    let (to, from, compact) = (fields.long()?, fields.long()?, fields.byte()?);
    Some(Record::Copy(frame, list, to, from, compact == 1))
}

/// A call asking builds at `frame` on the list numbered `list`, read from
/// `fields`.
#[cfg(test)]
fn builds_of(frame: u64, list: u64, fields: &mut Cursor<'_>) -> Option<Record> {
    let rehydrate = fields.byte()? == 1;
    let count = fields.word()?;
    let mut jobs = Vec::new();
    for _ in 0..count {
        let (destination, span, source, flags) = (
            fields.long()?,
            fields.long()?,
            fields.long()?,
            fields.word()?,
        );
        let inputs = match fields.byte()? {
            0 => {
                let geometries = fields.word()?;
                let mut read = Vec::new();
                for _ in 0..geometries {
                    read.push((
                        fields.word()?,
                        fields.word()?,
                        fields.word()?,
                        fields.word()?,
                        fields.word()?,
                        fields.long()?,
                        fields.long()?,
                        fields.long()?,
                        fields.byte()? == 1,
                    ));
                }
                Some(Ok(read))
            }
            1 => {
                let (count, at, names) = (fields.word()?, fields.long()?, fields.word()?);
                let names = (0..names)
                    .map(|_| fields.long())
                    .collect::<Option<Vec<u64>>>()?;
                Some(Err((count, at, names)))
            }
            _ => None,
        };
        jobs.push(Traced {
            destination,
            span,
            source,
            flags,
            inputs,
        });
    }
    Some(Record::Builds(frame, list, rehydrate, jobs))
}

#[cfg(test)]
mod tests {
    use super::{Kind, Record, Traced, builds_payload, encode, read};
    use crate::structures::{Inputs, Instances, Job, Triangles};

    /// Records read back as written: a call's builds with a bottom level's
    /// geometry and a top level's instances read as the processor reads
    /// them, a copy, a block made, memory given back, a sending and streamed
    /// memory released; a record cut short ends the reading.
    #[test]
    fn records_read_back_as_written() {
        let names = [0x7F00_0001_0000_u64, 0, 0x7F00_0001_0000, 0x7F00_0002_0000];
        let laid: Vec<[u8; 64]> = names
            .iter()
            .map(|name| {
                let mut instance = [0_u8; 64];
                instance[56..].copy_from_slice(&name.to_le_bytes());
                instance
            })
            .collect();
        let bottom = Job {
            destination: 0x7F00_0001_0000,
            span: 4096,
            flags: 1,
            source: 0,
            inputs: Ok(Inputs::Bottom(vec![Triangles {
                flags: 1,
                index_format: 57,
                vertex_format: 6,
                indices: 300,
                vertices: 102,
                index_buffer: 0x1000,
                vertex_buffer: 0x2000,
                stride: 12,
                ..Triangles::default()
            }])),
        };
        let top = Job {
            destination: 0x7E80_0000_0000,
            inputs: Ok(Inputs::Top(Instances {
                at: 0,
                count: 4,
                read: laid,
            })),
            ..bottom.clone()
        };
        let mut bytes = Vec::new();
        encode(
            &mut bytes,
            Kind::Builds,
            (7, 3),
            &builds_payload(&[bottom, top], false),
        );
        let mut copy = 0x10_u64.to_le_bytes().to_vec();
        copy.extend_from_slice(&0x20_u64.to_le_bytes());
        copy.push(1);
        encode(&mut bytes, Kind::Copy, (7, 3), &copy);
        let mut block = 0x30_u64.to_le_bytes().to_vec();
        block.extend_from_slice(&(1_u64 << 24).to_le_bytes());
        encode(&mut bytes, Kind::Block, (8, 0), &block);
        encode(&mut bytes, Kind::GivenBack, (8, 0), &0x30_u64.to_le_bytes());
        encode(&mut bytes, Kind::Sent, (8, 3), &5_u64.to_le_bytes());
        let mut released = 0x40_u64.to_le_bytes().to_vec();
        released.extend_from_slice(&0x2000_u64.to_le_bytes());
        encode(&mut bytes, Kind::Released, (9, 0), &released);
        let records = read(&bytes);
        let geometry = (1, 57, 6, 300, 102, 12, 0x1000, 0x2000, false);
        assert_eq!(
            records[0],
            Record::Builds(
                7,
                3,
                false,
                vec![
                    Traced {
                        destination: 0x7F00_0001_0000,
                        span: 4096,
                        source: 0,
                        flags: 1,
                        inputs: Some(Ok(vec![geometry])),
                    },
                    Traced {
                        destination: 0x7E80_0000_0000,
                        span: 4096,
                        source: 0,
                        flags: 1,
                        inputs: Some(Err((4, 0, vec![0, 0x7F00_0001_0000, 0x7F00_0002_0000]))),
                    },
                ]
            )
        );
        assert_eq!(
            records[1..],
            [
                Record::Copy(7, 3, 0x10, 0x20, true),
                Record::Block(8, 0x30, 1 << 24),
                Record::GivenBack(8, 0x30),
                Record::Sent(8, 3, 5),
                Record::Released(9, 0x40, 0x2000),
            ]
        );
        assert_eq!(read(&bytes[..bytes.len() - 1]).len(), 5);
    }
}
