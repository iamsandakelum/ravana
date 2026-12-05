//! The device's removal records. With them on, the runtime keeps for each
//! list the operations the card was given and how many it finished, and
//! for a page the card faulted on the objects that held it or had just
//! let it go, so a lost device can be told by list, operation and object.
//! They are turned on before the device is made, unless `RAVANA_DRED=0`;
//! the queue, the lists and the card copies of the title's memory and
//! textures are named for them, and a failure that finds the device lost
//! reads them once into its report. Indirect executions and dispatches
//! are marked in their lists, and the report tells a stopped operation by
//! the note of the last marked one before it, found by counting the
//! markers the records keep in its list, `draw::trail`, with what the
//! clamp of the last indirect execution the card ran let run.

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_AUTO_BREADCRUMB_NODE1, D3D12_DRED_ALLOCATION_NODE1, D3D12_DRED_DEVICE_STATE,
    D3D12_DRED_DEVICE_STATE_FAULT, D3D12_DRED_DEVICE_STATE_HUNG, D3D12_DRED_DEVICE_STATE_PAGEFAULT,
    D3D12_DRED_ENABLEMENT_FORCED_ON, D3D12_DRED_PAGE_FAULT_OUTPUT1, D3D12GetDebugInterface,
    ID3D12Device, ID3D12DeviceRemovedExtendedData1, ID3D12DeviceRemovedExtendedData2,
    ID3D12DeviceRemovedExtendedDataSettings, ID3D12DeviceRemovedExtendedDataSettings1,
    ID3D12Object,
};
use windows::core::{Interface, PCWSTR};

/// Whether the records are kept: `RAVANA_DRED`, on unless 0.
static KEPT: Flag = Flag::new("RAVANA_DRED", Rule::OnUnlessZero);

/// Operations shown on each side of the one a list stopped at.
const AROUND: usize = 4;

/// What a PC list's name for the records says before its number.
pub const LIST_NAME: &str = "host list ";

/// The number the records give a marker.
const SET_MARKER: i32 = 0;

/// Lists, and objects of each kind at a faulting page, a report names at
/// most.
const MOST: usize = 8;

/// The operations the records name, by their numbers.
const OPERATIONS: [&str; 49] = [
    "SetMarker",
    "BeginEvent",
    "EndEvent",
    "DrawInstanced",
    "DrawIndexedInstanced",
    "ExecuteIndirect",
    "Dispatch",
    "CopyBufferRegion",
    "CopyTextureRegion",
    "CopyResource",
    "CopyTiles",
    "ResolveSubresource",
    "ClearRenderTargetView",
    "ClearUnorderedAccessView",
    "ClearDepthStencilView",
    "ResourceBarrier",
    "ExecuteBundle",
    "Present",
    "ResolveQueryData",
    "BeginSubmission",
    "EndSubmission",
    "DecodeFrame",
    "ProcessFrames",
    "AtomicCopyBufferUINT",
    "AtomicCopyBufferUINT64",
    "ResolveSubresourceRegion",
    "WriteBufferImmediate",
    "DecodeFrame1",
    "SetProtectedResourceSession",
    "DecodeFrame2",
    "ProcessFrames1",
    "BuildRaytracingAccelerationStructure",
    "EmitRaytracingAccelerationStructurePostbuildInfo",
    "CopyRaytracingAccelerationStructure",
    "DispatchRays",
    "InitializeMetaCommand",
    "ExecuteMetaCommand",
    "EstimateMotion",
    "ResolveMotionVectorHeap",
    "SetPipelineState1",
    "InitializeExtensionCommand",
    "ExecuteExtensionCommand",
    "DispatchMesh",
    "EncodeFrame",
    "ResolveEncoderOutputMetadata",
    "Barrier",
    "BeginCommandList",
    "DispatchGraph",
    "SetProgram",
];

/// Whether the records are kept.
pub fn kept() -> bool {
    KEPT.on()
}

