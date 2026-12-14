//! Settings of the whole process: its priority class, whether Windows may
//! slow it down, how fine its timers are, and running it quietly on the
//! efficiency cores; caps on its working set and its commit, to hold it
//! as a PC with less memory would; groups of the processes it
//! starts, which end with it; what a process has read and written; pipes
//! handed down to the processes it starts; and a thread's static storage
//! block of an image.

use std::fs::File;
use std::os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE,
};
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};
use windows::Win32::System::Memory::{
    GetProcessWorkingSetSizeEx, QUOTA_LIMITS_HARDWS_MAX_ENABLE, QUOTA_LIMITS_HARDWS_MIN_DISABLE,
    SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentProcessId, GetProcessAffinityMask,
    GetProcessDefaultCpuSets, GetProcessId, GetProcessIoCounters, IO_COUNTERS,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, SetPriorityClass, SetProcessDefaultCpuSets, SetProcessInformation,
};

use windows::Win32::System::Environment::SetEnvironmentVariableW;
use windows::core::PCWSTR;

use crate::{SysError, SysResult};

/// Processes that end with this one: those added are ended when the group
/// is dropped or this process ends, however it ends.
#[derive(Debug)]
pub struct Group(HANDLE);

unsafe impl Send for Group {}

unsafe impl Sync for Group {}

impl Group {
    /// An empty group.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows refuses the job object.
    pub fn new() -> SysResult<Self> {
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .map_err(|source| SysError::new("CreateJobObjectW", source))?;
        let group = Self(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                group.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0),
            )
        }
        .map_err(|source| SysError::new("SetInformationJobObject", source))?;
        Ok(group)
    }

    /// Adds the process `child`.
    ///
    /// # Errors
    ///
    /// Returns an error when Windows refuses it.
    pub fn add(&self, child: &std::process::Child) -> SysResult<()> {
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }
            .map_err(|source| SysError::new("AssignProcessToJobObject", source))
    }
}

impl Drop for Group {
    /// Ends the processes added.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Holds this process's working set to `bytes` at most, a hard limit
/// Windows keeps by taking its oldest pages out as a PC with only that much
/// memory for it would; its least is kept, or lowered to half the most.
///
/// # Errors
///
/// Returns an error when Windows refuses it, or under the compatibility
/// layer, which leaves a process's memory to Linux.
pub fn cap_working_set(bytes: u64) -> SysResult<()> {
    if crate::layer::layered() {
        return Err(SysError::left_to_linux("SetProcessWorkingSetSizeEx"));
    }
    let process = unsafe { GetCurrentProcess() };
    let (mut least, mut most, mut flags) = (0_usize, 0_usize, 0_u32);
    unsafe { GetProcessWorkingSetSizeEx(process, &raw mut least, &raw mut most, &raw mut flags) }
        .ok()
        .map_err(|source| SysError::new("GetProcessWorkingSetSizeEx", source))?;
    let most = usize::try_from(bytes).unwrap_or(usize::MAX);
    unsafe {
        SetProcessWorkingSetSizeEx(
            process,
            least.min(most / 2),
            most,
            QUOTA_LIMITS_HARDWS_MAX_ENABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
        )
    }
    .map_err(|source| SysError::new("SetProcessWorkingSetSizeEx", source))
}

/// Holds this process's commit, its private memory, to `bytes` at most, in
/// a job of its own it joins, as a PC with only that much memory and page
/// file for it would: an allocation past it fails as it would there.
///
/// # Errors
///
/// Returns an error when Windows refuses the job, its limit or joining it,
/// or under the compatibility layer, which leaves a process's memory to
/// Linux.
pub fn cap_commit(bytes: u64) -> SysResult<()> {
    if crate::layer::layered() {
        return Err(SysError::left_to_linux("SetInformationJobObject"));
    }
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|source| SysError::new("CreateJobObjectW", source))?;
    let process = unsafe { GetCurrentProcess() };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    limits.ProcessMemoryLimit = usize::try_from(bytes).unwrap_or(usize::MAX);
    let set = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0),
        )
    }
    .map_err(|source| SysError::new("SetInformationJobObject", source))
    .and_then(|()| {
        unsafe { AssignProcessToJobObject(job, process) }
            .map_err(|source| SysError::new("AssignProcessToJobObject", source))
    });
    let _ = unsafe { CloseHandle(job) };
    set
}

