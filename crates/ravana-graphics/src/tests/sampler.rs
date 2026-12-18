//! A sampling profiler of the threads applying list calls, for the
//! whole-frames bench with `RAVANA_BENCH_SAMPLES=1`: a thread of its own
//! samples each list thread in turn every 100 microseconds while a frame
//! is applied, as `ravana_sys::samples` takes a sample: stopped, its
//! registers and stack copied, let go, and the copy walked by the
//! modules' unwind tables; at the end the functions are named as a
//! profile names them and told by the samples they were the innermost of
//! and those they were on the stack of.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::samples::names::{Image, Namer};
use ravana_sys::samples::{DEPTH, Frames, Sampled};

/// Whether the bench samples the list threads: `RAVANA_BENCH_SAMPLES=1`.
static SAMPLES: Flag = Flag::new("RAVANA_BENCH_SAMPLES", Rule::OnlyIfOne);

/// The samples kept at most.
const MOST: usize = 400_000;

/// Set while a frame is applied, for the sampler to look.
pub(crate) static APPLYING: AtomicBool = AtomicBool::new(false);

/// The sampler: whether to stop, the stacks taken, and its thread.
#[derive(Debug)]
pub(crate) struct Sampler {
    /// Set to end it.
    stop: Arc<AtomicBool>,
    /// The stacks taken, innermost first.
    stacks: Arc<Mutex<Vec<[u64; DEPTH]>>>,
    /// Its thread.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Sampler {
    /// A sampler of the threads applying list calls, started; none
    /// without the switch.
    pub(crate) fn started() -> Option<Self> {
        if !SAMPLES.on() {
            return None;
        }
        let ids = Arc::new(Mutex::new(Vec::new()));
        let gathered = Arc::clone(&ids);
        crate::list::thin::on_every_thread(move || {
            gathered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(ravana_sys::cpu::current_thread_id());
        });
        let ids: Vec<u32> = ids.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let threads: Vec<Sampled> = ids.iter().filter_map(|&id| Sampled::open(id)).collect();
        let stop = Arc::new(AtomicBool::new(false));
        let stacks = Arc::new(Mutex::new(Vec::with_capacity(MOST)));
        let (stopping, kept) = (Arc::clone(&stop), Arc::clone(&stacks));
        let thread = std::thread::spawn(move || sample(&threads, (&APPLYING, &stopping), &kept));
        Some(Self {
            stop,
            stacks,
            thread: Some(thread),
        })
    }

    /// Stops it and tells the functions the samples fell in, those they
    /// were the innermost of and those they were on the stack of, for each
    /// function `RAVANA_BENCH_SAMPLES_FOCUS` names, a list of names' ends,
    /// the functions it called in them, and for each one
    /// `RAVANA_BENCH_SAMPLES_CALLERS` names the functions that called it.
    #[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bench's counts are far below 2^52"
    )]
    pub(crate) fn tell(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let stacks =
            std::mem::take(&mut *self.stacks.lock().unwrap_or_else(PoisonError::into_inner));
        let names = named(&stacks);
        let mut innermost: HashMap<&str, u64> = HashMap::new();
        let mut inclusive: HashMap<&str, u64> = HashMap::new();
        for stack in &stacks {
            let mut seen: Vec<&str> = Vec::new();
            for (depth, &key) in stack.iter().enumerate().take_while(|&(_, &key)| key != 0) {
                let name = names.get(&key).map_or("?", String::as_str);
                if depth == 0 {
                    *innermost.entry(name).or_default() += 1;
                }
                if !seen.contains(&name) {
                    seen.push(name);
                    *inclusive.entry(name).or_default() += 1;
                }
            }
        }
        let all = stacks.len().max(1) as f64;
        println!("samples of the list threads applying: {}", stacks.len());
        for (variable, callers) in [
            ("RAVANA_BENCH_SAMPLES_FOCUS", false),
            ("RAVANA_BENCH_SAMPLES_CALLERS", true),
        ] {
            let asked = std::env::var(variable).unwrap_or_default();
            for wanted in asked.split(',').filter(|name| !name.is_empty()) {
                let (within, by) = neighbours(&stacks, &names, wanted, callers);
                let told = if callers { "callers" } else { "callees" };
                println!(
                    "{told} of {wanted}: {within} samples, {:.2}% of all",
                    within as f64 * 100.0 / all
                );
                tell_counts(&by, 40, within.max(1) as f64);
            }
        }
        for (title, counts, most) in [
            ("innermost", &innermost, 70),
            ("on the stack", &inclusive, 120),
        ] {
            println!("samples by function, {title}:");
            tell_counts(counts, most, all);
        }
    }
}

