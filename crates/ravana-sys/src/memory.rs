//! Physical memory and commit figures, the machine's pagefiles and the
//! room on their drives, and the memory tier the rules that hold memory back follow: decided once from
//! the PC's physical memory, `RAVANA_SMALL_RAM` and
//! `RAVANA_RESIDENCY_LIMITED`, with the defaults each tier sets in one
//! table.

use std::os::windows::io::{AsRawHandle as _, BorrowedHandle};
use std::sync::OnceLock;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::{SysError, SysResult};

/// The key that lists the machine's pagefiles.
const MEMORY_MANAGEMENT: &str =
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";

/// `1` or `0` forces the rules of a PC with 16 GiB of memory or less on or
/// off.
const SMALL_RAM: &str = "RAVANA_SMALL_RAM";

/// `1` or `0` forces the rules of a PC with 32 GiB of memory or less on or
/// off.
const RESIDENCY_LIMITED: &str = "RAVANA_RESIDENCY_LIMITED";

/// The most physical memory a PC of [`Tier::Small`] has: 16 GiB, which a
/// 16 GB PC reports as 15.6 to 15.9.
const SMALL_MOST: u64 = 16 << 30;

/// The most physical memory a PC of [`Tier::Limited`] has.
const LIMITED_MOST: u64 = 32 << 30;

/// How much memory the PC has, as the rules that hold memory back read
/// it; each tier past [`Tier::Large`] keeps the rules of those before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// More than 32 GiB of physical memory.
    Large,
    /// 32 GiB or less.
    Limited,
    /// 16 GiB or less.
    Small,
}

impl Tier {
    /// Every tier, the largest PC first.
    pub const ALL: [Self; 3] = [Self::Large, Self::Limited, Self::Small];

    /// Whether the PC has 32 GiB of memory or less, or is held to it.
    pub const fn limited(self) -> bool {
        !matches!(self, Self::Large)
    }

    /// Whether the PC has 16 GiB of memory or less, or is held to it.
    pub const fn small(self) -> bool {
        matches!(self, Self::Small)
    }

    /// The tier's word in the log.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Large => "large",
            Self::Limited => "limited",
            Self::Small => "small",
        }
    }
}

/// The tier of a PC with `total` bytes of physical memory, 0 where
/// unknown, `small` and `limited` the texts of `RAVANA_SMALL_RAM` and
/// `RAVANA_RESIDENCY_LIMITED`: [`Tier::Small`] when the first is `1`, or
/// unless it is `0` with 16 GiB or less; else [`Tier::Limited`] when the
/// second is `1`, or unless it is `0` with 32 GiB or less; else
/// [`Tier::Large`].
pub fn decide(total: u64, small: Option<&str>, limited: Option<&str>) -> Tier {
    let within = |most: u64| total > 0 && total <= most;
    let forced = |text: Option<&str>, most: u64| match text {
        Some("1") => true,
        Some("0") => false,
        _ => within(most),
    };
    if forced(small, SMALL_MOST) {
        Tier::Small
    } else if forced(limited, LIMITED_MOST) {
        Tier::Limited
    } else {
        Tier::Large
    }
}

/// The PC's memory tier as decided, with what decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decided {
    /// The tier.
    pub tier: Tier,
    /// The PC's physical memory in bytes, 0 where unknown.
    pub total: u64,
    /// Whether a switch gave a tier other than the PC's size does.
    pub forced: bool,
}

/// The PC's memory tier, decided at the first ask from its physical memory
/// and the two switches, and kept for the run.
pub fn decided() -> Decided {
    static DECIDED: OnceLock<Decided> = OnceLock::new();
    *DECIDED.get_or_init(|| {
        let total = status().map_or(0, |status| status.total_physical);
        let small = std::env::var(SMALL_RAM).ok();
        let limited = std::env::var(RESIDENCY_LIMITED).ok();
        let tier = decide(total, small.as_deref(), limited.as_deref());
        Decided {
            tier,
            total,
            forced: tier != decide(total, None, None),
        }
    })
}

/// The PC's memory tier, [`decided`].
pub fn tier() -> Tier {
    decided().tier
}