/// Runs the process above normal priority, ahead of ordinary programs that
/// keep every core busy.
///
/// # Errors
///
/// Returns an error when Windows refuses the class.
pub fn run_above_normal() -> SysResult<()> {
    let process = unsafe { GetCurrentProcess() };
    unsafe { SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS) }
        .map_err(|source| SysError::new("SetPriorityClass", source))
}

/// Keeps Windows from coarsening the process's timers while its window is
/// hidden, and, unless `efficiency` allows it, from running the process in
/// efficiency mode.
///
/// # Errors
///
/// Returns an error when Windows refuses the setting.
pub fn keep_timers(efficiency: bool) -> SysResult<()> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetProcessInformation"));
    }
    let control = if efficiency {
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
    } else {
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: control,
        StateMask: 0,
    };
    let size = u32::try_from(size_of::<PROCESS_POWER_THROTTLING_STATE>()).unwrap_or(0);
    let process = unsafe { GetCurrentProcess() };
    unsafe {
        SetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size,
        )
    }
    .map_err(|source| SysError::new("SetProcessInformation", source))
}

/// Has Windows run the whole process for efficiency, as work that must
/// never take a core from the game: at its lowest clocks, and with its
/// threads, those others make in it among them, on the efficiency cores
/// where the processor has them.
///
/// # Errors
///
/// Returns an error when Windows refuses either setting or cannot report
/// the CPU sets.
pub fn run_quietly() -> SysResult<()> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetProcessInformation"));
    }
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    let size = u32::try_from(size_of::<PROCESS_POWER_THROTTLING_STATE>()).unwrap_or(0);
    let process = unsafe { GetCurrentProcess() };
    unsafe {
        SetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size,
        )
    }
    .map_err(|source| SysError::new("SetProcessInformation", source))?;
    let sets = crate::cpu::efficiency_sets()?;
    if sets.is_empty() {
        return Ok(());
    }
    set_default_sets(&sets)
}

/// Keeps every thread of the process that keeps to no CPU sets of its own
/// on the CPU sets `sets`, those it has already among them; on any
/// processor when `sets` is empty.
///
/// # Errors
///
/// Returns an error when Windows refuses the sets.
pub fn set_default_sets(sets: &[u32]) -> SysResult<()> {
    if crate::layer::placement_skipped() {
        return Err(SysError::left_to_linux("SetProcessDefaultCpuSets"));
    }
    let process = unsafe { GetCurrentProcess() };
    let sets = (!sets.is_empty()).then_some(sets);
    unsafe { SetProcessDefaultCpuSets(process, sets) }
        .ok()
        .map_err(|source| SysError::new("SetProcessDefaultCpuSets", source))
}

/// The CPU sets the process's threads keep to unless they keep to their
/// own; empty when they may run on any processor.
///
/// # Errors
///
/// Returns an error when Windows does not say.
pub fn default_sets() -> SysResult<Vec<u32>> {
    if crate::layer::placement_skipped() {
        return Ok(Vec::new());
    }
    let process = unsafe { GetCurrentProcess() };
    let mut needed = 0_u32;
    let none = unsafe { GetProcessDefaultCpuSets(process, None, &raw mut needed) };
    if none.as_bool() || needed == 0 {
        return Ok(Vec::new());
    }
    let mut sets = vec![0_u32; usize::try_from(needed).unwrap_or(0)];
    unsafe { GetProcessDefaultCpuSets(process, Some(&mut sets), &raw mut needed) }
        .ok()
        .map_err(|source| SysError::new("GetProcessDefaultCpuSets", source))?;
    sets.truncate(usize::try_from(needed).unwrap_or(0));
    Ok(sets)
}

/// Sets the process's environment variable `name` to `value`, for its own
/// readers and the processes it starts after.
///
/// # Errors
///
/// Returns an error when Windows refuses it.
pub fn set_variable(name: &str, value: &std::ffi::OsStr) -> SysResult<()> {
    use std::os::windows::ffi::OsStrExt as _;
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let value: Vec<u16> = value.encode_wide().chain([0]).collect();
    unsafe { SetEnvironmentVariableW(PCWSTR(name.as_ptr()), PCWSTR(value.as_ptr())) }
        .map_err(|source| SysError::new("SetEnvironmentVariableW", source))
}

/// Whether the process may run on every processor of its group, as no
/// tool started it held to some; false when Windows does not say.
pub fn affinity_is_whole() -> bool {
    let process = unsafe { GetCurrentProcess() };
    let (mut own, mut system) = (0_usize, 0_usize);
    unsafe { GetProcessAffinityMask(process, &raw mut own, &raw mut system) }.is_ok()
        && system != 0
        && own == system
}

