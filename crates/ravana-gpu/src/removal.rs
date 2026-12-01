//! What the PC's graphics device says when it is lost. A fence the driver
//! completes to its highest value on removal wakes a thread that logs the
//! reason; with `RAVANA_DRED` set before the device is made, it also logs
//! the device's own record: whether it hung or faulted, how far every list
//! in flight had come and where each unfinished one stopped, and the page
//! the card faulted on, if it faulted on one.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_AUTO_BREADCRUMB_NODE, D3D12_AUTO_BREADCRUMB_NODE1, D3D12_AUTO_BREADCRUMB_OP,
    D3D12_AUTO_BREADCRUMB_OP_ATOMICCOPYBUFFERUINT, D3D12_AUTO_BREADCRUMB_OP_ATOMICCOPYBUFFERUINT64,
    D3D12_AUTO_BREADCRUMB_OP_BARRIER, D3D12_AUTO_BREADCRUMB_OP_BEGIN_COMMAND_LIST,
    D3D12_AUTO_BREADCRUMB_OP_BEGINEVENT,
    D3D12_AUTO_BREADCRUMB_OP_BUILDRAYTRACINGACCELERATIONSTRUCTURE,
    D3D12_AUTO_BREADCRUMB_OP_CLEARDEPTHSTENCILVIEW, D3D12_AUTO_BREADCRUMB_OP_CLEARRENDERTARGETVIEW,
    D3D12_AUTO_BREADCRUMB_OP_CLEARUNORDEREDACCESSVIEW, D3D12_AUTO_BREADCRUMB_OP_COPYBUFFERREGION,
    D3D12_AUTO_BREADCRUMB_OP_COPYRAYTRACINGACCELERATIONSTRUCTURE,
    D3D12_AUTO_BREADCRUMB_OP_COPYRESOURCE, D3D12_AUTO_BREADCRUMB_OP_COPYTEXTUREREGION,
    D3D12_AUTO_BREADCRUMB_OP_COPYTILES, D3D12_AUTO_BREADCRUMB_OP_DISPATCH,
    D3D12_AUTO_BREADCRUMB_OP_DISPATCHMESH, D3D12_AUTO_BREADCRUMB_OP_DISPATCHRAYS,
    D3D12_AUTO_BREADCRUMB_OP_DRAWINDEXEDINSTANCED, D3D12_AUTO_BREADCRUMB_OP_DRAWINSTANCED,
    D3D12_AUTO_BREADCRUMB_OP_EMITRAYTRACINGACCELERATIONSTRUCTUREPOSTBUILDINFO,
    D3D12_AUTO_BREADCRUMB_OP_ENDEVENT, D3D12_AUTO_BREADCRUMB_OP_EXECUTEINDIRECT,
    D3D12_AUTO_BREADCRUMB_OP_RESOLVEQUERYDATA, D3D12_AUTO_BREADCRUMB_OP_RESOLVESUBRESOURCE,
    D3D12_AUTO_BREADCRUMB_OP_RESOLVESUBRESOURCEREGION, D3D12_AUTO_BREADCRUMB_OP_RESOURCEBARRIER,
    D3D12_AUTO_BREADCRUMB_OP_SETMARKER, D3D12_AUTO_BREADCRUMB_OP_SETPIPELINESTATE1,
    D3D12_AUTO_BREADCRUMB_OP_WRITEBUFFERIMMEDIATE, D3D12_DRED_ALLOCATION_NODE,
    D3D12_DRED_DEVICE_STATE, D3D12_DRED_DEVICE_STATE_FAULT, D3D12_DRED_DEVICE_STATE_HUNG,
    D3D12_DRED_DEVICE_STATE_PAGEFAULT, D3D12_DRED_ENABLEMENT_FORCED_ON, D3D12_FENCE_FLAG_NONE,
    D3D12GetDebugInterface, ID3D12Device, ID3D12DeviceRemovedExtendedData,
    ID3D12DeviceRemovedExtendedData2, ID3D12DeviceRemovedExtendedDataSettings,
    ID3D12DeviceRemovedExtendedDataSettings1, ID3D12Fence, ID3D12GraphicsCommandList7,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

use windows::core::{Interface, PCSTR, PCWSTR};

