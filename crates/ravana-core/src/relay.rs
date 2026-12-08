//! The game process's side of the launcher's live panel: each log event of
//! note and, four times a second, the vitals, one line each on a pipe of
//! their own that the launcher reads. Events are handed to a thread of
//! their own through bounded queues, warnings and errors through one of
//! their own; an event that finds its queue full is dropped and counted,
//! so no thread that logs ever waits on the pipe or the launcher.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::thread::Thread;
use std::time::{Duration, Instant};

pub use tracing::Level;
use tracing::{Event as TracingEvent, Subscriber};
use tracing_subscriber::layer::Context;

use crate::logging::Fields;
use crate::vitals;

/// The environment variable that names the pipe, by its handle's number in
/// the game process.
pub const ENV: &str = "RAVANA_PANEL_PIPE";

/// The relay's version, in its first record.
pub const VERSION: u32 = 1;

/// Events waiting for the relay's thread at most.
const QUEUE: usize = 16_384;

/// Warnings and errors waiting for the relay's thread at most.
const URGENT_QUEUE: usize = 4_096;

/// How often the vitals are told.
const TICK: Duration = Duration::from_millis(250);

/// How often the card's memory is asked.
const CARD_EVERY: Duration = Duration::from_secs(1);

/// How long the relay's thread rests when the queues are empty.
const NAP: Duration = Duration::from_millis(25);

/// Events the relay's thread takes at most before it looks at the urgent
/// queue again.
const BATCH: usize = 512;

/// Separates the fields of a record.
const UNIT: char = '\u{1f}';

/// Stands for a line break inside a field.
const BREAK: char = '\u{1e}';

/// Events dropped because their queue was full.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Events handed to the relay's thread.
static SENT: AtomicU64 = AtomicU64::new(0);

/// Events the relay's thread has taken from its queues and written, or let
/// go once the pipe broke.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// The relay's thread, once started.
static THREAD: OnceLock<Thread> = OnceLock::new();

/// A record on the relay: one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// The first record, with the relay's version.
    Hello(u32),
    /// A log event.
    Event(Event),
    /// The vitals.
    Tick(Tick),
    /// A line that is not a record.
    Raw(String),
}

/// A log event as relayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// When it was logged, in milliseconds since logging started.
    pub ms: u64,
    /// Its level.
    pub level: Level,
    /// Its target.
    pub target: String,
    /// Its message.
    pub message: String,
    /// Its other fields, as names and values.
    pub fields: Vec<(String, String)>,
}

impl Event {
    /// The value of the field `name`, if it has one.
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.as_str())
    }
}

/// The vitals as relayed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tick {
    /// When they were read, in milliseconds since logging started.
    pub ms: u64,
    /// Frames shown so far.
    pub frames: u64,
    /// The longest time between frames since the last tick, in
    /// microseconds.
    pub longest: u64,
    /// Bytes sent to the card so far.
    pub uploaded: u64,
    /// The card's memory in use and its budget, in bytes, when known.
    pub card: Option<(u64, u64)>,
    /// Pipelines built so far.
    pub built: u64,
    /// Pipelines waiting.
    pub queued: u64,
    /// Events dropped so far.
    pub dropped: u64,
    /// Times between frames since the last tick, by bucket of
    /// [`vitals::bucket`]: bucket and count.
    pub times: Vec<(u16, u32)>,
}

/// The letter of `level` on the relay.
const fn letter(level: Level) -> char {
    match level {
        Level::ERROR => 'E',
        Level::WARN => 'W',
        Level::INFO => 'I',
        Level::DEBUG => 'D',
        Level::TRACE => 'T',
    }
}

/// The level of `letter` on the relay.
fn level_of(letter: &str) -> Option<Level> {
    match letter {
        "E" => Some(Level::ERROR),
        "W" => Some(Level::WARN),
        "I" => Some(Level::INFO),
        "D" => Some(Level::DEBUG),
        "T" => Some(Level::TRACE),
        _ => None,
    }
}

/// Appends `text` to `out` as a field: line breaks as [`BREAK`], separators
/// and carriage returns left out.
fn push_field(out: &mut String, text: &str) {
    for glyph in text.chars() {
        match glyph {
            '\n' => out.push(BREAK),
            '\r' | UNIT | BREAK => {}
            other => out.push(other),
        }
    }
}

/// A field as written, with its line breaks back.
fn field_text(field: &str) -> String {
    field.replace(BREAK, "\n")
}

