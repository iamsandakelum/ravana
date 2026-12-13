//! The writing of the counts of a module built with `-Cprofile-generate`,
//! through the profiling runtime linked into it. The runtime adds each
//! write to what its file holds, so a write goes to the file's name with
//! `.part` added, left empty first, and then takes the file's name: the
//! file always holds one whole write, the last, even where the process
//! ends in the middle of the next.

use std::ffi::{CString, OsString, c_char, c_int};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use super::EVERY;

unsafe extern "C" {
    /// Names the file the profiling runtime writes this module's counts
    /// to.
    fn __llvm_profile_set_filename(name: *const c_char);
    /// Writes this module's counts to the named file, after what it holds:
    /// 0, or -1 when they could not be written.
    fn __llvm_profile_write_file() -> c_int;
    /// As [`__llvm_profile_write_file`], then marks the counts written, so
    /// that no later write writes, the runtime's own at the process's end
    /// among them.
    fn __llvm_profile_dump() -> c_int;
}

/// The names this module's counts go by, once started.
static NAMES: OnceLock<Names> = OnceLock::new();

/// Held through each write: true once the last is made.
static WRITES: Mutex<bool> = Mutex::new(false);

/// The names a module's counts go by.
#[derive(Debug)]
struct Names {
    /// The file holding the last whole write.
    file: PathBuf,
    /// Where each write goes first.
    part: PathBuf,
    /// [`Names::part`] as the profiling runtime takes it.
    named: CString,
}

/// Starts writing this module's counts as `module` in `folder`, once: the
/// file they go to, or none where the folder cannot be made or the
/// profiling runtime cannot take its name, an ASCII path without `%`.
pub(super) fn start(folder: &Path, module: &str) -> Option<PathBuf> {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let file = super::file_in(folder, module, std::process::id(), seconds);
        let Some(names) = names(file) else {
            return;
        };
        if let Err(error) = std::fs::create_dir_all(folder) {
            tracing::warn!(target: "system", folder = %folder.display(), %error, "this build's path counts have no folder to go to");
            return;
        }
        let names = NAMES.get_or_init(|| names);
        {
            let _writes = writes();
            unsafe { name_file(&names.named) };
        }
        let writer = std::thread::Builder::new()
            .name(String::from("ravana-pgo"))
            .spawn(every);
        tracing::info!(target: "system", file = %names.file.display(), every_s = EVERY.as_secs(), writer = writer.is_ok(), "this build is instrumented for profile-guided optimisation: it writes the counts of the paths its code runs");
    });
    NAMES.get().map(|names| names.file.clone())
}

/// The names of `file`'s counts, or none where the profiling runtime cannot
/// take its name: it opens files by their ANSI name and reads `%` as the
/// start of a pattern.
fn names(file: PathBuf) -> Option<Names> {
    let mut part = OsString::from(file.as_os_str());
    part.push(".part");
    let part = PathBuf::from(part);
    let Some(named) = part
        .to_str()
        .filter(|text| text.is_ascii() && !text.contains('%'))
        .and_then(|text| CString::new(text).ok())
    else {
        tracing::warn!(target: "system", file = %file.display(), "this build's path counts cannot go to a path that is not ASCII or holds %");
        return None;
    };
    Some(Names { file, part, named })
}

/// Writes the counts every [`EVERY`] until the last write.
fn every() {
    loop {
        std::thread::sleep(EVERY);
        if *writes() {
            return;
        }
        write(false);
    }
}

/// The writes' lock, whether or not a panicking thread held it.
fn writes() -> MutexGuard<'static, bool> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes this module's counts, for the last time when `last`: to the
/// `.part` name, left empty first, which then takes the file's name.
/// Whether they were written; nothing is written before the start or after
/// the last write.
pub(super) fn write(last: bool) -> bool {
    let Some(names) = NAMES.get() else {
        return false;
    };
    let mut ended = writes();
    if *ended {
        return false;
    }
    *ended = last;
    let _ = std::fs::remove_file(&names.part);
    let written = if last {
        unsafe { dump() }
    } else {
        unsafe { write_file() }
    };
    let kept = written && std::fs::rename(&names.part, &names.file).is_ok();
    if !kept {
        tracing::warn!(target: "system", file = %names.file.display(), last, written, "this build's path counts were not written");
    }
    kept
}

/// Names `named` as the file the profiling runtime writes this module's
/// counts to.
///
/// # Safety
///
/// No write of the counts may run meanwhile.
unsafe fn name_file(named: &'static CString) {
    unsafe { __llvm_profile_set_filename(named.as_ptr()) }
}

/// Writes this module's counts to the named file, after what it holds:
/// whether they were written.
///
/// # Safety
///
/// No other write of the counts may run meanwhile, as the profiling
/// runtime's writer keeps no lock.
unsafe fn write_file() -> bool {
    unsafe { __llvm_profile_write_file() == 0 }
}

/// As [`write_file`], the last write: no later one writes.
///
/// # Safety
///
/// As [`write_file`].
unsafe fn dump() -> bool {
    unsafe { __llvm_profile_dump() == 0 }
}
