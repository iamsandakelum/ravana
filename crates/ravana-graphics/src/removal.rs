//! The device's removal records. With them on, the runtime keeps for a
//! page the card faulted on the objects that held it or had just let it
//! go, which costs next to nothing, and with `RAVANA_DRED_LEAN=0` for each
//! list the operations the card was given and how many it finished, so a
//! lost device can be told by list, operation and object; that costs a
//! record and a write on the card for every operation, and a text for
//! every marked one.
//! They are turned on before the device is made, unless `RAVANA_DRED=0`;
//! the queues, the lists and the card copies of the title's memory and
//! textures are named for them, and a failure that finds the device lost
//! reads them once into its report: every list the records hold with the
//! operations it reached, the operations around where one stopped and
//! all of that list's counted by kind, the chunk of structure work whose
//! event holds the stop with the item it stopped at, and the faulting
//! page with the objects there and the copies of title memory nearest it.
//! While the lists' operations are followed, indirect executions and
//! dispatches are marked in
//! their lists, and the report tells a stopped operation by the note of
//! the last marked one before it, found by counting the markers the
//! records keep in its list, `draw::trail`, with what the clamp of the
//! last indirect execution the card ran let run. `RAVANA_D3D12_DEBUG=1`
//! turns the debug layer on too, which checks every call at a great cost
//! of speed: what it refuses goes into the log after each submission, and
//! the first error into the report, so a device the runtime removed over
//! a call it refused, which the records cannot tell, names the call. With
//! `2` the layer checks the card's work as it runs too, its GPU-based
//! validation, at a far greater cost. With `RAVANA_AFTERMATH` the report
//! also waits for the card driver's own dump and names it with the fault
//! it decodes to, [`crate::aftermath`].

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D::WKPDID_D3DDebugObjectNameW;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_AUTO_BREADCRUMB_NODE1, D3D12_AUTO_BREADCRUMB_OP, D3D12_DRED_ALLOCATION_NODE1,
    D3D12_DRED_DEVICE_STATE, D3D12_DRED_DEVICE_STATE_FAULT, D3D12_DRED_DEVICE_STATE_HUNG,
    D3D12_DRED_DEVICE_STATE_PAGEFAULT, D3D12_DRED_ENABLEMENT, D3D12_DRED_ENABLEMENT_FORCED_OFF,
    D3D12_DRED_ENABLEMENT_FORCED_ON, D3D12_DRED_PAGE_FAULT_OUTPUT1, D3D12_MESSAGE,
    D3D12_MESSAGE_SEVERITY_ERROR, D3D12GetDebugInterface, ID3D12CommandList, ID3D12Debug,
    ID3D12Debug1, ID3D12Device, ID3D12DeviceRemovedExtendedData1, ID3D12DeviceRemovedExtendedData2,
    ID3D12DeviceRemovedExtendedDataSettings, ID3D12DeviceRemovedExtendedDataSettings1,
    ID3D12InfoQueue, ID3D12Object,
};
use windows::core::{Interface, PCWSTR};

/// Whether the records are kept: `RAVANA_DRED`, on unless 0.
static KEPT: Flag = Flag::new("RAVANA_DRED", Rule::OnUnlessZero);

/// Whether the records keep only the objects at a faulting page, leaving
/// out the lists' operations, their markers and contexts:
/// `RAVANA_DRED_LEAN`, on unless 0.
static LEAN: Flag = Flag::new("RAVANA_DRED_LEAN", Rule::OnUnlessZero);

/// How far the debug layer checks: `RAVANA_D3D12_DEBUG`, 1 for every
/// call, 2 for the card's work as it runs too; off otherwise.
static DEBUG_LAYER: Number = Number::new("RAVANA_D3D12_DEBUG");

/// How far the debug layer checks, as `RAVANA_D3D12_DEBUG` asks: 0, 1 or 2.
fn layer_level() -> i64 {
    DEBUG_LAYER
        .get()
        .filter(|level| (1..=2).contains(level))
        .unwrap_or(0)
}

