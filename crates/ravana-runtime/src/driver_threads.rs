//! The graphics driver's background threads (`RAVANA_DRIVER_THREADS`, on
//! unless 0). The threads doing the driver's optional work are named
//! "D3D Background Thread": every two seconds the process's threads are
//! read, and each such thread not placed yet is set to the idle priority
//! and kept to the last two logical processors the game's threads and the
//! submission line's core leave (`ravana_watch::parked_sets`), so that work
//! runs only where and when nothing of a frame's wants the processor. A
//! thread is placed once and forgotten when it ends; a thread of another
//! name is read once.

use std::collections::HashSet;
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenThread, SetThreadPriority, THREAD_PRIORITY_IDLE, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SET_LIMITED_INFORMATION,
};

/// `0` leaves the driver's background threads where Windows puts them.
static DRIVER_THREADS: Flag = Flag::new("RAVANA_DRIVER_THREADS", Rule::OnUnlessZero);

/// The start of the names the driver gives its background threads.
const PREFIX: &str = "D3D Background Thread";

/// How often the process's threads are read.
const EVERY: Duration = Duration::from_secs(2);

/// What reading one thread found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// One of the driver's background threads, placed now.
    Placed,
    /// A thread of another name, or one Windows would not place.
    Other,
    /// A thread with no name yet, or one that could not be opened.
    Unknown,
}

/// The threads read so far.
#[derive(Debug, Default)]
struct Seen {
    /// The driver's background threads placed, alive at the last look.
    placed: HashSet<u32>,
    /// The threads of other names, alive at the last look.
    other: HashSet<u32>,
}

impl Seen {
    /// One look at the process's threads `ids`: those ended are forgotten,
    /// each not read yet is read by `read`; the driver threads placed now.
    fn look(&mut self, ids: &[u32], mut read: impl FnMut(u32) -> Found) -> usize {
        let alive: HashSet<u32> = ids.iter().copied().collect();
        self.placed.retain(|id| alive.contains(id));
        self.other.retain(|id| alive.contains(id));
        let mut placed = 0;
        for &id in ids {
            if self.placed.contains(&id) || self.other.contains(&id) {
                continue;
            }
            match read(id) {
                Found::Placed => {
                    self.placed.insert(id);
                    placed += 1;
                }
                Found::Other => {
                    self.other.insert(id);
                }
                Found::Unknown => {}
            }
        }
        placed
    }
}

/// Whether a thread named `name` is one of the driver's background threads.
fn is_driver_thread(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// Reads thread `id` and, where it is one of the driver's background
/// threads, sets it to the idle priority and keeps it to the CPU sets
/// `sets`, any where they are none.
fn read(id: u32, sets: &[u32]) -> Found {
    let access = THREAD_QUERY_LIMITED_INFORMATION | THREAD_SET_LIMITED_INFORMATION;
    let Ok(thread) = (unsafe { OpenThread(access, false, id) }) else {
        return Found::Unknown;
    };
    let name = crate::threads::name_of(thread);
    let found = if name.is_empty() {
        Found::Unknown
    } else if !is_driver_thread(&name) {
        Found::Other
    } else if unsafe { SetThreadPriority(thread, THREAD_PRIORITY_IDLE) }.is_ok() {
        if !sets.is_empty() {
            let _ = ravana_sys::cpu::keep_thread_on(thread, sets);
        }
        Found::Placed
    } else {
        Found::Other
    };
    let _ = unsafe { CloseHandle(thread) };
    found
}

/// Starts the look every [`EVERY`] on a thread of its own, at below normal
/// priority on the same processors, unless `RAVANA_DRIVER_THREADS=0`.
pub(crate) fn schedule() {
    if !DRIVER_THREADS.on() {
        tracing::info!(target: "host", "the driver's background threads stay where Windows puts them (RAVANA_DRIVER_THREADS=0)");
        return;
    }
    let parked = ravana_watch::parked_sets();
    let sets: Vec<u32> = parked.iter().map(|set| set.id).collect();
    let processors = parked
        .iter()
        .map(|set| set.logical.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana driver threads"))
        .spawn(move || watch(&sets, &processors));
    if spawned.is_err() {
        tracing::warn!(target: "host", "the driver's background threads could not be watched");
    }
}

/// Places the driver's background threads on `sets`, the logical
/// processors `processors`, every [`EVERY`] for the rest of the run,
/// telling each time more of them are alive and placed than ever before.
fn watch(sets: &[u32], processors: &str) {
    let _ = ravana_sys::cpu::keep_current_thread_on(sets);
    let _ = ravana_sys::cpu::set_current_thread_priority(ravana_sys::cpu::Priority::BelowNormal);
    let mut seen = Seen::default();
    let mut most = 0;
    loop {
        let placed = seen.look(&crate::threads::ids(), |id| read(id, sets));
        if seen.placed.len() > most {
            most = seen.placed.len();
            tracing::info!(
                target: "host",
                placed,
                alive = most,
                processors,
                "the driver's background threads run at the idle priority on the last logical processors the game's threads and the submission line's core leave (RAVANA_DRIVER_THREADS)"
            );
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::{Found, Seen, is_driver_thread};

    /// The driver's background threads are told by their names' start.
    #[test]
    fn driver_threads_are_told_by_name() {
        assert!(is_driver_thread("D3D Background Thread"));
        assert!(is_driver_thread("D3D Background Thread (3)"));
        assert!(!is_driver_thread("D3D12 worker"));
        assert!(!is_driver_thread("ravana list 4"));
        assert!(!is_driver_thread(""));
    }

    /// A look reads each thread once: the driver's are placed, those of
    /// other names left for good, those with no name read again; the ended
    /// are forgotten, so an id used again is read again.
    #[test]
    fn each_thread_is_read_until_it_is_known() {
        let mut seen = Seen::default();
        let mut read = Vec::new();
        let found = |id: u32| match id {
            1 | 4 => Found::Placed,
            2 => Found::Other,
            _ => Found::Unknown,
        };
        let placed = seen.look(&[1, 2, 3, 4], |id| {
            read.push(id);
            found(id)
        });
        assert_eq!(placed, 2);
        assert_eq!(read, [1, 2, 3, 4]);
        read.clear();
        let placed = seen.look(&[1, 2, 3, 5], |id| {
            read.push(id);
            found(id)
        });
        assert_eq!(placed, 0);
        assert_eq!(read, [3, 5]);
        assert_eq!(seen.placed.len(), 1);
        read.clear();
        let placed = seen.look(&[1, 2, 3, 4], |id| {
            read.push(id);
            found(id)
        });
        assert_eq!(placed, 1);
        assert_eq!(read, [3, 4]);
        assert_eq!(seen.placed.len(), 2);
    }
}