/// Whether lists mark each draw and dispatch with its programs' names, so
/// that a lost device's records name the work that stopped.
static MARKING: AtomicBool = AtomicBool::new(false);

/// Whether lists mark their work for the removal records.
pub(crate) fn marking() -> bool {
    MARKING.load(Ordering::Relaxed)
}

/// The work each PC list marked since it was last opened, by its interface
/// pointer, in the order marked: what a stopped list's last marker names.
static NOTES: Mutex<Option<HashMap<usize, Vec<String>>>> = Mutex::new(None);

/// The notes, locked.
fn notes() -> MutexGuard<'static, Option<HashMap<usize, Vec<String>>>> {
    NOTES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `list` was opened: it has marked nothing yet.
pub(crate) fn opened(list: &ID3D12GraphicsCommandList7) {
    if !marking() {
        return;
    }
    let key = list.as_raw() as usize;
    notes()
        .get_or_insert_with(HashMap::new)
        .insert(key, Vec::new());
}

/// `list` marked the work `what`.
pub(crate) fn note(list: &ID3D12GraphicsCommandList7, what: String) {
    let key = list.as_raw() as usize;
    notes()
        .get_or_insert_with(HashMap::new)
        .entry(key)
        .or_default()
        .push(what);
}

/// Turns the device's removal records on when `RAVANA_DRED` is set, with
/// the markers lists put before their work. Call before the device is
/// made.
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
    if let Ok(contexts) = settings.cast::<ID3D12DeviceRemovedExtendedDataSettings1>() {
        unsafe { contexts.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
        MARKING.store(true, Ordering::Relaxed);
    }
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
    let state = device
        .cast::<ID3D12DeviceRemovedExtendedData2>()
        .ok()
        .map(|records| unsafe { records.GetDeviceState() });
    tracing::error!(
        target: "d3d12",
        reason = format_args!("{reason:#010x}"),
        state = state_name(state),
        memory = crate::pressure::figures(),
        "the graphics device was lost"
    );
    crate::ledger::lost();
    let Ok(records) = device.cast::<ID3D12DeviceRemovedExtendedData>() else {
        return;
    };
    breadcrumbs(&records);
    page_fault(&records);
}

/// What the device's own record says happened to it.
fn state_name(state: Option<D3D12_DRED_DEVICE_STATE>) -> &'static str {
    match state {
        Some(D3D12_DRED_DEVICE_STATE_HUNG) => "hung: work ran past the time the driver allows",
        Some(D3D12_DRED_DEVICE_STATE_FAULT) => "faulted",
        Some(D3D12_DRED_DEVICE_STATE_PAGEFAULT) => "faulted on a page",
        Some(_) => "not known",
        None => "not recorded",
    }
}

/// Logs how far every list the device kept breadcrumbs for had come, and
/// where each unfinished one stopped.
fn breadcrumbs(records: &ID3D12DeviceRemovedExtendedData) {
    if let Ok(named) = records.cast::<ID3D12DeviceRemovedExtendedData2>()
        && let Ok(output) = unsafe { named.GetAutoBreadcrumbsOutput1() }
    {
        let mut node = output.pHeadAutoBreadcrumbNode;
        while let Some(current) = unsafe { node.as_ref() } {
            let done = unsafe { current.pLastBreadcrumbValue.as_ref() }
                .copied()
                .unwrap_or(0);
            if done < current.BreadcrumbCount {
                stopped_marked(current, done);
            }
            node = current.pNext;
        }
    }
    let Ok(output) = (unsafe { records.GetAutoBreadcrumbsOutput() }) else {
        tracing::error!(target: "d3d12", "the device kept no breadcrumbs");
        return;
    };
    let (mut lists, mut finished) = (0_u32, 0_u32);
    let mut node = output.pHeadAutoBreadcrumbNode;
    while let Some(current) = unsafe { node.as_ref() } {
        lists += 1;
        let done = unsafe { current.pLastBreadcrumbValue.as_ref() }
            .copied()
            .unwrap_or(0);
        if done < current.BreadcrumbCount {
            stopped(current, done);
        } else {
            finished += 1;
        }
        node = current.pNext;
    }
    tracing::error!(target: "d3d12", lists, finished, "lists the device kept breadcrumbs for");
}

