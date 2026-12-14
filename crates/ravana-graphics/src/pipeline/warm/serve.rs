//! The warm child serving the launcher's requests from standard input,
//! asked `serve`: it reads each book the first time a request names it and
//! works on `RAVANA_WARM_THREADS` threads, every logical processor by
//! default, each taking the next record from one queue in the order the
//! requests came, so the launcher can keep it fed a record at a time. On
//! mains power, unless asked to run quietly, it asks Windows to run it at
//! full speed rather than for efficiency, so its compiles keep the fast
//! cores and their clocks. A build asked `long` holds its thread on the
//! performance cores while it builds. It ends with 0 once standard input
//! closes and every request was answered, with 1 when whoever asks stops
//! listening, and with 2 at a request it cannot read.
//!
//! ```text
//! in   hosts <book> <n>[,<n>...]         tell these records' host pipelines' own hashes
//!      build <book> <n> [long]           build this record
//! out  serve <threads> <mib>             ready: its threads and the memory it holds
//!      host <book> <n> <hash> <bytes>    a host pipeline's own hash, of its kept translations,
//!                                        and the bytes of its programs
//!      host <book> <n> refused <why>     the PC has no pipeline for it
//!      at <book> <n>                     building it now
//!      made <book> <n> <ms> <mib> built <hash>
//!      made <book> <n> <ms> <mib> refused <why>
//!      busy <book> <n>                   still building it, every 30 s
//! ```
//!
//! `<book>` is `book` for the book of created pipelines, else the folder of
//! a book the game's files give. A build's `<mib>` is how much the
//! process's physical memory grew at its most while it was built, as a
//! thread looking every 10 ms saw it, builds on other threads meanwhile
//! counted with it.

use std::collections::{HashMap, VecDeque};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use ravana_core::switches::Number;
use ravana_sys::power::PowerSource;

use super::{
    BUSY_EVERY, LOOK_EVERY, OWN_BOOK, UNHEARD, UNREAD_REQUEST, WARM_QUIET, held, one_line, say,
};
use crate::pipeline::book::{self, Entry, ShaderIndex};
use crate::pipeline::{host_build, shipped};

/// The threads a serving process works on, 1 to 64.
static THREADS: Number = Number::new("RAVANA_WARM_THREADS");

/// What a request asks of one record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    /// Its host pipeline's own hash.
    Host,
    /// Its host pipeline built.
    Build,
}

/// One record asked for: its book, by the word requests name it by, its
/// number and what is asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Job {
    /// Its book: [`OWN_BOOK`] for the book of created pipelines, else the
    /// folder of a book the game's files give.
    pub(super) book: &'static str,
    /// Its number in the book.
    pub(super) number: usize,
    /// What is asked of it.
    pub(super) ask: Ask,
    /// Whether its build holds its thread on the performance cores.
    pub(super) long: bool,
}

/// The book named `word` in a request, as a word that lives as long as
/// the process: [`OWN_BOOK`] for the book of created pipelines, else the
/// folder of a book the game's files give; none for another word.
fn book_named(word: &str) -> Option<&'static str> {
    std::iter::once(OWN_BOOK)
        .chain(shipped::BOOKS.iter().copied())
        .find(|&name| name == word)
}

