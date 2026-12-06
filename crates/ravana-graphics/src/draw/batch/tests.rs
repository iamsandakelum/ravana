//! The clamp of many indirect executions in one pass on WARP and the card:
//! jobs over records of two argument copies, one record asked for twice,
//! clamped into their places as the clamp of one execution bounds them,
//! charged to the budget once for each execution reading them; and the
//! table's places, a record asked again keeping its place, a copy the pass
//! does not read, a record off 4 bytes and a full table refused.

use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{
    BatchClamp, COPIES, DESTINATION_BYTES, JOB_LIST_BYTES, JobList, MOST_JOBS, PLACE_BYTES, record,
};
use crate::draw::clamp::widest;
use crate::draw::indirect::{DISPATCH, DRAW, INDEXED, MESH};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// Hosts on WARP and on the card when there is one, each with the pass.
fn hosts() -> Vec<(Host, BatchClamp)> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<(Host, BatchClamp)> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::on(Some(&adapter)).ok())
        .map(|host| {
            let clamp = BatchClamp::new(host.device(), widest(&host)).unwrap();
            (host, clamp)
        })
        .collect();
    assert!(!hosts.is_empty());
    hosts
}

/// A buffer of `kind` of `bytes` on `host` holding `words` from its start.
fn buffer(host: &Host, kind: Kind, bytes: u64, words: &[u32]) -> Buffer {
    let made = factory::make(host, kind, bytes).unwrap();
    let start = std::ptr::with_exposed_provenance_mut::<u32>(made.cpu);
    for (index, &word) in words.iter().enumerate() {
        unsafe { start.wrapping_add(index).write_volatile(word) };
    }
    made
}

/// The first `count` words of the processor-visible `buffer`.
fn words(buffer: &Buffer, count: usize) -> Vec<u32> {
    let start = std::ptr::with_exposed_provenance::<u32>(buffer.cpu);
    (0..count)
        .map(|index| unsafe { start.wrapping_add(index).read_volatile() })
        .collect()
}

/// A table's places: a record keeps its place when asked again, a copy
/// the pass does not read, a record off 4 bytes or reaching past 32 bits
/// have none, and the table holds 256 jobs.
#[test]
fn places_records() {
    let mut memory = vec![0_u32; usize::try_from(JOB_LIST_BYTES / 4).unwrap()];
    let copies = [0x1_0000, 0x2_0000, 0x1_0000, 0x1_0000];
    let mut table = unsafe { JobList::new(memory.as_mut_ptr().expose_provenance(), copies) };
    assert_eq!(table.slot_of(0x1_0000, 16, DISPATCH), Some(0));
    assert_eq!(table.slot_of(0x2_0000, 0, DRAW), Some(PLACE_BYTES));
    assert_eq!(table.slot_of(0x1_0000, 16, DISPATCH), Some(0));
    assert_eq!(table.slot_of(0x3_0000, 0, DRAW), None);
    assert_eq!(table.slot_of(0x1_0000, 2, DRAW), None);
    assert_eq!(
        table.slot_of(0x1_0000, u64::from(u32::MAX) - 3, INDEXED),
        None
    );
    assert_eq!(memory[0], 2);
    assert_eq!(memory[4..8], [2 << 4 | 3 << 8 | 2 << 16, 16, 0, 0]);
    assert_eq!(memory[8..12], [1 | 4 << 8 | 1 << 16, 0, PLACE_BYTES, 0]);
    for job in 2..MOST_JOBS {
        assert_eq!(
            table.slot_of(0x2_0000, u64::from(job) * 32, DRAW),
            Some(job * PLACE_BYTES)
        );
    }
    assert_eq!(table.slot_of(0x2_0000, 0x10_0000, DRAW), None);
    assert_eq!(table.slot_of(0x1_0000, 16, DISPATCH), Some(0));
}

