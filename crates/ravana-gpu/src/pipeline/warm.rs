//! Pipelines built ahead of play by a process the launcher starts as the
//! prepared game image, so that the graphics driver keeps what it builds
//! under the game's own program: the launcher names records of the game's
//! pipeline pack, which it has unpacked to a file, and hears of each on
//! standard output; or it asks for every pack record's key, to order them by
//! what earlier play drew with.
//!
//! ```text
//! warm <records>                      the pack's records, first of all
//! key <record> <key>                  each pack record's key, when asked
//! at <record>                         building it now
//! made <record> <ms> <mib> built <key>      built; the first 8 bytes of its key
//! made <record> <ms> <mib> refused <why>    the PC has no pipeline for it
//! made <record> <ms> <mib> declined <why>   the game makes it another way
//! busy <record>                       still building it, every 30 s
//! ```
//!
//! `<mib>` is the physical memory the build took at its most beyond what
//! the process held before it, as a thread looking every 10 ms saw it.
//!
//! ```text
//! ```
//!
//! Records count the pack's graphics records first, then its compute ones,
//! then the pipelines the game derived from others in earlier play, in the
//! file `RAVANA_WARM_DERIVED` names.

use std::collections::HashMap;
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ravana_shader::pack::derived::{self, Derivation};
use ravana_shader::pack::{self, Pack};
use ravana_sys::file::MappedFile;
use ravana_sys::vm::Placement;

use super::derive;
use super::describe::{self, Description, Key, Method};
use super::why::Why;
use super::{cache, checked, library, make, stored};

/// Where the pack's view may go: above anything the game would reserve.
const VIEW_PLACEMENT: Placement = Placement {
    lowest: 1 << 42,
    highest: 0,
    alignment: 0,
    top_down: false,
};

/// The address and size of `bytes` as a description's pair.
fn pair(bytes: &[u8]) -> [u64; 2] {
    [bytes.as_ptr() as u64, bytes.len() as u64]
}

/// The `DeserializeGraphicsPipelineStateX` description of `record`.
pub(crate) fn graphics_words(record: &pack::Graphics<'_>) -> [u64; 33] {
    let mut words = [0_u64; 33];
    words[1..3].copy_from_slice(&pair(record.packet));
    words[3..5].copy_from_slice(&pair(record.metadata));
    for (slot, stage) in record.stages.iter().enumerate() {
        if let Some(stage) = stage {
            words[5 + 4 * slot..7 + 4 * slot].copy_from_slice(&pair(stage.code));
            words[7 + 4 * slot..9 + 4 * slot].copy_from_slice(&pair(stage.metadata));
        }
    }
    words
}

/// The `DeserializeComputePipelineStateX` description of `record`.
pub(crate) fn compute_words(record: &pack::Compute<'_>) -> [u64; 9] {
    let mut words = [0_u64; 9];
    words[1..3].copy_from_slice(&pair(record.packet));
    words[3..5].copy_from_slice(&pair(record.metadata));
    words[5..7].copy_from_slice(&pair(record.stage.code));
    words[7..9].copy_from_slice(&pair(record.stage.metadata));
    words
}

/// What became of a record.
enum Outcome {
    /// Built, with its key.
    Built([u8; 32]),
    /// The PC has no pipeline for it, for the reason given.
    Refused(String),
    /// The game makes it another way, for the reason given.
    Declined(String),
}

/// Builds on this thread the pipeline that `method` describes as
/// `description`.
fn build(method: Method, description: Result<Description, Why>) -> Outcome {
    let description = match checked(description) {
        Ok(description) => description,
        Err(why) => return Outcome::Declined(why.to_string()),
    };
    let (pipeline, _) = make::intern(method, description);
    if let Some(description) = pipeline.take() {
        let _ = pipeline.build(&description);
    }
    match pipeline.built() {
        Some(Ok(_)) => Outcome::Built(*pipeline.key()),
        Some(Err(why)) => Outcome::Refused(why.to_string()),
        None => Outcome::Refused(String::from("built elsewhere and not yet done")),
    }
}

/// Builds the graphics pipeline of `record`.
fn graphics(record: &pack::Graphics<'_>) -> Outcome {
    let words = graphics_words(record);
    build(Method::DeserializeGraphics, unsafe {
        describe::deserialized_graphics(words.as_ptr().cast())
    })
}

/// Builds the compute pipeline of `record`.
fn compute(record: &pack::Compute<'_>) -> Outcome {
    let words = compute_words(record);
    build(Method::DeserializeCompute, unsafe {
        describe::deserialized_compute(words.as_ptr().cast())
    })
}

/// The descriptions derivations start from: the pack's own, found by
/// describing every record once when first needed, and those derived
/// before them.
struct Bases<'a> {
    /// The pack.
    pack: &'a Pack<'a>,
    /// The derivations, by key.
    derived: HashMap<Key, &'a Derivation>,
    /// The pack's records by their pipeline's key.
    records: OnceLock<HashMap<Key, usize>>,
}