/// Whether `process` names this process.
pub fn is_current_process(process: HANDLE) -> bool {
    let id = unsafe { GetProcessId(process) };
    id != 0 && id == unsafe { GetCurrentProcessId() }
}

/// The return addresses of the calling thread's stack, `skip` frames above
/// the caller, at most `most` of them.
pub fn return_addresses(skip: u32, most: usize) -> Vec<usize> {
    let mut frames = vec![std::ptr::null_mut(); most];
    let count = unsafe { RtlCaptureStackBackTrace(skip + 1, &mut frames, None) };
    frames
        .iter()
        .take(usize::from(count))
        .map(|frame| frame.addr())
        .collect()
}

/// Asks for timer ticks of one millisecond for the rest of the run, as the
/// console's timers have, so short sleeps end on time instead of on ticks
/// of 15.6 ms; whether Windows granted it.
pub fn fine_timers() -> bool {
    let answer = unsafe { timeBeginPeriod(1) };
    answer == 0
}

/// The file name of the module mapped at `address`, such as `game.exe`, and
/// where it begins; `None` when no module holds the address.
pub fn module_at(address: usize) -> Option<(String, usize)> {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    let mut module = HMODULE::default();
    let pointer = PCWSTR(std::ptr::with_exposed_provenance::<u16>(address));
    unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, pointer, &raw mut module) }
        .ok()?;
    let mut name = [0_u16; 1024];
    let length = unsafe { GetModuleFileNameW(Some(module), &mut name) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    let path = String::from_utf16_lossy(&name[..length]);
    let file = std::path::Path::new(&path)
        .file_name()
        .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
    Some((file, module.0.addr()))
}

/// Bytes a process has read and written through files, pipes and devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Io {
    /// Bytes read.
    pub read: u64,
    /// Bytes written.
    pub written: u64,
}

/// What `process`, a handle with the right to query it, has read and
/// written so far; `None` when Windows does not say.
pub fn io_of(process: BorrowedHandle<'_>) -> Option<Io> {
    let mut counters = IO_COUNTERS::default();
    unsafe { GetProcessIoCounters(HANDLE(process.as_raw_handle()), &raw mut counters) }.ok()?;
    Some(Io {
        read: counters.ReadTransferCount,
        written: counters.WriteTransferCount,
    })
}

/// What this process has read and written so far; `None` when Windows
/// does not say.
pub fn own_io() -> Option<Io> {
    let mut counters = IO_COUNTERS::default();
    let process = unsafe { GetCurrentProcess() };
    unsafe { GetProcessIoCounters(process, &raw mut counters) }.ok()?;
    Some(Io {
        read: counters.ReadTransferCount,
        written: counters.WriteTransferCount,
    })
}