/// A share of the logical processors, held between two counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    /// The parts taken.
    pub taken: usize,
    /// The parts the processors are cut in.
    pub out_of: usize,
    /// The fewest.
    pub least: usize,
    /// The most.
    pub most: usize,
}

impl Share {
    /// The share of `logical` processors, held between its counts.
    pub const fn of(self, logical: usize) -> usize {
        let share = logical * self.taken / self.out_of;
        if share < self.least {
            self.least
        } else if share > self.most {
            self.most
        } else {
            share
        }
    }
}

/// The defaults a memory tier sets; a switch set by hand wins over each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tiered {
    /// The general pipeline workers.
    pub workers: Share,
    /// The most pipeline workers in all while the title is held for
    /// pipelines; none past three quarters of the processors.
    pub hold_most: Option<usize>,
    /// The most mebibytes texture uploads stage in a window, past the
    /// card's own; none without such a cap.
    pub stage_most_mib: Option<u64>,
    /// The mebibytes of the pool exact copies' buffers come from.
    pub exact_pool_mib: u64,
    /// The free small pages each thread of Ravana's heap keeps of each
    /// size; none for mimalloc's own two.
    pub heap_pages_kept: Option<i32>,
    /// Whether the pipeline library is saved only while the title is held
    /// for pipelines and at the run's end.
    pub library_saves_held: bool,
    /// The mebibytes of serialized ray tracing structures kept in memory.
    pub rt_cache_mib: u64,
    /// The mebibytes of snapshot buffers kept for the next snapshots, and
    /// whether the sweep drains them while the PC is short of memory.
    pub snapshots_kept: (u64, bool),
    /// The lists the pool's trim keeps whatever it finds, and its window
    /// in milliseconds.
    pub list_trim: (usize, u64),
    /// The chunks of the threads applying the game's lists kept for use
    /// again.
    pub thin_spare_chunks: usize,
    /// The most DirectStorage workers while they yield to the game.
    pub dstorage_workers: usize,
    /// The mebibytes streamed memory may take past the game's pool budget.
    pub stream_headroom_mib: u64,
    /// The mebibytes of a kept heap of the PC's memory buffers are cut
    /// from, and the empty heaps each such table keeps.
    pub pc_heaps: (u64, usize),
    /// The mebibytes of send memory kept for later sends, and whether
    /// upload arenas idle ten seconds go, two kept.
    pub upload_spare: (u64, bool),
    /// Whether the pages loaded textures were placed in are given up in
    /// their maps' card chunks too, where they lie, not only in the
    /// processor ones.
    pub loaded_card_pages: bool,
    /// The mebibytes of free physical memory under which pipelines are
    /// built one at a time; none on a PC with room to page in.
    pub compile_ram_floor_mib: u64,
}

impl Tiered {
    /// The defaults of `tier`.
    pub const fn of(tier: Tier) -> Self {
        match tier {
            Tier::Large => Self {
                workers: Share {
                    taken: 2,
                    out_of: 3,
                    least: 2,
                    most: 16,
                },
                hold_most: None,
                stage_most_mib: None,
                exact_pool_mib: 320,
                heap_pages_kept: None,
                library_saves_held: false,
                rt_cache_mib: 512,
                snapshots_kept: (512, false),
                list_trim: (32, 10_000),
                thin_spare_chunks: 256,
                dstorage_workers: 12,
                stream_headroom_mib: 1024,
                pc_heaps: (128, 1),
                upload_spare: (768, false),
                loaded_card_pages: false,
                compile_ram_floor_mib: 0,
            },
            Tier::Limited => Self {
                workers: Share {
                    taken: 3,
                    out_of: 4,
                    least: 2,
                    most: 8,
                },
                hold_most: None,
                stage_most_mib: Some(128),
                exact_pool_mib: 256,
                heap_pages_kept: None,
                library_saves_held: false,
                rt_cache_mib: 512,
                snapshots_kept: (512, false),
                list_trim: (32, 10_000),
                thin_spare_chunks: 256,
                dstorage_workers: 12,
                stream_headroom_mib: 1024,
                pc_heaps: (128, 1),
                upload_spare: (768, false),
                loaded_card_pages: false,
                compile_ram_floor_mib: 0,
            },
            Tier::Small => Self {
                workers: Share {
                    taken: 3,
                    out_of: 4,
                    least: 2,
                    most: 4,
                },
                hold_most: Some(6),
                stage_most_mib: Some(128),
                exact_pool_mib: 64,
                heap_pages_kept: Some(0),
                library_saves_held: true,
                rt_cache_mib: 128,
                snapshots_kept: (64, true),
                list_trim: (16, 5_000),
                thin_spare_chunks: 64,
                dstorage_workers: 6,
                stream_headroom_mib: 0,
                pc_heaps: (32, 0),
                upload_spare: (128, true),
                loaded_card_pages: true,
                compile_ram_floor_mib: 1536,
            },
        }
    }
}