/// Operations shown on each side of the one a list stopped at.
const AROUND: usize = 4;

/// Lists a report names with the operations each reached, at most.
const LISTED: usize = 16;

/// What a PC list's name for the records says before its number.
pub const LIST_NAME: &str = "host list ";

/// The number the records give a marker.
const SET_MARKER: i32 = 0;

/// The number the records give the end of an event.
const END_EVENT: i32 = 2;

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

/// Whether the records follow each list's operations, so indirect
/// executions and dispatches are marked and structure work told by its
/// events: kept, and not lean.
pub fn marked() -> bool {
    KEPT.on() && !LEAN.on()
}

/// What the records turn on, lean or not: each list's operations, the
/// objects at faulting pages and the operations' contexts, in that order.
pub const fn enablements(lean: bool) -> [bool; 3] {
    [!lean, true, !lean]
}

/// The enablement that turns a part of the records on when `on`, and off
/// otherwise, whatever the system's own settings say.
const fn enablement(on: bool) -> D3D12_DRED_ENABLEMENT {
    if on {
        D3D12_DRED_ENABLEMENT_FORCED_ON
    } else {
        D3D12_DRED_ENABLEMENT_FORCED_OFF
    }
}

/// What the runtime answers an ask for the records of a device that
/// stands, when it keeps them.
const STANDING: i32 = 0x887A_0022_u32.cast_signed();

/// Says once, of `device` just made, whether it keeps the records: what it
/// answers when asked for the lists and the faulting page before any
/// loss, as the runtime refuses such an ask as not yet available on a
/// device that keeps them, and answers otherwise on one that does not,
/// warned of; lean records are judged by the faulting page alone.
pub fn tell_kept(device: &ID3D12Device) {
    if !KEPT.on() {
        return;
    }
    let Ok(records) = device.cast::<ID3D12DeviceRemovedExtendedData1>() else {
        tracing::warn!(target: "d3d12", "the device has no removal records to ask: a lost card will not be told by list or page");
        return;
    };
    let lists = unsafe { records.GetAutoBreadcrumbsOutput1() }
        .err()
        .map_or(0, |error| error.code().0);
    let pages = unsafe { records.GetPageFaultAllocationOutput1() }
        .err()
        .map_or(0, |error| error.code().0);
    let lean = LEAN.on();
    let kept = pages == STANDING && (lean || lists == STANDING);
    tracing::info!(target: "d3d12", kept, lean, lists = format_args!("{lists:#010x}"), pages = format_args!("{pages:#010x}"), "the device's removal records, as it answers before any loss");
    if !kept {
        tracing::warn!(target: "d3d12", "the device does not keep its removal records though they were asked for: a lost card will not be told by list or page");
    }
}

/// Turns the records on for the devices made after, when they are kept:
/// the objects at faulting pages, and unless lean every operation with its
/// context, the parts left out turned off whatever the system says.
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
    let [operations, pages, contexts] = enablements(LEAN.on());
    unsafe { settings.SetAutoBreadcrumbsEnablement(enablement(operations)) };
    unsafe { settings.SetPageFaultEnablement(enablement(pages)) };
    if let Ok(context) = settings.cast::<ID3D12DeviceRemovedExtendedDataSettings1>() {
        unsafe { context.SetBreadcrumbContextEnablement(enablement(contexts)) };
    }
    true
}

/// Turns the debug layer on for the devices made after, when
/// `RAVANA_D3D12_DEBUG=1` asks for it, checking the card's work as it runs
/// too with 2: whether it is on, warned of when the system has no layer.
pub fn turn_on_layer() -> bool {
    let level = layer_level();
    if level == 0 {
        return false;
    }
    let mut debug: Option<ID3D12Debug> = None;
    let made = unsafe { D3D12GetDebugInterface(&raw mut debug) };
    let Some(debug) = debug.filter(|_| made.is_ok()) else {
        tracing::warn!(target: "d3d12", "RAVANA_D3D12_DEBUG asks for the debug layer, which this system lacks: Windows' optional graphics tools hold it");
        return false;
    };
    unsafe { debug.EnableDebugLayer() };
    if level == 2
        && let Ok(checks) = debug.cast::<ID3D12Debug1>()
    {
        unsafe { checks.SetEnableGPUBasedValidation(true) };
    }
    true
}

