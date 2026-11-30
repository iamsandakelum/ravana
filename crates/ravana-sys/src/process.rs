//! Settings of the whole process: its priority class, whether Windows may
//! slow it down, and how fine its timers are; and groups of the processes
//! it starts, which end with it.

use std::os::windows::io::AsRawHandle as _;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetPriorityClass,
    SetProcessInformation,
};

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

/// Keeps Windows from slowing the process down while its window is not the
/// one in front: no efficiency mode, with its lower clocks and slow cores,
/// and no coarser timers.
///
/// # Errors
///
/// Returns an error when Windows refuses the setting.
pub fn keep_full_speed() -> SysResult<()> {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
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

/// Asks for timer ticks of one millisecond for the rest of the run, as the
/// console's timers have, so short sleeps end on time instead of on ticks
/// of 15.6 ms; whether Windows granted it.
pub fn fine_timers() -> bool {
    let answer = unsafe { timeBeginPeriod(1) };
    answer == 0
}
