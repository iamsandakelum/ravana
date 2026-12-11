//! The device's removal records as a failure's report reads them, from
//! records made up here, a marked operation told by its note, the copies
//! of title memory nearest a faulting address, what was sent and landed,
//! and the names lists carry for them on the card, read back.

use windows::Win32::Graphics::Direct3D::WKPDID_D3DDebugObjectNameW;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_AUTO_BREADCRUMB_NODE1, D3D12_AUTO_BREADCRUMB_OP, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_DRED_ALLOCATION_NODE1, D3D12_DRED_ALLOCATION_TYPE, D3D12_DRED_BREADCRUMB_CONTEXT,
    D3D12_DRED_PAGE_FAULT_OUTPUT1, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12GraphicsCommandList,
};
use windows::core::{Interface, PCWSTR};

use crate::draw::trail::{self, Note, What};
use crate::failure::sent_text;
use crate::list::host::HostList;
use crate::memory::table::nearest;
use crate::removal::{lists, names_of, page};

/// `text` as a wide string with its end.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A list the card stopped in at its third of five operations, a
/// dispatch inside a marker, beside one it finished: the stopped one is
/// named with its queue, the operations around it, the one reached in
/// brackets, and the marker, then its operations counted by kind, the
/// most first, finished of all; the counts close the report.
#[test]
fn stopped_lists_are_named() {
    let history = [15, 39, 6, 15, 3].map(D3D12_AUTO_BREADCRUMB_OP);
    let finished_history = [6, 6].map(D3D12_AUTO_BREADCRUMB_OP);
    let (list, queue, marker) = (
        wide("host list 7"),
        wide("the host queue"),
        wide("a shadow pass"),
    );
    let mut contexts = [D3D12_DRED_BREADCRUMB_CONTEXT {
        BreadcrumbIndex: 1,
        pContextString: PCWSTR(marker.as_ptr()),
    }];
    let (all, reached) = (2_u32, 2_u32);
    let finished = D3D12_AUTO_BREADCRUMB_NODE1 {
        BreadcrumbCount: 2,
        pLastBreadcrumbValue: &raw const all,
        pCommandHistory: finished_history.as_ptr(),
        ..Default::default()
    };
    let stopped = D3D12_AUTO_BREADCRUMB_NODE1 {
        pCommandListDebugNameW: PCWSTR(list.as_ptr()),
        pCommandQueueDebugNameW: PCWSTR(queue.as_ptr()),
        BreadcrumbCount: 5,
        pLastBreadcrumbValue: &raw const reached,
        pCommandHistory: history.as_ptr(),
        pNext: &raw const finished,
        BreadcrumbContextsCount: 1,
        pBreadcrumbContexts: contexts.as_mut_ptr(),
        ..Default::default()
    };
    assert_eq!(
        unsafe { lists(&raw const stopped) },
        [
            "host list 7 on the host queue stopped at operation 2 of 5: ResourceBarrier, SetPipelineState1, [Dispatch], ResourceBarrier, DrawInstanced, within a shadow pass",
            "host list 7's operations by kind, finished of all: ResourceBarrier 1/2, DrawInstanced 0/1, Dispatch 0/1, SetPipelineState1 1/1",
            "lists in the records: 1 finished, 1 stopped part way, 0 not begun",
            "each list with the operations it reached of its own: host list 7 2/5, a list 2/2",
        ]
    );
}

/// A list stopped inside a chunk of structure work is told by the chunk's
/// event: the builds the records count done after the event's start name
/// the item the card stopped at, and a stop past the event's end is told
/// as after it, no item named.
#[test]
fn stops_in_structure_work_name_the_item() {
    let history = [1, 15, 31, 31, 31, 2, 15, 6].map(D3D12_AUTO_BREADCRUMB_OP);
    let event = wide(
        "structures chunk 18446744073709551000: bottom levels 1 of 1, 3 items, 9 triangles in 3 geometries, first 0x10, last 0x30",
    );
    let (list, queue) = (wide("host list 9"), wide("the host queue"));
    let mut contexts = [D3D12_DRED_BREADCRUMB_CONTEXT {
        BreadcrumbIndex: 0,
        pContextString: PCWSTR(event.as_ptr()),
    }];
    let inside = 3_u32;
    let stopped = D3D12_AUTO_BREADCRUMB_NODE1 {
        pCommandListDebugNameW: PCWSTR(list.as_ptr()),
        pCommandQueueDebugNameW: PCWSTR(queue.as_ptr()),
        BreadcrumbCount: 8,
        pLastBreadcrumbValue: &raw const inside,
        pCommandHistory: history.as_ptr(),
        BreadcrumbContextsCount: 1,
        pBreadcrumbContexts: contexts.as_mut_ptr(),
        ..Default::default()
    };
    let told = unsafe { lists(&raw const stopped) };
    assert!(
        told[0].starts_with("host list 9 on the host queue stopped at operation 3 of 8: BeginEvent, ResourceBarrier, BuildRaytracingAccelerationStructure, [BuildRaytracingAccelerationStructure], BuildRaytracingAccelerationStructure, EndEvent, ResourceBarrier, Dispatch, within structures chunk 18446744073709551000:"),
        "{}",
        told[0]
    );
    assert!(
        told[0].ends_with("(its manifest no longer kept)"),
        "{}",
        told[0]
    );
    assert_eq!(
        told[1],
        "host list 9's operations by kind, finished of all: BuildRaytracingAccelerationStructure 1/3, ResourceBarrier 1/2, BeginEvent 1/1, EndEvent 0/1, Dispatch 0/1"
    );
    let past = 7_u32;
    let after = D3D12_AUTO_BREADCRUMB_NODE1 {
        pLastBreadcrumbValue: &raw const past,
        ..stopped
    };
    let told = unsafe { lists(&raw const after) };
    assert!(
        told[0].contains("[Dispatch], after structures chunk 18446744073709551000:"),
        "{}",
        told[0]
    );
}