/// Logs where `list`, which got through `done` of its commands, stopped.
fn stopped(list: &D3D12_AUTO_BREADCRUMB_NODE, done: u32) {
    let history = if list.pCommandHistory.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(list.pCommandHistory, list.BreadcrumbCount as usize) }
    };
    let at = |index: Option<u32>| {
        index
            .and_then(|index| history.get(index as usize))
            .map_or("none", |&operation| operation_name(operation))
    };
    let work_done = history
        .iter()
        .take(done as usize)
        .filter(|&&operation| is_work(operation))
        .count();
    let stop = done as usize;
    tracing::error!(
        target: "d3d12",
        queue = text(PCSTR(list.pCommandQueueDebugNameA)),
        list = text(PCSTR(list.pCommandListDebugNameA)),
        done,
        of = list.BreadcrumbCount,
        work_done,
        last_done = at(done.checked_sub(1)),
        stopped_at = at(Some(done)),
        first = operations(history, 0..8),
        around = operations(history, stop.saturating_sub(4)..stop.saturating_add(4)),
        "a list the device did not finish"
    );
    let markers = history
        .iter()
        .take(done as usize + 1)
        .filter(|&&operation| operation == D3D12_AUTO_BREADCRUMB_OP_SETMARKER)
        .count();
    let key = list
        .pCommandList
        .as_ref()
        .map(|list| list.as_raw() as usize);
    let named = key.and_then(|key| {
        notes()
            .as_ref()?
            .get(&key)?
            .get(markers.checked_sub(1)?)
            .cloned()
    });
    if let Some(work) = named {
        tracing::error!(target: "d3d12", done, work = %work, "the work a list stopped in");
    }
}

/// Logs the marker last set before `list` stopped after `done` of its
/// commands: the work that did not finish.
fn stopped_marked(list: &D3D12_AUTO_BREADCRUMB_NODE1, done: u32) {
    if list.pBreadcrumbContexts.is_null() || list.BreadcrumbContextsCount == 0 {
        return;
    }
    let contexts = unsafe {
        std::slice::from_raw_parts(
            list.pBreadcrumbContexts,
            list.BreadcrumbContextsCount as usize,
        )
    };
    let Some(nearest) = contexts
        .iter()
        .filter(|context| context.BreadcrumbIndex <= done)
        .max_by_key(|context| context.BreadcrumbIndex)
    else {
        return;
    };
    let marked = wide(nearest.pContextString);
    tracing::error!(
        target: "d3d12",
        done,
        of = list.BreadcrumbCount,
        marked_at = nearest.BreadcrumbIndex,
        work = %marked,
        "the work a list stopped in"
    );
}

/// The text of a wide string, empty when null or unreadable.
fn wide(text: PCWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    unsafe { text.to_string() }.unwrap_or_default()
}

/// The names of the operations of `history` in `range`, in order.
fn operations(history: &[D3D12_AUTO_BREADCRUMB_OP], range: std::ops::Range<usize>) -> String {
    let end = range.end.min(history.len());
    history
        .get(range.start.min(end)..end)
        .unwrap_or_default()
        .iter()
        .map(|&operation| operation_name(operation))
        .collect::<Vec<_>>()
        .join(" > ")
}

/// Whether `operation` draws, dispatches, copies or builds.
fn is_work(operation: D3D12_AUTO_BREADCRUMB_OP) -> bool {
    matches!(
        operation,
        D3D12_AUTO_BREADCRUMB_OP_DRAWINSTANCED
            | D3D12_AUTO_BREADCRUMB_OP_DRAWINDEXEDINSTANCED
            | D3D12_AUTO_BREADCRUMB_OP_EXECUTEINDIRECT
            | D3D12_AUTO_BREADCRUMB_OP_DISPATCH
            | D3D12_AUTO_BREADCRUMB_OP_DISPATCHMESH
            | D3D12_AUTO_BREADCRUMB_OP_DISPATCHRAYS
            | D3D12_AUTO_BREADCRUMB_OP_COPYBUFFERREGION
            | D3D12_AUTO_BREADCRUMB_OP_COPYTEXTUREREGION
            | D3D12_AUTO_BREADCRUMB_OP_COPYRESOURCE
            | D3D12_AUTO_BREADCRUMB_OP_BUILDRAYTRACINGACCELERATIONSTRUCTURE
    )
}

