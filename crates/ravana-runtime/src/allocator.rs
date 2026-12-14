//! The allocator Ravana's own Rust code uses, spec 02 3.10: mimalloc, with
//! its heaps per thread and frees from other threads without a lock, or
//! the process heap with `RAVANA_ALLOCATOR=system`. The choice is made at
//! the first allocation, before any runtime thread starts, and never
//! changes, so every block goes back to the allocator that made it. The
//! title's code, its C runtime, the graphics runtime and the driver keep
//! the process heap, so the title's blocks and Ravana's never share one.
//! The bytes of Ravana's blocks alive are counted, in sixteen counters a
//! thread picks by its id, so the line on the process's private memory
//! names them, with the bytes mimalloc holds committed from Windows.
//! Unless `RAVANA_HEAP_GIVE_BACK=0`, mimalloc gives back what it no longer
//! holds: freed memory waits 200 ms for reuse rather than a second, and
//! two seconds rather than ten in its arenas, its larger pages are
//! committed as they are used rather than whole, threads keep no free
//! small pages on a PC of 16 GiB or less, and the line's thread has it give
//! back every ten seconds what waited long enough, and all it holds free
//! once as the PC turns short of memory.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::{c_int, c_long, c_void};
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::memory::{Tier, Tiered};

use mimalloc::MiMalloc;
use windows::Win32::System::Environment::GetEnvironmentVariableA;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::s;

/// Not chosen yet.
const UNCHOSEN: u8 = 0;

/// mimalloc.
const MIMALLOC: u8 = 1;

/// The process heap.
const PROCESS_HEAP: u8 = 2;

/// The allocator chosen at the first allocation.
static CHOSEN: AtomicU8 = AtomicU8::new(UNCHOSEN);

/// The version of mimalloc whose statistics this reads: 3.3.2.
pub(crate) const MIMALLOC_VERSION: c_int = 30302;

/// The version of mimalloc's statistics this reads.
const STATS_VERSION: usize = 5;

/// The bytes of mimalloc's statistics of that version.
const STATS_BYTES: usize = 4368;

/// The words of mimalloc's statistics past their size and version.
const STATS_WORDS: usize = (STATS_BYTES - 2 * size_of::<usize>()) / size_of::<i64>();

/// The word of mimalloc's statistics past their size and version that
/// holds the bytes it has committed now: the third word of its third
/// count, after the pages' and the reserved bytes'.
const COMMITTED_NOW: usize = 8;

/// mimalloc's statistics of the version it was written against: their
/// size and version, then counts of three words and counters of one.
#[repr(C)]
struct Stats {
    /// Their bytes.
    size: usize,
    /// Their version.
    version: usize,
    /// The counts and counters.
    words: [i64; STATS_WORDS],
}

/// mimalloc's option of the milliseconds freed memory waits before it goes
/// back to Windows, ten times as long in its arenas.
const PURGE_DELAY: c_int = 15;

/// mimalloc's option of the free small pages each thread keeps of each
/// size.
const PAGE_FULL_RETAIN: c_int = 36;

/// mimalloc's option that commits a page's memory as it is used rather
/// than whole.
const PAGE_COMMIT_ON_DEMAND: c_int = 40;

/// The milliseconds freed memory waits with give back on.
const GIVE_BACK_DELAY: c_long = 200;

/// Whether mimalloc gives back what it no longer holds:
/// `RAVANA_HEAP_GIVE_BACK`, on unless 0.
static GIVE_BACK: Flag = Flag::new("RAVANA_HEAP_GIVE_BACK", Rule::OnUnlessZero);

/// mimalloc's group of heaps, as it names one.
#[repr(C)]
#[derive(Clone, Copy)]
struct Group {
    /// Its id.
    id: *mut c_void,
}

unsafe extern "C" {
    /// mimalloc's version, as major, two digits of minor and two of patch.
    safe fn mi_version() -> c_int;

    /// The group of heaps the process starts with, which every thread's
    /// heap belongs to.
    safe fn mi_subproc_main() -> Group;

    /// Copies `group`'s own statistics, those of the memory it takes from
    /// Windows, into `stats`, whose size and version must be mimalloc's;
    /// whether they were.
    fn mi_subproc_stats_get_exclusive(group: Group, stats: *mut Stats) -> bool;

    /// Sets `option` to `value` unless a `MIMALLOC_` variable set it.
    safe fn mi_option_set_default(option: c_int, value: c_long);

    /// The value of `option`.
    safe fn mi_option_get(option: c_int) -> c_long;

    /// Gives back what waited long enough of the memory freed, all of it
    /// when `force`, with the calling thread's own free pages.
    safe fn mi_collect(force: bool);
}