/// The defaults of the PC's own tier.
pub fn tiered() -> Tiered {
    Tiered::of(tier())
}

/// One of the machine's pagefiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pagefile {
    /// The root of its volume, as `C:\`.
    pub root: String,
    /// The size it starts at in bytes, when set by hand; `None` when
    /// Windows manages its size.
    pub initial: Option<u64>,
    /// The most it may grow to in bytes, when set by hand; `None` when
    /// Windows manages its size.
    pub most: Option<u64>,
}

/// The machine's pagefiles as the registry lists them; empty when the list
/// cannot be read.
#[must_use]
pub fn pagefiles() -> Vec<Pagefile> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| String::from("C:"));
    crate::registry::read_strings(MEMORY_MANAGEMENT, "PagingFiles")
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| parse_pagefile(entry, &drive))
        .collect()
}

/// The bytes free to this user on the volume whose root is `root`, as
/// `C:\`; none where Windows refuses, or under the compatibility layer
/// where it leaves the call unimplemented.
pub fn volume_free(root: &str) -> Option<u64> {
    if !crate::layer::callable("GetDiskFreeSpaceExW") {
        return None;
    }
    let mut free = 0_u64;
    let root = windows::core::HSTRING::from(root);
    unsafe { GetDiskFreeSpaceExW(&root, Some(&raw mut free), None, None) }
        .ok()
        .map(|()| free)
}

/// One `PagingFiles` entry, `<path> [<initial MB> <most MB>]`: no most or
/// a most of 0 means Windows manages its size, and the drive `?:` is
/// `system_drive`'s.
fn parse_pagefile(entry: &str, system_drive: &str) -> Option<Pagefile> {
    let mut words = entry.split_whitespace();
    let letter = match words.next()?.as_bytes() {
        [b'?', b':', ..] => *system_drive.as_bytes().first()?,
        [letter, b':', ..] => *letter,
        _ => return None,
    };
    let mut size = || {
        words
            .next()
            .and_then(|size| size.parse::<u64>().ok())
            .filter(|&size| size > 0)
            .map(|size| size << 20)
    };
    let initial = size();
    let most = size();
    letter.is_ascii_alphabetic().then(|| Pagefile {
        root: format!("{}:\\", char::from(letter.to_ascii_uppercase())),
        initial: most.and(initial),
        most,
    })
}

/// The machine's memory figures, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStatus {
    /// Installed physical memory visible to Windows.
    pub total_physical: u64,
    /// Physical memory available right now.
    pub available_physical: u64,
    /// The commit limit: physical memory plus page files.
    pub commit_limit: u64,
    /// Commit still available below the limit.
    pub commit_available: u64,
}

/// The current memory figures.
///
/// # Errors
///
/// Returns an error when Windows refuses the request.
pub fn status() -> SysResult<MemoryStatus> {
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&raw mut status) }
        .map_err(|source| SysError::new("GlobalMemoryStatusEx", source))?;
    Ok(MemoryStatus {
        total_physical: status.ullTotalPhys,
        available_physical: status.ullAvailPhys,
        commit_limit: status.ullTotalPageFile,
        commit_available: status.ullAvailPageFile,
    })
}

/// A process's memory, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProcessMemory {
    /// Memory committed to it alone.
    pub private: u64,
    /// Its pages in physical memory.
    pub working_set: u64,
    /// The most memory committed to it alone so far.
    pub peak_private: u64,
    /// The most of its pages in physical memory so far.
    pub peak_working_set: u64,
    /// Its page faults so far, those met in memory and those read from
    /// disk alike.
    pub page_faults: u64,
}

