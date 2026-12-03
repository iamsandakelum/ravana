//! What DirectStorage tells of itself. Every 5 s a debug line sums up the
//! reads finished: requests, megabytes a second, busy workers and time
//! spent reading files. `RAVANA_WALLS_TRACE` writes a line for every
//! failed request (1) or every request (2). `RAVANA_DSTORAGE_LOG` names a
//! file for the streaming log: tab-separated lines, times in milliseconds
//! since the Unix epoch, buffered and flushed once a second by a thread
//! that also writes the mapping costs; `R` a read, `S` a status written,
//! `P` a status the game first saw done, `F` a file opened, `M` the
//! mapping costs of the second.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ravana_core::switches::{Number, Text};

use super::StatusArray;
use super::scheduler::Job;
use crate::xmem::costs;

/// `RAVANA_DSTORAGE_LOG`: the streaming log's file.
static LOG_FILE: Text = Text::new("RAVANA_DSTORAGE_LOG");

/// `RAVANA_WALLS_TRACE`: 1 a line for every failed request, 2 for every
/// request.
static WALLS: Number = Number::new("RAVANA_WALLS_TRACE");

/// The buffer the streaming log flushes at.
const BUFFER: usize = 1 << 20;

/// How often the summary is written.
const SUMMARY: Duration = Duration::from_secs(5);

/// The streaming log, when one is asked for.
#[derive(Debug)]
struct Streaming {
    /// The file; `None` when it could not be made, which still counts as
    /// on.
    file: Option<File>,
    /// Lines not written yet.
    buffer: Vec<u8>,
}

/// The streaming log, opened the first time it is asked about.
fn streaming() -> Option<&'static Mutex<Streaming>> {
    static STREAMING: OnceLock<Option<Mutex<Streaming>>> = OnceLock::new();
    STREAMING
        .get_or_init(|| {
            let path = LOG_FILE.get()?;
            let file = File::create(path)
                .map_err(|error| {
                    tracing::warn!(target: "dstorage", path, %error, "the streaming log could not be made");
                })
                .ok();
            costs::count();
            let _ = std::thread::Builder::new()
                .name(String::from("ravana-streaming-log"))
                .spawn(flusher);
            Some(Mutex::new(Streaming {
                file,
                buffer: Vec::with_capacity(BUFFER),
            }))
        })
        .as_ref()
}

/// Whether the streaming log is on.
pub fn on() -> bool {
    streaming().is_some()
}