/// A PC list the card stopped in at an indirect execution after the
/// second marker of its recording: with the records keeping markers' text,
/// the marker is told by its operation's note; without it, the markers
/// before the stopped operation counted name the same note, and a list
/// whose recording has no such marker, or whose name is not a PC list's,
/// tells none.
#[test]
fn marked_operations_are_told() {
    let note = || Note {
        what: What::Indirect {
            kind: 2,
            stride: 12,
            most: 37,
        },
        pipeline: None,
        record: None,
    };
    let (first, second) = (trail::keep(note()), trail::keep(note()));
    let list_number = 4_000_000_001_u64;
    trail::mark_in(list_number, first);
    trail::mark_in(list_number, second);
    let history = [0, 6, 15, 5, 15, 0, 6, 15, 5, 15].map(D3D12_AUTO_BREADCRUMB_OP);
    let (list, queue, marker) = (
        wide(&format!("host list {list_number}")),
        wide("the host queue"),
        wide(&format!("op {second}")),
    );
    let mut contexts = [D3D12_DRED_BREADCRUMB_CONTEXT {
        BreadcrumbIndex: 5,
        pContextString: PCWSTR(marker.as_ptr()),
    }];
    let reached = 8_u32;
    let with_text = D3D12_AUTO_BREADCRUMB_NODE1 {
        pCommandListDebugNameW: PCWSTR(list.as_ptr()),
        pCommandQueueDebugNameW: PCWSTR(queue.as_ptr()),
        BreadcrumbCount: 10,
        pLastBreadcrumbValue: &raw const reached,
        pCommandHistory: history.as_ptr(),
        BreadcrumbContextsCount: 1,
        pBreadcrumbContexts: contexts.as_mut_ptr(),
        ..Default::default()
    };
    let told = format!(
        "op {second}, an indirect execution of dispatches, stride 12, most 37, no host pipeline noted"
    );
    let ops =
        "ResourceBarrier, SetMarker, Dispatch, ResourceBarrier, [ExecuteIndirect], ResourceBarrier";
    let kinds = format!(
        "host list {list_number}'s operations by kind, finished of all: ResourceBarrier 3/4, SetMarker 2/2, ExecuteIndirect 1/2, Dispatch 2/2"
    );
    let counts = String::from("lists in the records: 0 finished, 1 stopped part way, 0 not begun");
    let reached = format!(
        "each list with the operations it reached of its own: host list {list_number} 8/10"
    );
    assert_eq!(
        unsafe { lists(&raw const with_text) },
        [
            format!(
                "host list {list_number} on the host queue stopped at operation 8 of 10: {ops}, within {told}; the last marked operation before it: {told}"
            ),
            kinds.clone(),
            counts.clone(),
            reached.clone(),
        ]
    );
    let without_text = D3D12_AUTO_BREADCRUMB_NODE1 {
        BreadcrumbContextsCount: 0,
        pBreadcrumbContexts: std::ptr::null_mut(),
        ..with_text
    };
    assert_eq!(
        unsafe { lists(&raw const without_text) },
        [
            format!(
                "host list {list_number} on the host queue stopped at operation 8 of 10: {ops}; the last marked operation before it: {told}"
            ),
            kinds.clone(),
            counts.clone(),
            reached.clone(),
        ]
    );
    trail::forget(list_number);
    assert_eq!(
        unsafe { lists(&raw const without_text) },
        [
            format!(
                "host list {list_number} on the host queue stopped at operation 8 of 10: {ops}"
            ),
            kinds,
            counts,
            reached,
        ]
    );
}