impl Record {
    /// The record as one line, without its line break.
    pub fn encode(&self) -> String {
        match self {
            Self::Hello(version) => format!("H{UNIT}{version}"),
            Self::Event(event) => event_line(
                event.ms,
                event.level,
                &event.target,
                &event.message,
                event
                    .fields
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str())),
            ),
            Self::Tick(tick) => tick_line(tick),
            Self::Raw(text) => text.replace(['\n', '\r'], " "),
        }
    }

    /// The record `line` holds; a line that holds none is [`Record::Raw`].
    pub fn decode(line: &str) -> Self {
        let line = line.trim_end_matches(['\n', '\r']);
        let parts: Vec<&str> = line.split(UNIT).collect();
        let decoded = match parts.first().copied() {
            Some("H") if parts.len() == 2 => parts[1].parse().ok().map(Self::Hello),
            Some("E") if parts.len() >= 5 => decode_event(&parts),
            Some("T") if parts.len() == 11 => decode_tick(&parts),
            _ => None,
        };
        decoded.unwrap_or_else(|| Self::Raw(line.to_owned()))
    }
}

/// An event's line.
fn event_line<'a>(
    ms: u64,
    level: Level,
    target: &str,
    message: &str,
    fields: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut out = String::with_capacity(64 + message.len());
    let _ = write!(out, "E{UNIT}{ms}{UNIT}{}{UNIT}", letter(level));
    push_field(&mut out, target);
    out.push(UNIT);
    push_field(&mut out, message);
    for (name, value) in fields {
        out.push(UNIT);
        push_field(&mut out, name);
        out.push('=');
        push_field(&mut out, value);
    }
    out
}