/// Milliseconds since the Unix epoch while the streaming log is on, else
/// 0.
pub fn stamp() -> u64 {
    if !on() {
        return 0;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Adds `line` to the streaming log.
fn line(line: &str) {
    if let Some(streaming) = streaming() {
        let mut streaming = streaming.lock().unwrap_or_else(PoisonError::into_inner);
        streaming.buffer.extend_from_slice(line.as_bytes());
        streaming.buffer.push(b'\n');
        if streaming.buffer.len() >= BUFFER {
            flush(&mut streaming);
        }
    }
}

/// Writes out what the streaming log holds.
fn flush(streaming: &mut Streaming) {
    let buffer = std::mem::take(&mut streaming.buffer);
    if let Some(file) = streaming.file.as_mut() {
        let _ = file.write_all(&buffer);
    }
    streaming.buffer = buffer;
    streaming.buffer.clear();
}

/// Once a second: the mapping costs' `M` line when there were mapping
/// calls or copies, then a flush.
fn flusher() {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let c = costs::take();
        if c.calls > 0 || c.copies > 0 {
            let ms = |nanoseconds: u64| nanoseconds / 1_000_000;
            line(&format!(
                "M\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                stamp(),
                c.calls,
                c.pages,
                ms(c.call_ns),
                ms(c.longest_ns),
                ms(c.wait_ns),
                c.copies,
                ms(c.copy_ns),
                c.unmaps,
                ms(c.unmap_ns),
                c.splits,
                ms(c.split_ns),
                c.maps,
                ms(c.map_ns),
                c.commits,
                ms(c.commit_ns),
                c.copy_pages,
                c.continuing,
            ));
        }
        if let Some(streaming) = streaming() {
            flush(&mut streaming.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }
}

/// The paths of the files opened, by file object, for the walls trace.
static FILES: LazyLock<Mutex<HashMap<usize, String>>> = LazyLock::new(Mutex::default);

/// A file was opened as file object `object`.
pub fn file_opened(object: usize, path: &str) {
    FILES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(object, path.to_owned());
    line(&format!("F\t{object:#x}\t{path}"));
}

/// Summary counters since the last summary.
#[derive(Debug, Default)]
struct Summary {
    /// When the period began.
    began: Option<Instant>,
    /// Requests finished.
    requests: u64,
    /// Destination bytes.
    bytes: u64,
    /// Nanoseconds workers were busy.
    busy: u64,
}

/// The summary.
static SUMMARY_STATE: Mutex<Summary> = Mutex::new(Summary {
    began: None,
    requests: 0,
    bytes: 0,
    busy: 0,
});

/// Nanoseconds spent reading files since the last summary.
static READING: AtomicU64 = AtomicU64::new(0);

/// A file read took `spent`.
pub fn reading(spent: Duration) {
    READING.fetch_add(
        u64::try_from(spent.as_nanos()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

/// A read finished with `result`: counted for the summary, traced as
/// `RAVANA_WALLS_TRACE` says, and logged as an `R` line.
pub fn read_done(job: &Job, began: Instant, result: Result<(), i32>) {
    let done = Instant::now();
    let busy = u64::try_from(done.duration_since(began).as_nanos()).unwrap_or(u64::MAX);
    {
        let mut summary = SUMMARY_STATE.lock().unwrap_or_else(PoisonError::into_inner);
        let start = *summary.began.get_or_insert(began);
        summary.requests += 1;
        summary.bytes += u64::from(job.request.destination_size);
        summary.busy += busy;
        let period = done.duration_since(start);
        if period >= SUMMARY {
            let seconds = period.as_secs().max(1);
            tracing::debug!(
                target: "dstorage",
                requests = summary.requests,
                mb_per_second = summary.bytes / 1_000_000 / seconds,
                busy_workers = summary.busy / 1_000_000_000 / seconds,
                reading_ms = READING.swap(0, Ordering::Relaxed) / 1_000_000,
                "DirectStorage"
            );
            *summary = Summary::default();
        }
    }
    let code = result.err().unwrap_or(0);
    let walls = WALLS.get().unwrap_or(0);
    if walls >= 2 || (walls == 1 && code != 0) {
        let request = &job.request;
        let source = if request.memory_source() {
            String::from("memory")
        } else {
            FILES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&request.source.addr())
                .cloned()
                .unwrap_or_else(|| String::from("?"))
        };
        tracing::info!(
            target: "dstorage",
            source,
            offset = request.offset,
            source_size = request.source_size,
            destination_size = request.destination_size,
            pages = request.goes_to_pages(),
            options = format_args!("{:#x}", request.options),
            ms = busy / 1_000_000,
            result = format_args!("{:#010x}", code.cast_unsigned()),
            "a request"
        );
    }
    if on() {
        let request = &job.request;
        let started = stamp().saturating_sub(busy / 1_000_000);
        line(&format!(
            "R\t{}\t{}\t{:#x}\t{}\t{}\t{}\t{:#x}\t{}\t{}\t{}\t{}\t{:#x}",
            job.lane,
            job.sequence,
            request.source.addr(),
            request.offset,
            request.source_size,
            request.destination_size,
            request.options,
            job.enqueued,
            job.submitted,
            started,
            stamp(),
            code.cast_unsigned(),
        ));
    }
}

/// A status entry was written: an `S` line, and the entry's written time
/// for its `P` line.
pub fn status_written(
    status: &StatusArray,
    array: usize,
    index: u32,
    sequence: u64,
    enqueued: u64,
) {
    if !on() {
        return;
    }
    let written = stamp();
    status.note_written(index, written);
    line(&format!("S\t{array:#x}\t{sequence}\t{enqueued}\t{written}"));
}

/// The game saw an entry of status array `array`, written at `written`,
/// done for the first time: a `P` line.
pub fn status_seen(array: usize, written: u64) {
    line(&format!("P\t{array:#x}\t{written}\t{}", stamp()));
}
