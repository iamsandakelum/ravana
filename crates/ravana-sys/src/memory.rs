//! Physical memory and commit figures.

use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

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

#[cfg(test)]
mod tests {
    use super::status;

    /// The figures are present and ordered sensibly.
    #[test]
    fn figures_are_consistent() {
        let memory = status().unwrap();
        assert!(memory.total_physical > 0);
        assert!(memory.available_physical <= memory.total_physical);
        assert!(memory.commit_limit >= memory.total_physical);
    }
}
