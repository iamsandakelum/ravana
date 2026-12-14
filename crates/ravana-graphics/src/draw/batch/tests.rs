//! The clamp of many indirect executions in one pass on WARP and the card:
//! jobs over records of two argument copies, one record asked for twice,
//! clamped into their places as the clamp of one execution bounds them,
//! charged to the budget once for each execution reading them; the
//! table's places, a record asked again keeping its place, a copy the pass
//! does not read, a record off 4 bytes and a full table refused; and each
//! place's count, 0 exactly when the record written there runs nothing,
//! whatever the record, so an execution reading it skips only what would
//! have run empty.

use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{
    BatchClamp, COPIES, COUNT_BYTE, DESTINATION_BYTES, JOB_LIST_BYTES, JobList, MOST_JOBS,
    PLACE_BYTES, record,
};
use crate::draw::clamp::widest;
use crate::draw::fold::FOLDED;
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

/// Whether the record of `kind` written as `words` runs anything, as the
/// card runs it: a draw's count and instances, a dispatch's three axes, a
/// folded dispatch's past its word, a mesh dispatch's X by one by one.
fn runs_anything(kind: u32, words: &[u32]) -> bool {
    match kind {
        DRAW | INDEXED => words[0] != 0 && words[1] != 0,
        FOLDED => words[1..4].iter().all(|&word| word != 0),
        _ => words[0..3].iter().all(|&word| word != 0),
    }
}

/// Runs on `host` the pass of `clamp` over `jobs`, each a kind and the
/// record's words, every record 32 bytes apart in one argument copy, with
/// the budget already spent as `spent`: each place's written record and
/// count, in the jobs' order, and the records the budget's sixth word says
/// were written empty.
fn clamped_with_counts(
    host: &Host,
    clamp: &BatchClamp,
    jobs: &[(u32, [u32; 5])],
    spent: u32,
) -> (Vec<(Vec<u32>, u32)>, u32) {
    let flat: Vec<u32> = jobs
        .iter()
        .flat_map(|(_, words)| words.iter().copied().chain([0, 0, 0]))
        .collect();
    let bytes = u64::try_from(flat.len() * 4).unwrap().max(64);
    let source = buffer(host, Kind::Upload, bytes, &flat);
    let table_memory = buffer(host, Kind::Upload, JOB_LIST_BYTES, &[]);
    let place_words = usize::try_from(DESTINATION_BYTES / 4).unwrap();
    let destination = buffer(
        host,
        Kind::Shared,
        DESTINATION_BYTES,
        &vec![0xDEAD_BEEF; place_words],
    );
    let budget = buffer(host, Kind::Shared, 256, &[spent, 0, 0, 0, 0, 0]);
    let copies: [u64; COPIES] = [source.gpu; COPIES];
    let mut table = unsafe { JobList::new(table_memory.cpu, copies) };
    for (index, (kind, _)) in jobs.iter().enumerate() {
        let offset = u64::try_from(index).unwrap() * 32;
        let place = u32::try_from(index).unwrap() * PLACE_BYTES;
        assert_eq!(table.slot_of(source.gpu, offset, *kind), Some(place));
    }
    let mut list = HostList::make(host).unwrap();
    record(
        list.list(),
        clamp,
        (&destination.resource, D3D12_RESOURCE_STATE_COMMON),
        (copies, table_memory.gpu, budget.gpu),
    );
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    let placed = words(&destination, place_words);
    let (step, counted) = (
        usize::try_from(PLACE_BYTES / 4).unwrap(),
        usize::try_from(COUNT_BYTE / 4).unwrap(),
    );
    let written = jobs
        .iter()
        .enumerate()
        .map(|(index, (kind, _))| {
            let at = index * step;
            let length = if *kind == FOLDED {
                4
            } else {
                usize::try_from(super::words_of(*kind).unwrap()).unwrap()
            };
            (placed[at..at + length].to_vec(), placed[at + counted])
        })
        .collect();
    (written, words(&budget, 6)[5])
}