/// Turns the records on for the devices made after, when they are kept:
/// every operation with its context, and the objects at faulting pages.
/// Whether they are on.
pub fn turn_on() -> bool {
    if !KEPT.on() {
        return false;
    }
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
    if unsafe { D3D12GetDebugInterface(&raw mut settings) }.is_err() {
        return false;
    }
    let Some(settings) = settings else {
        return false;
    };
    unsafe { settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
    unsafe { settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
    if let Ok(context) = settings.cast::<ID3D12DeviceRemovedExtendedDataSettings1>() {
        unsafe { context.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
    }
    true
}

/// Names `object` in the records by `text`, made only when they are
/// kept.
pub fn name(object: &ID3D12Object, text: impl FnOnce() -> String) {
    if !KEPT.on() {
        return;
    }
    let wide: Vec<u16> = text().encode_utf16().chain(std::iter::once(0)).collect();
    let _ = unsafe { object.SetName(PCWSTR(wide.as_ptr())) };
}

/// What the records of the lost `device` say, a line each: the state the
/// runtime gives it; each list the card began and did not finish, with
/// the operations around where it stopped, or the first it had not begun
/// when none stopped part way; the count of each; the page it faulted
/// on, with the objects there and those let go there just before; and
/// the last indirect execution the card clamped. Empty when the records
/// are off.
pub fn report(device: &ID3D12Device) -> Vec<String> {
    let mut lines = Vec::new();
    if !KEPT.on() {
        return lines;
    }
    if let Ok(records) = device.cast::<ID3D12DeviceRemovedExtendedData2>() {
        lines.push(format!(
            "the card {}",
            state(unsafe { records.GetDeviceState() })
        ));
    }
    let Ok(records) = device.cast::<ID3D12DeviceRemovedExtendedData1>() else {
        lines.push(String::from("the runtime keeps no removal records"));
        return lines;
    };
    match unsafe { records.GetAutoBreadcrumbsOutput1() } {
        Ok(output) => lines.extend(unsafe { lists(output.pHeadAutoBreadcrumbNode) }),
        Err(error) => lines.push(format!("no records of lists: {error}")),
    }
    if let Ok(output) = unsafe { records.GetPageFaultAllocationOutput1() } {
        lines.extend(unsafe { page(&output) });
    }
    lines.extend(crate::draw::trail::last_clamped());
    lines
}

/// What the records say of the device's `state`.
fn state(state: D3D12_DRED_DEVICE_STATE) -> &'static str {
    match state {
        D3D12_DRED_DEVICE_STATE_HUNG => {
            "stopped answering: its work ran past the time Windows allows"
        }
        D3D12_DRED_DEVICE_STATE_FAULT => "faulted",
        D3D12_DRED_DEVICE_STATE_PAGEFAULT => "faulted on a page",
        _ => "was lost for a reason the records do not give",
    }
}

/// The lines for the lists from `head` on: those the card stopped part
/// way through, or the first it had not begun when none stopped, then the
/// counts of the finished, stopped and waiting ones.
///
/// # Safety
///
/// `head` is null or starts a chain of list records, each with its
/// history of `BreadcrumbCount` operations and its contexts, all valid
/// for the call.
pub unsafe fn lists(head: *const D3D12_AUTO_BREADCRUMB_NODE1) -> Vec<String> {
    let mut lines = Vec::new();
    let mut node = head;
    let (mut finished, mut stopped, mut waiting) = (0_usize, 0_usize, 0_usize);
    let mut first_waiting = None;
    while let Some(entry) = unsafe { node.as_ref() } {
        let count = entry.BreadcrumbCount;
        let reached = unsafe { entry.pLastBreadcrumbValue.as_ref() }
            .copied()
            .unwrap_or(0);
        if reached >= count {
            finished += 1;
        } else if reached == 0 {
            waiting += 1;
            first_waiting.get_or_insert(entry);
        } else {
            stopped += 1;
            if stopped <= MOST {
                lines.push(stopped_at(entry, reached, "stopped at"));
            }
        }
        node = entry.pNext;
    }
    if stopped == 0
        && let Some(entry) = first_waiting
    {
        lines.push(stopped_at(entry, 0, "had not begun, or failed at"));
    }
    lines.push(format!(
        "lists in the records: {finished} finished, {stopped} stopped part way, {waiting} not begun"
    ));
    lines
}

/// The line for the list of `entry` at operation `reached`: its name, its
/// queue's, the operations around it with the one reached in brackets,
/// the context the records keep for it, a marked number told by its
/// note, and for a PC list the note of the last marked operation before
/// it, as the markers before it count.
fn stopped_at(entry: &D3D12_AUTO_BREADCRUMB_NODE1, reached: u32, how: &str) -> String {
    let named = text(entry.pCommandListDebugNameW).unwrap_or_else(|| String::from("a list"));
    let queue = text(entry.pCommandQueueDebugNameW).unwrap_or_else(|| String::from("a queue"));
    let count = usize::try_from(entry.BreadcrumbCount).unwrap_or(0);
    let history = if entry.pCommandHistory.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(entry.pCommandHistory, count) }
    };
    let at = usize::try_from(reached).unwrap_or(0);
    let from = at.saturating_sub(AROUND);
    let to = at.saturating_add(AROUND + 1).min(history.len());
    let shown: Vec<String> = history
        .get(from..to)
        .unwrap_or_default()
        .iter()
        .zip(from..)
        .map(|(operation, index)| {
            let name = usize::try_from(operation.0)
                .ok()
                .and_then(|number| OPERATIONS.get(number))
                .map_or_else(
                    || format!("operation {}", operation.0),
                    |name| (*name).to_owned(),
                );
            if index == at {
                format!("[{name}]")
            } else {
                name
            }
        })
        .collect();
    let context = context_of(entry, reached).map_or_else(String::new, |context| {
        format!(", within {}", crate::draw::trail::told(&context))
    });
    let markers = history
        .iter()
        .take(at)
        .filter(|operation| operation.0 == SET_MARKER)
        .count();
    let marked = named
        .strip_prefix(LIST_NAME)
        .and_then(|number| number.parse::<u64>().ok())
        .and_then(|list| crate::draw::trail::told_marker(list, markers))
        .map_or_else(String::new, |told| {
            format!("; the last marked operation before it: {told}")
        });
    format!(
        "{named} on {queue} {how} operation {reached} of {count}: {}{context}{marked}",
        shown.join(", ")
    )
}