/// The samples of `stacks` whose names `names` give that hold a function
/// whose name ends with `wanted`, and how many of them each function held
/// beside it: the one it called, innermost first, `(self)` where it is the
/// innermost; with `callers` the one that called it, outermost first.
fn neighbours<'a>(
    stacks: &[[u64; DEPTH]],
    names: &'a HashMap<u64, String>,
    wanted: &str,
    callers: bool,
) -> (u64, HashMap<&'a str, u64>) {
    let mut by: HashMap<&str, u64> = HashMap::new();
    let mut within = 0_u64;
    for stack in stacks {
        let depth = stack.iter().take_while(|&&pc| pc != 0).count();
        let is_wanted = |at: &usize| {
            names
                .get(&stack[*at])
                .is_some_and(|name| name.ends_with(wanted))
        };
        let at = if callers {
            (0..depth).find(is_wanted)
        } else {
            (0..depth).rev().find(is_wanted)
        };
        let Some(at) = at else {
            continue;
        };
        within += 1;
        let beside = if callers {
            stack.get(at + 1).filter(|&&pc| pc != 0)
        } else {
            at.checked_sub(1).and_then(|inner| stack.get(inner))
        };
        let name = match beside {
            Some(pc) => names.get(pc).map_or("?", String::as_str),
            None if callers => "?",
            None => "(self)",
        };
        *by.entry(name).or_default() += 1;
    }
    (within, by)
}

/// Tells the `most` functions of `counts` with the most samples, each with
/// its share of `whole`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn tell_counts(counts: &HashMap<&str, u64>, most: usize, whole: f64) {
    let mut sorted: Vec<(&&str, &u64)> = counts.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1));
    for (name, count) in sorted.into_iter().take(most) {
        let shown: String = name.chars().take(150).collect();
        println!("  {:6.2}% {count:7} {shown}", *count as f64 * 100.0 / whole);
    }
}

/// Samples `threads` every 100 microseconds while `window` says a frame
/// is applied, until `stop`, each stack kept in `stacks` as its functions'
/// first addresses, a leaf's place where it has no unwind entry.
fn sample(
    threads: &[Sampled],
    (window, stop): (&AtomicBool, &AtomicBool),
    stacks: &Mutex<Vec<[u64; DEPTH]>>,
) {
    let mut sampler = ravana_sys::samples::Sampler::default();
    let mut frames = Frames::default();
    let mut taken: Vec<[u64; DEPTH]> = Vec::with_capacity(MOST);
    while !stop.load(Ordering::Relaxed) {
        if !window.load(Ordering::Relaxed) || taken.len() >= MOST {
            std::thread::sleep(Duration::from_micros(200));
            continue;
        }
        for thread in threads {
            if sampler.take(thread, &mut frames).is_none() || frames.depth == 0 {
                continue;
            }
            let mut stack = [0_u64; DEPTH];
            for (slot, (at, start)) in stack.iter_mut().zip(frames.walked()) {
                *slot = if start == 0 { at } else { start };
            }
            if taken.len() < MOST {
                taken.push(stack);
            }
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    *stacks.lock().unwrap_or_else(PoisonError::into_inner) = taken;
}

/// The names of the functions `stacks` hold, as a profile of the bench's
/// own image names them, its PDB looked for beside it.
fn named(stacks: &[[u64; DEPTH]]) -> HashMap<u64, String> {
    let own =
        (named as fn(&[[u64; DEPTH]]) -> HashMap<u64, String> as *const ()).expose_provenance();
    let Some(image) = Image::holding(own) else {
        return HashMap::new();
    };
    let folders: Vec<std::path::PathBuf> =
        image.path.parent().map(Into::into).into_iter().collect();
    let mut namer = Namer::new(&image, &folders);
    let mut given = HashMap::new();
    for &key in stacks.iter().flatten() {
        if key != 0 && !given.contains_key(&key) {
            given.insert(key, namer.named(key).name);
        }
    }
    given
}
