//! The device's removal records as a failure's report reads them, from
//! records made up here, a marked operation told by its note, and the
//! names lists carry for them on the card.

use windows::Win32::Graphics::Direct3D::WKPDID_D3DDebugObjectNameW;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_AUTO_BREADCRUMB_NODE1, D3D12_AUTO_BREADCRUMB_OP, D3D12_DRED_ALLOCATION_NODE1,
    D3D12_DRED_ALLOCATION_TYPE, D3D12_DRED_BREADCRUMB_CONTEXT, D3D12_DRED_PAGE_FAULT_OUTPUT1,
};
use windows::core::PCWSTR;

use crate::draw::trail::{self, Note, What};
use crate::list::host::HostList;
use crate::removal::{lists, page};

/// `text` as a wide string with its end.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A list the card stopped in at its third of five operations, a
/// dispatch inside a marker, beside one it finished: the stopped one is
/// named with its queue, the operations around it, the one reached in
/// brackets, and the marker; the counts close the report.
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
            "lists in the records: 1 finished, 1 stopped part way, 0 not begun",
        ]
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
    let counts = String::from("lists in the records: 0 finished, 1 stopped part way, 0 not begun");
    assert_eq!(
        unsafe { lists(&raw const with_text) },
        [
            format!(
                "host list {list_number} on the host queue stopped at operation 8 of 10: {ops}, within {told}; the last marked operation before it: {told}"
            ),
            counts.clone(),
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
            counts.clone(),
        ]
    );
    trail::forget(list_number);
    assert_eq!(
        unsafe { lists(&raw const without_text) },
        [
            format!(
                "host list {list_number} on the host queue stopped at operation 8 of 10: {ops}"
            ),
            counts,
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