/// A copy of `handle` that the processes started from now on inherit,
/// under the same number in them.
///
/// # Errors
///
/// Returns an error when Windows refuses the copy.
pub fn inheritable(handle: BorrowedHandle<'_>) -> SysResult<OwnedHandle> {
    let process = unsafe { GetCurrentProcess() };
    let mut copy = HANDLE::default();
    unsafe {
        DuplicateHandle(
            process,
            HANDLE(handle.as_raw_handle()),
            process,
            &raw mut copy,
            0,
            true,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .map_err(|source| SysError::new("DuplicateHandle", source))?;
    Ok(unsafe { OwnedHandle::from_raw_handle(copy.0) })
}

/// The pipe this process inherited under the number `value`, to write to;
/// `None` when it holds no pipe under that number.
pub fn inherited_pipe(value: usize) -> Option<File> {
    let raw = std::ptr::with_exposed_provenance_mut(value);
    if value == 0 || unsafe { GetFileType(HANDLE(raw)) } != FILE_TYPE_PIPE {
        return None;
    }
    Some(unsafe { File::from_raw_handle(raw) })
}

/// The calling thread's static storage block of the image whose storage
/// index is `index`: its thread's table of static storage, the thread
/// block's pointer at +0x58, at that index; 0 where the thread has none.
pub fn static_storage(index: u32) -> usize {
    let table: usize;
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) table, options(nostack, readonly, preserves_flags));
    }
    if table == 0 {
        return 0;
    }
    let mut block = [0_u8; 8];
    let at = table.saturating_add(8 * usize::try_from(index).unwrap_or(usize::MAX));
    if !crate::safe::read(at, &mut block) {
        return 0;
    }
    usize::from_le_bytes(block)
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _};

    use super::{inheritable, inherited_pipe, io_of, own_io};

    /// The child of [`caps_hold_the_process`], run only with
    /// `RAVANA_TEST_CAPS=1`, as the caps are the whole process's: with its
    /// working set held to 64 MiB, 256 MiB written leaves it at that, give
    /// or take a little; with its commit then held to 256 MiB past what it
    /// has, an allocation of 512 MiB fails and one of 64 MiB is made.
    #[test]
    fn caps_child() {
        if std::env::var("RAVANA_TEST_CAPS").as_deref() != Ok("1") {
            return;
        }
        let commit = |bytes: usize| {
            crate::vm::allocate(None, bytes, 0x3000, 0x04, crate::vm::Placement::ANYWHERE)
        };
        super::cap_working_set(64 << 20).unwrap();
        let written = commit(256 << 20).unwrap();
        assert!(crate::safe::write(written, &vec![3_u8; 256 << 20]));
        let set = crate::memory::process().working_set;
        assert!(set <= 80 << 20, "{}", set >> 20);
        unsafe { crate::vm::free(written, 0, 0x8000) }.unwrap();
        let private = crate::memory::process().private;
        super::cap_commit(private + (256 << 20)).unwrap();
        assert!(commit(512 << 20).is_err());
        let held = commit(64 << 20).unwrap();
        unsafe { crate::vm::free(held, 0, 0x8000) }.unwrap();
    }

    /// A process's commit and working set are held to their caps; run in a
    /// child of its own, ended after 60 s if it hangs. Under the
    /// compatibility layer, in the test lane on Linux, both are left to
    /// Linux and refused as not implemented.
    #[test]
    fn caps_hold_the_process() {
        if crate::layer::layered() {
            assert!(super::cap_commit(1 << 40).is_err());
            assert!(super::cap_working_set(1 << 40).is_err());
            return;
        }
        let program = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(program)
            .args(["process::tests::caps_child", "--exact", "--test-threads=1"])
            .env("RAVANA_TEST_CAPS", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let began = std::time::Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if began.elapsed() > std::time::Duration::from_secs(60) {
                let _ = child.kill();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(status.is_some_and(|status| status.success()), "{status:?}");
    }

    /// This process's reads are counted, and grow with a file read.
    #[test]
    fn counts_its_own_reads() {
        let before = own_io().unwrap();
        let mut file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let mut bytes = vec![0_u8; 4096];
        file.read_exact(&mut bytes).unwrap();
        let after = own_io().unwrap();
        assert!(after.read >= before.read + 4096);
    }

    /// The test program holds its own code, and nothing holds address 16.
    #[test]
    fn finds_modules_by_address() {
        let at = finds_modules_by_address as *const () as usize;
        let (name, base) = super::module_at(at).unwrap();
        assert!(name.to_ascii_lowercase().ends_with(".exe"), "{name}");
        assert!(base > 0 && base <= at);
        assert!(super::module_at(16).is_none());
    }

    /// Stacks name their callers, and timer settings are taken, except
    /// under the compatibility layer, which leaves them to Linux.
    #[test]
    fn stacks_and_timers() {
        let callers = super::return_addresses(0, 8);
        assert_ne!(callers.len(), 0);
        let skipped = crate::layer::placement_skipped();
        assert_eq!(super::keep_timers(true).is_ok(), !skipped);
        assert_eq!(super::keep_timers(false).is_ok(), !skipped);
    }

    /// A process's reads and writes are counted.
    #[test]
    fn counts_reads_and_writes() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "type", "Cargo.toml"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let _ = child.wait();
        let io = io_of(child.as_handle()).unwrap();
        assert!(io.read > 0);
    }

    /// A pipe's inheritable copy is found again by its number, and what is
    /// written to it comes out of the pipe; other numbers hold no pipe.
    #[test]
    fn hands_pipes_down() {
        let (mut reader, writer) = std::io::pipe().unwrap();
        let copy = inheritable(writer.as_handle()).unwrap();
        let value = copy.as_raw_handle().addr();
        let mut pipe = inherited_pipe(value).unwrap();
        std::mem::forget(copy);
        drop(writer);
        pipe.write_all(b"relayed\n").unwrap();
        drop(pipe);
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, "relayed\n");
        assert!(inherited_pipe(0).is_none());
        let file = tempfile::tempfile().unwrap();
        assert!(inherited_pipe(file.as_raw_handle().addr()).is_none());
    }
}
