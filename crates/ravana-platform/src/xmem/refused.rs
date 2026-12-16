//! A commit Windows refuses. When Windows' commit limit is reached the
//! game soon faults on the null it got, so the crash log is where the
//! player learns why: the bytes asked for, Windows' own words, the
//! system's commit against its limit, and what to do. Any other refusal is
//! a warning.

use std::fmt::Write as _;

/// `ERROR_COMMITMENT_LIMIT`.
const COMMITMENT_LIMIT: u32 = 1455;

/// What a refused commit was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commit {
    /// The game's virtual memory.
    VirtualMemory,
    /// The game's physical pages, committed through a view.
    PhysicalPages,
    /// A block of the game's general allocator.
    Block,
}

impl Commit {
    /// The words for the message.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::VirtualMemory => "virtual memory",
            Self::PhysicalPages => "physical pages",
            Self::Block => "a block of the game's allocator",
        }
    }
}

/// The Win32 error code inside `error`.
pub fn code(error: &windows::core::Error) -> u32 {
    error.code().0.cast_unsigned() & 0xFFFF
}

/// The crash log's message for `bytes` of `what` refused at the commit
/// limit with Win32 error `code`, given the system's commit in use and
/// its limit, in bytes, when they are known.
pub fn message(bytes: usize, what: Commit, code: u32, system: Option<(u64, u64)>) -> String {
    let error = std::io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX));
    let mut text = format!(
        "Committing {bytes} bytes for {} hit the commit limit: {error}.",
        what.words()
    );
    if let Some((used, limit)) = system {
        let _ = write!(
            text,
            "\nSystem commit: {} MiB of {} MiB in use.",
            used >> 20,
            limit >> 20
        );
    }
    text.push_str(
        "\nClose other applications or enlarge the Windows paging file size, then try again.",
    );
    text
}

/// The system's commit in use and its limit, in bytes, when Windows says.
fn system_commit() -> Option<(u64, u64)> {
    let status = ravana_sys::memory::status().ok()?;
    Some((
        status.commit_limit.saturating_sub(status.commit_available),
        status.commit_limit,
    ))
}

/// Reports that Windows refused to commit `bytes` of `what` with Win32
/// error `code`.
pub fn report(bytes: usize, what: Commit, code: u32) {
    if code == COMMITMENT_LIMIT {
        crate::loader::crash_note(&message(bytes, what, code, system_commit()));
    } else {
        let error = std::io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX));
        tracing::warn!(target: "xmem", bytes, what = what.words(), %error, "Windows refused a commit");
    }
}
