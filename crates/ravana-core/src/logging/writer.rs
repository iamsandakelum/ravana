//! The log file's writer: a thread of its own takes each line through a
//! bounded queue and writes it, so no thread that logs ever waits on the
//! file. A write the disk holds up, as while Windows installs an update or
//! a scanner holds the file, holds up only this thread; a line that finds
//! the queue full is left out and counted, and once the queue is empty
//! again a line says how many. Lines reach the file in the order they were
//! handed over. As the process ends, panics or reports a crash, [`flush`]
//! gives the lines handed over a short while to reach the file.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use tracing::Level;

/// Lines waiting for the writer at most.
pub(super) const QUEUE: usize = 65_536;

/// Bytes the writer gathers before it writes them at once.
const BATCH: usize = 256 << 10;

/// How long the writer rests when no line waits.
const NAP: Duration = Duration::from_millis(20);

/// How often a flush looks whether the writer has caught up.
const LOOK: Duration = Duration::from_millis(1);

/// The log file's writer, once logging writes its file through one.
static FILE: OnceLock<Arc<Shared>> = OnceLock::new();

/// What a queue's callers and its writer share: the lines handed over,
/// written and left out, and the writer's thread.
#[derive(Debug, Default)]
pub(super) struct Shared {
    /// Lines handed to the writer.
    sent: AtomicU64,
    /// Lines the writer has written, or tried to.
    written: AtomicU64,
    /// Lines left out as the queue was full.
    dropped: AtomicU64,
    /// The writer's thread.
    thread: OnceLock<Thread>,
}