/// A short name for `operation`.
fn operation_name(operation: D3D12_AUTO_BREADCRUMB_OP) -> &'static str {
    match operation {
        D3D12_AUTO_BREADCRUMB_OP_SETMARKER => "marker",
        D3D12_AUTO_BREADCRUMB_OP_BEGINEVENT => "event start",
        D3D12_AUTO_BREADCRUMB_OP_ENDEVENT => "event end",
        D3D12_AUTO_BREADCRUMB_OP_DRAWINSTANCED => "draw",
        D3D12_AUTO_BREADCRUMB_OP_DRAWINDEXEDINSTANCED => "indexed draw",
        D3D12_AUTO_BREADCRUMB_OP_EXECUTEINDIRECT => "indirect work",
        D3D12_AUTO_BREADCRUMB_OP_DISPATCH => "dispatch",
        D3D12_AUTO_BREADCRUMB_OP_DISPATCHMESH => "mesh dispatch",
        D3D12_AUTO_BREADCRUMB_OP_DISPATCHRAYS => "ray dispatch",
        D3D12_AUTO_BREADCRUMB_OP_COPYBUFFERREGION => "buffer copy",
        D3D12_AUTO_BREADCRUMB_OP_COPYTEXTUREREGION => "texture copy",
        D3D12_AUTO_BREADCRUMB_OP_COPYRESOURCE => "resource copy",
        D3D12_AUTO_BREADCRUMB_OP_COPYTILES => "tile copy",
        D3D12_AUTO_BREADCRUMB_OP_RESOLVESUBRESOURCE
        | D3D12_AUTO_BREADCRUMB_OP_RESOLVESUBRESOURCEREGION => "resolve",
        D3D12_AUTO_BREADCRUMB_OP_CLEARRENDERTARGETVIEW => "target clear",
        D3D12_AUTO_BREADCRUMB_OP_CLEARUNORDEREDACCESSVIEW => "unordered clear",
        D3D12_AUTO_BREADCRUMB_OP_CLEARDEPTHSTENCILVIEW => "depth clear",
        D3D12_AUTO_BREADCRUMB_OP_RESOURCEBARRIER | D3D12_AUTO_BREADCRUMB_OP_BARRIER => "barrier",
        D3D12_AUTO_BREADCRUMB_OP_RESOLVEQUERYDATA => "query resolve",
        D3D12_AUTO_BREADCRUMB_OP_WRITEBUFFERIMMEDIATE => "value write",
        D3D12_AUTO_BREADCRUMB_OP_BUILDRAYTRACINGACCELERATIONSTRUCTURE => "structure build",
        D3D12_AUTO_BREADCRUMB_OP_COPYRAYTRACINGACCELERATIONSTRUCTURE => "structure copy",
        D3D12_AUTO_BREADCRUMB_OP_EMITRAYTRACINGACCELERATIONSTRUCTUREPOSTBUILDINFO => {
            "structure sizes"
        }
        D3D12_AUTO_BREADCRUMB_OP_ATOMICCOPYBUFFERUINT
        | D3D12_AUTO_BREADCRUMB_OP_ATOMICCOPYBUFFERUINT64 => "atomic copy",
        D3D12_AUTO_BREADCRUMB_OP_SETPIPELINESTATE1 => "pipeline",
        D3D12_AUTO_BREADCRUMB_OP_BEGIN_COMMAND_LIST => "list start",
        _ => "other",
    }
}

/// Logs the page the card faulted on and the allocations around it, or
/// that it faulted on none.
fn page_fault(records: &ID3D12DeviceRemovedExtendedData) {
    let Ok(fault) = (unsafe { records.GetPageFaultAllocationOutput() }) else {
        return;
    };
    if fault.PageFaultVA == 0 {
        tracing::error!(target: "d3d12", "the card faulted on no page");
        return;
    }
    tracing::error!(
        target: "d3d12",
        address = format_args!("{:#x}", fault.PageFaultVA),
        existing = names(fault.pHeadExistingAllocationNode),
        freed = names(fault.pHeadRecentFreedAllocationNode),
        "the card faulted on a page"
    );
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
