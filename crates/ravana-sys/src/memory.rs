//! Physical memory and commit figures.

use windows::Win32::System::Memory::{GetProcessHeap, HEAP_SUMMARY, HeapSummary};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::{SysError, SysResult};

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

/// This process's memory, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemory {
    /// Memory committed to it alone.
    pub private: u64,
    /// Its pages in physical memory.
    pub working_set: u64,
}

/// This process's memory figures; zero where Windows does not give them.
pub fn process() -> ProcessMemory {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    let process = unsafe { GetCurrentProcess() };
    let answered = unsafe {
        K32GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    if !answered.as_bool() {
        return ProcessMemory {
            private: 0,
            working_set: 0,
        };
    }
    ProcessMemory {
        private: u64::try_from(counters.PrivateUsage).unwrap_or(u64::MAX),
        working_set: u64::try_from(counters.WorkingSetSize).unwrap_or(u64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::{process, status};

    /// The process has private memory and a working set.
    #[test]
    fn process_figures() {
        let memory = process();
        assert!(memory.private > 0);
        assert!(memory.working_set > 0);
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