/// The folder under the book's own of the book a request names `word`, none
/// for the book of created pipelines.
fn folder_of(word: &'static str) -> Option<&'static str> {
    (word != OWN_BOOK).then_some(word)
}

/// The records `line` asks for, in order: `hosts`, a book and numbers
/// listed with commas, or `build`, a book, a number and `long` when its
/// thread is to be held on the performance cores; none when it does not
/// read. An empty line asks for nothing.
pub(super) fn jobs_of(line: &str) -> Option<Vec<Job>> {
    let mut words = line.split_whitespace();
    let Some(verb) = words.next() else {
        return Some(Vec::new());
    };
    let ask = match verb {
        "hosts" => Ask::Host,
        "build" => Ask::Build,
        _ => return None,
    };
    let book = book_named(words.next()?)?;
    let numbers = words.next()?;
    let long = match words.next() {
        None => false,
        Some("long") if ask == Ask::Build => true,
        Some(_) => return None,
    };
    if words.next().is_some() {
        return None;
    }
    let numbers: Vec<usize> = numbers
        .split(',')
        .map(|number| number.parse().ok())
        .collect::<Option<_>>()?;
    if ask == Ask::Build && numbers.len() != 1 {
        return None;
    }
    Some(
        numbers
            .into_iter()
            .map(|number| Job {
                book,
                number,
                ask,
                long,
            })
            .collect(),
    )
}

/// The requests waiting, and whether no more will come.
#[derive(Debug, Default)]
struct Waiting {
    /// The records asked for, in the order asked.
    jobs: VecDeque<Job>,
    /// Whether standard input closed.
    closed: bool,
}

/// A book read: its pipelines and its shaders' index.
type Read = Arc<(Vec<Entry>, ShaderIndex)>;

/// What the serving threads share.
struct Served {
    /// The pipelines folder, which holds the book of created pipelines and
    /// the folders of the books the game's files give.
    folder: PathBuf,
    /// Each book read so far, none for one that does not read.
    books: Mutex<HashMap<&'static str, Option<Read>>>,
    /// The requests waiting.
    waiting: Mutex<Waiting>,
    /// Woken when a request comes or standard input closes.
    ready: Condvar,
    /// Whether whoever asks is still listening.
    heard: AtomicBool,
    /// Each thread's build: its record and when it began, none between
    /// builds.
    building: Vec<Mutex<Option<(Job, Instant)>>>,
    /// Each thread's most physical memory held since its build began.
    peaks: Vec<AtomicU64>,
}

impl Served {
    /// The book `book`, read the first time it is asked for; none when it
    /// does not read.
    fn book(&self, book: &'static str) -> Option<Read> {
        let mut books = self.books.lock().unwrap_or_else(PoisonError::into_inner);
        books
            .entry(book)
            .or_insert_with(|| book::read_book(&self.place(book)).ok().map(Arc::new))
            .clone()
    }

    /// The folder of `book`.
    fn place(&self, book: &'static str) -> PathBuf {
        folder_of(book).map_or_else(|| self.folder.clone(), |name| self.folder.join(name))
    }

    /// Says `line`, noting when whoever asks no longer listens.
    fn say(&self, line: std::fmt::Arguments<'_>) {
        if !say(&mut std::io::stdout().lock(), line) {
            self.heard.store(false, Ordering::Relaxed);
            self.ready.notify_all();
        }
    }

    /// The next record for a thread, waiting while none is asked for; none
    /// once standard input closed and nothing waits, or whoever asks went
    /// away.
    fn next(&self) -> Option<Job> {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if !self.heard.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(job) = waiting.jobs.pop_front() {
                return Some(job);
            }
            if waiting.closed {
                return None;
            }
            waiting = self
                .ready
                .wait(waiting)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Answers `job` on thread `slot`.
    fn answer(&self, slot: usize, job: Job) {
        let word = job.book;
        let number = job.number;
        let Some(read) = self.book(job.book) else {
            match job.ask {
                Ask::Host => self.say(format_args!(
                    "host {word} {number} refused the book does not read"
                )),
                Ask::Build => self.say(format_args!(
                    "made {word} {number} 0.0 0 refused the book does not read"
                )),
            }
            return;
        };
        let (entries, shaders) = (&read.0, &read.1);
        let place = self.place(job.book);
        match job.ask {
            Ask::Host => {
                let host =
                    super::record_of(&place, entries.get(number), shaders).and_then(|record| {
                        host_build::host_key(&record).map_err(|why| why.to_string())
                    });
                match host {
                    Ok((hash, bytes)) => {
                        self.say(format_args!("host {word} {number} {hash} {bytes}"));
                    }
                    Err(why) => self.say(format_args!(
                        "host {word} {number} refused {}",
                        one_line(&why)
                    )),
                }
            }
            Ask::Build => self.build(slot, job, (&place, entries, shaders)),
        }
    }

    /// Builds `job`'s record on thread `slot` from the book in `place`,
    /// telling of it.
    fn build(
        &self,
        slot: usize,
        job: Job,
        (place, entries, shaders): (&Path, &[Entry], &ShaderIndex),
    ) {
        let word = job.book;
        let number = job.number;
        self.say(format_args!("at {word} {number}"));
        let before = held();
        self.peaks[slot].store(before, Ordering::Relaxed);
        *self.building[slot]
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((job, Instant::now()));
        let started = Instant::now();
        let held_on = job.long && hold_on_fast_cores(true);
        let made = super::build(place, entries.get(number), shaders);
        if held_on {
            hold_on_fast_cores(false);
        }
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        *self.building[slot]
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let mib = self.peaks[slot]
            .load(Ordering::Relaxed)
            .max(held())
            .saturating_sub(before)
            >> 20;
        match made {
            Ok(hash) => self.say(format_args!(
                "made {word} {number} {ms:.1} {mib} built {hash}"
            )),
            Err(why) => self.say(format_args!(
                "made {word} {number} {ms:.1} {mib} refused {}",
                one_line(&why)
            )),
        }
    }
}

/// Holds the calling thread on the performance cores, or lets it go
/// again; whether it is held, false on a processor of one core kind or
/// where Windows refuses.
fn hold_on_fast_cores(hold: bool) -> bool {
    static FAST: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    let fast = FAST.get_or_init(|| ravana_sys::cpu::fast_sets().unwrap_or_default());
    if fast.is_empty() {
        return false;
    }
    let sets: &[u32] = if hold { fast } else { &[] };
    ravana_sys::cpu::keep_current_thread_on(sets).is_ok()
}

/// The threads a serving process works on: `asked` clamped to 1 to 64,
/// else every one of the `logical` processors.
pub(super) fn threads(logical: usize, asked: Option<i64>) -> usize {
    asked
        .map_or(logical, |asked| {
            usize::try_from(asked.clamp(1, 64)).unwrap_or(1)
        })
        .max(1)
}

/// Reads requests from standard input into `served`'s queue until it
/// closes; false at a request that does not read.
fn read_requests(served: &Served) -> bool {
    let mut understood = true;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Some(jobs) = jobs_of(&line) else {
            understood = false;
            break;
        };
        if !jobs.is_empty() {
            let mut waiting = served
                .waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            waiting.jobs.extend(jobs);
            drop(waiting);
            served.ready.notify_all();
        }
        if !served.heard.load(Ordering::Relaxed) {
            break;
        }
    }
    served
        .waiting
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .closed = true;
    served.ready.notify_all();
    understood
}

/// Watches `served`'s threads: every 10 ms each building thread's most
/// memory is brought up to what the process holds, and every 30 s each
/// build still going is said, until `over`.
fn watch(served: &Served, over: &AtomicBool) {
    let mut said = Instant::now();
    while !over.load(Ordering::Relaxed) {
        std::thread::sleep(LOOK_EVERY);
        let now = held();
        for peak in &served.peaks {
            peak.fetch_max(now, Ordering::Relaxed);
        }
        if said.elapsed() < BUSY_EVERY {
            continue;
        }
        said = Instant::now();
        for slot in &served.building {
            let build = *slot.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((job, since)) = build
                && since.elapsed() >= BUSY_EVERY
            {
                served.say(format_args!("busy {} {}", job.book, job.number));
            }
        }
    }
}

/// Serves the launcher's requests from standard input for the books in the
/// pipelines folder `folder`; the process's exit code.
pub(super) fn serve(folder: PathBuf) -> u32 {
    if !WARM_QUIET.on() && ravana_sys::power::source() == PowerSource::Mains {
        let _ = ravana_sys::process::keep_timers(false);
    }
    let logical = std::thread::available_parallelism().map_or(1, usize::from);
    let count = threads(logical, THREADS.get());
    let served = Served {
        folder,
        books: Mutex::new(HashMap::new()),
        waiting: Mutex::new(Waiting::default()),
        ready: Condvar::new(),
        heard: AtomicBool::new(true),
        building: (0..count).map(|_| Mutex::new(None)).collect(),
        peaks: (0..count).map(|_| AtomicU64::new(0)).collect(),
    };
    served.say(format_args!("serve {count} {}", held() >> 20));
    let over = AtomicBool::new(false);
    let understood = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..count)
            .filter_map(|slot| {
                let served = &served;
                crate::pipeline::pipeline_thread(format!("ravana warm serving {slot}"))
                    .spawn_scoped(scope, move || {
                        while let Some(job) = served.next() {
                            served.answer(slot, job);
                        }
                    })
                    .ok()
            })
            .collect();
        scope.spawn(|| watch(&served, &over));
        let understood = read_requests(&served);
        for worker in workers {
            let _ = worker.join();
        }
        over.store(true, Ordering::Relaxed);
        understood
    });
    if !served.heard.load(Ordering::Relaxed) {
        UNHEARD
    } else if understood {
        0
    } else {
        UNREAD_REQUEST
    }
}