impl<'a> Bases<'a> {
    /// The bases of `derivations` in `pack`.
    fn new(pack: &'a Pack<'a>, derivations: &'a [Derivation]) -> Self {
        Self {
            pack,
            derived: derivations
                .iter()
                .map(|derivation| (derivation.key, derivation))
                .collect(),
            records: OnceLock::new(),
        }
    }

    /// The description of the pack's record `record`, as the game makes it.
    fn record(&self, record: usize) -> Option<Description> {
        let graphics = self.pack.counts().graphics;
        let described = if record < graphics {
            let words = graphics_words(&self.pack.graphics().nth(record)?);
            unsafe { describe::deserialized_graphics(words.as_ptr().cast()) }
        } else {
            let words = compute_words(&self.pack.compute().nth(record - graphics)?);
            unsafe { describe::deserialized_compute(words.as_ptr().cast()) }
        };
        checked(described).ok()
    }

    /// The pack's records by their pipeline's key.
    fn records(&self) -> &HashMap<Key, usize> {
        self.records.get_or_init(|| {
            let graphics = self.pack.graphics().map(|record| {
                let words = graphics_words(&record);
                unsafe { describe::deserialized_graphics(words.as_ptr().cast()) }
            });
            let compute = self.pack.compute().map(|record| {
                let words = compute_words(&record);
                unsafe { describe::deserialized_compute(words.as_ptr().cast()) }
            });
            graphics
                .chain(compute)
                .enumerate()
                .filter_map(|(record, description)| Some((description.ok()?.key, record)))
                .collect()
        })
    }

    /// The description of pipeline `key`: from the pack, or derived from
    /// one at most `depth` derivations deep.
    fn description(&self, key: &Key, depth: u8) -> Option<Description> {
        if let Some(&record) = self.records().get(key) {
            return self.record(record);
        }
        let derivation = self.derived.get(key)?;
        let base = self.description(&derivation.base, depth.checked_sub(1)?)?;
        derive::derived(&base, &derivation.parts).ok()
    }

    /// Builds the pipeline `derivation` gives.
    fn build(&self, derivation: &Derivation) -> Outcome {
        match self.description(&derivation.base, MOST_DEPTH) {
            Some(base) => build(Method::Derived, derive::derived(&base, &derivation.parts)),
            None => Outcome::Declined(String::from("the pipeline it is derived from is not known")),
        }
    }
}

/// The most derivations deep a pipeline is found.
const MOST_DEPTH: u8 = 8;

/// The derivations in the file `RAVANA_WARM_DERIVED` names.
fn derivations() -> Vec<Derivation> {
    std::env::var_os("RAVANA_WARM_DERIVED")
        .and_then(|path| std::fs::read(path).ok())
        .map_or_else(Vec::new, |bytes| derived::decode(&bytes).0)
}

/// How often the process's memory is looked at while it builds.
const LOOK_EVERY: Duration = Duration::from_millis(10);

/// The most physical memory the process has held since it was last reset,
/// kept up to date by a thread of its own.
fn peak_watch() -> Arc<AtomicU64> {
    let most = Arc::new(AtomicU64::new(0));
    let watched = Arc::clone(&most);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana warm memory"))
        .spawn(move || {
            loop {
                watched.fetch_max(ravana_sys::memory::process().working_set, Ordering::Relaxed);
                std::thread::sleep(LOOK_EVERY);
            }
        });
    most
}

/// How often a process says it is still building a record, so that the
/// launcher, which ends a process silent for minutes, keeps one the driver
/// takes long over.
const BUSY_EVERY: Duration = Duration::from_secs(30);