/// This process's memory figures; zero where Windows does not give them.
pub fn process() -> ProcessMemory {
    figures(unsafe { GetCurrentProcess() })
}

/// The memory figures of `process`, a handle with the right to query it;
/// zero where Windows does not give them.
pub fn process_of(process: BorrowedHandle<'_>) -> ProcessMemory {
    figures(HANDLE(process.as_raw_handle()))
}

/// The memory figures of the process `process` names, from the counters
/// Windows keeps as it goes; zero where it does not give them. The private
/// part of the working set is never asked for: Windows works it out by
/// walking the whole working set under its lock, which held up the
/// process's write watch and page faults for up to a second while the
/// working set was some 16 GiB.
fn figures(process: HANDLE) -> ProcessMemory {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    let asked = unsafe {
        K32GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    if !asked.as_bool() {
        return ProcessMemory::default();
    }
    let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
    ProcessMemory {
        private: bytes(counters.PrivateUsage),
        working_set: bytes(counters.WorkingSetSize),
        peak_private: bytes(counters.PeakPagefileUsage),
        peak_working_set: bytes(counters.PeakWorkingSetSize),
        page_faults: u64::from(counters.PageFaultCount),
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsHandle as _;

    use super::{
        Pagefile, Share, Tier, Tiered, decide, parse_pagefile, process, process_of, status,
    };

    /// The defaults of every tier, the largest PC first: adding a rule
    /// that follows the tier adds its row here, and a rule that ignores
    /// it fails.
    #[test]
    fn tiers() {
        let share = |taken, out_of, least, most| Share {
            taken,
            out_of,
            least,
            most,
        };
        let table = [
            (
                Tier::Large,
                Tiered {
                    workers: share(2, 3, 2, 16),
                    hold_most: None,
                    stage_most_mib: None,
                    exact_pool_mib: 320,
                    heap_pages_kept: None,
                    library_saves_held: false,
                    rt_cache_mib: 512,
                    snapshots_kept: (512, false),
                    list_trim: (32, 10_000),
                    thin_spare_chunks: 256,
                    dstorage_workers: 12,
                    stream_headroom_mib: 1024,
                    pc_heaps: (128, 1),
                    upload_spare: (768, false),
                    loaded_card_pages: false,
                    compile_ram_floor_mib: 0,
                },
            ),
            (
                Tier::Limited,
                Tiered {
                    workers: share(3, 4, 2, 8),
                    hold_most: None,
                    stage_most_mib: Some(128),
                    exact_pool_mib: 256,
                    heap_pages_kept: None,
                    library_saves_held: false,
                    rt_cache_mib: 512,
                    snapshots_kept: (512, false),
                    list_trim: (32, 10_000),
                    thin_spare_chunks: 256,
                    dstorage_workers: 12,
                    stream_headroom_mib: 1024,
                    pc_heaps: (128, 1),
                    upload_spare: (768, false),
                    loaded_card_pages: false,
                    compile_ram_floor_mib: 0,
                },
            ),
            (
                Tier::Small,
                Tiered {
                    workers: share(3, 4, 2, 4),
                    hold_most: Some(6),
                    stage_most_mib: Some(128),
                    exact_pool_mib: 64,
                    heap_pages_kept: Some(0),
                    library_saves_held: true,
                    rt_cache_mib: 128,
                    snapshots_kept: (64, true),
                    list_trim: (16, 5_000),
                    thin_spare_chunks: 64,
                    dstorage_workers: 6,
                    stream_headroom_mib: 0,
                    pc_heaps: (32, 0),
                    upload_spare: (128, true),
                    loaded_card_pages: true,
                    compile_ram_floor_mib: 1536,
                },
            ),
        ];
        assert_eq!(table.map(|(tier, _)| tier), Tier::ALL);
        for (tier, defaults) in table {
            assert_eq!(Tiered::of(tier), defaults, "{tier:?}");
        }
    }

    /// A PC's size picks its tier unless a switch forces one: `1` for
    /// small wins over everything, `0` for small leaves the limited rules
    /// to the PC's size or their own switch, and an unknown size is large.
    #[test]
    fn switches_win_over_the_pcs_size() {
        let gib = |count: u64| count << 30;
        let pc = |total: u64| decide(total, None, None);
        assert_eq!(pc(gib(64)), Tier::Large);
        assert_eq!(pc(gib(32)), Tier::Limited);
        assert_eq!(pc(gib(24)), Tier::Limited);
        assert_eq!(pc(gib(16)), Tier::Small);
        assert_eq!(pc(gib(15) + gib(1) * 3 / 4), Tier::Small);
        assert_eq!(pc(0), Tier::Large);
        assert_eq!(decide(gib(64), Some("1"), None), Tier::Small);
        assert_eq!(decide(gib(64), Some("1"), Some("0")), Tier::Small);
        assert_eq!(decide(gib(15), Some("0"), None), Tier::Limited);
        assert_eq!(decide(gib(15), Some("0"), Some("0")), Tier::Large);
        assert_eq!(decide(gib(32), Some("0"), None), Tier::Limited);
        assert_eq!(decide(gib(32), None, Some("0")), Tier::Large);
        assert_eq!(decide(gib(64), None, Some("1")), Tier::Limited);
        assert_eq!(decide(gib(64), Some("yes"), None), Tier::Large);
        assert_eq!(decide(gib(16), Some(""), None), Tier::Small);
        assert!(Tier::Small.limited() && Tier::Small.small());
        assert!(Tier::Limited.limited() && !Tier::Limited.small());
        assert!(!Tier::Large.limited() && !Tier::Large.small());
    }

    /// A share of the processors is held between its counts.
    #[test]
    fn shares_of_the_processors() {
        let share = Share {
            taken: 3,
            out_of: 4,
            least: 2,
            most: 8,
        };
        assert_eq!(share.of(1), 2);
        assert_eq!(share.of(8), 6);
        assert_eq!(share.of(32), 8);
    }

    /// Entries name their volume and their most, or none for a size
    /// Windows manages.
    #[test]
    fn pagefile_entries_parse() {
        let file = |root: &str, most: Option<u64>| Pagefile {
            root: String::from(root),
            initial: most.map(|_| 16384 << 20),
            most,
        };
        assert_eq!(
            parse_pagefile(r"?:\pagefile.sys", "C:"),
            Some(file(r"C:\", None))
        );
        assert_eq!(
            parse_pagefile(r"d:\pagefile.sys 0 0", "C:"),
            Some(file(r"D:\", None))
        );
        assert_eq!(
            parse_pagefile(r"C:\pagefile.sys 16384 49152", "C:"),
            Some(file(r"C:\", Some(49152 << 20)))
        );
        assert_eq!(
            parse_pagefile(r"e:\pagefile.sys 4096", "C:"),
            Some(file(r"E:\", None))
        );
        assert_eq!(parse_pagefile("", "C:"), None);
        assert_eq!(parse_pagefile("pagefile.sys", "C:"), None);
        assert_eq!(parse_pagefile(r"1:\pagefile.sys", "C:"), None);
    }

    /// The system drive has room free, and a volume that is not there has
    /// none known.
    #[test]
    fn volumes_tell_their_room() {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| String::from("C:"));
        let free = super::volume_free(&format!("{drive}\\"));
        assert!(free.is_some_and(|free| free > 0), "{free:?}");
        assert_eq!(super::volume_free("no such volume"), None);
    }

    /// The process has private memory, a working set at most its peak and
    /// page faults; asked through a handle, the same.
    #[test]
    fn process_figures() {
        let memory = process();
        assert!(memory.private > 0);
        assert!(memory.working_set > 0);
        assert!(memory.peak_working_set >= memory.working_set);
        assert!(memory.page_faults > 0);
        let child = std::process::Command::new("cmd.exe")
            .args(["/c", "exit"])
            .spawn()
            .unwrap();
        let other = process_of(child.as_handle());
        assert!(other.peak_private >= other.private);
        let mut child = child;
        let _ = child.wait();
    }

    /// The figures are present and ordered sensibly.
    #[test]
    fn figures_are_consistent() {
        let memory = status().unwrap();
        assert!(memory.total_physical > 0);
        assert!(memory.available_physical <= memory.total_physical);
        assert!(memory.commit_limit >= memory.total_physical);
    }
}
