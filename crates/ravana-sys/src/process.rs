//! Settings of the whole process: its priority class, whether Windows may
//! slow it down, and how fine its timers are.

use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetPriorityClass,
    SetProcessInformation,
};

use crate::{SysError, SysResult};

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
