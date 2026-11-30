//! What the PC's graphics device says when it is lost. A fence the driver
//! completes to its highest value on removal wakes a thread that logs the
//! reason; with `RAVANA_DRED` set before the device is made, it also logs
//! the device's own record of the work in flight and of the page the card
//! faulted on.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_DRED_ALLOCATION_NODE, D3D12_DRED_ENABLEMENT_FORCED_ON, D3D12_FENCE_FLAG_NONE,
    D3D12GetDebugInterface, ID3D12Device, ID3D12DeviceRemovedExtendedData,
    ID3D12DeviceRemovedExtendedDataSettings, ID3D12Fence,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, PCSTR};

/// Turns the device's removal records on when `RAVANA_DRED` is set. Call
/// before the device is made.
pub(crate) fn enable_records() {
    if std::env::var_os("RAVANA_DRED").is_none() {
        return;
    }
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
    if unsafe { D3D12GetDebugInterface(&raw mut settings) }.is_err() {
        return;
    }
    let Some(settings) = settings else {
        return;
    };
    unsafe { settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
    unsafe { settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
    tracing::info!(target: "d3d12", "the graphics device keeps removal records");
}

/// Starts the thread that logs why the device was lost, when it is.
pub(crate) fn watch() {
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana removal"))
        .spawn(wait);
    if let Err(error) = spawned {
        tracing::warn!(target: "d3d12", %error, "no thread to report a lost graphics device");
    }
}

/// Waits for the device's removal, then reports it.
fn wait() {
    let Some(host) = crate::host::host() else {
        return;
    };
    let device = host.device();
    let Ok(fence) = (unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }) else {
        return;
    };
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    if unsafe { fence.SetEventOnCompletion(u64::MAX, event) }.is_err() {
        return;
    }
    unsafe { WaitForSingleObject(event, INFINITE) };
    report(device);
}

/// Logs why `device` was lost, and its removal records when it kept them.
fn report(device: &ID3D12Device) {
    let reason = unsafe { device.GetDeviceRemovedReason() }
        .err()
        .map_or(0, |error| error.code().0);
    tracing::error!(
        target: "d3d12",
        reason = format_args!("{reason:#010x}"),
        memory = crate::pressure::figures(),
        "the graphics device was lost"
    );
    let Ok(records) = device.cast::<ID3D12DeviceRemovedExtendedData>() else {
        return;
    };
    if let Ok(output) = unsafe { records.GetAutoBreadcrumbsOutput() } {
        let mut node = output.pHeadAutoBreadcrumbNode;
        while let Some(current) = unsafe { node.as_ref() } {
            let done = unsafe { current.pLastBreadcrumbValue.as_ref() }
                .copied()
                .unwrap_or(0);
            if done < current.BreadcrumbCount {
                let at = current.pCommandHistory.wrapping_add(done as usize);
                let next = unsafe { at.as_ref() }.map_or(-1, |operation| operation.0);
                tracing::error!(
                    target: "d3d12",
                    queue = text(PCSTR(current.pCommandQueueDebugNameA)),
                    list = text(PCSTR(current.pCommandListDebugNameA)),
                    done,
                    of = current.BreadcrumbCount,
                    next,
                    "work in flight when the device was lost"
                );
            }
            node = current.pNext;
        }
    }
    if let Ok(fault) = unsafe { records.GetPageFaultAllocationOutput() } {
        tracing::error!(
            target: "d3d12",
            address = format_args!("{:#x}", fault.PageFaultVA),
            existing = names(fault.pHeadExistingAllocationNode),
            freed = names(fault.pHeadRecentFreedAllocationNode),
            "the card faulted on a page"
        );
    }
}

/// The names of the allocations in the list starting at `node`.
fn names(mut node: *const D3D12_DRED_ALLOCATION_NODE) -> String {
    let mut found = Vec::new();
    while let Some(current) = unsafe { node.as_ref() } {
        found.push(format!(
            "{} (type {})",
            text(PCSTR(current.ObjectNameA)),
            current.AllocationType.0
        ));
        node = current.pNext;
    }
    found.join(", ")
}

/// The text of C string `string`, or "?" when there is none.
fn text(string: PCSTR) -> String {
    if string.is_null() {
        return String::from("?");
    }
    unsafe { string.to_string() }.unwrap_or_else(|_| String::from("?"))
}