impl Shared {
    /// Waits up to `timeout` for the writer to write the lines handed over
    /// before the call; whether it did.
    pub(super) fn caught_up(&self, timeout: Duration) -> bool {
        let sent = self.sent.load(Ordering::Acquire);
        let deadline = Instant::now() + timeout;
        loop {
            if self.written.load(Ordering::Acquire) >= sent {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            if let Some(thread) = self.thread.get() {
                thread.unpark();
            }
            std::thread::sleep(LOOK);
        }
    }

    /// Lines left out as the queue was full, since the start.
    #[cfg(test)]
    pub(super) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// The callers' end of a log file's queue: hands each line to the writer
/// without waiting.
#[derive(Debug)]
pub(super) struct Queue {
    /// Where lines go.
    sender: SyncSender<Vec<u8>>,
    /// The counts and the writer's thread.
    shared: Arc<Shared>,
}

impl Queue {
    /// A queue of `room` lines and the thread that writes them to `sink`,
    /// its own lines timed from `timed_from`; `sink` given back when the
    /// thread cannot start.
    ///
    /// # Errors
    ///
    /// `sink`, when no thread could start to take it.
    pub(super) fn start<W>(sink: W, room: usize, timed_from: Instant) -> Result<Self, W>
    where
        W: Write + Send + 'static,
    {
        let (sender, lines) = std::sync::mpsc::sync_channel(room);
        let (give, given) = std::sync::mpsc::sync_channel::<W>(1);
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana log"))
            .spawn(move || {
                if let Ok(sink) = given.recv() {
                    write_lines(&lines, sink, &theirs, timed_from);
                }
            });
        let Ok(thread) = spawned else {
            return Err(sink);
        };
        let _ = shared.thread.set(thread.thread().clone());
        give.send(sink).map_err(|refused| refused.0)?;
        Ok(Self { sender, shared })
    }

    /// Hands `line` over, or leaves it out and counts it when the queue is
    /// full or the writer has ended.
    pub(super) fn hand(&self, line: Vec<u8>) {
        if self.sender.try_send(line).is_ok() {
            self.shared.sent.fetch_add(1, Ordering::Release);
        } else {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The counts and the writer's thread.
    pub(super) fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }
}

/// Notes `shared` as the log file's writer, for [`flush`].
pub(super) fn keep(shared: Arc<Shared>) {
    let _ = FILE.set(shared);
}

/// Waits up to `timeout` for the log file's writer to write the lines
/// handed to it before the call, as the process ends, panics or reports a
/// crash; at once when the file is written where lines are logged, or
/// there is none. Whether they were written.
pub fn flush(timeout: Duration) -> bool {
    FILE.get().is_none_or(|shared| shared.caught_up(timeout))
}

/// How a batch's gathering ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gathered {
    /// The batch is full and more lines may wait.
    Full,
    /// No line waits.
    Empty,
    /// No caller can hand more.
    Ended,
}

/// Takes the lines waiting into `batch`, up to [`BATCH`] bytes: how many,
/// and how the gathering ended.
fn gather(lines: &Receiver<Vec<u8>>, batch: &mut Vec<u8>) -> (u64, Gathered) {
    let mut taken = 0;
    while batch.len() < BATCH {
        match lines.try_recv() {
            Ok(line) => {
                batch.extend_from_slice(&line);
                taken += 1;
            }
            Err(TryRecvError::Empty) => return (taken, Gathered::Empty),
            Err(TryRecvError::Disconnected) => return (taken, Gathered::Ended),
        }
    }
    (taken, Gathered::Full)
}

/// The writer: the lines in the order they were handed over, a batch at a
/// time; once a look finds the queue empty, a line saying how many were
/// left out since the last such line; it rests while nothing waits and
/// ends once no caller can hand it more.
fn write_lines(lines: &Receiver<Vec<u8>>, mut sink: impl Write, shared: &Shared, start: Instant) {
    let mut told = 0;
    let mut batch = Vec::new();
    loop {
        batch.clear();
        let (taken, gathered) = gather(lines, &mut batch);
        if !batch.is_empty() {
            let _ = sink.write_all(&batch);
        }
        shared.written.fetch_add(taken, Ordering::Release);
        if taken > 0 && gathered != Gathered::Ended {
            continue;
        }
        let dropped = shared.dropped.load(Ordering::Relaxed);
        if dropped > told {
            let _ = sink.write_all(left_out(dropped - told, start).as_bytes());
            told = dropped;
        }
        if gathered == Gathered::Ended {
            let _ = sink.flush();
            return;
        }
        std::thread::park_timeout(NAP);
    }
}

/// The line telling `count` lines left out, timed from `start`.
fn left_out(count: u64, start: Instant) -> String {
    let count = count.to_string();
    let mut text = super::line(
        start.elapsed(),
        Level::WARN,
        "log",
        "lines that found the log's queue full while the file was slow to take them were left out",
        [("left_out", count.as_str())].into_iter(),
        false,
    );
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::mpsc::{Receiver, SyncSender};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::Queue;

    /// A file that keeps what it is given, and, when made with a gate,
    /// says when its first write comes and holds it until the gate opens,
    /// ten seconds at most.
    #[derive(Debug)]
    struct Sink {
        /// What it was given.
        kept: Kept,
        /// Told when the first write comes, and opened to let it go on.
        gate: Option<(SyncSender<()>, Receiver<()>)>,
    }

    impl Write for Sink {
        /// Keeps `bytes`, the first write held at the gate when there is
        /// one.
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if let Some((entered, open)) = self.gate.take() {
                let _ = entered.send(());
                let _ = open.recv_timeout(Duration::from_secs(10));
            }
            self.kept
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        /// Nothing to flush.
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What a sink keeps.
    type Kept = Arc<Mutex<Vec<u8>>>;

    /// A sink whose first write waits for its gate, and what goes with it.
    struct Gated {
        /// The sink.
        sink: Sink,
        /// What it keeps.
        kept: Kept,
        /// Told when its first write comes.
        told: Receiver<()>,
        /// Opens the gate.
        key: SyncSender<()>,
    }

    /// A sink without a gate, and what it keeps.
    fn open_sink() -> (Sink, Kept) {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let sink = Sink {
            kept: Arc::clone(&kept),
            gate: None,
        };
        (sink, kept)
    }

    /// A sink whose first write waits for its gate, with what it keeps,
    /// where its first write is told and the gate's key.
    fn gated_sink() -> Gated {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let (entered, told) = std::sync::mpsc::sync_channel(1);
        let (key, open) = std::sync::mpsc::sync_channel(1);
        let sink = Sink {
            kept: Arc::clone(&kept),
            gate: Some((entered, open)),
        };
        Gated {
            sink,
            kept,
            told,
            key,
        }
    }

    /// What `kept` holds, as text.
    fn text(kept: &Mutex<Vec<u8>>) -> String {
        String::from_utf8_lossy(&kept.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }

    /// While the file holds up a write, handing lines over never waits: a
    /// hundred lines past the queue's room go at once, those that find it
    /// full are left out and counted; once the file takes lines again the
    /// queued ones reach it in order, then a line saying how many were
    /// left out, and a flush finds them written.
    #[test]
    fn a_stalled_file_never_holds_up_the_callers() {
        let Gated {
            sink,
            kept,
            told,
            key,
        } = gated_sink();
        let queue = Queue::start(sink, 8, Instant::now()).unwrap();
        queue.hand(b"first\n".to_vec());
        told.recv_timeout(Duration::from_secs(10)).unwrap();
        let handing = Instant::now();
        for index in 0..100 {
            queue.hand(format!("line {index}\n").into_bytes());
        }
        let took = handing.elapsed();
        assert!(took < Duration::from_secs(1), "{took:?}");
        let shared = queue.shared();
        assert_eq!(shared.dropped(), 92);
        key.send(()).unwrap();
        assert!(shared.caught_up(Duration::from_secs(10)));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !text(&kept).contains("left_out=92") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let written = text(&kept);
        let lines: Vec<&str> = written.lines().collect();
        assert_eq!(lines[0], "first");
        let expected: Vec<String> = (0..8).map(|index| format!("line {index}")).collect();
        assert_eq!(&lines[1..9], expected.as_slice());
        assert!(
            lines[9].contains("WARN") && lines[9].ends_with("left_out=92"),
            "{written}"
        );
        assert_eq!(lines.len(), 10, "{written}");
    }

    /// Lines from several threads reach the file in each thread's order,
    /// every one of them, and a flush finds them written.
    #[test]
    fn lines_keep_their_order() {
        let (sink, kept) = open_sink();
        let queue = Arc::new(Queue::start(sink, 4_096, Instant::now()).unwrap());
        let threads: Vec<_> = (0..4)
            .map(|thread| {
                let queue = Arc::clone(&queue);
                std::thread::spawn(move || {
                    for index in 0..500 {
                        queue.hand(format!("{thread} {index}\n").into_bytes());
                        if index % 64 == 0 {
                            std::thread::yield_now();
                        }
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let shared = queue.shared();
        assert!(shared.caught_up(Duration::from_secs(10)));
        assert_eq!(shared.dropped(), 0);
        let written = text(&kept);
        let mut next = [0_u32; 4];
        for line in written.lines() {
            let (thread, index) = line.split_once(' ').unwrap();
            let thread: usize = thread.parse().unwrap();
            let index: u32 = index.parse().unwrap();
            assert_eq!(index, next[thread], "{line}");
            next[thread] += 1;
        }
        assert_eq!(next, [500; 4]);
    }

    /// A flush waits only its time for a file that holds up a write, and
    /// finds the line written once the file takes it.
    #[test]
    fn a_flush_waits_only_its_time() {
        let Gated {
            sink,
            kept,
            told,
            key,
        } = gated_sink();
        let queue = Queue::start(sink, 8, Instant::now()).unwrap();
        queue.hand(b"held\n".to_vec());
        told.recv_timeout(Duration::from_secs(10)).unwrap();
        let shared = queue.shared();
        let waiting = Instant::now();
        assert!(!shared.caught_up(Duration::from_millis(100)));
        assert!(waiting.elapsed() < Duration::from_secs(5));
        key.send(()).unwrap();
        assert!(shared.caught_up(Duration::from_secs(10)));
        assert_eq!(text(&kept), "held\n");
    }

    /// Once its queue is gone, the writer writes what was handed over and
    /// ends.
    #[test]
    fn the_writer_ends_with_its_queue() {
        let (sink, kept) = open_sink();
        let queue = Queue::start(sink, 8, Instant::now()).unwrap();
        queue.hand(b"last\n".to_vec());
        let shared = queue.shared();
        drop(queue);
        assert!(shared.caught_up(Duration::from_secs(10)));
        assert_eq!(text(&kept), "last\n");
    }
}