/// With no list stopped part way, the first not begun is shown from its
/// first operation, unnamed lists and queues said as such; no records at
/// all give the counts alone.
#[test]
fn lists_not_begun_are_shown_when_none_stopped() {
    let history = [8, 15, 6].map(D3D12_AUTO_BREADCRUMB_OP);
    let none = 0_u32;
    let waiting = D3D12_AUTO_BREADCRUMB_NODE1 {
        BreadcrumbCount: 3,
        pLastBreadcrumbValue: &raw const none,
        pCommandHistory: history.as_ptr(),
        ..Default::default()
    };
    assert_eq!(
        unsafe { lists(&raw const waiting) },
        [
            "a list on a queue had not begun, or failed at operation 0 of 3: [CopyTextureRegion], ResourceBarrier, Dispatch",
            "lists in the records: 0 finished, 0 stopped part way, 1 not begun",
            "each list with the operations it reached of its own: a list 0/3",
        ]
    );
    assert_eq!(
        unsafe { lists(std::ptr::null()) },
        ["lists in the records: 0 finished, 0 stopped part way, 0 not begun"]
    );
}

/// A page fault names its card address, eight of the ten objects there
/// and the count of the rest, and an unnamed pipeline let go there; no
/// fault, no lines.
#[test]
fn page_faults_name_their_objects() {
    let names: Vec<Vec<u16>> = (0..10).map(|at| wide(&format!("object {at}"))).collect();
    let mut held: Vec<D3D12_DRED_ALLOCATION_NODE1> = names
        .iter()
        .map(|name| D3D12_DRED_ALLOCATION_NODE1 {
            ObjectNameW: PCWSTR(name.as_ptr()),
            AllocationType: D3D12_DRED_ALLOCATION_TYPE(34),
            ..Default::default()
        })
        .collect();
    for at in 1..held.len() {
        let next = &raw const held[at];
        held[at - 1].pNext = next;
    }
    let gone = D3D12_DRED_ALLOCATION_NODE1 {
        AllocationType: D3D12_DRED_ALLOCATION_TYPE(21),
        ..Default::default()
    };
    let output = D3D12_DRED_PAGE_FAULT_OUTPUT1 {
        PageFaultVA: 0x0012_3400_0000,
        pHeadExistingAllocationNode: held.as_ptr(),
        pHeadRecentFreedAllocationNode: &raw const gone,
    };
    let mut expected = vec![String::from(
        "the card faulted at card address 0x1234000000",
    )];
    expected.extend((0..8).map(|at| format!("held there by object {at} (a resource)")));
    expected.push(String::from("held there by 2 more"));
    expected.push(String::from(
        "let go there just before by an unnamed object (a pipeline)",
    ));
    assert_eq!(unsafe { page(&output) }, expected);
    assert_eq!(
        unsafe { page(&D3D12_DRED_PAGE_FAULT_OUTPUT1::default()) },
        Vec::<String>::new()
    );
}

/// On the card, a list made for the host carries its number as its name,
/// for the records.
#[test]
fn lists_carry_names_for_the_records() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let made = HostList::make(host).unwrap();
    let key = WKPDID_D3DDebugObjectNameW;
    let mut size = 0_u32;
    unsafe {
        made.list()
            .GetPrivateData(&raw const key, &raw mut size, None)
    }
    .unwrap();
    let mut name = vec![0_u16; usize::try_from(size).unwrap() / 2];
    unsafe {
        made.list().GetPrivateData(
            &raw const key,
            &raw mut size,
            Some(name.as_mut_ptr().cast()),
        )
    }
    .unwrap();
    let text = String::from_utf16_lossy(&name);
    assert!(
        text.trim_end_matches('\0').starts_with("host list "),
        "{text}"
    );
}

/// More lists than a report names give the first sixteen with the
/// operations each reached, and the count of the rest.
#[test]
fn many_lists_are_counted_past_those_named() {
    let history = [6].map(D3D12_AUTO_BREADCRUMB_OP);
    let all = 1_u32;
    let mut nodes = vec![
        D3D12_AUTO_BREADCRUMB_NODE1 {
            BreadcrumbCount: 1,
            pLastBreadcrumbValue: &raw const all,
            pCommandHistory: history.as_ptr(),
            ..Default::default()
        };
        20
    ];
    for at in 1..nodes.len() {
        let next = &raw const nodes[at];
        nodes[at - 1].pNext = next;
    }
    let told = unsafe { lists(nodes.as_ptr()) };
    let named = vec!["a list 1/1"; 16].join(", ");
    assert_eq!(
        told,
        [
            String::from("lists in the records: 20 finished, 0 stopped part way, 0 not begun"),
            format!("each list with the operations it reached of its own: {named} and 4 more"),
        ]
    );
}