/// Whether mimalloc is the allocator chosen and the one this was written
/// against, whose options and statistics this reads.
fn mimalloc_known() -> bool {
    CHOSEN.load(Ordering::Acquire) == MIMALLOC && mi_version() == MIMALLOC_VERSION
}

/// Has mimalloc give back what it no longer holds on a PC of `tier`, unless
/// `RAVANA_HEAP_GIVE_BACK=0`: freed memory waits [`GIVE_BACK_DELAY`] rather
/// than a second, ten times as long in its arenas; larger pages commit as
/// they are used; and threads started after keep the free small pages the
/// tier gives. A `MIMALLOC_` variable set still wins over each. Whether it
/// was asked.
pub(crate) fn give_back_start(tier: Tier) -> bool {
    if !GIVE_BACK.on() || !mimalloc_known() {
        return false;
    }
    mi_option_set_default(PURGE_DELAY, GIVE_BACK_DELAY);
    mi_option_set_default(PAGE_COMMIT_ON_DEMAND, 1);
    if let Some(kept) = Tiered::of(tier).heap_pages_kept {
        mi_option_set_default(PAGE_FULL_RETAIN, kept);
    }
    true
}

/// mimalloc's options give back sets, as they stand: the milliseconds
/// freed memory waits, the free small pages a thread keeps, and whether
/// pages commit as they are used.
pub(crate) fn give_back_options() -> [c_long; 3] {
    [
        mi_option_get(PURGE_DELAY),
        mi_option_get(PAGE_FULL_RETAIN),
        mi_option_get(PAGE_COMMIT_ON_DEMAND),
    ]
}

/// Has mimalloc give back now what waited long enough of the memory freed,
/// or all of it when `forced`, unless `RAVANA_HEAP_GIVE_BACK=0`.
pub(crate) fn give_back(forced: bool) {
    if GIVE_BACK.on() && mimalloc_known() {
        mi_collect(forced);
    }
}

/// The bytes mimalloc holds committed from Windows now, in its arenas and
/// outside them; 0 with the process heap chosen, or where mimalloc's
/// statistics are not of the shape this reads.
pub(crate) fn heap_committed() -> u64 {
    if !mimalloc_known() {
        return 0;
    }
    let mut stats = Stats {
        size: STATS_BYTES,
        version: STATS_VERSION,
        words: [0; STATS_WORDS],
    };
    let copied = unsafe { mi_subproc_stats_get_exclusive(mi_subproc_main(), &raw mut stats) };
    if !copied {
        return 0;
    }
    u64::try_from(stats.words[COMMITTED_NOW]).unwrap_or(0)
}

/// A counter alone on its cache line.
#[repr(align(64))]
struct Padded(AtomicI64);

/// The counters of bytes alive, a thread's picked by its id: what blocks
/// it made less what blocks it gave back, either thread's.
static ALIVE: [Padded; 16] = [const { Padded(AtomicI64::new(0)) }; 16];

/// Adds `bytes` to this thread's counter of bytes alive, less when
/// negative.
fn count(bytes: i64) {
    let thread = unsafe { GetCurrentThreadId() } as usize;
    ALIVE[thread % ALIVE.len()]
        .0
        .fetch_add(bytes, Ordering::Relaxed);
}

/// A size in bytes as a count.
fn signed(size: usize) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

/// The bytes of Ravana's own blocks alive now, every thread's.
pub(crate) fn alive() -> u64 {
    let sum: i64 = ALIVE
        .iter()
        .map(|counter| counter.0.load(Ordering::Relaxed))
        .sum();
    u64::try_from(sum).unwrap_or(0)
}

/// Ravana's allocator: mimalloc unless `RAVANA_ALLOCATOR=system`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chosen;

/// The allocator in use, chosen now if this is the first allocation.
fn chosen() -> u8 {
    let now = CHOSEN.load(Ordering::Acquire);
    if now != UNCHOSEN {
        return now;
    }
    let picked = if process_heap_asked() {
        PROCESS_HEAP
    } else {
        MIMALLOC
    };
    match CHOSEN.compare_exchange(UNCHOSEN, picked, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => picked,
        Err(first) => first,
    }
}

/// Whether `RAVANA_ALLOCATOR` names the process heap: `system` in any
/// case, read into 16 bytes on the stack so that reading it allocates
/// nothing.
fn process_heap_asked() -> bool {
    let mut text = [0_u8; 16];
    let length = unsafe { GetEnvironmentVariableA(s!("RAVANA_ALLOCATOR"), Some(&mut text)) };
    names_process_heap(&text, length)
}