/// The event in the fields of a line.
fn decode_event(parts: &[&str]) -> Option<Record> {
    let fields = parts[5..]
        .iter()
        .map(|part| {
            let (name, value) = part.split_once('=')?;
            Some((field_text(name), field_text(value)))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Record::Event(Event {
        ms: parts[1].parse().ok()?,
        level: level_of(parts[2])?,
        target: field_text(parts[3]),
        message: field_text(parts[4]),
        fields,
    }))
}

/// A tick's line.
fn tick_line(tick: &Tick) -> String {
    let (used, budget) = tick.card.map_or_else(
        || (String::new(), String::new()),
        |(used, budget)| (used.to_string(), budget.to_string()),
    );
    let mut times = String::new();
    for (index, (bucket, count)) in tick.times.iter().enumerate() {
        if index > 0 {
            times.push(',');
        }
        let _ = write!(times, "{bucket}:{count}");
    }
    format!(
        "T{UNIT}{}{UNIT}{}{UNIT}{}{UNIT}{}{UNIT}{used}{UNIT}{budget}{UNIT}{}{UNIT}{}{UNIT}{}{UNIT}{times}",
        tick.ms, tick.frames, tick.longest, tick.uploaded, tick.built, tick.queued, tick.dropped
    )
}

/// The tick in the fields of a line.
fn decode_tick(parts: &[&str]) -> Option<Record> {
    let number = |index: usize| parts.get(index)?.parse::<u64>().ok();
    let card = match (number(5), number(6)) {
        (Some(used), Some(budget)) => Some((used, budget)),
        _ => None,
    };
    let times = if parts[10].is_empty() {
        Vec::new()
    } else {
        parts[10]
            .split(',')
            .map(|pair| {
                let (bucket, count) = pair.split_once(':')?;
                Some((bucket.parse().ok()?, count.parse().ok()?))
            })
            .collect::<Option<Vec<_>>>()?
    };
    Some(Record::Tick(Tick {
        ms: number(1)?,
        frames: number(2)?,
        longest: number(3)?,
        uploaded: number(4)?,
        card,
        built: number(7)?,
        queued: number(8)?,
        dropped: number(9)?,
        times,
    }))
}

/// Hands events to the relay's thread.
#[derive(Debug, Clone)]
pub struct Sender {
    /// Info and below.
    normal: SyncSender<String>,
    /// Warnings and errors.
    urgent: SyncSender<String>,
}

impl Sender {
    /// Hands `line` over, to the urgent queue when `urgent`; drops and
    /// counts it when its queue is full.
    fn send(&self, urgent: bool, line: String) {
        let queue = if urgent { &self.urgent } else { &self.normal };
        if queue.try_send(line).is_ok() {
            SENT.fetch_add(1, Ordering::Release);
        } else {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// What the relay's thread takes events from.
#[derive(Debug)]
pub struct Queues {
    /// Info and below.
    normal: Receiver<String>,
    /// Warnings and errors.
    urgent: Receiver<String>,
}

/// A sender and the queues it fills.
pub fn channel() -> (Sender, Queues) {
    let (normal, normal_queue) = std::sync::mpsc::sync_channel(QUEUE);
    let (urgent, urgent_queue) = std::sync::mpsc::sync_channel(URGENT_QUEUE);
    (
        Sender { normal, urgent },
        Queues {
            normal: normal_queue,
            urgent: urgent_queue,
        },
    )
}

/// The tracing layer that hands each event to the relay's thread.
#[derive(Debug)]
pub struct Layer {
    /// Where events go.
    sender: Sender,
    /// When logging started.
    start: Instant,
}

impl Layer {
    /// A layer handing events to `sender`, timed from `start`.
    pub fn new(sender: Sender, start: Instant) -> Self {
        Self { sender, start }
    }
}

impl<S: Subscriber> tracing_subscriber::Layer<S> for Layer {
    /// Encodes the event once and hands it over without waiting.
    fn on_event(&self, event: &TracingEvent<'_>, _context: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let metadata = event.metadata();
        let level = *metadata.level();
        let ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let line = event_line(
            ms,
            level,
            metadata.target(),
            &fields.message,
            fields
                .others
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
        );
        self.sender.send(level <= Level::WARN, line);
    }
}

/// Starts the relay's thread writing to `pipe`, timed from `start`; the
/// sender to hand it events, or `None` when no thread can start.
pub fn start(pipe: File, start: Instant) -> Option<Sender> {
    let (sender, queues) = channel();
    let thread = std::thread::Builder::new()
        .name(String::from("ravana relay"))
        .spawn(move || serve(&queues, pipe, start))
        .ok()?;
    let _ = THREAD.set(thread.thread().clone());
    Some(sender)
}

/// Writes lines to the pipe until it breaks, then lets them go.
#[derive(Debug)]
struct Pipe {
    /// The pipe.
    file: File,
    /// Whether a write failed.
    broken: bool,
}

impl Pipe {
    /// Writes `text`, unless the pipe broke.
    fn write(&mut self, text: &str) {
        if !self.broken && !text.is_empty() {
            self.broken = self.file.write_all(text.as_bytes()).is_err();
        }
    }
}

/// The relay's thread: the first record, then the events as they come,
/// warnings and errors first, and the vitals every [`TICK`]. It never ends,
/// as the game is told of every thread that ends.
fn serve(queues: &Queues, file: File, start: Instant) -> ! {
    let mut pipe = Pipe {
        file,
        broken: false,
    };
    pipe.write(&format!("{}\n", Record::Hello(VERSION).encode()));
    let mut next_tick = Instant::now() + TICK;
    let mut card = (None, None::<Instant>);
    loop {
        let mut batch = String::new();
        let mut taken = 0_u64;
        let mut more = false;
        while let Ok(line) = queues.urgent.try_recv() {
            batch.push_str(&line);
            batch.push('\n');
            taken += 1;
        }
        for _ in 0..BATCH {
            match queues.normal.try_recv() {
                Ok(line) => {
                    batch.push_str(&line);
                    batch.push('\n');
                    taken += 1;
                    more = true;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                    more = false;
                    break;
                }
            }
        }
        let now = Instant::now();
        if now >= next_tick {
            if card
                .1
                .is_none_or(|asked: Instant| now - asked >= CARD_EVERY)
            {
                card = (vitals::card(), Some(now));
            }
            batch.push_str(&Record::Tick(tick(start, card.0)).encode());
            batch.push('\n');
            next_tick = now + TICK;
        }
        pipe.write(&batch);
        TAKEN.fetch_add(taken, Ordering::Release);
        if !more {
            std::thread::park_timeout(NAP.min(next_tick.saturating_duration_since(now)));
        }
    }
}

/// The vitals now, with the card's memory `card`.
fn tick(start: Instant, card: Option<(u64, u64)>) -> Tick {
    let reading = vitals::read();
    Tick {
        ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        frames: reading.frames,
        longest: reading.longest,
        uploaded: reading.uploaded,
        card,
        built: reading.built,
        queued: reading.queued,
        dropped: DROPPED.load(Ordering::Relaxed),
        times: reading.times,
    }
}

/// Waits up to `timeout` for the log file's writer to write the lines
/// handed to it so far (`logging::flush`), then up to `timeout` for the
/// relay's thread to write the events handed to it, before the process ends
/// at once.
pub fn flush(timeout: Duration) {
    crate::logging::flush(timeout);
    let Some(thread) = THREAD.get() else {
        return;
    };
    let sent = SENT.load(Ordering::Acquire);
    let deadline = Instant::now() + timeout;
    while TAKEN.load(Ordering::Acquire) < sent && Instant::now() < deadline {
        thread.unpark();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::time::{Duration, Instant};

    use tracing::Level;
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::{DROPPED, Event, Layer, Record, Tick, channel, start};

    /// Every kind of record reads back as it was written, line breaks,
    /// separators and other scripts in its text included; other lines are
    /// raw.
    #[test]
    fn records_round_trip() {
        let event = Record::Event(Event {
            ms: 2_630,
            level: Level::WARN,
            target: String::from("d3d12"),
            message: String::from("presented through: direct scanout\nsecond line \u{e9}\u{4e2d}"),
            fields: vec![
                (String::from("display"), String::from("NE160QDM-NZC")),
                (String::from("note"), String::from("a=b")),
            ],
        });
        assert_eq!(Record::decode(&event.encode()), event);
        let tick = Record::Tick(Tick {
            ms: 250,
            frames: 7,
            longest: 33_400,
            uploaded: 1 << 30,
            card: Some((5_000 << 20, 7_123 << 20)),
            built: 52_599,
            queued: 18_422,
            dropped: 3,
            times: vec![(333, 6), (1040, 1)],
        });
        assert_eq!(Record::decode(&tick.encode()), tick);
        let quiet = Record::Tick(Tick::default());
        assert_eq!(Record::decode(&quiet.encode()), quiet);
        assert_eq!(Record::decode("H\u{1f}1\r\n"), Record::Hello(1));
        assert_eq!(
            Record::decode("thread 'main' panicked at src/lib.rs:1:1"),
            Record::Raw(String::from("thread 'main' panicked at src/lib.rs:1:1"))
        );
        assert_eq!(
            Record::decode("E\u{1f}x\u{1f}I\u{1f}t\u{1f}m"),
            Record::Raw(String::from("E\u{1f}x\u{1f}I\u{1f}t\u{1f}m"))
        );
        let odd = Record::Event(Event {
            ms: 1,
            level: Level::INFO,
            target: String::from("t"),
            message: String::from("a\u{1f}b\u{1e}c\rd"),
            fields: Vec::new(),
        });
        let Record::Event(back) = Record::decode(&odd.encode()) else {
            panic!("not an event");
        };
        assert_eq!(back.message, "abcd");
    }

    /// The layer hands each event over with its target and fields.
    #[test]
    fn forwards_fields() {
        let (sender, queues) = channel();
        let subscriber = tracing_subscriber::registry().with(Layer::new(sender, Instant::now()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "saves", container = "Player", bytes = 12, "the game saved");
            tracing::warn!(target: "d3d12", "a warning");
        });
        let Record::Event(warning) = Record::decode(&queues.urgent.try_recv().unwrap()) else {
            panic!("not an event");
        };
        assert_eq!(warning.level, Level::WARN);
        let Record::Event(saved) = Record::decode(&queues.normal.try_recv().unwrap()) else {
            panic!("not an event");
        };
        assert_eq!(saved.target, "saves");
        assert_eq!(saved.message, "the game saved");
        assert_eq!(saved.field("container"), Some("Player"));
        assert_eq!(saved.field("bytes"), Some("12"));
    }

    /// A full queue drops events and counts them, without waiting.
    #[test]
    fn drops_without_waiting() {
        let (sender, _queues) = channel();
        let before = DROPPED.load(std::sync::atomic::Ordering::Relaxed);
        let began = Instant::now();
        for _ in 0..super::URGENT_QUEUE + 10 {
            sender.send(true, String::from("x"));
        }
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(DROPPED.load(std::sync::atomic::Ordering::Relaxed) >= before + 10);
    }

    /// The thread writes the first record, then events, then ticks a few
    /// times a second.
    #[test]
    fn serves_records() {
        let (reader, writer) = std::io::pipe().unwrap();
        let file = std::fs::File::from(std::os::windows::io::OwnedHandle::from(writer));
        let sender = start(file, Instant::now()).unwrap();
        sender.send(false, Record::Raw(String::from("hello there")).encode());
        let mut lines = BufReader::new(reader).lines();
        assert_eq!(
            Record::decode(&lines.next().unwrap().unwrap()),
            Record::Hello(1)
        );
        let mut raw = false;
        let mut ticks = 0;
        let began = Instant::now();
        while ticks < 3 && began.elapsed() < Duration::from_secs(10) {
            match Record::decode(&lines.next().unwrap().unwrap()) {
                Record::Raw(text) => raw = text == "hello there",
                Record::Tick(_) => ticks += 1,
                _ => {}
            }
        }
        assert!(raw);
        assert_eq!(ticks, 3);
        assert!(began.elapsed() >= Duration::from_millis(400));
        super::flush(Duration::from_millis(100));
    }
}