/// A faulting address is told against the copies of title memory: the
/// side starting nearest at or below it, inside it or past its end, and
/// the one nearest above it; with none below, that is said.
#[test]
fn faults_are_told_against_the_nearest_copies() {
    let sides = [
        (0x1000_0000, 0x1_0000, 0x5_0000_0000, 0x1_0000, "PC side"),
        (0x2000_0000, 0x2_0000, 0x5_0001_0000, 0x2_0000, "card side"),
    ];
    assert_eq!(
        nearest(&sides, 0x1000_8000),
        [
            "the copy of title memory nearest at or below it: the PC side of 0x500000000+0x10000 at card address 0x10000000, 0x8000 in, inside it",
            "the copy nearest above it: the card side of 0x500010000+0x20000 at card address 0x20000000, 0xfff8000 on, of 2 sides in all",
        ]
    );
    assert_eq!(
        nearest(&sides, 0x2004_0000),
        [
            "the copy of title memory nearest at or below it: the card side of 0x500010000+0x20000 at card address 0x20000000, 0x40000 in, past its end"
        ]
    );
    assert_eq!(
        nearest(&sides, 0x100),
        [
            "no copy of title memory lies at or below it",
            "the copy nearest above it: the PC side of 0x500000000+0x10000 at card address 0x10000000, 0xfffff00 on, of 2 sides in all",
        ]
    );
}

/// What was sent and landed is told with the time since the last
/// submission and its lists, or that none was sent.
#[test]
fn sending_is_told() {
    assert_eq!(
        sent_text(1204, (3, Some(2.25)), 1190),
        "when the loss was found: 1204 submissions sent to the card's queues, the last 2.2 ms before, of 3 lists; 1190 flights landed"
    );
    assert_eq!(
        sent_text(0, (0, None), 0),
        "when the loss was found: 0 submissions sent to the card's queues, none sent yet; 0 flights landed"
    );
}

/// On the card, the names lists were given for the records are read back
/// for a report, and a list given none is said to have none.
#[test]
fn list_names_are_read_back() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let made = HostList::make(host).unwrap();
    let device = host.device();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let plain: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    unsafe { plain.Close() }.unwrap();
    let lists: [Option<ID3D12CommandList>; 2] = [
        Some(made.list().cast().unwrap()),
        Some(plain.cast().unwrap()),
    ];
    let names = names_of(&lists);
    assert!(names.starts_with("host list "), "{names}");
    assert!(names.ends_with(", a list without a name"), "{names}");
}

/// The whole path of [`full_records_child`], which
/// [`the_device_keeps_its_records`] runs in a process of its own.
const FULL_RECORDS_CHILD: &str = "tests::removal::full_records_child";

/// On the card, the device made for the tests keeps its removal records,
/// as they were turned on before it was made: asked for its faulting page
/// while it stands, it answers that it is not available yet, as only a
/// device keeping it does. Lean, as by default, the lists' operations are
/// not followed; with `RAVANA_DRED_LEAN=0`, in a process of its own, they
/// are, and the device answers the same of its lists.
#[test]
fn the_device_keeps_its_records() {
    assert_eq!(crate::removal::enablements(true), [false, true, false]);
    assert_eq!(crate::removal::enablements(false), [true, true, true]);
    assert!(!crate::removal::marked());
    keeps_records();
    crate::tests::in_own_process_with(FULL_RECORDS_CHILD, &[("RAVANA_DRED_LEAN", "0")]);
}

/// The body of [`the_device_keeps_its_records`] with the records not lean.
#[test]
fn full_records_child() {
    if !crate::tests::own_process(FULL_RECORDS_CHILD) {
        return;
    }
    assert_eq!(crate::removal::marked(), crate::removal::kept());
    keeps_records();
}

/// On the card, with the records kept: the device made for the tests
/// answers that its faulting page is not available yet, and so of its
/// lists where the records follow their operations.
fn keeps_records() {
    use windows::Win32::Graphics::Direct3D12::ID3D12DeviceRemovedExtendedData1;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::removal::kept() {
        return;
    }
    let records: ID3D12DeviceRemovedExtendedData1 = host.device().cast().unwrap();
    let standing = 0x887A_0022_u32.cast_signed();
    let pages = unsafe { records.GetPageFaultAllocationOutput1() }
        .err()
        .map(|error| error.code().0);
    assert_eq!(pages, Some(standing));
    if crate::removal::marked() {
        let lists = unsafe { records.GetAutoBreadcrumbsOutput1() }
            .err()
            .map(|error| error.code().0);
        assert_eq!(lists, Some(standing));
    }
}