/// Spec 06 3.10.2: a pass over three jobs, a dispatch record read by two
/// executions, a draw of too many vertices and a dispatch of 70,000 groups
/// along X, clamps each into its place, the draw emptied and the wide
/// dispatch run whole on a card that runs wide dispatches, else cut to
/// 65,535, and charges the dispatches' groups times 64 once for each
/// execution reading them.
#[test]
fn clamps_jobs_together() {
    for (host, clamp) in hosts() {
        let first = buffer(&host, Kind::Upload, 64, &[0, 0, 0, 0, 3, 2, 1, 0]);
        let second = buffer(&host, Kind::Upload, 64, &[1 << 23, 2, 0, 0, 70_000, 1, 1]);
        let table_memory = buffer(&host, Kind::Upload, JOB_LIST_BYTES, &[]);
        let destination = factory::make(&host, Kind::Shared, DESTINATION_BYTES).unwrap();
        let budget = buffer(&host, Kind::Shared, 256, &[0; 5]);
        let copies: [u64; COPIES] = [first.gpu, second.gpu, first.gpu, first.gpu];
        let mut table = unsafe { JobList::new(table_memory.cpu, copies) };
        assert_eq!(table.slot_of(first.gpu, 16, DISPATCH), Some(0));
        assert_eq!(table.slot_of(first.gpu, 16, DISPATCH), Some(0));
        assert_eq!(table.slot_of(second.gpu, 0, DRAW), Some(PLACE_BYTES));
        assert_eq!(
            table.slot_of(second.gpu, 16, DISPATCH),
            Some(2 * PLACE_BYTES)
        );
        let mut list = HostList::make(&host).unwrap();
        record(
            list.list(),
            &clamp,
            (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
            (copies, table_memory.gpu, budget.gpu),
        );
        list.close().unwrap();
        host.run_now(&[list.command_list()]).unwrap();
        let placed = words(&destination, 24);
        let wide = widest(&host).clamp(65_535, 70_000);
        assert_eq!(placed[0..3], [3, 2, 1]);
        assert_eq!(placed[8..12], [0, 0, 0, 0]);
        assert_eq!(placed[16..19], [wide, 1, 1]);
        assert_eq!(words(&budget, 1)[0], (6 * 2 + wide) * 64);
    }
}

/// A console mesh record names only its X: the pass writes it as X by one
/// by one whatever its Y and Z, 0 groups for an X past 65,535, and charges
/// each group 128.
#[test]
fn places_mesh_records_as_x_by_one() {
    for (host, clamp) in hosts() {
        let source = buffer(
            &host,
            Kind::Upload,
            64,
            &[5, 0, 0, 0, 70_000, 3, 3, 0, 9, 4, 2],
        );
        let table_memory = buffer(&host, Kind::Upload, JOB_LIST_BYTES, &[]);
        let destination = factory::make(&host, Kind::Shared, DESTINATION_BYTES).unwrap();
        let budget = buffer(&host, Kind::Shared, 256, &[0; 5]);
        let copies: [u64; COPIES] = [source.gpu; COPIES];
        let mut table = unsafe { JobList::new(table_memory.cpu, copies) };
        assert_eq!(table.slot_of(source.gpu, 0, MESH), Some(0));
        assert_eq!(table.slot_of(source.gpu, 16, MESH), Some(PLACE_BYTES));
        assert_eq!(table.slot_of(source.gpu, 32, MESH), Some(2 * PLACE_BYTES));
        let mut list = HostList::make(&host).unwrap();
        record(
            list.list(),
            &clamp,
            (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
            (copies, table_memory.gpu, budget.gpu),
        );
        list.close().unwrap();
        host.run_now(&[list.command_list()]).unwrap();
        let placed = words(&destination, 24);
        assert_eq!(placed[0..3], [5, 1, 1]);
        assert_eq!(placed[8..11], [0, 1, 1]);
        assert_eq!(placed[16..19], [9, 1, 1]);
        assert_eq!(words(&budget, 1)[0], (5 + 9) * 128);
    }
}