/// Whether the first `length` bytes of `text` say `system` in any case.
pub(crate) fn names_process_heap(text: &[u8; 16], length: u32) -> bool {
    length == 6 && text[..6].eq_ignore_ascii_case(b"system")
}

unsafe impl GlobalAlloc for Chosen {
    /// A block from the chosen allocator, its bytes counted.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = match chosen() {
            PROCESS_HEAP => unsafe { System.alloc(layout) },
            _ => unsafe { MiMalloc.alloc(layout) },
        };
        if !block.is_null() {
            count(signed(layout.size()));
        }
        block
    }

    /// A zeroed block from the chosen allocator, its bytes counted.
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let block = match chosen() {
            PROCESS_HEAP => unsafe { System.alloc_zeroed(layout) },
            _ => unsafe { MiMalloc.alloc_zeroed(layout) },
        };
        if !block.is_null() {
            count(signed(layout.size()));
        }
        block
    }

    /// Gives a block back to the allocator that made it, its bytes
    /// counted off.
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match chosen() {
            PROCESS_HEAP => unsafe { System.dealloc(block, layout) },
            _ => unsafe { MiMalloc.dealloc(block, layout) },
        }
        count(-signed(layout.size()));
    }

    /// A block resized by the allocator that made it, the change counted.
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let moved = match chosen() {
            PROCESS_HEAP => unsafe { System.realloc(block, layout, size) },
            _ => unsafe { MiMalloc.realloc(block, layout, size) },
        };
        if !moved.is_null() {
            count(signed(size) - signed(layout.size()));
        }
        moved
    }
}

#[cfg(test)]
mod counted_tests {
    use std::time::Duration;

    use super::{
        GIVE_BACK_DELAY, MIMALLOC_VERSION, alive, give_back, give_back_options, give_back_start,
        heap_committed, mi_version,
    };
    use ravana_sys::memory::Tier;

    /// Memory eight threads took in blocks of 4 MiB, touched and freed,
    /// goes back to Windows within 300 ms once given back, where mimalloc
    /// alone holds it for ten seconds; the options are set as asked unless
    /// a `MIMALLOC_` variable set them.
    #[test]
    fn heap_gives_back() {
        assert!(give_back_start(Tier::Small));
        let [delay, kept, on_demand] = give_back_options();
        if std::env::var_os("MIMALLOC_PURGE_DELAY").is_none() {
            assert_eq!(delay, GIVE_BACK_DELAY);
        }
        if std::env::var_os("MIMALLOC_PAGE_FULL_RETAIN").is_none() {
            assert_eq!(kept, 0);
        }
        if std::env::var_os("MIMALLOC_PAGE_COMMIT_ON_DEMAND").is_none() {
            assert_eq!(on_demand, 1);
        }
        let before = heap_committed();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    let blocks: Vec<Vec<u8>> = (0..64).map(|_| vec![1_u8; 4 << 20]).collect();
                    blocks
                        .iter()
                        .map(|block| usize::from(block[4096]))
                        .sum::<usize>()
                })
            })
            .collect();
        let touched: usize = threads
            .into_iter()
            .map(|thread| thread.join().unwrap_or(0))
            .sum();
        assert_eq!(touched, 8 * 64);
        give_back(true);
        std::thread::sleep(Duration::from_millis(300));
        let after = heap_committed();
        assert!(after <= before + (256 << 20), "{before} then {after}");
    }

    /// The mimalloc linked is the one whose statistics and options this
    /// reads, so a new version fails here before the words read go stale;
    /// a block of 64 MiB held counts in its committed bytes.
    #[test]
    fn mimalloc_is_the_version_read() {
        assert_eq!(mi_version(), MIMALLOC_VERSION);
        let block = vec![7_u8; 64 << 20];
        let committed = heap_committed();
        assert!(committed >= 64 << 20, "{committed}");
        drop(block);
    }

    /// A block of 64 MiB counts as alive while it is held and no more once
    /// it goes, within what the other tests' threads allocate meanwhile.
    #[test]
    fn blocks_alive_are_counted() {
        let before = alive();
        let block = vec![7_u8; 64 << 20];
        let held = alive();
        drop(block);
        let after = alive();
        let slack = 16 << 20;
        assert!(held + slack >= before + (64 << 20), "{before} {held}");
        assert!(after + (64 << 20) <= held + slack, "{held} {after}");
    }
}