/// Moves what the debug layer kept of `device` into the log, a warning
/// each, and gives the first error or corruption among it; none without
/// the layer.
pub fn layer_messages(device: &ID3D12Device) -> Option<String> {
    if layer_level() == 0 {
        return None;
    }
    let queue = device.cast::<ID3D12InfoQueue>().ok()?;
    let mut first = None;
    for index in 0..unsafe { queue.GetNumStoredMessages() } {
        let Some((severity, id, text)) = message(&queue, index) else {
            continue;
        };
        tracing::warn!(target: "d3d12", id, severity, "the debug layer: {text}");
        if severity <= D3D12_MESSAGE_SEVERITY_ERROR.0 && first.is_none() {
            first = Some(text);
        }
    }
    unsafe { queue.ClearStoredMessages() };
    first
}

/// The debug layer's message `index` in `queue`: its severity, number and
/// text.
fn message(queue: &ID3D12InfoQueue, index: u64) -> Option<(i32, i32, String)> {
    let mut size = 0_usize;
    unsafe { queue.GetMessage(index, None, &raw mut size) }.ok()?;
    if size == 0 {
        return None;
    }
    let mut held = vec![0_u64; size.div_ceil(8)];
    let message = held.as_mut_ptr().cast::<D3D12_MESSAGE>();
    unsafe { queue.GetMessage(index, Some(message), &raw mut size) }.ok()?;
    let message = unsafe { &*message };
    if message.pDescription.is_null() {
        return None;
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength) };
    let text = String::from_utf8_lossy(bytes)
        .trim_end_matches('\0')
        .to_owned();
    Some((message.Severity.0, message.ID.0, text))
}

/// Names `object` in the records by `text`, made only when they are kept
/// or the card driver's dumps are asked for, whose resource tracking is
/// told the name too, [`crate::aftermath::named`].
pub fn name(object: &ID3D12Object, text: impl FnOnce() -> String) {
    if !KEPT.on() && !crate::aftermath::wanted() {
        return;
    }
    let wide: Vec<u16> = text().encode_utf16().chain(std::iter::once(0)).collect();
    let _ = unsafe { object.SetName(PCWSTR(wide.as_ptr())) };
    crate::aftermath::named(object);
}

/// The name `object` was given for the records; none when it has none.
pub fn name_of(object: &ID3D12Object) -> Option<String> {
    let key = WKPDID_D3DDebugObjectNameW;
    let mut size = 0_u32;
    unsafe { object.GetPrivateData(&raw const key, &raw mut size, None) }.ok()?;
    let mut wide = vec![0_u16; usize::try_from(size).ok()?.div_ceil(2)];
    let at = Some(wide.as_mut_ptr().cast());
    unsafe { object.GetPrivateData(&raw const key, &raw mut size, at) }.ok()?;
    let text = String::from_utf16_lossy(&wide);
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_owned())
}