/// Starts the thread that tells standard output, every [`BUSY_EVERY`],
/// of the record being built: the record plus 1 that the returned value
/// holds, 0 between records.
fn busy_beat() -> Arc<AtomicU64> {
    let building = Arc::new(AtomicU64::new(0));
    let told = Arc::clone(&building);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana warm busy"))
        .spawn(move || {
            loop {
                std::thread::sleep(BUSY_EVERY);
                let record = told.load(Ordering::Relaxed);
                if record == 0 {
                    continue;
                }
                let mut out = std::io::stdout().lock();
                if writeln!(out, "busy {}", record - 1)
                    .and_then(|()| out.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
    building
}

/// What the launcher asks of a process.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    /// Tell every pack record's key.
    Keys,
    /// Build these records, in this order.
    Build(Vec<usize>),
}

/// The request `spec` names: `keys`, `<first>+<count>`, or records listed
/// with commas.
fn parse(spec: &str) -> Option<Request> {
    let spec = spec.trim();
    if spec == "keys" {
        return Some(Request::Keys);
    }
    if let Some((first, count)) = spec.split_once('+') {
        let (first, count): (usize, usize) = (first.parse().ok()?, count.parse().ok()?);
        return Some(Request::Build((first..first.checked_add(count)?).collect()));
    }
    spec.split(',')
        .map(|record| record.trim().parse().ok())
        .collect::<Option<Vec<usize>>>()
        .map(Request::Build)
}

/// Tells `out` the key of every pack record of `pack` that has one; false
/// when whoever asked stopped listening.
fn tell_keys(pack: &Pack<'_>, out: &mut impl std::io::Write) -> bool {
    let graphics = pack.graphics().map(|record| {
        let words = graphics_words(&record);
        unsafe { describe::deserialized_graphics(words.as_ptr().cast()) }
    });
    let compute = pack.compute().map(|record| {
        let words = compute_words(&record);
        unsafe { describe::deserialized_compute(words.as_ptr().cast()) }
    });
    for (record, description) in graphics.chain(compute).enumerate() {
        if let Ok(description) = description
            && writeln!(out, "key {record} {}", cache::hex(&description.key)).is_err()
        {
            return false;
        }
    }
    out.flush().is_ok()
}

/// `text` on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Builds the records `spec` names as `<first>+<count>` of the pack in the
/// file `RAVANA_WARM_PACK` names, telling standard output of each. The
/// process's exit code: 0 when every one was tried, 1 when whoever asked
/// stopped listening, 2 when the request cannot be read and 3 when the
/// pack cannot be.
pub(crate) fn run(spec: &str) -> u32 {
    let (Some(request), Some(path)) = (parse(spec), std::env::var_os("RAVANA_WARM_PACK")) else {
        return 2;
    };
    let wide: Vec<u16> = path.encode_wide().chain([0]).collect();
    let Ok(file) = MappedFile::open(&wide, VIEW_PLACEMENT) else {
        return 3;
    };
    let Ok(pack) = Pack::parse(file.bytes()) else {
        return 3;
    };
    let counts = pack.counts();
    let total = counts.graphics + counts.compute;
    let stdout = std::io::stdout();
    if writeln!(stdout.lock(), "warm {total}")
        .and_then(|()| stdout.lock().flush())
        .is_err()
    {
        return 1;
    }
    let records = match request {
        Request::Keys => return u32::from(!tell_keys(&pack, &mut stdout.lock())),
        Request::Build(records) => records,
    };
    stored::turn_off();
    let _ = library::wait();
    let derivations = derivations();
    let bases = Bases::new(&pack, &derivations);
    let peak = peak_watch();
    let building = busy_beat();
    for index in records {
        let mut out = stdout.lock();
        if writeln!(out, "at {index}")
            .and_then(|()| out.flush())
            .is_err()
        {
            return 1;
        }
        drop(out);
        building.store(index as u64 + 1, Ordering::Relaxed);
        let before = ravana_sys::memory::process().working_set;
        peak.store(before, Ordering::Relaxed);
        let started = Instant::now();
        let outcome = if index < counts.graphics {
            pack.graphics().nth(index).map(|record| graphics(&record))
        } else if index < total {
            pack.compute()
                .nth(index - counts.graphics)
                .map(|record| compute(&record))
        } else {
            derivations
                .get(index - total)
                .map(|derivation| bases.build(derivation))
        };
        let outcome = outcome.unwrap_or_else(|| Outcome::Declined(String::from("no such record")));
        building.store(0, Ordering::Relaxed);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let most = peak
            .load(Ordering::Relaxed)
            .max(ravana_sys::memory::process().working_set);
        let mib = most.saturating_sub(before) >> 20;
        let mut out = stdout.lock();
        let told = match outcome {
            Outcome::Built(key) => writeln!(
                out,
                "made {index} {ms:.1} {mib} built {}",
                cache::hex(&key[..8])
            ),
            Outcome::Refused(why) => {
                writeln!(out, "made {index} {ms:.1} {mib} refused {}", one_line(&why))
            }
            Outcome::Declined(why) => {
                writeln!(
                    out,
                    "made {index} {ms:.1} {mib} declined {}",
                    one_line(&why)
                )
            }
        };
        if told.and_then(|()| out.flush()).is_err() {
            return 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::{Request, one_line, parse};

    /// Requests read as keys, a first record and a count, or a list.
    #[test]
    fn reads_requests() {
        assert_eq!(parse("keys"), Some(Request::Keys));
        assert_eq!(parse("120+3"), Some(Request::Build(vec![120, 121, 122])));
        assert_eq!(parse(" 0+1\n"), Some(Request::Build(vec![0])));
        assert_eq!(parse("7,3,30000"), Some(Request::Build(vec![7, 3, 30_000])));
        assert_eq!(parse("12"), Some(Request::Build(vec![12])));
        assert_eq!(parse("a+1"), None);
        assert_eq!(parse("1,x"), None);
    }

    /// Reasons fit on one line.
    #[test]
    fn reasons_fit_one_line() {
        assert_eq!(one_line("a\nreason  with\tspaces"), "a reason with spaces");
    }
}
