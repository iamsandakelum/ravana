//! The game's threads as Ravana places them (`RAVANA_TITLE_CORES`, on
//! unless 0). With the game's masks not passed on, its threads could run
//! anywhere, the efficiency cores among them, its job workers at highest
//! priority too. So each thread the game
//! starts is placed as it starts, before any of its code runs, and again
//! when it moves its priority across normal: at normal priority or above
//! on the fast cores the submission line's core leaves
//! (`ravana_watch::title_sets`), below normal on any processor the process
//! has. Where the plan places none, as on a processor of one core kind,
//! nothing is placed. Each decision reads the thread's priority as Windows
//! has it, under one lock, so a priority set while the thread starts never
//! leaves it where its old priority put it.
//!
//! The game turns Windows' wake-up priority boosts off for its whole
//! process; with `RAVANA_KEEP_BOOSTS` (on unless 0) that is applied to its
//! live threads and to each it starts after, and Ravana's keep theirs.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};

/// `0` leaves the game's threads where Windows puts them.
static TITLE_CORES: Flag = Flag::new("RAVANA_TITLE_CORES", Rule::OnUnlessZero);

/// What `GetThreadPriority` answers when it cannot tell.
const PRIORITY_UNKNOWN: i32 = 0x7FFF_FFFF;

/// A live thread of the game's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Live {
    /// Its id.
    id: u32,
    /// Whether it keeps to the fast cores, as at normal priority or above;
    /// none where it was not placed.
    fast: Option<bool>,
}

/// The game's live threads: those started in its images, and its main one.
static LIVE: Mutex<Vec<Live>> = Mutex::new(Vec::new());

/// The sets the game's threads at normal priority or above keep to, taken
/// before its code runs; empty where they are not placed.
static SETS: OnceLock<&'static [u32]> = OnceLock::new();

/// Whether the game asked for its threads to have no wake boosts.
static BOOSTS_OFF: AtomicBool = AtomicBool::new(false);

/// [`COUNTS`]: the game's threads placed as they started.
const PLACED: usize = 0;

/// [`COUNTS`]: those moved as their priority crossed normal.
const MOVED: usize = 1;

/// [`COUNTS`]: placements Windows refused.
const REFUSED: usize = 2;

/// [`COUNTS`]: the game's priority calls on its live threads.
const ASKED: usize = 3;

/// The counts of the game's threads' placing, by [`PLACED`], [`MOVED`],
/// [`REFUSED`] and [`ASKED`].
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Readies the placing of the game's threads, once, before any of its code
/// runs and after `ravana_watch::plan_placement`: the switch read and the
/// plan's sets taken, said in one line.
pub fn ready() {
    let sets = if TITLE_CORES.on() {
        ravana_watch::title_sets()
    } else {
        &[]
    };
    if SETS.set(sets).is_err() {
        return;
    }
    if sets.is_empty() {
        tracing::info!(
            switch = TITLE_CORES.on(),
            "the game's threads are left where Windows puts them"
        );
        return;
    }
    tracing::info!(
        processors = sets.len(),
        "the game's threads at normal priority or above keep to the fast cores the submission line leaves, those below normal run anywhere (RAVANA_TITLE_CORES)"
    );
    ravana_graphics::output::meter::add_speaker(speak);
}

/// Places `thread`, one of the game's that is now on the fast cores as
/// `was` says (none where not placed), by the priority Windows says it has:
/// on `sets` at normal or above, on the process's default sets below;
/// where it is now. Nothing changes where its priority cannot be read, it
/// is where it belongs, or Windows refuses.
fn place(thread: HANDLE, sets: &[u32], was: Option<bool>) -> Option<bool> {
    let level = unsafe { GetThreadPriority(thread) };
    if level == PRIORITY_UNKNOWN {
        return was;
    }
    let fast = level >= 0;
    if was == Some(fast) {
        return was;
    }
    let chosen = if fast { sets } else { &[] };
    if ravana_sys::cpu::keep_thread_on(thread, chosen).is_err() {
        COUNTS[REFUSED].fetch_add(1, Ordering::Relaxed);
        return was;
    }
    Some(fast)
}

/// The calling thread, started in one of the game's images or its main
/// one, made one of its live threads and placed by its priority on `sets`
/// unless they are empty.
fn started_on(sets: &[u32]) {
    let id = ravana_sys::cpu::current_thread_id();
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let fast = if sets.is_empty() {
        None
    } else {
        place(unsafe { GetCurrentThread() }, sets, None)
    };
    if fast.is_some() {
        COUNTS[PLACED].fetch_add(1, Ordering::Relaxed);
    }
    if BOOSTS_OFF.load(Ordering::SeqCst) {
        let _ = ravana_sys::cpu::set_thread_boosts(unsafe { GetCurrentThread() }, false);
    }
    match live.iter_mut().find(|thread| thread.id == id) {
        Some(thread) => thread.fast = fast,
        None => live.push(Live { id, fast }),
    }
}

/// `started_on` the sets [`ready`] took. Runs under Windows' loader lock
/// as a thread starts, so it says nothing and makes nothing the first
/// time.
pub fn started() {
    started_on(SETS.get().copied().unwrap_or(&[]));
}