#[cfg(test)]
mod tests {
    use super::{Ask, Job, jobs_of, threads};

    /// T8 F1's naming requests and T9 F3's long builds: `hosts` takes a
    /// book and numbers listed with commas, `build` a book, one number and
    /// `long` when its thread is held on the performance cores; an empty
    /// line asks for nothing, and another verb, book, number or word more
    /// does not read.
    #[test]
    fn reads_served_requests() {
        let job = |book, number, ask| Job {
            book,
            number,
            ask,
            long: false,
        };
        assert_eq!(
            jobs_of("hosts pack 3,17,4"),
            Some(vec![
                job("pack", 3, Ask::Host),
                job("pack", 17, Ask::Host),
                job("pack", 4, Ask::Host),
            ])
        );
        assert_eq!(
            jobs_of("build book 12\r"),
            Some(vec![job("book", 12, Ask::Build)])
        );
        assert_eq!(
            jobs_of("hosts shipped 0"),
            Some(vec![job("shipped", 0, Ask::Host)])
        );
        assert_eq!(
            jobs_of("build pack 7 long"),
            Some(vec![Job {
                long: true,
                ..job("pack", 7, Ask::Build)
            }])
        );
        assert_eq!(jobs_of("hosts pack 7 long"), None);
        assert_eq!(jobs_of("build pack 7 slow"), None);
        assert_eq!(jobs_of("build pack 7 long more"), None);
        assert_eq!(jobs_of("  "), Some(Vec::new()));
        assert_eq!(jobs_of("build book 1,2"), None);
        assert_eq!(jobs_of("hosts other 1"), None);
        assert_eq!(jobs_of("hosts pack 1,x"), None);
        assert_eq!(jobs_of("hosts pack"), None);
        assert_eq!(jobs_of("hosts pack 1 2"), None);
        assert_eq!(jobs_of("keys pack"), None);
    }

    /// A serving process works on every logical processor unless told,
    /// and on 1 to 64 threads when told.
    #[test]
    fn serves_on_its_threads() {
        assert_eq!(threads(32, None), 32);
        assert_eq!(threads(0, None), 1);
        assert_eq!(threads(32, Some(8)), 8);
        assert_eq!(threads(32, Some(0)), 1);
        assert_eq!(threads(32, Some(500)), 64);
    }
}