/// A place's count says whether the record written there runs anything,
/// for every kind: draws of no vertices or no instances, dispatches empty
/// along any axis, a folded dispatch of no groups and one past the
/// widest, mesh records of no X or one past 65,535 counted 0; each with
/// work counted 1; and a record past what is left of the list's budget,
/// written empty, counted 0 beside a smaller one that fits.
#[test]
fn counts_say_whether_records_run() {
    let cases: [(u32, [u32; 5], u32); 17] = [
        (DRAW, [0, 1, 0, 0, 0], 0),
        (DRAW, [3, 0, 0, 0, 0], 0),
        (DRAW, [3, 1, 0, 0, 0], 1),
        (INDEXED, [0, 4, 0, 0, 0], 0),
        (INDEXED, [6, 2, 0, 0, 0], 1),
        (INDEXED, [1 << 23, 1, 0, 0, 0], 0),
        (DISPATCH, [0, 1, 1, 0, 0], 0),
        (DISPATCH, [1, 0, 1, 0, 0], 0),
        (DISPATCH, [1, 1, 0, 0, 0], 0),
        (DISPATCH, [2, 2, 2, 0, 0], 1),
        (FOLDED, [0, 1, 1, 0, 0], 0),
        (FOLDED, [70_000, 1, 1, 0, 0], 1),
        (FOLDED, [4, 2, 0, 0, 0], 0),
        (MESH, [0, 5, 5, 0, 0], 0),
        (MESH, [5, 0, 0, 0, 0], 1),
        (MESH, [70_000, 1, 1, 0, 0], 0),
        (MESH, [1, 1, 1, 0, 0], 1),
    ];
    let jobs: Vec<(u32, [u32; 5])> = cases
        .iter()
        .map(|&(kind, words, _)| (kind, words))
        .collect();
    for (host, clamp) in hosts() {
        let (placed, empty) = clamped_with_counts(&host, &clamp, &jobs, 0);
        let counted_empty = cases.iter().filter(|(_, _, counted)| *counted == 0).count();
        assert_eq!(usize::try_from(empty).unwrap(), counted_empty);
        for ((kind, words, counted), (written, count)) in cases.iter().zip(&placed) {
            assert_eq!(*count, *counted, "{kind} {words:?} written {written:?}");
            assert_eq!(
                *count == 1,
                runs_anything(*kind, written),
                "{kind} {words:?}"
            );
        }
        let budget = (1_u32 << 27) - 50;
        let tight = [(DISPATCH, [1, 1, 1, 0, 0]), (DRAW, [10, 1, 0, 0, 0])];
        let (placed, empty) = clamped_with_counts(&host, &clamp, &tight, budget);
        assert_eq!(placed[0], (vec![0, 0, 0], 0));
        assert_eq!(placed[1], (vec![10, 1, 0, 0], 1));
        assert_eq!(empty, 1);
    }
}

/// A record the pass misjudges never skips work: over 256 records of every
/// kind drawn at random, zeros and huge counts among them, each place's
/// count is 0 exactly when the record written there runs nothing, so an
/// execution reading its count runs what it would have run reading the
/// record alone.
#[test]
fn counts_never_skip_work() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let kinds = [DRAW, INDEXED, DISPATCH, FOLDED, MESH];
    let jobs: Vec<(u32, [u32; 5])> = (0..MOST_JOBS)
        .map(|_| {
            let kind = kinds[usize::try_from(next() % 5).unwrap()];
            let words = std::array::from_fn(|_| match next() % 6 {
                0 => 0,
                1 => 1,
                2 => u32::try_from(next() % 8).unwrap(),
                3 => u32::try_from(next() % 70_000).unwrap(),
                4 => u32::MAX,
                _ => u32::try_from(next() >> 32).unwrap(),
            });
            (kind, words)
        })
        .collect();
    for (host, clamp) in hosts() {
        let (placed, empty) = clamped_with_counts(&host, &clamp, &jobs, 0);
        let mut ran = 0;
        for ((kind, words), (written, count)) in jobs.iter().zip(&placed) {
            assert!(*count <= 1, "{kind} {words:?}: count {count}");
            assert_eq!(
                *count == 1,
                runs_anything(*kind, written),
                "{kind} {words:?} written {written:?}"
            );
            ran += count;
        }
        assert!(ran > 0 && ran < MOST_JOBS, "{ran}");
        assert_eq!(empty, MOST_JOBS - ran);
    }
}

/// The pass's program for each widest dispatch a card is given is one the
/// build compiled, which the runtime takes under the compatibility layer.
#[test]
fn every_widest_is_built() {
    for widest in [crate::draw::clamp::WIDEST, crate::draw::clamp::WIDEST_WIDE] {
        let text = super::source(widest);
        assert!(
            crate::helpers::built(&text, "main", "cs_5_1").is_some(),
            "{widest}"
        );
    }
}