/// Gives the game's live threads wake boosts (`on`) or none, and those it
/// starts from now on the same: the game's wish for its process, kept to
/// its own threads.
pub(crate) fn boosts(on: bool) {
    BOOSTS_OFF.store(!on, Ordering::SeqCst);
    let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    for thread in live.iter() {
        if ravana_sys::cpu::set_boosts_of(thread.id, on).is_err() {
            COUNTS[REFUSED].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The calling thread, ending, no longer one of the game's live threads.
pub fn ended() {
    let id = ravana_sys::cpu::current_thread_id();
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(at) = live.iter().position(|thread| thread.id == id) {
        live.swap_remove(at);
    }
}

/// `thread`, whose priority the game has just set, placed again on `sets`
/// by it where it is one of the game's live threads.
fn moved_on(thread: HANDLE, sets: &[u32]) {
    let id = ravana_sys::cpu::thread_id(thread);
    if id == 0 {
        return;
    }
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(entry) = live.iter_mut().find(|thread| thread.id == id) else {
        return;
    };
    COUNTS[ASKED].fetch_add(1, Ordering::Relaxed);
    let now = place(thread, sets, entry.fast);
    if now != entry.fast {
        COUNTS[MOVED].fetch_add(1, Ordering::Relaxed);
        entry.fast = now;
    }
}

/// [`moved_on`] the sets [`ready`] took; nothing where the game's threads
/// are not placed.
pub(crate) fn moved(thread: HANDLE) {
    let sets = SETS.get().copied().unwrap_or(&[]);
    if !sets.is_empty() {
        moved_on(thread, sets);
    }
}

/// The ids of the game's live threads.
#[cfg(test)]
fn live_ids() -> Vec<u32> {
    LIVE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|thread| thread.id)
        .collect()
}

/// The counts as told, when they moved since they were last told.
fn speak(_frames: u64, _long: bool) {
    static TOLD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let now: [u64; 4] = std::array::from_fn(|at| COUNTS[at].load(Ordering::Relaxed));
    let before: [u64; 4] = std::array::from_fn(|at| TOLD[at].swap(now[at], Ordering::Relaxed));
    if now == before {
        return;
    }
    tracing::info!(
        placed = now[PLACED],
        moved = now[MOVED],
        refused = now[REFUSED],
        priority_calls = now[ASKED],
        "the game's threads placed as they started, moved by their priority, refused, and its priority calls, so far"
    );
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_HIGHEST,
        THREAD_PRIORITY_NORMAL,
    };

    use super::{ended, live_ids, moved_on, started_on};

    /// Two fast sets of this PC to place the tests' threads on, or any two
    /// of its sets on a processor of one kind.
    fn sets() -> Vec<u32> {
        let fast = ravana_sys::cpu::fast_sets().unwrap();
        let all: Vec<u32> = ravana_sys::cpu::cpu_set_list()
            .unwrap()
            .iter()
            .map(|set| set.id)
            .collect();
        let mut two: Vec<u32> = if fast.is_empty() { all } else { fast }
            .into_iter()
            .take(2)
            .collect();
        two.sort_unstable();
        two
    }

    /// The calling thread's sets, sorted.
    fn kept() -> Vec<u32> {
        let mut kept = ravana_sys::cpu::current_thread_sets().unwrap();
        kept.sort_unstable();
        kept
    }

    /// A thread of the game's keeps to the sets from its start at normal
    /// priority, leaves them below normal and takes them again above; its
    /// end takes it out of the live threads. Not under the compatibility
    /// layer, which leaves the processors to Linux.
    #[test]
    fn the_games_threads_follow_their_priority() {
        if ravana_sys::layer::layered() {
            return;
        }
        let sets = sets();
        std::thread::spawn(move || {
            let thread = unsafe { GetCurrentThread() };
            started_on(&sets);
            assert_eq!(kept(), sets);
            assert!(live_ids().contains(&ravana_sys::cpu::current_thread_id()));
            unsafe { SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL) }.unwrap();
            moved_on(thread, &sets);
            assert_eq!(kept(), [] as [u32; 0]);
            unsafe { SetThreadPriority(thread, THREAD_PRIORITY_HIGHEST) }.unwrap();
            moved_on(thread, &sets);
            assert_eq!(kept(), sets);
            unsafe { SetThreadPriority(thread, THREAD_PRIORITY_NORMAL) }.unwrap();
            moved_on(thread, &sets);
            assert_eq!(kept(), sets);
            ended();
            assert!(!live_ids().contains(&ravana_sys::cpu::current_thread_id()));
        })
        .join()
        .unwrap();
    }

    /// A thread whose priority went below normal before its start was told
    /// starts on any processor, and a thread not of the game's is never
    /// moved by its priority. Not under the compatibility layer, which
    /// leaves the processors to Linux.
    #[test]
    fn placing_reads_the_priority_the_thread_has() {
        if ravana_sys::layer::layered() {
            return;
        }
        let sets = sets();
        let early = sets.clone();
        std::thread::spawn(move || {
            let thread = unsafe { GetCurrentThread() };
            unsafe { SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL) }.unwrap();
            started_on(&early);
            assert_eq!(kept(), [] as [u32; 0]);
            ended();
        })
        .join()
        .unwrap();
        std::thread::spawn(move || {
            let thread = unsafe { GetCurrentThread() };
            unsafe { SetThreadPriority(thread, THREAD_PRIORITY_HIGHEST) }.unwrap();
            moved_on(thread, &sets);
            assert_eq!(kept(), [] as [u32; 0]);
        })
        .join()
        .unwrap();
    }

    /// With no sets the game's threads are only counted live, kept nowhere.
    #[test]
    fn no_sets_place_nothing() {
        std::thread::spawn(|| {
            started_on(&[]);
            assert_eq!(kept(), [] as [u32; 0]);
            assert!(live_ids().contains(&ravana_sys::cpu::current_thread_id()));
            ended();
        })
        .join()
        .unwrap();
    }
}