/// The names of `lists` as the records know them, in order, "a list
/// without a name" for one that has none.
pub fn names_of(lists: &[Option<ID3D12CommandList>]) -> String {
    lists
        .iter()
        .map(|list| {
            list.as_ref()
                .and_then(|list| name_of(list))
                .unwrap_or_else(|| String::from("a list without a name"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What is known of the lost `device`, a line each: what its records say,
/// [`records`], then the card driver's dump when NVIDIA Aftermath's dumps
/// were asked for, waited for, with its files and the fault it decodes
/// to, [`crate::aftermath::told`].
pub fn report(device: &ID3D12Device) -> Vec<String> {
    let mut lines = records(device);
    lines.extend(crate::aftermath::told());
    lines
}

/// What the records of the lost `device` say, a line each: the state the
/// runtime gives it; each list the card began and did not finish, with
/// the operations around where it stopped, or the first it had not begun
/// when none stopped part way; the count of each and every list held with
/// the operations it reached; the page it faulted on, with the objects
/// there, those let go there just before and the copies of title memory
/// nearest it, or that the records hold no fault; the last indirect
/// execution the card clamped; and with host structures, the instances
/// found naming one before it was built and the structure work recorded
/// last, the manifest of the chunk the records named first. A line saying
/// the records were off when they are, and one saying the lists'
/// operations were not followed when the records are lean.
pub fn records(device: &ID3D12Device) -> Vec<String> {
    let mut lines = Vec::new();
    if !KEPT.on() {
        lines.push(String::from("the removal records were off (RAVANA_DRED=0)"));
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
    if LEAN.on() {
        lines.push(String::from(
            "the records did not follow the lists' operations (RAVANA_DRED_LEAN=0 follows them)",
        ));
    } else {
        match unsafe { records.GetAutoBreadcrumbsOutput1() } {
            Ok(output) => lines.extend(unsafe { lists(output.pHeadAutoBreadcrumbNode) }),
            Err(error) => lines.push(format!("no records of lists: {error}")),
        }
    }
    match unsafe { records.GetPageFaultAllocationOutput1() } {
        Ok(output) => {
            let fault = unsafe { page(&output) };
            if fault.is_empty() {
                lines.push(String::from("the records hold no page fault"));
            } else {
                lines.extend(fault);
                lines.extend(crate::memory::table::near(output.PageFaultVA));
            }
        }
        Err(error) => lines.push(format!("no record of a page fault: {error}")),
    }
    lines.extend(crate::draw::trail::last_clamped());
    lines.extend(crate::structures::told_at_loss(std::time::Instant::now()));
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
/// counts of the finished, stopped and waiting ones, and when there are
/// any, every list with the operations it reached of its own, the first
/// sixteen by name.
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
    let mut reached_by = Vec::new();
    while let Some(entry) = unsafe { node.as_ref() } {
        let count = entry.BreadcrumbCount;
        let reached = unsafe { entry.pLastBreadcrumbValue.as_ref() }
            .copied()
            .unwrap_or(0);
        if reached_by.len() < LISTED {
            let named =
                text(entry.pCommandListDebugNameW).unwrap_or_else(|| String::from("a list"));
            reached_by.push(format!("{named} {reached}/{count}"));
        }
        if reached >= count {
            finished += 1;
        } else if reached == 0 {
            waiting += 1;
            first_waiting.get_or_insert(entry);
        } else {
            stopped += 1;
            if stopped <= MOST {
                lines.push(stopped_at(entry, reached, "stopped at"));
                lines.push(kinds_of(entry, reached));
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
    let all = finished + stopped + waiting;
    if all > 0 {
        let more = if all > reached_by.len() {
            format!(" and {} more", all - reached_by.len())
        } else {
            String::new()
        };
        lines.push(format!(
            "each list with the operations it reached of its own: {}{more}",
            reached_by.join(", ")
        ));
    }
    lines
}

/// The operations the records keep of the list of `entry`, in order.
fn history_of(entry: &D3D12_AUTO_BREADCRUMB_NODE1) -> &[D3D12_AUTO_BREADCRUMB_OP] {
    let count = usize::try_from(entry.BreadcrumbCount).unwrap_or(0);
    if entry.pCommandHistory.is_null() || count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(entry.pCommandHistory, count) }
    }
}

/// The name of the operation the records number `number`.
fn operation_name(number: i32) -> String {
    usize::try_from(number)
        .ok()
        .and_then(|place| OPERATIONS.get(place))
        .map_or_else(|| format!("operation {number}"), |name| (*name).to_owned())
}

/// The line counting the operations of the list of `entry` by kind, the
/// most first, each with how many of them the card finished, the first
/// `reached`, of all.
fn kinds_of(entry: &D3D12_AUTO_BREADCRUMB_NODE1, reached: u32) -> String {
    let named = text(entry.pCommandListDebugNameW).unwrap_or_else(|| String::from("a list"));
    let done = usize::try_from(reached).unwrap_or(0);
    let mut kinds: std::collections::BTreeMap<i32, (usize, usize)> =
        std::collections::BTreeMap::new();
    for (index, operation) in history_of(entry).iter().enumerate() {
        let counted = kinds.entry(operation.0).or_default();
        counted.1 += 1;
        if index < done {
            counted.0 += 1;
        }
    }
    let mut sorted: Vec<(i32, (usize, usize))> = kinds.into_iter().collect();
    sorted.sort_by(|left, right| right.1.1.cmp(&left.1.1).then(left.0.cmp(&right.0)));
    let told: Vec<String> = sorted
        .iter()
        .map(|(number, (done, all))| format!("{} {done}/{all}", operation_name(*number)))
        .collect();
    format!(
        "{named}'s operations by kind, finished of all: {}",
        told.join(", ")
    )
}

/// The words for the context the records keep at operation `index` of
/// `history`, `context`, for a list stopped at operation `at`: inside it
/// while no event ended between them, after it otherwise; a chunk of
/// structure work told by its manifest with the item the card stopped at,
/// as the operations finished since its start count, a marked number by
/// its note.
fn context_words(
    history: &[D3D12_AUTO_BREADCRUMB_OP],
    (index, context): (u32, &str),
    at: usize,
) -> String {
    let start = usize::try_from(index).unwrap_or(0).saturating_add(1);
    let between: Vec<i32> = history
        .get(start..at)
        .unwrap_or_default()
        .iter()
        .map(|operation| operation.0)
        .collect();
    let closed = between.contains(&END_EVENT);
    let told = crate::structures::chunks::told(context, (!closed).then_some(&between))
        .unwrap_or_else(|| crate::draw::trail::told(context));
    if closed {
        format!(", after {told}")
    } else {
        format!(", within {told}")
    }
}

/// The line for the list of `entry` at operation `reached`: its name, its
/// queue's, the operations around it with the one reached in brackets,
/// the context the records keep for it, a marked number told by its note
/// and a chunk of structure work by its manifest, and for a PC list the
/// note of the last marked operation before it, as the markers before it
/// count.
fn stopped_at(entry: &D3D12_AUTO_BREADCRUMB_NODE1, reached: u32, how: &str) -> String {
    let named = text(entry.pCommandListDebugNameW).unwrap_or_else(|| String::from("a list"));
    let queue = text(entry.pCommandQueueDebugNameW).unwrap_or_else(|| String::from("a queue"));
    let count = usize::try_from(entry.BreadcrumbCount).unwrap_or(0);
    let history = history_of(entry);
    let at = usize::try_from(reached).unwrap_or(0);
    let from = at.saturating_sub(AROUND);
    let to = at.saturating_add(AROUND + 1).min(history.len());
    let shown: Vec<String> = history
        .get(from..to)
        .unwrap_or_default()
        .iter()
        .zip(from..)
        .map(|(operation, index)| {
            let name = operation_name(operation.0);
            if index == at {
                format!("[{name}]")
            } else {
                name
            }
        })
        .collect();
    let context = context_of(entry, reached).map_or_else(String::new, |(index, context)| {
        context_words(history, (index, &context), at)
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
/// operation `reached`: the operation the last marker or event there is,
/// and its text.
fn context_of(entry: &D3D12_AUTO_BREADCRUMB_NODE1, reached: u32) -> Option<(u32, String)> {
    if entry.pBreadcrumbContexts.is_null() {
        return None;
    }
    let count = usize::try_from(entry.BreadcrumbContextsCount).ok()?;
    let contexts = unsafe { std::slice::from_raw_parts(entry.pBreadcrumbContexts, count) };
    contexts
        .iter()
        .filter(|context| context.BreadcrumbIndex <= reached)
        .max_by_key(|context| context.BreadcrumbIndex)
        .and_then(|context| Some((context.BreadcrumbIndex, text(context.pContextString)?)))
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