/// The context the records keep for the list of `entry` at or before
/// operation `reached`: the text of the last marker or event there.
fn context_of(entry: &D3D12_AUTO_BREADCRUMB_NODE1, reached: u32) -> Option<String> {
    if entry.pBreadcrumbContexts.is_null() {
        return None;
    }
    let count = usize::try_from(entry.BreadcrumbContextsCount).ok()?;
    let contexts = unsafe { std::slice::from_raw_parts(entry.pBreadcrumbContexts, count) };
    contexts
        .iter()
        .filter(|context| context.BreadcrumbIndex <= reached)
        .max_by_key(|context| context.BreadcrumbIndex)
        .and_then(|context| text(context.pContextString))
}

/// The lines for the page fault `output` names, none when it names none.
///
/// # Safety
///
/// The chains of object records `output` starts are each null or valid
/// for the call.
pub unsafe fn page(output: &D3D12_DRED_PAGE_FAULT_OUTPUT1) -> Vec<String> {
    let mut lines = Vec::new();
    let held = output.pHeadExistingAllocationNode;
    let gone = output.pHeadRecentFreedAllocationNode;
    if output.PageFaultVA == 0 && held.is_null() && gone.is_null() {
        return lines;
    }
    lines.push(format!(
        "the card faulted at card address {:#x}",
        output.PageFaultVA
    ));
    objects(held, "held there by", &mut lines);
    objects(gone, "let go there just before by", &mut lines);
    lines
}

/// A line for each object from `head` on, `what` saying how it stands to
/// the page, at most [`MOST`] and then the count of the rest.
fn objects(head: *const D3D12_DRED_ALLOCATION_NODE1, what: &str, lines: &mut Vec<String>) {
    let mut node = head;
    let mut seen = 0_usize;
    while let Some(entry) = unsafe { node.as_ref() } {
        seen += 1;
        if seen <= MOST {
            let name = text(entry.ObjectNameW).unwrap_or_else(|| String::from("an unnamed object"));
            lines.push(format!("{what} {name} ({})", kind(entry.AllocationType.0)));
        }
        node = entry.pNext;
    }
    if seen > MOST {
        lines.push(format!("{what} {} more", seen - MOST));
    }
}

/// The kind of object an allocation record's `number` names.
fn kind(number: i32) -> String {
    let name = match number {
        19 => "a queue",
        20 => "a list allocator",
        21 => "a pipeline",
        22 => "a list",
        23 => "a fence",
        24 => "a descriptor heap",
        25 => "a heap",
        27 => "a query heap",
        28 => "a command signature",
        29 => "a pipeline library",
        34 => "a resource",
        42 => "a state object",
        _ => return format!("an object of kind {number}"),
    };
    name.to_owned()
}

/// The text of the wide string at `name`; none when it is null or empty.
fn text(name: PCWSTR) -> Option<String> {
    if name.is_null() {
        return None;
    }
    unsafe { name.to_string() }
        .ok()
        .filter(|text| !text.is_empty())
}
