//! The game's questions about the system. Its memory status is answered with
//! the console's budget and the game's own use, so it agrees with what
//! `XMemGetWorkingSetStatistics` says instead of describing the PC.

use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::xmem::budget;
use crate::{FALSE, TRUE};

/// Ravana's replacement for the host system function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "GlobalMemoryStatusEx" => global_memory_status_ex as *const (),
        _ => return None,
    };
    Some(function)
}

/// The game's `GlobalMemoryStatusEx`: physical memory is the title's budget
/// and what is left of it; the page file and address space figures stay
/// the host's, the page file at least as large as the budget.
///
/// # Safety
///
/// `status` is null or the game's structure with its length filled in.
unsafe extern "system" fn global_memory_status_ex(status: *mut MEMORYSTATUSEX) -> i32 {
    if status.is_null() || unsafe { GlobalMemoryStatusEx(status) }.is_err() {
        return FALSE;
    }
    let limit = u64::try_from(budget::limit()).unwrap_or(u64::MAX);
    let used = u64::try_from(budget::used()).unwrap_or(u64::MAX);
    let mut figures = unsafe { status.read_unaligned() };
    figures.ullTotalPhys = limit;
    figures.ullAvailPhys = limit.saturating_sub(used);
    figures.dwMemoryLoad =
        u32::try_from((used.saturating_mul(100) / limit.max(1)).min(100)).unwrap_or(100);
    figures.ullTotalPageFile = figures.ullTotalPageFile.max(limit);
    unsafe { status.write_unaligned(figures) };
    TRUE
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::SystemInformation::MEMORYSTATUSEX;

    use super::global_memory_status_ex;

    /// The physical figures are the console budget's.
    #[test]
    fn reports_the_title_budget() {
        let mut status = MEMORYSTATUSEX {
            dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).unwrap(),
            ..Default::default()
        };
        assert_eq!(unsafe { global_memory_status_ex(&raw mut status) }, 1);
        assert!(status.ullTotalPhys <= 27 << 29);
        assert!(status.ullAvailPhys <= status.ullTotalPhys);
    }
}
