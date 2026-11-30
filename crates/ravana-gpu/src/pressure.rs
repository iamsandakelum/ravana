//! The memory figures that say which budget ran out: the PC's free memory
//! and commit, this process's, and the card's use against what Windows
//! grants it, logged with every heartbeat, where memory was refused and
//! when the device is lost.

use windows::Win32::Foundation::E_OUTOFMEMORY;

/// The figures now, as log fields.
pub(crate) fn figures() -> String {
    let mut fields = Vec::new();
    if let Ok(status) = ravana_sys::memory::status() {
        fields.push(format!("free_ram_mib={}", status.available_physical >> 20));
        fields.push(format!(
            "free_commit_mib={} of {}",
            status.commit_available >> 20,
            status.commit_limit >> 20
        ));
    }
    let process = ravana_sys::memory::process();
    fields.push(format!(
        "private_mib={} working_set_mib={}",
        process.private >> 20,
        process.working_set >> 20
    ));
    if let Some([(local, local_budget), (shared, shared_budget)]) =
        crate::host::host().and_then(crate::host::Host::video_memory)
    {
        fields.push(format!(
            "card_mib={} of {} shared_mib={} of {}",
            local >> 20,
            local_budget >> 20,
            shared >> 20,
            shared_budget >> 20
        ));
    }
    fields.join("  ")
}

/// Whether `error` is the PC running out of memory.
pub(crate) fn out_of_memory(error: &windows::core::Error) -> bool {
    error.code() == E_OUTOFMEMORY
}
