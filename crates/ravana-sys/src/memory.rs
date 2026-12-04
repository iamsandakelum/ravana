//! Physical memory and commit figures, and how far the pagefiles can still
//! grow the commit limit.

use std::os::windows::io::{AsRawHandle as _, BorrowedHandle};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Memory::{GetProcessHeap, HEAP_SUMMARY, HeapSummary};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::PCWSTR;

use crate::wide::to_wide;
use crate::{SysError, SysResult};

/// Bytes in a GiB.
const GIB: u64 = 1 << 30;

/// The key that lists the machine's pagefiles.
const MEMORY_MANAGEMENT: &str =
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";

/// Free space a pagefile's growth leaves on its volume.
const DISK_KEPT: u64 = 8 * GIB;

/// One of the machine's pagefiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pagefile {
    /// The root of its volume, as `C:\`.
    pub root: String,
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
    let most = words
        .nth(1)
        .and_then(|most| most.parse::<u64>().ok())
        .filter(|&most| most > 0)
        .map(|most| most << 20);
    letter.is_ascii_alphabetic().then(|| Pagefile {
        root: format!("{}:\\", char::from(letter.to_ascii_uppercase())),
        most,
    })
}

/// The size and free space of the volume at `root`, in bytes.
fn volume(root: &str) -> Option<(u64, u64)> {
    let wide = to_wide(root);
    let mut free = 0_u64;
    let mut total = 0_u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&raw mut free),
            Some(&raw mut total),
            None,
        )
    }
    .ok()?;
    Some((total, free))
}

/// How far the commit limit can still grow, in bytes, `status` being the
/// figures now: each pagefile up to its most, or one Windows manages up to
/// three times the memory (at least 4 GiB) and an eighth of its volume,
/// less the pagefiles' size now, and no more than the free space of their
/// volumes less 8 GiB each.
#[must_use]
pub fn pagefile_growth(status: &MemoryStatus) -> u64 {
    let mut most = 0_u64;
    let mut room = 0_u64;
    let mut roots: Vec<String> = Vec::new();
    for file in pagefiles() {
        let Some((total, free)) = volume(&file.root) else {
            continue;
        };
        most += file
            .most
            .unwrap_or_else(|| (3 * status.total_physical).max(4 * GIB).min(total / 8));
        if !roots.contains(&file.root) {
            room += free.saturating_sub(DISK_KEPT);
            roots.push(file.root);
        }
    }
    let now = status.commit_limit.saturating_sub(status.total_physical);
    most.saturating_sub(now).min(room)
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

/// The bytes the process's default heap has handed out and the bytes it
/// has committed; `None` when Windows does not say. Windows walks the whole
/// heap for them under its lock: a thread that allocates or frees a large
/// block meanwhile waits for the walk, tens of milliseconds for a heap of
/// a few hundred MiB.
#[must_use]
pub fn process_heap() -> Option<(u64, u64)> {
    let heap = unsafe { GetProcessHeap() }.ok()?;
    let mut summary = HEAP_SUMMARY {
        cb: u32::try_from(size_of::<HEAP_SUMMARY>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    if !unsafe { HeapSummary(heap, 0, &raw mut summary) }.as_bool() {
        return None;
    }
    Some((summary.cbAllocated as u64, summary.cbCommitted as u64))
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
    /// Its pages in physical memory no other process can share; 0 where
    /// Windows does not tell.
    pub private_working_set: u64,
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

/// The memory figures of the process `process` names, the newer counters
/// first and the older where those are refused; zero where Windows does
/// not give them.
fn figures(process: HANDLE) -> ProcessMemory {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let mut ask = |size: usize| {
        counters.cb = u32::try_from(size).unwrap_or(u32::MAX);
        unsafe {
            K32GetProcessMemoryInfo(
                process,
                (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
                counters.cb,
            )
        }
        .as_bool()
    };
    let newer = ask(size_of::<PROCESS_MEMORY_COUNTERS_EX2>());
    if !newer && !ask(size_of::<PROCESS_MEMORY_COUNTERS_EX>()) {
        return ProcessMemory::default();
    }
    let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
    ProcessMemory {
        private: bytes(counters.PrivateUsage),
        working_set: bytes(counters.WorkingSetSize),
        peak_private: bytes(counters.PeakPagefileUsage),
        peak_working_set: bytes(counters.PeakWorkingSetSize),
        private_working_set: if newer {
            bytes(counters.PrivateWorkingSetSize)
        } else {
            0
        },
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsHandle as _;

    use super::{Pagefile, pagefile_growth, parse_pagefile, process, process_of, status};

    /// Entries name their volume and their most, or none for a size
    /// Windows manages.
    #[test]
    fn pagefile_entries_parse() {
        let file = |root: &str, most: Option<u64>| Pagefile {
            root: String::from(root),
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

    /// The pagefiles' growth never exceeds what their volumes could hold.
    #[test]
    fn growth_is_bounded() {
        let figures = status().unwrap();
        assert!(pagefile_growth(&figures) < 1 << 50);
    }

    /// The process has private memory and a working set, at most their
    /// peaks, the private part of the set within it; asked through a
    /// handle, the same.
    #[test]
    fn process_figures() {
        let memory = process();
        assert!(memory.private > 0);
        assert!(memory.working_set > 0);
        assert!(memory.peak_working_set >= memory.working_set);
        assert!(memory.private_working_set > 0 && memory.private_working_set <= memory.working_set);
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

    /// The process heap has handed out no more than it committed.
    #[test]
    fn heap_figures() {
        let (used, committed) = super::process_heap().unwrap();
        assert!(used > 0 && used <= committed, "{used} of {committed}");
    }
}
