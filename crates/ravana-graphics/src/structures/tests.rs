//! Host ray-tracing structures: ranges cut and joined, spare buffers and
//! unnamed bottom levels let go as the card fills, the formats the host
//! builds from, structures ended by others over their bytes, and, on
//! the card, levels built, updated, copied and refused, built from the
//! console's packed indices and quantised positions, ended as the title
//! gives their memory back, a block's first range given back alone, memory
//! given back after calls not yet sent ending what it holds only once they
//! are, compacted, the reasons an instance names
//! none, instances named before the card built their bottom level, top
//! levels built again in the range a dispatch bound before, what a
//! dispatch's range holds as its top level moves on, a ray traced through
//! the submission line, and held builds built from their inputs as they
//! were at their call; with structure work at its call, a structure traced
//! by the next dispatch on its list, an update in place at its
//! destination, runs cut by an update's destination, the least memory for
//! bottom levels on a small card, and the bottom levels put on lists not
//! sent counted; an AMD card's dispatches over top levels not built yet
//! in the title's structure memory dropped; each card test ends with the
//! debug layer, when it is on, having said nothing.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_CURRENT_SIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC, D3D12_RAYTRACING_GEOMETRY_DESC,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
    ID3D12PipelineState, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::book::submitted;
use super::budget::{Keeping, Ways};
use super::decode::{Read, Unpack};
use super::frozen::Snapshot;
use super::nameless::Why;
use super::slabs::{Need, beyond, fitting, give_range, let_go, scratch_size, take_range};
use super::{
    ALLOW_COMPACTION, ALLOW_UPDATE, BLOCKS, BOOK, BUILDS, COMPACTED, COPIED_FLOATS, COPIED_INDICES,
    COUNTS, Calling, GIVEN, Inputs, Instances, Job, PAST, Positions, Ready, Refusal, TOP_ALIKE,
    TOP_BUILDS, TOP_INSTANCES, TOP_UPDATES, Triangles, UNCOMPACTED, UNPACKED_INDICES,
    UNPACKED_POSITIONS, UPDATE, UPDATES, WHOLE_COPY_WAITS, at, block_made, bounded_transform,
    called_shape, given_back, keeping, overlapping, record_copy, record_given, record_jobs, refits,
    shape_of,
};
use crate::host::HostQueue;
use crate::list::host::HostList;
use crate::memory::factory::{Kind, make};

/// Ranges are cut from the first free range that takes them, and given
/// back joined to the free ranges they touch, so a buffer cut whole and
/// given back in any order is one free range again.
#[test]
fn ranges_are_cut_first_fit_and_joined() {
    let mut ranges = BTreeMap::from([(0, 4096)]);
    assert_eq!(take_range(&mut ranges, 1024), Some(0));
    assert_eq!(take_range(&mut ranges, 2048), Some(1024));
    assert_eq!(take_range(&mut ranges, 2048), None);
    assert_eq!(take_range(&mut ranges, 1024), Some(3072));
    assert!(ranges.is_empty());
    give_range(&mut ranges, 1024, 2048);
    assert_eq!(take_range(&mut ranges, 512), Some(1024));
    give_range(&mut ranges, 3072, 1024);
    give_range(&mut ranges, 0, 1024);
    give_range(&mut ranges, 1024, 512);
    assert_eq!(ranges, BTreeMap::from([(0, 4096)]));
}

/// Of the buffers of structures no range of is taken, those made for one
/// structure go, and shared ones but the first; buffers in use stay. While
/// the caches on the card give way past the spares' line, the look begins
/// with a spare taken as kept, so the first shared one goes too.
#[test]
fn idle_buffers_go_but_one_spare() {
    let gone = |giving: bool| {
        let mut spare = giving;
        [(true, false), (false, false), (true, false), (true, true)]
            .into_iter()
            .map(|(idle, own)| let_go(idle, own, &mut spare))
            .collect::<Vec<bool>>()
    };
    assert_eq!(gone(false), [false, false, true, true]);
    assert_eq!(gone(true), [true, false, true, true]);
}

/// Bottom levels no top level names go past the card's target as before:
/// what host structures take past three quarters of their quarter of the
/// target, or the use past the budget, whichever is more. While the caches
/// on the card give way they go from the structures' line on, under the
/// target too, until the use is back under it, past the target where that
/// asks more; with no target known none go.
#[test]
fn unnamed_bottom_levels_give_way_past_their_line() {
    use super::evict::excess_at;
    let mib = 1_u64 << 20;
    let card = (6_400 * mib, 7_000 * mib);
    let line = Some(5_846 * mib);
    assert_eq!(excess_at(5_800 * mib, card, 0, line), 0);
    assert_eq!(excess_at(5_900 * mib, card, 0, line), 54 * mib);
    assert_eq!(excess_at(5_900 * mib, card, 0, None), 0);
    assert_eq!(excess_at(6_500 * mib, card, 1_500 * mib, None), 300 * mib);
    assert_eq!(excess_at(6_500 * mib, card, 1_500 * mib, line), 654 * mib);
    assert_eq!(excess_at(7_100 * mib, card, 0, None), 100 * mib);
    assert_eq!(excess_at(7_100 * mib, (0, 7_000 * mib), 0, line), 0);
}

/// Scratch is made the next multiple over its ask of a sixteenth of the
/// power of two over it, 1 MiB at least, so less than an eighth of it, or
/// under 1 MiB, is spare.
#[test]
fn scratch_is_made_close_to_its_ask() {
    let mib = 1_u64 << 20;
    assert_eq!(scratch_size(1), mib);
    assert_eq!(scratch_size(mib + 1), 2 * mib);
    assert_eq!(scratch_size(5 * mib), 5 * mib);
    assert_eq!(scratch_size(17 * mib), 18 * mib);
    assert_eq!(scratch_size(65 * mib), 72 * mib);
    assert_eq!(scratch_size(200 * mib + 1), 208 * mib);
    for ask in [mib + 1, 3 * mib + 7, 33 * mib, 129 * mib, 700 * mib] {
        let size = scratch_size(ask);
        assert!(
            size >= ask && size - ask < (ask / 8).max(mib),
            "{ask}: {size}"
        );
    }
}

/// A kept scratch buffer serves an ask when it takes it and is no more
/// than twice what one made for it would be, the smallest such first.
#[test]
fn scratch_takes_the_smallest_kept_that_fits() {
    let mib = 1_u64 << 20;
    let kept = [128 * mib, 8 * mib, 40 * mib, 36 * mib];
    assert_eq!(fitting(kept.into_iter(), 35 * mib), Some(3));
    assert_eq!(fitting(kept.into_iter(), 37 * mib), Some(2));
    assert_eq!(fitting(kept.into_iter(), 3 * mib), None);
    assert_eq!(fitting(kept.into_iter(), 100 * mib), Some(0));
    assert_eq!(fitting(kept.into_iter(), 200 * mib), None);
    assert_eq!(fitting(std::iter::empty(), mib), None);
}

/// Kept scratch past what the pool keeps goes largest first, until the
/// rest are within it.
#[test]
fn scratch_beyond_the_need_goes_largest_first() {
    let mib = 1_u64 << 20;
    let kept = [8 * mib, 128 * mib, 40 * mib, 8 * mib];
    assert_eq!(beyond(&kept, 184 * mib), Vec::<usize>::new());
    assert_eq!(beyond(&kept, 60 * mib), [1]);
    assert_eq!(beyond(&kept, 50 * mib), [1, 2]);
    assert_eq!(beyond(&kept, 0).len(), 4);
}

/// The pool keeps the most scratch out at once over this window and the
/// last, within a thirty-second of the card's line or 256 MiB where none
/// is told; over the line, this window's alone. A burst is forgotten two
/// windows on, and at once after a window passed unseen.
#[test]
fn scratch_kept_follows_the_need_and_the_line() {
    let mib = 1_u64 << 20;
    let gib = 1_u64 << 30;
    let start = Instant::now();
    let mut need = Need::new();
    need.roll(start, 0);
    need.saw(300 * mib);
    assert_eq!(need.kept(None), 256 * mib);
    assert_eq!(need.kept(Some((5 * gib, 6 * gib))), 192 * mib);
    need.roll(start + Duration::from_secs(5), 0);
    need.saw(40 * mib);
    assert_eq!(need.kept(Some((5 * gib, 7 * gib))), 224 * mib);
    assert_eq!(need.kept(Some((8 * gib, 7 * gib))), 40 * mib);
    need.roll(start + Duration::from_secs(10), 40 * mib);
    assert_eq!(need.kept(Some((5 * gib, 7 * gib))), 40 * mib);
    need.roll(start + Duration::from_secs(30), 0);
    assert_eq!(need.kept(None), 0);
}

/// A geometry's transform is given as it comes while every value is
/// finite and within 1e10, 1e10 itself included, and as zeros once one is
/// not.
#[test]
fn transforms_past_bounds_become_zeros() {
    let bytes = |values: [f32; 12]| -> [u8; 48] {
        let mut bytes = [0_u8; 48];
        for (into, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            *into = value.to_le_bytes();
        }
        bytes
    };
    let mut values = [0.0_f32; 12];
    values[0] = 1.0;
    values[5] = 1.0;
    values[10] = 1.0;
    values[3] = -1.0e10;
    assert_eq!(bounded_transform(bytes(values)), bytes(values));
    for unbounded in [f32::NAN, f32::INFINITY, -f32::INFINITY, 2.0e10] {
        values[7] = unbounded;
        assert_eq!(bounded_transform(bytes(values)), [0; 48], "{unbounded}");
    }
}

/// The host builds from 16 and 32-bit indices or none, and from the
/// position formats of DXR 1.1 with their components' bytes, positions of
/// 32-bit floats copied as they are and of two or four 16-bit floats as
/// three 32-bit ones; the console's packed indices as 16-bit ones and its
/// quantised positions of 8 bytes once unpacked; other formats are
/// refused.
#[test]
fn formats_the_host_builds_from() {
    let triangles = |index_format, vertex_format| Triangles {
        index_format,
        vertex_format,
        ..Triangles::default()
    };
    let read = |index_format, vertex_format| {
        shape_of(&triangles(index_format, vertex_format)).map(|shape| {
            let sizes = (shape.index_format.0, shape.index_bytes);
            (
                sizes,
                (shape.component, shape.vertex_bytes),
                (shape.packed, shape.positions == Positions::Quantised),
            )
        })
    };
    assert_eq!(read(57, 6), Ok(((57, 2), (4, 12), (false, false))));
    assert_eq!(read(42, 10), Ok(((42, 4), (2, 8), (false, false))));
    assert_eq!(read(0, 24), Ok(((0, 0), (4, 4), (false, false))));
    assert_eq!(read(0, 49), Ok(((0, 0), (1, 2), (false, false))));
    assert_eq!(read(53, 6), Ok(((57, 2), (4, 12), (true, false))));
    assert_eq!(read(57, 16), Ok(((57, 2), (4, 8), (false, true))));
    assert_eq!(read(41, 6), Err(Refusal::Format));
    assert_eq!(read(57, 2), Err(Refusal::Format));
    let copied =
        |vertex_format| shape_of(&triangles(57, vertex_format)).map(|shape| shape.positions);
    assert_eq!(copied(6), Ok(Positions::Floats));
    assert_eq!(copied(10), Ok(Positions::Halves));
    assert_eq!(copied(34), Ok(Positions::Halves));
    assert_eq!(copied(35), Ok(Positions::Plain));
}

/// What an update must find alike holds the title address of each
/// geometry's indices, spec 15 3.5.5: two bottom levels alike but for
/// where their indices lie differ, so an update from one to the other is
/// built whole; the same address gives the same shape.
#[test]
fn an_update_needs_its_indices_where_they_were() {
    let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        ..D3D12_RAYTRACING_GEOMETRY_DESC::default()
    };
    let ready = |indices: u64| Ready {
        geometries: vec![geometry],
        topology: vec![indices],
        ..Ready::default()
    };
    assert_eq!(ready(0x1000).shape(), ready(0x1000).shape());
    assert_ne!(ready(0x1000).shape(), ready(0x2000).shape());
}

/// An update weighs as one only where the structure standing at its source
/// is one it is built as an update of: of its level, built for updates
/// with its host flags, its call naming the same geometries, whatever
/// their vertices' place. Any other, an update of another geometry's
/// flags, formats, counts, transform or indices' place, of more
/// geometries, with other host flags, of a structure not built for
/// updates or of a top level, is built whole, so it weighs as a build, as
/// a job that is no update or was refused does.
#[test]
fn an_update_weighs_as_one_only_where_it_is_built_as_one() {
    let triangles = Triangles {
        flags: 1,
        index_format: 57,
        vertex_format: 6,
        indices: 3,
        vertices: 3,
        index_buffer: 0x1000,
        vertex_buffer: 0x2000,
        stride: 12,
        ..Triangles::default()
    };
    let at = 0x7000;
    let built = job(at, ALLOW_UPDATE, 0, Inputs::Bottom(vec![triangles]));
    let standing = (false, ALLOW_UPDATE, called_shape(&built));
    let update = |flags, geometries| job(at, flags | UPDATE, at, Inputs::Bottom(geometries));
    assert!(refits(&update(ALLOW_UPDATE, vec![triangles]), standing));
    let moved = Triangles {
        vertex_buffer: 0x3000,
        ..triangles
    };
    assert!(refits(&update(ALLOW_UPDATE, vec![moved]), standing));
    let others = [
        Triangles {
            flags: 0,
            ..triangles
        },
        Triangles {
            index_format: 42,
            ..triangles
        },
        Triangles {
            vertex_format: 10,
            ..triangles
        },
        Triangles {
            indices: 6,
            ..triangles
        },
        Triangles {
            vertices: 4,
            ..triangles
        },
        Triangles {
            transform: Some([0; 48]),
            ..triangles
        },
        Triangles {
            index_buffer: 0x1800,
            ..triangles
        },
    ];
    for other in others {
        assert!(
            !refits(&update(ALLOW_UPDATE, vec![other]), standing),
            "{other:?}"
        );
    }
    assert!(!refits(&update(ALLOW_UPDATE, vec![triangles; 2]), standing));
    assert!(!refits(
        &update(ALLOW_UPDATE | 0x4, vec![triangles]),
        standing
    ));
    assert!(!refits(&update(0, vec![triangles]), (false, 0, standing.2)));
    assert!(!refits(
        &update(ALLOW_UPDATE, vec![triangles]),
        (true, ALLOW_UPDATE, standing.2)
    ));
    assert!(!refits(&built, standing));
    let refused = Job {
        inputs: Err(Refusal::PackedIndices),
        ..update(ALLOW_UPDATE, Vec::new())
    };
    assert!(!refits(&refused, standing));
    let instances = [instance(at), instance(at)];
    let top = Ready {
        top: true,
        instances: 2,
        ..Ready::default()
    };
    assert_eq!(called_shape(&job(at, 0, 0, laid(&instances))), top.shape());
}

/// A structure whose bytes meet another's ends it: the one before it that
/// reaches into it and those starting inside it; those beside it, and the
/// one at its own address, stay.
#[test]
fn structures_over_others_end_them() {
    let book = BTreeMap::from([
        (0x1000_u64, 0x100_u64),
        (0x1100, 0x200),
        (0x1300, 0x100),
        (0x1400, 0x100),
        (0x2000, 0x1000),
    ]);
    let span = |value: &u64| *value;
    let none = Vec::<u64>::new();
    assert_eq!(overlapping(&book, span, (0x1100, 0x200)), none);
    assert_eq!(overlapping(&book, span, (0x1080, 0x100)), [0x1000, 0x1100]);
    assert_eq!(overlapping(&book, span, (0x1200, 0x180)), [0x1100, 0x1300]);
    assert_eq!(overlapping(&book, span, (0x2800, 0x10)), [0x2000]);
    assert_eq!(overlapping(&book, span, (0x1500, 0xB00)), none);
}

/// One triangle of three vertices of 32-bit floats, indexed by 16-bit
/// indices, in the test's own memory `vertices` and `indices`.
fn triangle(vertices: &[f32], indices: &[u16]) -> Triangles {
    Triangles {
        flags: 1,
        index_format: 57,
        vertex_format: 6,
        indices: 3,
        vertices: 3,
        index_buffer: u64::try_from(indices.as_ptr().expose_provenance()).unwrap(),
        vertex_buffer: u64::try_from(vertices.as_ptr().expose_provenance()).unwrap(),
        stride: 12,
        ..Triangles::default()
    }
}

/// An instance of the bottom level at title address `bottom`, with the
/// identity transform and every mask bit.
fn instance(bottom: u64) -> [u8; 64] {
    let mut instance = [0_u8; 64];
    for at in [0, 20, 40] {
        instance[at..at + 4].copy_from_slice(&1.0_f32.to_le_bytes());
    }
    instance[51] = 0xFF;
    instance[56..].copy_from_slice(&bottom.to_le_bytes());
    instance
}

/// The instances in the test's memory `instances`, read on the card from
/// their copy.
fn laid(instances: &[[u8; 64]]) -> Inputs {
    Inputs::Top(Instances {
        at: u64::try_from(instances.as_ptr().expose_provenance()).unwrap(),
        count: u32::try_from(instances.len()).unwrap(),
        read: Vec::new(),
    })
}

/// Brings the copy on the card holding `bytes` bytes of the test's memory
/// at `at` up to date, as a submission does.
fn brought_up(host: &crate::host::Host, at: usize, bytes: usize) {
    let (address, bytes) = (u64::try_from(at).unwrap(), u64::try_from(bytes).unwrap());
    let copy = crate::memory::table::find(host, address, bytes).unwrap();
    assert_eq!(copy.refresh(address, bytes), bytes);
}

/// A job of 4096 bytes at `destination` with the console's `flags`,
/// from `source`, of `inputs`.
fn job(destination: u64, flags: u32, source: u64, inputs: Inputs) -> Job {
    Job {
        destination,
        span: 4096,
        flags,
        source,
        inputs: Ok(inputs),
    }
}

/// Records `jobs` on `list` of `host`, rehydrates when `rehydrate`, as
/// [`record_jobs`] does, and sends what they did to the book, as a
/// submission does.
fn recorded(host: &crate::host::Host, list: &mut HostList, jobs: &[Job], rehydrate: bool) {
    record_jobs(host, list, jobs, rehydrate);
    submitted(list);
}

/// Records on `list` of `host` a copy of the structure at title address
/// `from` to `to`, a compaction when `compact`, as [`record_copy`] does,
/// and sends it to the book, as a submission does.
fn copied_now(
    host: &crate::host::Host,
    list: &mut HostList,
    (to, from): (u64, u64),
    compact: bool,
) {
    record_copy(host, list, (to, from), (compact, None), None);
    submitted(list);
}

/// Runs `list`, closed, alone as a run of the game's queue at `title` the
/// line routed to the host queue `which`.
fn run_routed(host: &crate::host::Host, title: usize, which: HostQueue, mut list: HostList) {
    assert!(list.close().is_ok());
    let run = crate::list::handoff::Run {
        sides: vec![crate::list::handoff::Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    crate::list::beside::routed(title, which, || run.run(host));
}

/// On the card with its second queue: a bottom level built in a run the
/// line routed to the second queue, as a compute queue's runs are, goes to
/// the main queue with its structure work, and a refit of it in a run of
/// the main queue after it reads it built: the card gives it a size within
/// its range, is not removed, and the debug layer says nothing.
#[test]
fn a_compute_runs_build_comes_before_its_refit_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host().filter(|host| host.has_second()) else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let bottom = 0x7E40_0000_0000_u64;
    crate::list::send::wait_sent();
    let mut build = HostList::fresh(host).unwrap();
    let made = job(bottom, ALLOW_UPDATE, 0, Inputs::Bottom(vec![triangles]));
    record_jobs(host, &mut build, &[made], false);
    assert!(build.structure_work().0 > 0);
    let (main, second) = (
        host.last_on(HostQueue::Main),
        host.last_on(HostQueue::Second),
    );
    run_routed(host, 0x5EC2_0000, HostQueue::Second, build);
    crate::list::send::wait_sent();
    assert_eq!(
        host.last_on(HostQueue::Second),
        second,
        "the build went to the second queue"
    );
    assert!(host.last_on(HostQueue::Main) > main);
    let mut refit = HostList::fresh(host).unwrap();
    let update = job(
        bottom,
        ALLOW_UPDATE | UPDATE,
        bottom,
        Inputs::Bottom(vec![triangles]),
    );
    record_jobs(host, &mut refit, &[update], false);
    run_routed(host, 0x5EC2_0100, HostQueue::Main, refit);
    crate::list::send::wait_sent();
    let sizes = sizes_on_the_card(host, HostList::fresh(host).unwrap(), &[bottom]);
    let length = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        book.get(&bottom).unwrap().range.len()
    };
    assert!(sizes[0] > 0 && sizes[0] <= length, "{sizes:?} {length}");
    assert_eq!(host.removed(), None);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The sizes the card gives the structures at title addresses `built`,
/// asked at the end of `list`, which is run and let go.
fn sizes_on_the_card(host: &crate::host::Host, mut list: HostList, built: &[u64]) -> Vec<u64> {
    let gpus: Vec<u64> = built
        .iter()
        .map(|&address| at(address).unwrap().0)
        .collect();
    let sizes = make(host, Kind::Shared, 256).unwrap();
    let asked = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
        DestBuffer: sizes.gpu,
        InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_CURRENT_SIZE,
    };
    let newest = list.newest().cloned().unwrap();
    unsafe { newest.EmitRaytracingAccelerationStructurePostbuildInfo(&raw const asked, &gpus) };
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    let written = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u64>(sizes.cpu),
            built.len(),
        )
    };
    written.to_vec()
}

/// On the card: a top level and the bottom level it names, asked in that
/// order, are built bottom first, the top level holding the bottom level's
/// range among those standing and an instance naming nothing counted by
/// the card once the list ran; an update in place keeps the bottom level's
/// range and weighs as an update, one asked of a structure of another shape
/// is built whole and weighs as a build, a copy clones it into another, and
/// the card gives each a size within its range.
/// A structure refused takes out what stood at its address. The top level
/// is counted with its instances, and counted again as built over one
/// alike when built there again.
#[test]
fn structures_are_built_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let (bottom, top, copied) = (0x7E00_0000_0000_u64, 0x7E00_0010_0000, 0x7E00_0020_0000);
    let (nameless, _) = super::instances::missed();
    let updates = COUNTS[UPDATES].load(Ordering::Relaxed);
    let tops = COUNTS[TOP_BUILDS].load(Ordering::Relaxed);
    let alike = COUNTS[TOP_ALIKE].load(Ordering::Relaxed);
    let named = COUNTS[TOP_INSTANCES].load(Ordering::Relaxed);
    let instances = [instance(bottom), instance(0x7D00_0000)];
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [
        job(top, 0, 0, laid(&instances)),
        job(bottom, ALLOW_UPDATE, 0, Inputs::Bottom(vec![triangles])),
    ];
    recorded(host, &mut list, &jobs, false);
    assert_eq!(COUNTS[TOP_BUILDS].load(Ordering::Relaxed), tops + 1);
    assert_eq!(COUNTS[TOP_INSTANCES].load(Ordering::Relaxed), named + 2);
    assert_eq!(COUNTS[TOP_ALIKE].load(Ordering::Relaxed), alike);
    let (bottom_gpu, bottom_top) = at(bottom).unwrap();
    assert!(!bottom_top && at(top).unwrap().1);
    {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let held = book.get(&top).unwrap().held.clone().unwrap();
        assert!(held.ranges().contains(&bottom_gpu));
    }
    let update = job(
        bottom,
        ALLOW_UPDATE | UPDATE,
        bottom,
        Inputs::Bottom(vec![triangles]),
    );
    let calling = Calling {
        host,
        list: &mut list,
    };
    assert!(calling.weigh(&update).1);
    recorded(host, &mut list, &[update], false);
    assert_eq!(at(bottom).unwrap().0, bottom_gpu);
    assert_eq!(COUNTS[UPDATES].load(Ordering::Relaxed), updates + 1);
    let builds = COUNTS[BUILDS].load(Ordering::Relaxed);
    let reshaped = job(
        bottom,
        ALLOW_UPDATE | UPDATE,
        bottom,
        Inputs::Bottom(vec![Triangles {
            flags: 0,
            ..triangles
        }]),
    );
    let calling = Calling {
        host,
        list: &mut list,
    };
    assert!(!calling.weigh(&reshaped).1);
    recorded(host, &mut list, &[reshaped], false);
    assert_eq!(COUNTS[UPDATES].load(Ordering::Relaxed), updates + 1);
    assert_eq!(COUNTS[BUILDS].load(Ordering::Relaxed), builds + 1);
    copied_now(host, &mut list, (copied, bottom), false);
    let (copy_gpu, copy_top) = at(copied).unwrap();
    assert!(!copy_top && copy_gpu != bottom_gpu);
    let built = [bottom, top, copied];
    brought_up(
        host,
        instances.as_ptr().expose_provenance(),
        size_of_val(&instances),
    );
    let sizes = sizes_on_the_card(host, list, &built);
    assert_eq!(super::instances::missed().0.wrapping_sub(nameless), 1);
    let lengths = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        built.map(|address| book.get(&address).unwrap().range.len())
    };
    for (size, len) in sizes.iter().zip(lengths) {
        assert!(*size > 0 && *size <= len, "{sizes:?} {lengths:?}");
    }
    let mut list = HostList::fresh(host).unwrap();
    let refused = Job {
        inputs: Err(Refusal::PackedIndices),
        ..job(copied, 0, 0, Inputs::Bottom(Vec::new()))
    };
    recorded(host, &mut list, &[refused], false);
    assert_eq!(at(copied), None);
    recorded(host, &mut list, &[job(top, 0, 0, laid(&instances))], false);
    assert_eq!(COUNTS[TOP_BUILDS].load(Ordering::Relaxed), tops + 2);
    assert_eq!(COUNTS[TOP_ALIKE].load(Ordering::Relaxed), alike + 1);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a bottom level of the console's packed indices and
/// quantised positions is built from what the passes unpack, each counted.
#[test]
fn packed_geometries_are_built_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let packed: [u32; 11] = [
        1,
        2,
        0,
        0,
        0,
        0,
        0,
        (1 << 7) | (2 << 14),
        2 | (1 << 7) | (3 << 14),
        1 << 16,
        2 | (3 << 16),
    ];
    let floats = [0.0_f32, 0.0, 0.0].map(f32::to_bits);
    let scale = [1.0_f32, 1.0, 1.0].map(f32::to_bits);
    let mut quantised = floats.to_vec();
    quantised.extend([2, scale[0], scale[1], scale[2], 0]);
    quantised.extend([0, 0, 1 << 8, 0, 0, 1, 1 << 8, 1]);
    let address = |words: &[u32]| u64::try_from(words.as_ptr().expose_provenance()).unwrap();
    let triangles = Triangles {
        flags: 1,
        index_format: 53,
        vertex_format: 16,
        indices: 6,
        vertices: 4,
        index_buffer: address(&packed),
        vertex_buffer: address(&quantised) + 32,
        stride: 8,
        ..Triangles::default()
    };
    let destination = 0x7E00_0030_0000_u64;
    let indices = COUNTS[UNPACKED_INDICES].load(Ordering::Relaxed);
    let positions = COUNTS[UNPACKED_POSITIONS].load(Ordering::Relaxed);
    let mut list = HostList::fresh(host).unwrap();
    let built = job(destination, 0, 0, Inputs::Bottom(vec![triangles]));
    recorded(host, &mut list, &[built], false);
    assert!(at(destination).is_some());
    assert_eq!(
        COUNTS[UNPACKED_INDICES].load(Ordering::Relaxed),
        indices + 1
    );
    assert_eq!(
        COUNTS[UNPACKED_POSITIONS].load(Ordering::Relaxed),
        positions + 1
    );
    let sizes = sizes_on_the_card(host, list, &[destination]);
    assert!(sizes[0] > 0, "{sizes:?}");
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a bottom level whose 16-bit indices name a vertex past its
/// count and whose float positions hold an infinity, a NaN and a coordinate
/// past 1e10 is built from the copies the passes write: counted as passing
/// its count, its indices and positions as copied, and the card gives it a
/// size; the debug layer says nothing. Given the title's own, the card's
/// builder would read past the vertices and meet positions it cannot bound.
#[test]
fn unsafe_geometries_are_built_safe_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [
        0.0_f32,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        f32::INFINITY,
        0.0,
        0.0,
        0.0,
        f32::NAN,
        0.0,
        0.0,
        0.0,
        1.0e30,
    ];
    let indices = [0_u16, 1, 2, 3, 4, 5, 0, 1, 9, 0];
    let triangles = Triangles {
        indices: 9,
        vertices: 6,
        ..triangle(&vertices, &indices)
    };
    let destination = 0x7E00_0040_0000_u64;
    let given = GIVEN.each_ref().map(|count| count.load(Ordering::Relaxed));
    let mut list = HostList::fresh(host).unwrap();
    let built = job(destination, 0, 0, Inputs::Bottom(vec![triangles]));
    recorded(host, &mut list, &[built], false);
    assert!(at(destination).is_some());
    let now = GIVEN.each_ref().map(|count| count.load(Ordering::Relaxed));
    assert_eq!(now[PAST], given[PAST] + 1);
    assert_eq!(now[COPIED_INDICES], given[COPIED_INDICES] + 1);
    assert_eq!(now[COPIED_FLOATS], given[COPIED_FLOATS] + 1);
    let sizes = sizes_on_the_card(host, list, &[destination]);
    assert!(sizes[0] > 0, "{sizes:?}");
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a structure ends when the title gives its memory back,
/// and every structure in a block of structure memory when the block goes
/// back; one elsewhere stays. The block lies at addresses of its own: a
/// bottom level another test left standing at its address would make the
/// block given back its first range alone (`RAVANA_RT_FIRST_RANGES`).
#[test]
fn structures_end_with_their_memory() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let block = 0x7D60_0000_0000_u64;
    let (first, second, apart) = (block + 0x1000, block + 0x3000, block + 0x10_0000);
    block_made(block, 0x8000);
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [first, second, apart].map(|at| job(at, 0, 0, Inputs::Bottom(vec![triangles])));
    recorded(host, &mut list, &jobs, false);
    assert!(
        [first, second, apart]
            .iter()
            .all(|&address| at(address).is_some())
    );
    given_back(apart);
    assert_eq!(at(apart), None);
    assert!(at(first).is_some() && at(second).is_some());
    given_back(block);
    assert_eq!((at(first), at(second)), (None, None));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A rehydrate of `triangles` at `destination`, given the least bytes, as
/// the title's prebuilt bottom levels in streamed memory are.
fn prebuilt(destination: u64, triangles: Triangles) -> Job {
    Job {
        span: crate::rays::ALIGNMENT,
        ..job(destination, 0, 0, Inputs::Bottom(vec![triangles]))
    }
}

/// On the card: bottom levels the title rehydrates into streamed memory
/// end as that memory is released. One sent before the release ends, and
/// its range goes once its list is let go; one whose call came before the
/// release, its list sent after, ends once that list is sent; one
/// rehydrated at a released address by a call after the release, its list
/// sent before the release's turn, stands; one beside the range stands; a
/// build held there for a later frame is dropped at the release. With
/// `RAVANA_RT_STREAMED_RELEASES=0` every one stands, its range with it,
/// and the held build still waits, as before: a session's worth of
/// prebuilt bottom levels stood so for good.
#[test]
fn prebuilt_bottom_levels_end_with_their_streamed_memory_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let after = |base: u64| {
        let (first, second, held, gone, beside) = (
            base + 0x100,
            base + 0x4100,
            base + 0x8100,
            base + 0xC100,
            base + 0x10_0100,
        );
        let mut standing = HostList::fresh(host).unwrap();
        let jobs = [first, gone, beside].map(|address| prebuilt(address, triangles));
        recorded(host, &mut standing, &jobs, true);
        ran(host, standing);
        let range = {
            let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::downgrade(&book.get(&gone).unwrap().range)
        };
        super::OVER_TARGET_TESTED.set(true);
        crate::frame_begun();
        let mut holding = HostList::fresh(host).unwrap();
        super::called(host, &mut holding, vec![prebuilt(held, triangles)], true);
        submitted(&mut holding);
        ran(host, holding);
        super::OVER_TARGET_TESTED.set(false);
        let waited = super::budget::waits_within(held, held + 1);
        let call = super::order::called();
        let mut late = HostList::fresh(host).unwrap();
        super::book::calling(&mut late, call);
        record_jobs(host, &mut late, &[prebuilt(second, triangles)], true);
        super::released(base, 0x1_0000);
        let still = at(gone).is_some();
        let again = super::order::called();
        let mut anew = HostList::fresh(host).unwrap();
        super::book::calling(&mut anew, again);
        record_jobs(host, &mut anew, &[prebuilt(first, triangles)], true);
        submitted(&mut anew);
        submitted(&mut late);
        ran(host, anew);
        ran(host, late);
        let found = [first, second, gone, beside].map(|address| at(address).is_some());
        let waits = super::budget::waits_within(held, held + 1);
        super::budget::forget(base, base + 0x20_0000);
        ((waited, still), found, waits, range.upgrade().is_none())
    };
    let ended = COUNTS[super::ENDED_WITH_STREAMED].load(Ordering::Relaxed);
    assert_eq!(
        after(0x7B10_0000_0000),
        ((true, true), [true, false, false, true], false, true)
    );
    assert_eq!(
        COUNTS[super::ENDED_WITH_STREAMED].load(Ordering::Relaxed),
        ended + 2
    );
    super::STREAMED_KEPT_TESTED.set(true);
    let kept = after(0x7B10_1000_0000);
    super::STREAMED_KEPT_TESTED.set(false);
    assert_eq!(kept, ((true, true), [true, true, true, true], true, false));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// Whether a block of structure memory stands at title address `block`.
fn a_block_at(block: u64) -> bool {
    BLOCKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&block)
}

/// On the card: memory given back at the address of a block where a bottom
/// level stands while the block holds others ends that bottom level alone
/// and the block stays, as the title's arena gives back the first range it
/// hands out, which lies at its block's address; a top level built after
/// names the others and finds them, and the block given back once nothing
/// stands at its address ends them with it. A block holding a top level or
/// a bottom level at its address and nothing more goes whole with it. With
/// `RAVANA_RT_FIRST_RANGES=0` the first range given back ends the whole
/// block, as before, and the top level built after finds nothing.
#[test]
fn a_blocks_first_range_ends_alone_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let found_after_first = |arena: u64| {
        let (first, second, third) = (arena, arena + 0x1000, arena + 0x3000);
        block_made(arena, 0x8000);
        let mut builds = HostList::fresh(host).unwrap();
        let jobs = [first, second, third]
            .map(|address| job(address, 0, 0, Inputs::Bottom(vec![triangles])));
        recorded(host, &mut builds, &jobs, false);
        ran(host, builds);
        given_back(first);
        let instances = [instance(second), instance(third)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(
            host,
            &mut tops,
            &[job(arena + 0x20_0000, 0, 0, laid(&instances))],
            false,
        );
        ran(host, tops);
        let standing = [first, second, third].map(|address| at(address).is_some());
        (
            standing,
            a_block_at(arena),
            super::instances::missed().0.wrapping_sub(missed),
        )
    };
    let arena = 0x7EF0_0000_0000_u64;
    let alone = COUNTS[super::FIRST_RANGES_ALONE].load(Ordering::Relaxed);
    assert_eq!(found_after_first(arena), ([false, true, true], true, 0));
    assert_eq!(
        COUNTS[super::FIRST_RANGES_ALONE].load(Ordering::Relaxed),
        alone + 1
    );
    given_back(arena + 0x1000);
    given_back(arena);
    assert_eq!((at(arena + 0x3000), a_block_at(arena)), (None, false));
    let (top_block, single) = (0x7EF0_0200_0000_u64, 0x7EF0_0300_0000_u64);
    block_made(top_block, 0x4000);
    block_made(single, 0x2000);
    let mut lone = HostList::fresh(host).unwrap();
    let jobs = [
        job(top_block, 0, 0, Inputs::Top(Instances::default())),
        job(single, 0, 0, Inputs::Bottom(vec![triangles])),
    ];
    recorded(host, &mut lone, &jobs, false);
    ran(host, lone);
    given_back(top_block);
    given_back(single);
    assert_eq!(
        (at(top_block), at(single)),
        (None, None),
        "a block holding one structure at its address goes with it"
    );
    assert!(!a_block_at(top_block) && !a_block_at(single));
    super::WHOLE_BLOCKS_TESTED.set(true);
    let whole = found_after_first(0x7EF0_0100_0000);
    super::WHOLE_BLOCKS_TESTED.set(false);
    assert_eq!(whole, ([false, false, false], false, 2));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: memory given back at the address of the title's arena,
/// where nothing stands while the arena holds other bottom levels, as when
/// the build of its first range was refused or ended before, ends nothing
/// and keeps the arena where the arena says the address is a range it
/// handed out; untold, it is judged the whole block, every bottom level in
/// it ending and the arena no longer among the blocks, as in a two-hour
/// play log at its 27th minute. A block given back where the arena says it
/// handed out no range there goes whole, a bottom level at its address and
/// one past it too; untold, that one is judged a first range alone and the
/// block stays.
#[test]
fn the_arenas_word_tells_a_first_range_from_its_block_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let built = |at: u64| job(at, 0, 0, Inputs::Bottom(vec![triangles]));
    let empty_base = |arena: u64, told: super::Told| {
        block_made(arena, 0x8000);
        let mut list = HostList::fresh(host).unwrap();
        recorded(
            host,
            &mut list,
            &[built(arena + 0x1000), built(arena + 0x3000)],
            false,
        );
        ran(host, list);
        super::given_back_told(arena, told);
        let standing = [arena + 0x1000, arena + 0x3000].map(|address| at(address).is_some());
        (standing, a_block_at(arena))
    };
    let alone = COUNTS[super::FIRST_RANGES_ALONE].load(Ordering::Relaxed);
    assert_eq!(
        empty_base(0x7B20_0000_0000, super::Told::Range),
        ([true, true], true)
    );
    assert_eq!(
        COUNTS[super::FIRST_RANGES_ALONE].load(Ordering::Relaxed),
        alone + 1
    );
    assert_eq!(
        empty_base(0x7B20_0100_0000, super::Told::Unknown),
        ([false, false], false)
    );
    let whole_block = |block: u64, told: super::Told| {
        block_made(block, 0x8000);
        let mut list = HostList::fresh(host).unwrap();
        recorded(
            host,
            &mut list,
            &[built(block), built(block + 0x2000)],
            false,
        );
        ran(host, list);
        super::given_back_told(block, told);
        let standing = [block, block + 0x2000].map(|address| at(address).is_some());
        (standing, a_block_at(block))
    };
    assert_eq!(
        whole_block(0x7B20_0200_0000, super::Told::Elsewhere),
        ([false, false], false)
    );
    assert_eq!(
        whole_block(0x7B20_0300_0000, super::Told::Unknown),
        ([false, true], true)
    );
    for block in [0x7B20_0000_0000_u64, 0x7B20_0300_0000] {
        given_back(block + 0x1000);
        given_back(block + 0x2000);
        given_back(block + 0x3000);
        given_back(block);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The ranges the title's arena handed out as a test tells them: 1 KiB at
/// each address from `0x7B40_0000_0000` on, none elsewhere.
fn kibibyte_ranges(at: u64) -> Option<u64> {
    (0x7B40_0000_0000..0x7B40_0001_0000)
        .contains(&at)
        .then_some(0x400)
}

/// On the card: two bottom levels the title builds side by side in its
/// arena, the size told for their shape past the ranges the arena handed
/// out, both stand where each spans its range as the arena tells it, and
/// so does a copy into the arena and a bottom level built beside it; a top
/// level naming them all finds them all. Each spanning the size told for
/// its shape, as before, the one put after takes out the one before it as
/// put over its bytes, counted, the copy of one taken out is refused, and
/// the top level finds those three nowhere: in play logs with hardware rays
/// such bottom levels went on being named and stayed missing, a fifth of
/// all instances naming nothing.
#[test]
fn bottom_levels_side_by_side_in_the_arena_stand_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let built = |at: u64| job(at, 0, 0, Inputs::Bottom(vec![triangles]));
    let side_by_side = |base: u64, told: bool| {
        super::SPANS_TESTED.set(told.then_some(kibibyte_ranges as fn(u64) -> Option<u64>));
        let (first, second, copy, beside) = (base, base + 0x400, base + 0x800, base + 0xC00);
        let mut list = HostList::fresh(host).unwrap();
        recorded(host, &mut list, &super::spanned(vec![built(first)]), false);
        recorded(host, &mut list, &super::spanned(vec![built(second)]), false);
        let span = super::arena_span(copy);
        record_copy(host, &mut list, (copy, first), (false, span), None);
        submitted(&mut list);
        recorded(host, &mut list, &super::spanned(vec![built(beside)]), false);
        ran(host, list);
        super::SPANS_TESTED.set(None);
        let instances = [first, second, copy, beside].map(instance);
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(
            host,
            &mut tops,
            &[job(base + 0x10_0000, 0, 0, laid(&instances))],
            false,
        );
        ran(host, tops);
        let standing = [first, second, copy, beside].map(|address| at(address).is_some());
        for address in [first, second, copy, beside, base + 0x10_0000] {
            given_back(address);
        }
        (standing, super::instances::missed().0.wrapping_sub(missed))
    };
    let (spanned, smaller) = (
        super::ARENA_SPANNED[0].load(Ordering::Relaxed),
        super::ARENA_SPANNED[1].load(Ordering::Relaxed),
    );
    assert_eq!(
        side_by_side(0x7B40_0000_0000, true),
        ([true, true, true, true], 0)
    );
    assert_eq!(
        [
            super::ARENA_SPANNED[0].load(Ordering::Relaxed),
            super::ARENA_SPANNED[1].load(Ordering::Relaxed),
        ],
        [spanned + 4, smaller + 3]
    );
    let evicted = super::nameless::evictions().0[0];
    assert_eq!(
        side_by_side(0x7B40_1000_0000, false),
        ([false, false, false, true], 3)
    );
    assert_eq!(super::nameless::evictions().0[0], evicted + 2);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The mark of the slot of the range the bottom level at title address
/// `at` lies in: the frame a top level last named it, or that it was made.
fn mark_of(at: u64) -> Option<u32> {
    let slot = BOOK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&at)?
        .range
        .slot();
    super::stamps::marked(slot)
}

/// Records and runs on `host` a top level at title address `top` whose one
/// instance names the bottom level at `bottom`.
fn named_by(host: &crate::host::Host, top: u64, bottom: u64) {
    let instances = [instance(bottom)];
    brought_up(
        host,
        instances.as_ptr().expose_provenance(),
        size_of_val(&instances),
    );
    let mut tops = HostList::fresh(host).unwrap();
    recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
    ran(host, tops);
}

/// On the card: a bottom level's mark is the frame it was made at until a
/// top level names it, then the frame that top level was recorded at; one
/// no top level names keeps the frame it was made at.
#[test]
fn instances_mark_the_bottom_levels_they_name_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let (named, unnamed, top) = (0x7B50_0000_0000_u64, 0x7B50_0000_1000, 0x7B50_0010_0000);
    crate::frame_begun();
    let made = super::stamps::mark_now();
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [named, unnamed].map(|at| job(at, 0, 0, Inputs::Bottom(vec![triangles])));
    recorded(host, &mut list, &jobs, false);
    ran(host, list);
    for _ in 0..5 {
        crate::frame_begun();
    }
    let recording = super::stamps::mark_now();
    named_by(host, top, named);
    assert_eq!(
        (mark_of(named), mark_of(unnamed)),
        (Some(recording), Some(made))
    );
    assert_ne!(made, recording);
    for address in [named, unnamed, top] {
        given_back(address);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: asked to let go of room, a bottom level no top level named
/// for the frames asked goes and one named lately stays, counted; a top
/// level naming the one let go names nothing, and at the next frame's call
/// it is built again first, counted, and found. Not asked, as with
/// `RAVANA_RT_EVICT_UNNAMED=0`, every one stays.
#[test]
fn unnamed_bottom_levels_go_for_room_and_come_back_named_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let (kept, gone) = (0x7B50_0100_0000_u64, 0x7B50_0100_1000);
    let (first_top, second_top) = (0x7B50_0110_0000_u64, 0x7B50_0120_0000);
    super::budget::forget(0, u64::MAX);
    crate::frame_begun();
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [kept, gone].map(|at| job(at, 0, 0, Inputs::Bottom(vec![triangles])));
    recorded(host, &mut list, &jobs, false);
    ran(host, list);
    for _ in 0..5 {
        crate::frame_begun();
    }
    named_by(host, first_top, kept);
    crate::frame_begun();
    super::evict::run();
    assert!(at(kept).is_some() && at(gone).is_some());
    let ([let_go, _, again], _) = super::evict::figures();
    super::evict::TESTED.set(Some((u64::MAX, 3)));
    super::evict::run();
    super::evict::TESTED.set(None);
    assert_eq!((at(kept).is_some(), at(gone).is_some()), (true, false));
    assert!(super::evict::figures().0[0] > let_go);
    let missed = super::instances::missed().0;
    named_by(host, second_top, gone);
    assert_eq!(super::instances::missed().0.wrapping_sub(missed), 1);
    crate::frame_begun();
    let mut call = HostList::fresh(host).unwrap();
    super::called(host, &mut call, Vec::new(), false);
    submitted(&mut call);
    ran(host, call);
    assert!(at(gone).is_some());
    assert!(super::evict::figures().0[2] > again);
    for address in [kept, gone, first_top, second_top] {
        given_back(address);
    }
    super::budget::forget(0, u64::MAX);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a copy the title calls before it gives back its source's
/// memory, recorded and sent after the give-back, as the list threads and
/// the submission line run behind the title, still copies the source,
/// which ends once the copy's list is sent; a top level built after names
/// the copy and finds it. With `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` the source
/// ends at the give-back's call, the copy is refused for want of a source
/// and the top level finds nothing.
#[test]
fn a_copy_called_before_its_source_is_given_back_copies_it_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let copied_after = |base: u64| {
        let (source, copy, top) = (base, base + 0x10_0000, base + 0x20_0000);
        let mut builds = HostList::fresh(host).unwrap();
        let built = job(source, 0, 0, Inputs::Bottom(vec![triangles]));
        recorded(host, &mut builds, &[built], false);
        ran(host, builds);
        let call = super::order::called();
        given_back(source);
        let kept = at(source).is_some();
        let mut copies = HostList::fresh(host).unwrap();
        super::book::calling(&mut copies, call);
        copied_now(host, &mut copies, (copy, source), false);
        ran(host, copies);
        let instances = [instance(copy)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
        ran(host, tops);
        (
            kept,
            at(source).is_some(),
            at(copy).is_some(),
            super::instances::missed().0.wrapping_sub(missed),
        )
    };
    assert_eq!(copied_after(0x7D10_0000_0000), (true, false, true, 0));
    super::order::AT_CALL_TESTED.set(true);
    let at_call = copied_after(0x7D10_1000_0000);
    super::order::AT_CALL_TESTED.set(false);
    assert_eq!(at_call, (false, false, false, 1));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a copy whose source the frame's budget gave on another
/// list not sent yet, recorded and sent before that list, builds the
/// source again on its own list first, counted, and copies it; a top level
/// built after names the copy and finds it, and once the other list is
/// sent nothing is noted of it. With `RAVANA_RT_COPY_SOURCES_AGAIN=0` the
/// copy is refused for want of a source and the top level finds nothing.
#[test]
fn a_copy_whose_source_waits_on_another_list_builds_it_again_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let copied = |base: u64| {
        let (source, copy, top) = (base, base + 0x10_0000, base + 0x20_0000);
        let held: super::budget::Held = (
            job(source, 0, 0, Inputs::Bottom(vec![triangles])),
            false,
            None,
        );
        let mut given = HostList::fresh(host).unwrap();
        record_given(host, &mut given, vec![(&held.0, None)], false);
        super::book::handed(&mut given, std::slice::from_ref(&held));
        let again = COUNTS[super::SOURCES_AGAIN_BUILT].load(Ordering::Relaxed);
        let mut copies = HostList::fresh(host).unwrap();
        copied_now(host, &mut copies, (copy, source), false);
        let built_again = COUNTS[super::SOURCES_AGAIN_BUILT].load(Ordering::Relaxed) - again;
        submitted(&mut given);
        let noted = super::book::handed_elsewhere(&copies, source).is_some();
        ran(host, copies);
        ran(host, given);
        let instances = [instance(copy)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
        ran(host, tops);
        (
            built_again,
            noted,
            at(copy).is_some(),
            super::instances::missed().0.wrapping_sub(missed),
        )
    };
    assert_eq!(copied(0x7D50_0000_0000), (1, false, true, 0));
    super::SOURCES_LEFT_TESTED.set(true);
    let left = copied(0x7D50_1000_0000);
    super::SOURCES_LEFT_TESTED.set(false);
    assert_eq!(left, (0, false, false, 1));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// Where a copy's source stands as the copy's list records it.
#[derive(Debug, Clone, Copy)]
enum Standing {
    /// Built at its call on another list, not sent yet.
    Unsent,
    /// Asked on another list whose calls are not applied yet.
    Unapplied,
    /// Waiting for a later frame, then dropped as the title gave its
    /// memory back after the copy's call.
    GivenBack,
}

/// On the card: a copy whose source no list it may read holds as its list
/// records it, the source built at its call on another list not sent yet,
/// asked on a list whose calls are not applied yet, or waiting for a later
/// frame and dropped as the title gave its memory back after the copy's
/// call, builds the source first on its own list from the job the title
/// asked there before the copy's call, counted, and copies it; a top level
/// built after names the copy and finds it, the copy's list run before the
/// other. With `RAVANA_RT_COPY_SOURCES_ASKED=0` each copy is refused for
/// want of a source and the top level finds nothing.
#[test]
fn a_copy_builds_the_source_the_title_asked_before_it_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let copied = |base: u64, standing: Standing| {
        let (source, copy, top) = (base, base + 0x10_0000, base + 0x20_0000);
        let built = job(source, 0, 0, Inputs::Bottom(vec![triangles]));
        super::asked::asked(std::slice::from_ref(&built), false);
        let mut builds = HostList::fresh(host).unwrap();
        match standing {
            Standing::Unsent => record_jobs(host, &mut builds, std::slice::from_ref(&built), false),
            Standing::Unapplied => {}
            Standing::GivenBack => {
                super::OVER_TARGET_TESTED.set(true);
                crate::frame_begun();
                super::called(host, &mut builds, vec![built.clone()], false);
                super::OVER_TARGET_TESTED.set(false);
                submitted(&mut builds);
            }
        }
        let call = super::order::called();
        let asked = super::asked::copied((copy, source), None);
        if matches!(standing, Standing::GivenBack) {
            given_back(source);
        }
        let before = COUNTS[super::SOURCES_ASKED_BUILT].load(Ordering::Relaxed);
        let mut copies = HostList::fresh(host).unwrap();
        super::book::calling(&mut copies, call);
        record_copy(
            host,
            &mut copies,
            (copy, source),
            (false, None),
            asked.as_deref(),
        );
        let built_asked = COUNTS[super::SOURCES_ASKED_BUILT].load(Ordering::Relaxed) - before;
        submitted(&mut copies);
        ran(host, copies);
        if matches!(standing, Standing::Unapplied) {
            record_jobs(host, &mut builds, std::slice::from_ref(&built), false);
        }
        submitted(&mut builds);
        ran(host, builds);
        let instances = [instance(copy)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
        ran(host, tops);
        super::asked::forget(base, base + 0x30_0000);
        (
            built_asked,
            at(copy).is_some(),
            super::instances::missed().0.wrapping_sub(missed),
        )
    };
    let all = [Standing::Unsent, Standing::Unapplied, Standing::GivenBack];
    let mut base = 0x7D80_0000_0000;
    for standing in all {
        assert_eq!(copied(base, standing), (1, true, 0), "{standing:?}");
        base += 0x1000_0000;
    }
    super::asked::UNASKED_TESTED.set(true);
    let unasked: Vec<(u64, bool, u32)> = all
        .iter()
        .map(|&standing| {
            base += 0x1000_0000;
            copied(base, standing)
        })
        .collect();
    super::asked::UNASKED_TESTED.set(false);
    assert_eq!(unasked, [(0, false, 1); 3]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// Where a bottom level the title asked before giving its memory back
/// waits as the give-back is called.
#[derive(Debug, Clone, Copy)]
enum Waited {
    /// In its list's calls, applied only after the give-back's call, then
    /// held for a later frame.
    Unapplied,
    /// Held for a later frame in a block the title's arena then gives back
    /// whole, while a call made before the give-back is still open.
    InBlock,
}

/// On the card: a bottom level the title asks before it gives that memory
/// back never stands after the give-back, wherever it waited. One whose
/// call Ravana applies only after the give-back's call is dropped as it
/// is applied, so the bottom level the title builds there after the
/// give-back stands once a later frame's call is sent; one waiting for a
/// later frame in a block the title's arena gives back whole, while a call
/// made before the give-back is open, is dropped as that later call would
/// give it, so nothing stands in the block. Each is counted. With
/// `RAVANA_RT_GIVE_BACKS_WIN=0` each goes at the later frame's call and
/// stands after the give-back: over the newer bottom level at its address,
/// or alone in the block given back.
#[test]
fn a_bottom_level_asked_before_its_memory_went_back_never_stands_after_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let built = |at: u64| job(at, 0, 0, Inputs::Bottom(vec![triangles]));
    let held = |list: &mut HostList, at: u64| {
        super::OVER_TARGET_TESTED.set(true);
        crate::frame_begun();
        super::called(host, list, vec![built(at)], false);
        super::OVER_TARGET_TESTED.set(false);
        submitted(list);
    };
    let stood = |base: u64, waited: Waited| {
        let (address, top) = (base + 0x1000, base + 0x10_0000);
        let gone = super::budget::gone();
        let open = matches!(waited, Waited::InBlock).then(|| {
            block_made(base, 0x8000);
            super::order::called()
        });
        let first = super::order::called();
        let mut stale = HostList::fresh(host).unwrap();
        super::book::calling(&mut stale, first);
        let newer = match waited {
            Waited::Unapplied => {
                given_back(address);
                let second = super::order::called();
                let mut fresh = HostList::fresh(host).unwrap();
                super::book::calling(&mut fresh, second);
                record_jobs(host, &mut fresh, &[built(address)], false);
                submitted(&mut fresh);
                ran(host, fresh);
                let newer = at(address);
                held(&mut stale, address);
                newer
            }
            Waited::InBlock => {
                held(&mut stale, address);
                super::given_back_told(base, super::Told::Elsewhere);
                None
            }
        };
        ran(host, stale);
        crate::frame_begun();
        let instances = [instance(address)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let third = super::order::called();
        let mut later = HostList::fresh(host).unwrap();
        super::book::calling(&mut later, third);
        super::called(
            host,
            &mut later,
            vec![job(top, 0, 0, laid(&instances))],
            false,
        );
        submitted(&mut later);
        ran(host, later);
        drop(open);
        super::budget::forget(base, base + 0x8000);
        (super::budget::gone() - gone, at(address) == newer)
    };
    let both = [Waited::Unapplied, Waited::InBlock];
    let mut base = 0x7D90_0000_0000;
    for waited in both {
        assert_eq!(stood(base, waited), (1, true), "{waited:?}");
        base += 0x1000_0000;
    }
    super::order::LOST_TESTED.set(true);
    let lost: Vec<(u64, bool)> = both
        .iter()
        .map(|&waited| {
            base += 0x1000_0000;
            stood(base, waited)
        })
        .collect();
    super::order::LOST_TESTED.set(false);
    assert_eq!(lost, [(0, false); 2]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card, with the card past its memory target and host structures'
/// own memory with room, as after a load fills the card with textures: a
/// bottom level held for memory, named by a top level that finds it
/// unbuilt, goes at the next frame's call past the target, counted, and
/// the top level that call builds finds it. With
/// `RAVANA_RT_NAMED_PAST_TARGET=0` it stays waiting while the card stays
/// past its target, and the top level finds nothing.
#[test]
fn a_held_bottom_level_top_levels_name_goes_past_the_cards_target_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let found = |base: u64| {
        let (bottom, top) = (base, base + 0x10_0000);
        super::OVER_TARGET_TESTED.set(true);
        crate::frame_begun();
        let mut held = HostList::fresh(host).unwrap();
        let built = job(bottom, 0, 0, Inputs::Bottom(vec![triangles]));
        super::called(host, &mut held, vec![built], false);
        let waiting = super::budget::waits_within(bottom, bottom + 1);
        submitted(&mut held);
        ran(host, held);
        let instances = [instance(bottom)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
        ran(host, tops);
        let named = super::instances::missed().0.wrapping_sub(missed);
        crate::frame_begun();
        let past = super::budget::memory_figures()[3];
        let missed = super::instances::missed().0;
        let mut next = HostList::fresh(host).unwrap();
        super::called(
            host,
            &mut next,
            vec![job(top, 0, 0, laid(&instances))],
            false,
        );
        submitted(&mut next);
        ran(host, next);
        super::OVER_TARGET_TESTED.set(false);
        super::budget::forget(bottom, bottom + 1);
        (
            waiting,
            named,
            super::budget::memory_figures()[3] - past,
            super::instances::missed().0.wrapping_sub(missed),
            at(bottom).is_some(),
        )
    };
    assert_eq!(found(0x7D70_0000_0000), (true, 1, 1, 0, true));
    super::budget::NAMED_HELD_TESTED.set(true);
    let held = found(0x7D70_1000_0000);
    super::budget::NAMED_HELD_TESTED.set(false);
    assert_eq!(held, (true, 1, 0, 1, false));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card, host structures' memory bound at what they take now: the
/// bytes their buffers hold free rise by a range let go and fall by one
/// taken; a bottom level asked with a buffer's worth and more free in
/// their buffers and a chunk's worth and more free in the pool of copies
/// adds no memory, so it goes at its call, built; weighed by all the
/// memory it is reckoned to take (`RAVANA_RT_FREE_ROOM=0`) it waits for a
/// later frame, as before, though it would have added none.
#[test]
fn a_build_into_free_room_goes_at_its_bound_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    super::budget::forget(0, u64::MAX);
    super::positions::UNTRIMMED_TESTED.set(true);
    let made = super::slabs::bytes();
    let mut taken = Vec::new();
    while super::slabs::bytes() < made + 2 * super::slabs::SLAB {
        taken.push(super::slabs::take(host, 16 << 20).unwrap());
    }
    let spare = super::slabs::spare();
    let len = taken.pop().map(|one| one.len()).unwrap();
    assert_eq!(super::slabs::spare(), spare + len);
    let holding = taken.pop().unwrap();
    drop(taken);
    drop(super::positions::take(host, 3 * super::reserved::CHUNK));
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let asked = |address: u64| {
        let built = job(address, 0, 0, Inputs::Bottom(vec![triangles]));
        super::BOUND_TESTED.set(Some(super::card_bytes()));
        crate::frame_begun();
        let mut list = HostList::fresh(host).unwrap();
        super::called(host, &mut list, vec![built], false);
        submitted(&mut list);
        ran(host, list);
        super::BOUND_TESTED.set(None);
        let found = (
            at(address).is_some(),
            super::budget::waits_within(address, address + 1),
        );
        super::budget::forget(address, address + 1);
        found
    };
    assert_eq!(asked(0x7B30_0000_0000), (true, false));
    super::FREE_ROOM_LEFT_TESTED.set(true);
    let whole = asked(0x7B30_0100_0000);
    super::FREE_ROOM_LEFT_TESTED.set(false);
    assert_eq!(whole, (false, true));
    drop(holding);
    given_back(0x7B30_0000_0000);
    super::positions::UNTRIMMED_TESTED.set(false);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a top level the title calls before it gives back the
/// memory of the bottom level its instance names, its list sent after the
/// give-back, finds that bottom level, which ends once the list is sent.
/// With `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` the bottom level ends at the
/// give-back's call and the top level finds nothing.
#[test]
fn a_top_level_called_before_its_bottom_level_is_given_back_finds_it_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let found_after = |base: u64| {
        let (bottom, top) = (base, base + 0x10_0000);
        let mut builds = HostList::fresh(host).unwrap();
        let built = job(bottom, 0, 0, Inputs::Bottom(vec![triangles]));
        recorded(host, &mut builds, &[built], false);
        ran(host, builds);
        let instances = [instance(bottom)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let call = super::order::called();
        let mut tops = HostList::fresh(host).unwrap();
        super::book::calling(&mut tops, call);
        record_jobs(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
        given_back(bottom);
        let missed = super::instances::missed().0;
        submitted(&mut tops);
        let ended = at(bottom).is_none();
        ran(host, tops);
        (ended, super::instances::missed().0.wrapping_sub(missed))
    };
    assert_eq!(found_after(0x7D20_0000_0000), (true, 0));
    super::order::AT_CALL_TESTED.set(true);
    let at_call = found_after(0x7D20_1000_0000);
    super::order::AT_CALL_TESTED.set(false);
    assert_eq!(at_call, (true, 1));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a bottom level whose memory the title gives back before
/// Ravana sends its build, and in whose memory it builds another sent
/// first, stands no more once its list is sent, the give-back having
/// waited for it, and takes out none put by a call after its own, so a top
/// level naming the other finds it; one built again at the same address
/// and sent first stands, the older build sent after it dropped, counted.
/// With `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` the give-back finds nothing
/// standing, the build sent last stands and takes out the other, and the
/// top level finds nothing.
#[test]
fn a_build_sent_after_its_memory_was_given_back_stands_no_more_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let built = |at: u64| job(at, 0, 0, Inputs::Bottom(vec![triangles]));
    let sent_late = |(old, new): (u64, u64)| {
        let first = super::order::called();
        let mut stale = HostList::fresh(host).unwrap();
        super::book::calling(&mut stale, first);
        record_jobs(host, &mut stale, &[built(old)], false);
        given_back(old);
        let second = super::order::called();
        let mut fresh = HostList::fresh(host).unwrap();
        super::book::calling(&mut fresh, second);
        record_jobs(host, &mut fresh, &[built(new)], false);
        submitted(&mut fresh);
        let standing = at(new).map(|(gpu, _)| gpu);
        submitted(&mut stale);
        ran(host, fresh);
        ran(host, stale);
        standing
    };
    let stood = |base: u64| {
        let (old, new, top) = (base, base + 0x800, base + 0x10_0000);
        sent_late((old, new));
        let instances = [instance(new)];
        brought_up(
            host,
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        );
        let missed = super::instances::missed().0;
        let mut tops = HostList::fresh(host).unwrap();
        recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
        ran(host, tops);
        (
            at(old).is_some(),
            at(new).is_some(),
            super::instances::missed().0.wrapping_sub(missed),
        )
    };
    let [_, late, _, dropped] = super::order::figures();
    assert_eq!(stood(0x7D30_0000_0000), (false, true, 0));
    let again = 0x7D30_0200_0000_u64;
    let fresh = sent_late((again, again));
    assert_eq!(at(again).map(|(gpu, _)| gpu), fresh);
    let [_, late_now, _, dropped_now] = super::order::figures();
    assert_eq!((late_now, dropped_now), (late + 1, dropped + 1));
    super::order::AT_CALL_TESTED.set(true);
    let at_call = stood(0x7D30_1000_0000);
    let again = 0x7D30_1200_0000_u64;
    let fresh = sent_late((again, again));
    let replaced = at(again).map(|(gpu, _)| gpu) != fresh;
    super::order::AT_CALL_TESTED.set(false);
    assert_eq!((at_call, replaced), ((true, false, 1), true));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: memory given back at the address of the title's arena of
/// bottom levels, its first range, while the build there waits on a list
/// not sent yet, ends that bottom level alone once the list is sent, the
/// arena and the bottom levels standing in it kept, counted as ending one
/// the book did not hold at the call; a list let go unsent closes the
/// calls it held, and a give-back that waited for them alone ends what it
/// gives back then, with no list sent after. With
/// `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` the call finds nothing at the arena's
/// address and takes the whole arena back, every bottom level standing in
/// it with it, and the first range's build stands once sent.
#[test]
fn an_arenas_first_range_given_back_before_its_build_is_sent_ends_alone_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let built = |at: u64| job(at, 0, 0, Inputs::Bottom(vec![triangles]));
    let after = |arena: u64| {
        let (first, second, third) = (arena, arena + 0x1000, arena + 0x3000);
        block_made(arena, 0x8000);
        let mut standing = HostList::fresh(host).unwrap();
        recorded(host, &mut standing, &[built(second), built(third)], false);
        ran(host, standing);
        let call = super::order::called();
        let mut builds = HostList::fresh(host).unwrap();
        super::book::calling(&mut builds, call);
        record_jobs(host, &mut builds, &[built(first)], false);
        given_back(first);
        submitted(&mut builds);
        ran(host, builds);
        (
            [first, second, third].map(|address| at(address).is_some()),
            a_block_at(arena),
        )
    };
    let [_, late, ..] = super::order::figures();
    assert_eq!(after(0x7D40_0000_0000), ([false, true, true], true));
    assert_eq!(super::order::figures()[1], late + 1);
    let unsent = 0x7D40_0100_0000_u64;
    let mut sent = HostList::fresh(host).unwrap();
    recorded(host, &mut sent, &[built(unsent)], false);
    ran(host, sent);
    let call = super::order::called();
    let mut list = HostList::fresh(host).unwrap();
    super::book::calling(&mut list, call);
    record_jobs(host, &mut list, &[built(unsent)], false);
    given_back(unsent);
    let waited = (super::order::waiting(), at(unsent).is_some());
    list.recycle();
    assert_eq!(
        (waited, super::order::waiting(), at(unsent)),
        ((1, true), 0, None)
    );
    super::order::AT_CALL_TESTED.set(true);
    let at_call = after(0x7D40_1000_0000);
    super::order::AT_CALL_TESTED.set(false);
    assert_eq!(at_call, ([true, false, false], false));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a lifted program's structure view binds the host top
/// level built at its title address, which the binding list keeps alive,
/// and an address with no top level, a bottom level's or none binds the
/// empty top level, built once and the same each time; each bind counted,
/// those of the empty one by why.
#[test]
fn top_levels_bind_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top) = (0x7E00_0040_0000_u64, 0x7E00_0050_0000);
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [
        job(
            top,
            0,
            0,
            Inputs::Top(Instances {
                at: 0,
                count: 1,
                read: vec![instance(bottom)],
            }),
        ),
        job(
            bottom,
            0,
            0,
            Inputs::Bottom(vec![triangle(&vertices, &indices)]),
        ),
    ];
    recorded(host, &mut list, &jobs, false);
    let (top_gpu, is_top) = at(top).unwrap();
    assert!(is_top);
    let [built_before, empty_before, ..] = super::binds();
    let mut binding = HostList::fresh(host).unwrap();
    assert_eq!(
        super::top::bound_on(host, &mut binding, Some(top)),
        Some(top_gpu)
    );
    let why = |place: usize| super::top::EMPTY_WHYS[place].load(Ordering::Relaxed);
    let bottom_why = super::top::NAMELESS + super::nameless::place(Why::Late);
    let whys_before = [why(super::top::UNNAMED), why(bottom_why)];
    let empty = super::top::bound_on(host, &mut binding, Some(0x7D00_0000)).unwrap();
    assert!(empty != 0 && empty != top_gpu);
    assert_eq!(super::top::bound_on(host, &mut binding, None), Some(empty));
    assert_eq!(
        super::top::bound_on(host, &mut binding, Some(bottom)),
        Some(empty)
    );
    let [built_after, empty_after, ..] = super::binds();
    assert_eq!(built_after, built_before + 1);
    assert_eq!(empty_after, empty_before + 3);
    assert_eq!(
        [why(super::top::UNNAMED), why(bottom_why)],
        [whys_before[0] + 1, whys_before[1] + 1]
    );
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A dispatch over a place where no top level is built is dropped only
/// with an AMD card's rule, and only where the place, not 0, lies in the
/// title's structure memory; a view naming no address, address 0 or a
/// place outside that memory binds the empty top level.
#[test]
fn only_an_amd_card_drops_dispatches_over_tops_not_built() {
    let inside = |at: u64| (0x1000..0x2000).contains(&at);
    assert!(super::top::drops_unbuilt(true, Some(0x1800), inside));
    assert!(!super::top::drops_unbuilt(false, Some(0x1800), inside));
    assert!(!super::top::drops_unbuilt(true, Some(0x2800), inside));
    assert!(!super::top::drops_unbuilt(true, Some(0), |_| true));
    assert!(!super::top::drops_unbuilt(true, None, |_| true));
}

/// On the card, with an AMD card's rule, a structure view naming a place
/// in a block of the title's structure memory where no top level is built
/// drops its dispatch, counted, while one naming a top level built binds
/// it and one naming no address or a place outside every block binds the
/// empty top level; without the rule the place not built binds the empty
/// top level too.
#[test]
fn tops_not_built_drop_with_an_amd_cards_rule_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top) = (0x7E00_0140_0000_u64, 0x7E00_0150_0000);
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [
        job(
            top,
            0,
            0,
            Inputs::Top(Instances {
                at: 0,
                count: 1,
                read: vec![instance(bottom)],
            }),
        ),
        job(
            bottom,
            0,
            0,
            Inputs::Bottom(vec![triangle(&vertices, &indices)]),
        ),
    ];
    recorded(host, &mut list, &jobs, false);
    let (top_gpu, is_top) = at(top).unwrap();
    assert!(is_top);
    let block = 0x7E00_0160_0000_u64;
    let unbuilt = block + 0x4000;
    block_made(block, 0x8000);
    let mut binding = HostList::fresh(host).unwrap();
    let dropped = super::top::unbuilt_drops();
    assert_eq!(
        super::top::bound_as(host, &mut binding, Some(unbuilt), true),
        None
    );
    assert_eq!(super::top::unbuilt_drops(), dropped + 1);
    assert_eq!(
        super::top::bound_as(host, &mut binding, Some(top), true),
        Some(top_gpu)
    );
    let empty = super::top::bound_as(host, &mut binding, Some(0x7D00_0000), true).unwrap();
    assert!(empty != 0 && empty != top_gpu);
    assert_eq!(
        super::top::bound_as(host, &mut binding, None, true),
        Some(empty)
    );
    assert_eq!(
        super::top::bound_as(host, &mut binding, Some(unbuilt), false),
        Some(empty)
    );
    assert_eq!(super::top::unbuilt_drops(), dropped + 1);
    BLOCKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&block);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card, the title's vertices, indices and instances brought to
/// their copies first as a submission does: a bottom level's copy holds its count of
/// geometries, its geometry's first triangle and the total, then its one
/// triangle's corners in index order; the top level naming it has an instance array of its
/// count of instances, then for the instance naming it that copy's place
/// and its transform, and for one naming nothing none; a copy of the bottom
/// level gets a copy of its triangles with the same corners elsewhere.
#[test]
fn triangles_are_copied_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [2_u16, 0, 1, 0];
    let triangles = triangle(&vertices, &indices);
    let (bottom, top, copied) = (0x7E10_0000_0000_u64, 0x7E10_0010_0000, 0x7E10_0020_0000);
    let instances = [instance(bottom), instance(0x7D00_0000)];
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [
        job(top, 0, 0, laid(&instances)),
        job(bottom, ALLOW_UPDATE, 0, Inputs::Bottom(vec![triangles])),
    ];
    recorded(host, &mut list, &jobs, false);
    copied_now(host, &mut list, (copied, bottom), false);
    let pieces = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        [bottom, top, copied].map(|address| book.get(&address).unwrap().copy.clone().unwrap())
    };
    for (at, bytes) in [
        (
            vertices.as_ptr().expose_provenance(),
            size_of_val(&vertices),
        ),
        (indices.as_ptr().expose_provenance(), size_of_val(&indices)),
        (
            instances.as_ptr().expose_provenance(),
            size_of_val(&instances),
        ),
    ] {
        brought_up(host, at, bytes);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    let [first, array, second] = pieces
        .each_ref()
        .map(|piece| super::positions::read_back(host, piece));
    let floats =
        |words: &[u32]| -> Vec<f32> { words.iter().map(|&word| f32::from_bits(word)).collect() };
    assert_eq!(first[..3], [1, 0, 1]);
    assert_eq!(
        floats(&first[3..12]),
        [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    );
    let identity = [
        1.0_f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    ]
    .map(f32::to_bits);
    assert_eq!(array[..2], [2, pieces[0].offset()]);
    assert_eq!(array[2..14], identity);
    assert_eq!(array[14], super::positions::NONE);
    assert_eq!(second[..12], first[..12]);
    assert_ne!(pieces[2].offset(), pieces[0].offset());
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A build made ready reads its passes' bytes and the positions it reads
/// in place; moved into a snapshot holding them, each reads them where the
/// snapshot keeps them, in the same place of a dword, and a snapshot
/// missing one leaves it as it was.
#[test]
fn a_build_made_ready_moves_into_its_snapshot() {
    let mut plain = D3D12_RAYTRACING_GEOMETRY_DESC::default();
    plain.Anonymous.Triangles = D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
        VertexFormat: DXGI_FORMAT(13),
        VertexCount: 3,
        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
            StartAddress: 0x1_0000,
            StrideInBytes: 8,
        },
        ..Default::default()
    };
    let indices = Unpack::copied_indices(
        Read {
            at: 0x2_0006,
            len: 6,
        },
        1,
        2,
        3,
    );
    let made = Ready {
        geometries: vec![plain, D3D12_RAYTRACING_GEOMETRY_DESC::default()],
        unpacks: vec![(1, indices)],
        ..Ready::default()
    };
    assert_eq!(made.reads(), [(0x2_0006, 6), (0x1_0000, 24)]);
    let parts = vec![(0x1_0000, 24, 0x9_0000), (0x2_0004, 8, 0x9_0104)];
    let (snapshot, _witness) = Snapshot::written(parts, 1);
    let mut moved = made.clone();
    assert!(moved.moved_into(&snapshot));
    let start = |made: &Ready| unsafe { made.geometries[0].Anonymous.Triangles }.VertexBuffer;
    assert_eq!(start(&moved).StartAddress, 0x9_0000);
    let read = moved.unpacks[0].1.read();
    assert_eq!((read.at, read.len), (0x9_0106, 6));
    assert_eq!(moved.reads(), [(0x9_0106, 6), (0x9_0000, 24)]);
    let (partial, _witness) = Snapshot::written(vec![(0x1_0000, 24, 0x9_0000)], 1);
    let mut kept = made.clone();
    assert!(!kept.moved_into(&partial));
    assert_eq!(kept.reads(), made.reads());
    assert_eq!(start(&kept).StartAddress, 0x1_0000);
}

/// On the card: a bottom level held for a later frame is built from its
/// inputs as they were at its call though the title wrote them again
/// before it was recorded: the bytes it reads were copied into the ring on
/// the calling list, counted as its structure work, and the held build,
/// recorded on a later list, reads that copy, while a build made ready
/// from the title's memory then reads what it holds now. Each build's copy
/// of its triangles shows what it read.
#[test]
fn held_builds_read_their_inputs_as_at_their_call_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() || !super::frozen::ready(host) {
        return;
    }
    let mut vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [2_u16, 0, 1, 0];
    let triangles = triangle(&vertices, &indices);
    let (held, plain) = (0x7E30_0000_0000_u64, 0x7E30_0010_0000);
    let held_job = job(held, 0, 0, Inputs::Bottom(vec![triangles]));
    let mut calling = HostList::fresh(host).unwrap();
    let Keeping::Frozen(frozen) = keeping(host, &mut calling, &held_job) else {
        panic!("a held build's inputs are kept where the ring has room");
    };
    let (work, alone) = calling.structure_work();
    assert!(work > 0 && !alone);
    let bring_up = |vertices: &[f32]| {
        brought_up(
            host,
            vertices.as_ptr().expose_provenance(),
            size_of_val(vertices),
        );
        brought_up(
            host,
            indices.as_ptr().expose_provenance(),
            size_of_val(&indices),
        );
    };
    bring_up(&vertices);
    submitted(&mut calling);
    assert!(calling.close().is_ok());
    assert!(host.run_now(&[calling.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    calling.recycle();
    vertices = vertices.map(|value| value * 5.0);
    bring_up(&vertices);
    let plain_job = job(plain, 0, 0, Inputs::Bottom(vec![triangles]));
    let mut later = HostList::fresh(host).unwrap();
    let given = vec![(&held_job, Some(&frozen)), (&plain_job, None)];
    record_given(host, &mut later, given, false);
    submitted(&mut later);
    let pieces = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        [held, plain].map(|address| book.get(&address).unwrap().copy.clone().unwrap())
    };
    assert!(later.close().is_ok());
    assert!(host.run_now(&[later.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    later.recycle();
    drop(frozen);
    let [then, now] = pieces
        .each_ref()
        .map(|piece| super::positions::read_back(host, piece));
    let floats =
        |words: &[u32]| -> Vec<f32> { words.iter().map(|&word| f32::from_bits(word)).collect() };
    assert_eq!(
        floats(&then[3..12]),
        [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    );
    assert_eq!(
        floats(&now[3..12]),
        [0.0, 5.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0]
    );
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: an address an instance names with no structure there is
/// sorted by why: 0, a top level's, a bottom level's standing there by then,
/// inside a bottom level past its start, a structure's ended as its memory
/// went back, a bottom level's taken out as another was put over part of
/// its bytes, one where a copy was refused, in a block of structure memory
/// with nothing built there, and where no bottom level was ever put; the
/// eviction is told with both structures' addresses and spans.
#[test]
fn nameless_instances_are_sorted_by_why() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let block = 0x7E20_0000_0000_u64;
    let (bottom, top, ended) = (block + 0x1000, block + 0x3000, block + 0x5000);
    let (evicted, over, refused) = (
        0x7E20_0010_0000_u64,
        0x7E20_0010_0800_u64,
        0x7E20_0020_0000_u64,
    );
    block_made(block, 0x8000);
    let mut list = HostList::fresh(host).unwrap();
    let jobs = [
        job(bottom, 0, 0, Inputs::Bottom(vec![triangles])),
        job(ended, 0, 0, Inputs::Bottom(vec![triangles])),
        job(top, 0, 0, Inputs::Top(Instances::default())),
        job(evicted, 0, 0, Inputs::Bottom(vec![triangles])),
    ];
    recorded(host, &mut list, &jobs, false);
    let over_it = [job(over, 0, 0, Inputs::Bottom(vec![triangles]))];
    recorded(host, &mut list, &over_it, false);
    copied_now(host, &mut list, (refused, 0x7E20_0030_0000), false);
    given_back(ended);
    let (_, latest) = super::nameless::evictions();
    assert_eq!(
        super::nameless::eviction_of(evicted).map(|one| (one.evicted, one.by)),
        Some(((evicted, 4096), (over, 4096, false)))
    );
    assert!(latest.is_some());
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    let why = |address| super::nameless::why(&book, &blocks, address);
    assert_eq!(why(0), Why::Zero);
    assert_eq!(why(top), Why::Top);
    assert_eq!(why(bottom), Why::Late);
    assert_eq!(why(bottom + 0x10), Why::Inside);
    assert_eq!(why(ended), Why::Ended);
    assert_eq!(why(evicted), Why::Evicted);
    assert_eq!(why(refused), Why::Refused);
    assert_eq!(why(block + 0x7000), Why::Unbuilt);
    assert_eq!(why(0x7D00_0000), Why::Unput);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a bottom level built to be compacted has the card write
/// its compacted size as its build ends, within its range; a copy asked to
/// compact before the build ran is made as a clone, counted, and one asked
/// once it ran takes a range of that size, counted, the card's own size of
/// it fitting, and is not compacted again; the debug layer, when it is on,
/// says nothing.
#[test]
fn structures_are_compacted_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, early, compacted) = (0x7E30_0000_0000_u64, 0x7E30_0010_0000, 0x7E30_0020_0000);
    let mut list = HostList::fresh(host).unwrap();
    let triangles = Inputs::Bottom(vec![triangle(&vertices, &indices)]);
    recorded(
        host,
        &mut list,
        &[job(bottom, ALLOW_COMPACTION, 0, triangles)],
        false,
    );
    let unread = COUNTS[UNCOMPACTED].load(Ordering::Relaxed);
    copied_now(host, &mut list, (early, bottom), true);
    assert_eq!(COUNTS[UNCOMPACTED].load(Ordering::Relaxed), unread + 1);
    brought_up(
        host,
        vertices.as_ptr().expose_provenance(),
        size_of_val(&vertices),
    );
    brought_up(
        host,
        indices.as_ptr().expose_provenance(),
        size_of_val(&indices),
    );
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    let (size, len) = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let standing = book.get(&bottom).unwrap();
        (
            standing.compacted.as_ref().unwrap().read(),
            standing.range.len(),
        )
    };
    assert!(size > 0 && size <= len, "{size} {len}");
    let count = COUNTS[COMPACTED].load(Ordering::Relaxed);
    let mut list = HostList::fresh(host).unwrap();
    copied_now(host, &mut list, (compacted, bottom), true);
    assert_eq!(COUNTS[COMPACTED].load(Ordering::Relaxed), count + 1);
    {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let made = book.get(&compacted).unwrap();
        assert_eq!(made.range.len(), size.div_ceil(256) * 256);
        assert!(made.compacted.is_none());
    }
    let sizes = sizes_on_the_card(host, list, &[compacted]);
    assert!(sizes[0] > 0 && sizes[0] <= size, "{sizes:?} {size}");
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a bottom level built for updates and to be compacted,
/// copied where the title asks it compacted once the card wrote its
/// compacted size, is cloned whole into a range as long as its own, with a
/// full barrier on each side, on a test thread that takes the process to
/// run under the compatibility layer on an NVIDIA card, and compacted
/// with no full barrier on any other card or with the layer not taken; the
/// copies stand and the debug layer, when it is on, says nothing.
#[test]
fn updatable_structures_are_copied_whole_under_the_layer_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, kept, compacted) = (0x7E3A_0000_0000_u64, 0x7E3A_0010_0000, 0x7E3A_0020_0000);
    let mut list = HostList::fresh(host).unwrap();
    let triangles = Inputs::Bottom(vec![triangle(&vertices, &indices)]);
    recorded(
        host,
        &mut list,
        &[job(bottom, ALLOW_UPDATE | ALLOW_COMPACTION, 0, triangles)],
        false,
    );
    brought_up(
        host,
        vertices.as_ptr().expose_provenance(),
        size_of_val(&vertices),
    );
    brought_up(
        host,
        indices.as_ptr().expose_provenance(),
        size_of_val(&indices),
    );
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    let (size, len) = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let standing = book.get(&bottom).unwrap();
        (
            standing.compacted.as_ref().unwrap().read(),
            standing.range.len(),
        )
    };
    assert!(size > 0 && size <= len, "{size} {len}");
    let mut list = HostList::fresh(host).unwrap();
    let waits = WHOLE_COPY_WAITS.load(Ordering::Relaxed);
    ravana_sys::layer::pretend(Some(true));
    copied_now(host, &mut list, (kept, bottom), true);
    ravana_sys::layer::pretend(None);
    let whole_waits = if host.nvidia() { 2 } else { 0 };
    assert_eq!(
        WHOLE_COPY_WAITS.load(Ordering::Relaxed),
        waits + whole_waits
    );
    copied_now(host, &mut list, (compacted, bottom), true);
    assert_eq!(
        WHOLE_COPY_WAITS.load(Ordering::Relaxed),
        waits + whole_waits
    );
    let fitted = size.div_ceil(256) * 256;
    {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let whole = if host.nvidia() { len } else { fitted };
        assert_eq!(book.get(&kept).unwrap().range.len(), whole);
        assert_eq!(book.get(&compacted).unwrap().range.len(), fitted);
    }
    let sizes = sizes_on_the_card(host, list, &[kept, compacted]);
    assert!(sizes.iter().all(|&size| size > 0), "{sizes:?}");
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card, with compaction on Ravana's own asked on the test's
/// thread: a bottom level built neither for updates nor to be compacted is
/// built to be compacted and waits until the card wrote its compacted size;
/// the next call starts by copying it compacted into a range of that size,
/// which its entry in the book takes, compacted for good, the card's own
/// size of it fitting; the debug layer, when it is on, says nothing.
#[test]
fn structures_are_compacted_on_ravanas_own() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    super::OWN_TESTED.set(true);
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, other) = (0x7E40_0000_0000_u64, 0x7E40_0010_0000);
    let mut list = HostList::fresh(host).unwrap();
    let triangles = || Inputs::Bottom(vec![triangle(&vertices, &indices)]);
    recorded(host, &mut list, &[job(bottom, 0, 0, triangles())], false);
    let built = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let standing = book.get(&bottom).unwrap();
        assert!(standing.compacted.is_some());
        standing.range.len()
    };
    brought_up(
        host,
        vertices.as_ptr().expose_provenance(),
        size_of_val(&vertices),
    );
    brought_up(
        host,
        indices.as_ptr().expose_provenance(),
        size_of_val(&indices),
    );
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    let size = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        book.get(&bottom)
            .unwrap()
            .compacted
            .as_ref()
            .unwrap()
            .read()
    };
    assert!(size > 0 && size <= built, "{size} {built}");
    let mut list = HostList::fresh(host).unwrap();
    recorded(
        host,
        &mut list,
        &[job(other, ALLOW_UPDATE, 0, triangles())],
        false,
    );
    {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        let compacted = book.get(&bottom).unwrap();
        assert_eq!(compacted.range.len(), size.div_ceil(256) * 256);
        assert!(compacted.compacted.is_none());
    }
    let sizes = sizes_on_the_card(host, list, &[bottom]);
    assert!(sizes[0] > 0 && sizes[0] <= size, "{sizes:?} {size}");
    super::OWN_TESTED.set(false);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// Closes `list` and runs it on `host`'s queue, waited for, then lets it
/// go; the card still stands.
fn ran(host: &crate::host::Host, mut list: HostList) {
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
}

/// The card address and the stamp of the structure the work recorded next
/// on `list` finds at title address `at`.
fn stamp_of(list: &HostList, at: u64) -> (u64, u32) {
    let structure = super::book::get(list, at).unwrap();
    (structure.range.gpu(), structure.stamp)
}

/// On the card: a top level whose list, sent after the list building the
/// bottom level its instance names, runs before it finds another stamp in
/// that bottom level's slot, so the instance names none and is counted as
/// named before built; a top level recorded and run once the build has
/// run names it. In one list, an update in place keeps the bottom level's
/// range and stamp, a build again gives it a range and a stamp of its
/// own, and the top level built after each names it; nothing more is
/// counted.
#[test]
fn instances_named_before_built_name_none_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let triangles = triangle(&vertices, &indices);
    let (bottom, top) = (0x7E50_0000_0000_u64, 0x7E50_0010_0000);
    let mut builds = HostList::fresh(host).unwrap();
    let built = job(bottom, ALLOW_UPDATE, 0, Inputs::Bottom(vec![triangles]));
    recorded(host, &mut builds, &[built], false);
    let instances = [instance(bottom)];
    brought_up(
        host,
        instances.as_ptr().expose_provenance(),
        size_of_val(&instances),
    );
    let early = super::instances::unbuilt();
    let mut tops = HostList::fresh(host).unwrap();
    recorded(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
    ran(host, tops);
    assert_eq!(super::instances::unbuilt().wrapping_sub(early), 1);
    ran(host, builds);
    let mut again = HostList::fresh(host).unwrap();
    recorded(host, &mut again, &[job(top, 0, 0, laid(&instances))], false);
    ran(host, again);
    assert_eq!(super::instances::unbuilt().wrapping_sub(early), 1);
    let mut kept = HostList::fresh(host).unwrap();
    let standing = stamp_of(&kept, bottom);
    let update = job(
        bottom,
        ALLOW_UPDATE | UPDATE,
        bottom,
        Inputs::Bottom(vec![triangles]),
    );
    record_jobs(host, &mut kept, &[update], false);
    assert_eq!(stamp_of(&kept, bottom), standing);
    record_jobs(host, &mut kept, &[job(top, 0, 0, laid(&instances))], false);
    let rebuilt = job(bottom, ALLOW_UPDATE, 0, Inputs::Bottom(vec![triangles]));
    record_jobs(host, &mut kept, &[rebuilt], false);
    let renewed = stamp_of(&kept, bottom);
    assert!(renewed.0 != standing.0 && renewed.1 != standing.1);
    record_jobs(host, &mut kept, &[job(top, 0, 0, laid(&instances))], false);
    submitted(&mut kept);
    ran(host, kept);
    assert_eq!(super::instances::unbuilt().wrapping_sub(early), 1);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The card addresses of the bottom levels the table of the top level at
/// title address `top` was filled with, as the lists sent so far leave it.
fn held_by(top: u64) -> Vec<u64> {
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    book.get(&top)
        .and_then(|structure| structure.held.clone())
        .map_or_else(Vec::new, |held| held.ranges())
}

/// What one list builds is not seen by another until it is sent: while a
/// list building a bottom level again is not sent, the book keeps the old
/// one, and a top level recorded meanwhile and sent first names the old
/// range, as the card would run it first; once the building list is sent
/// the book has the new range, a range of its own, and a top level sent
/// after names it. A list let go unsent leaves the book as it was.
#[test]
fn what_a_list_builds_is_seen_once_it_is_sent() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top) = (0x7E60_0000_0000_u64, 0x7E60_0010_0000_u64);
    let bottom_job = || {
        job(
            bottom,
            0,
            0,
            Inputs::Bottom(vec![triangle(&vertices, &indices)]),
        )
    };
    let instances = [instance(bottom)];
    let mut first = HostList::fresh(host).unwrap();
    recorded(host, &mut first, &[bottom_job()], false);
    let old = at(bottom).unwrap().0;
    let mut again = HostList::fresh(host).unwrap();
    record_jobs(host, &mut again, &[bottom_job()], false);
    assert_eq!(at(bottom).unwrap().0, old);
    let mut tops = HostList::fresh(host).unwrap();
    record_jobs(host, &mut tops, &[job(top, 0, 0, laid(&instances))], false);
    submitted(&mut tops);
    assert!(held_by(top).contains(&old));
    submitted(&mut again);
    let new = at(bottom).unwrap().0;
    assert_ne!(new, old);
    let mut after = HostList::fresh(host).unwrap();
    recorded(host, &mut after, &[job(top, 0, 0, laid(&instances))], false);
    let named = held_by(top);
    assert!(named.contains(&new) && !named.contains(&old), "{named:x?}");
    let mut unsent = HostList::fresh(host).unwrap();
    record_jobs(host, &mut unsent, &[bottom_job()], false);
    unsent.recycle();
    assert_eq!(at(bottom).unwrap().0, new);
    for list in [first, again, tops, after] {
        list.recycle();
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// With `RAVANA_ORDERED_NAMES=0` what a list builds is the book's as it is
/// recorded, before the list is sent, and a top level's table is filled as
/// it is recorded, from the book with the work recorded before it.
#[test]
fn what_a_list_builds_is_seen_at_once_with_the_switch_off() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    super::book::UNORDERED_TESTED.set(true);
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top) = (0x7E70_0000_0000_u64, 0x7E70_0010_0000_u64);
    let built = job(
        bottom,
        0,
        0,
        Inputs::Bottom(vec![triangle(&vertices, &indices)]),
    );
    let mut list = HostList::fresh(host).unwrap();
    record_jobs(host, &mut list, &[built], false);
    let (gpu, is_top) = at(bottom).unwrap();
    assert!(!is_top);
    let instances = [instance(bottom)];
    record_jobs(host, &mut list, &[job(top, 0, 0, laid(&instances))], false);
    assert!(held_by(top).contains(&gpu));
    assert!(list.structures().is_empty());
    super::book::UNORDERED_TESTED.set(false);
    list.recycle();
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The card address of the top level the lists sent so far leave at title
/// address `top`, of its instance array, and its table of bottom levels.
fn top_at(top: u64) -> (u64, Option<u64>, Arc<super::instances::Fill>) {
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let structure = book.get(&top).unwrap();
    let array = structure.copy.as_deref().and_then(super::positions::gpu);
    (
        structure.range.gpu(),
        array,
        structure.held.clone().unwrap(),
    )
}

/// Whether the range and the instance array of the top level the lists
/// sent so far leave at title address `top` both hold `table`.
fn both_hold(top: u64, table: &Arc<super::instances::Fill>) -> bool {
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let structure = book.get(&top).unwrap();
    let array = structure.copy.as_ref().unwrap().named().get();
    [structure.range.named().get(), array].iter().all(|named| {
        named
            .as_ref()
            .is_some_and(|named| Arc::ptr_eq(named, table))
    })
}

/// The instances of a top level at the test's title address 0, `count`
/// of them, each of the bottom level at title address `bottom`, read at
/// the call.
fn tops_of(top: u64, bottom: u64, count: u32) -> Job {
    job(
        top,
        0,
        0,
        Inputs::Top(Instances {
            at: 0,
            count,
            read: vec![instance(bottom); usize::try_from(count).unwrap()],
        }),
    )
}

/// The card address of the range of the structure the work recorded next
/// on `list` finds at title address `at`.
fn range_of(list: &HostList, at: u64) -> u64 {
    super::book::get(list, at).unwrap().range.gpu()
}

/// On the card: a top level built whole again at its address with more
/// instances, up to the room its first build took, lies in the range and
/// the instance array the one standing there lies in, so a dispatch bound
/// to it before the list building it again is sent binds where that build
/// writes, as on the console, where the card runs the dispatch after the
/// build; the card gives the top level built there a size within its
/// range. The range and the array hold the table of the top level sent
/// there last, and the list sending another there keeps the table they
/// held before until its reset, while a dispatch bound to the one before
/// holds only the range. One with more instances than that room takes a
/// range and an array of their own. With `RAVANA_RT_TOPS_IN_PLACE=0`
/// every top level built whole takes a range of its own, and a dispatch
/// bound before its list is sent keeps the one standing before.
#[test]
fn top_levels_are_built_again_in_place_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top) = (0x7EA0_0000_0000_u64, 0x7EA0_0010_0000_u64);
    let tops = |count: u32| tops_of(top, bottom, count);
    let bottom_job = job(
        bottom,
        0,
        0,
        Inputs::Bottom(vec![triangle(&vertices, &indices)]),
    );
    let mut first = HostList::fresh(host).unwrap();
    recorded(host, &mut first, &[tops(1), bottom_job], false);
    ran(host, first);
    let (standing, array, table) = top_at(top);
    assert!(array.is_some() && both_hold(top, &table));
    let mut binding = HostList::fresh(host).unwrap();
    assert_eq!(
        super::top::bound_on(host, &mut binding, Some(top)),
        Some(standing)
    );
    let mut again = HostList::fresh(host).unwrap();
    record_jobs(host, &mut again, &[tops(super::TOP_ROOM_LEAST)], false);
    submitted(&mut again);
    let (rebuilt, rebuilt_array, rebuilt_table) = top_at(top);
    assert_eq!((rebuilt, rebuilt_array), (standing, array));
    assert!(!Arc::ptr_eq(&rebuilt_table, &table) && both_hold(top, &rebuilt_table));
    let before = Arc::downgrade(&table);
    drop(table);
    binding.recycle();
    assert!(before.upgrade().is_some());
    ran(host, again);
    assert!(before.upgrade().is_none());
    let length = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        book.get(&top).unwrap().range.len()
    };
    let sizes = sizes_on_the_card(host, HostList::fresh(host).unwrap(), &[top]);
    assert!(sizes[0] > 0 && sizes[0] <= length, "{sizes:?} {length}");
    let mut grown = HostList::fresh(host).unwrap();
    record_jobs(host, &mut grown, &[tops(super::TOP_ROOM_LEAST + 1)], false);
    submitted(&mut grown);
    let (moved, moved_array, _) = top_at(top);
    assert!(moved != standing && moved_array != array);
    ran(host, grown);
    super::TOPS_MOVED_TESTED.set(true);
    let mut binding = HostList::fresh(host).unwrap();
    let before = super::top::bound_on(host, &mut binding, Some(top));
    assert_eq!(before, Some(moved));
    let mut apart = HostList::fresh(host).unwrap();
    record_jobs(host, &mut apart, &[tops(1)], false);
    submitted(&mut apart);
    let (own, _, _) = top_at(top);
    super::TOPS_MOVED_TESTED.set(false);
    assert!(own != moved && before == Some(moved));
    binding.recycle();
    ran(host, apart);
    assert_eq!(host.removed(), None);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card, the chain of the review: a top level built again in its
/// range by a list recorded before the list building it there before is
/// sent, then built where its room no longer takes it, in a range of its
/// own, with the bottom level it named built again. A dispatch bound to
/// the first range before any of them was sent, and sent after them all,
/// holds through that range, once the lists building there are reset,
/// the table of the top level the card finds there, the one sent there
/// last, and so the bottom level that table alone still holds; it holds
/// no table of the top levels it found before, and once its list is reset
/// the range and that table go. Its instance array holds the same table.
/// Binds made while a top level put at the address waits unsent are
/// counted, and as stale where that one lies in another range.
#[test]
fn a_dispatch_holds_what_its_range_names_after_the_top_level_moves_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (first, top, second) = (
        0x7EB0_0000_0000_u64,
        0x7EB0_0010_0000_u64,
        0x7EB0_0020_0000_u64,
    );
    let bottom = |at: u64| {
        job(
            at,
            0,
            0,
            Inputs::Bottom(vec![triangle(&vertices, &indices)]),
        )
    };
    let mut made = HostList::fresh(host).unwrap();
    recorded(
        host,
        &mut made,
        &[tops_of(top, first, 1), bottom(first)],
        false,
    );
    ran(host, made);
    let (range, array, made_table) = top_at(top);
    let mut reader = HostList::fresh(host).unwrap();
    assert_eq!(
        super::top::bound_on(host, &mut reader, Some(top)),
        Some(range)
    );
    assert_eq!(super::top::array(&mut reader, Some(top)), array);
    let [_, _, behind, stale] = super::binds();
    let mut built = HostList::fresh(host).unwrap();
    record_jobs(host, &mut built, &[tops_of(top, first, 2)], false);
    let mut early = HostList::fresh(host).unwrap();
    super::top::bound_on(host, &mut early, Some(top));
    let mut over = HostList::fresh(host).unwrap();
    let jobs = [tops_of(top, second, 1), bottom(second)];
    record_jobs(host, &mut over, &jobs, false);
    assert_eq!(range_of(&over, top), range);
    assert_eq!(super::binds()[2..], [behind + 1, stale]);
    submitted(&mut built);
    let built_table = top_at(top).2;
    submitted(&mut over);
    let (last, last_array, over_table) = top_at(top);
    assert_eq!((last, last_array), (range, array));
    assert!(both_hold(top, &over_table));
    let alone = at(second).unwrap().0;
    assert!(over_table.ranges().contains(&alone));
    let mut grown = HostList::fresh(host).unwrap();
    let jobs = [
        tops_of(top, second, super::TOP_ROOM_LEAST + 1),
        bottom(second),
    ];
    record_jobs(host, &mut grown, &jobs, false);
    let mut late = HostList::fresh(host).unwrap();
    assert_eq!(
        super::top::bound_on(host, &mut late, Some(top)),
        Some(range)
    );
    assert_eq!(super::binds()[2..], [behind + 2, stale + 1]);
    submitted(&mut grown);
    assert!(top_at(top).0 != range && at(second).unwrap().0 != alone);
    let weak = [made_table, built_table, over_table].map(|table| Arc::downgrade(&table));
    for list in [built, over, grown] {
        ran(host, list);
    }
    for list in [early, late] {
        list.recycle();
    }
    let live: Vec<bool> = weak.iter().map(|table| table.upgrade().is_some()).collect();
    assert_eq!(live, [false, false, true]);
    let kept = weak[2].upgrade().unwrap();
    assert!(kept.ranges().contains(&alone));
    drop(kept);
    ran(host, reader);
    assert!(weak[2].upgrade().is_none());
    assert_eq!(host.removed(), None);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: top levels built whole at an address on lists recorded
/// before the first of them is sent lie in the range the first was placed
/// in, and so do those recorded after one that grew past its room before
/// that one is sent, so the book takes one range there from the first
/// build; a dispatch bound once the first was sent, while the next waits
/// unsent, binds where that one is built, and is counted as bound behind
/// it but not as stale. With `RAVANA_RT_TOPS_IN_PLACE=0` each takes a
/// range of its own, and such a bind counts as stale too.
#[test]
fn top_levels_recorded_before_the_one_before_is_sent_share_its_range() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top, apart) = (
        0x7EC0_0000_0000_u64,
        0x7EC0_0010_0000_u64,
        0x7EC0_0020_0000_u64,
    );
    let built = job(
        bottom,
        0,
        0,
        Inputs::Bottom(vec![triangle(&vertices, &indices)]),
    );
    let mut first = HostList::fresh(host).unwrap();
    record_jobs(host, &mut first, &[tops_of(top, bottom, 1), built], false);
    let mut next = HostList::fresh(host).unwrap();
    record_jobs(host, &mut next, &[tops_of(top, bottom, 2)], false);
    let home = range_of(&first, top);
    assert_eq!(range_of(&next, top), home);
    submitted(&mut first);
    let [_, _, behind, stale] = super::binds();
    let mut binding = HostList::fresh(host).unwrap();
    assert_eq!(
        super::top::bound_on(host, &mut binding, Some(top)),
        Some(home)
    );
    assert_eq!(super::binds()[2..], [behind + 1, stale]);
    submitted(&mut next);
    assert_eq!(top_at(top).0, home);
    let room = super::TOP_ROOM_LEAST;
    let mut grown = HostList::fresh(host).unwrap();
    record_jobs(host, &mut grown, &[tops_of(top, bottom, room + 1)], false);
    let mut after = HostList::fresh(host).unwrap();
    record_jobs(host, &mut after, &[tops_of(top, bottom, room + 2)], false);
    let moved = range_of(&grown, top);
    assert!(moved != home && range_of(&after, top) == moved);
    submitted(&mut grown);
    submitted(&mut after);
    assert_eq!(top_at(top).0, moved);
    for list in vec![first, next, grown, after, binding].into_boxed_slice() {
        ran(host, list);
    }
    super::TOPS_MOVED_TESTED.set(true);
    let mut first = HostList::fresh(host).unwrap();
    record_jobs(host, &mut first, &[tops_of(apart, bottom, 1)], false);
    let mut next = HostList::fresh(host).unwrap();
    record_jobs(host, &mut next, &[tops_of(apart, bottom, 1)], false);
    super::TOPS_MOVED_TESTED.set(false);
    let own = range_of(&first, apart);
    assert_ne!(range_of(&next, apart), own);
    submitted(&mut first);
    let [_, _, behind, stale] = super::binds();
    let mut binding = HostList::fresh(host).unwrap();
    assert_eq!(
        super::top::bound_on(host, &mut binding, Some(apart)),
        Some(own)
    );
    assert_eq!(super::binds()[2..], [behind + 1, stale + 1]);
    submitted(&mut next);
    for list in [first, next, binding] {
        ran(host, list);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a copy of a top level recorded before the list building
/// that top level again in its range is sent, and sent after it, takes as
/// its own table, and for its range and its instance array to hold, the
/// table the source's range holds as the copy is sent, that of the top
/// level the card copies; asked to compact, a top level is cloned into a
/// range of its source's size, counted neither as compacted nor as made a
/// clone for want of a compacted size. A top level updated in place keeps
/// its range and its instance array, which has room for more instances
/// than it holds.
#[test]
fn copies_and_updates_of_top_levels_built_in_place_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, top, copy) = (
        0x7ED0_0000_0000_u64,
        0x7ED0_0010_0000_u64,
        0x7ED0_0020_0000_u64,
    );
    let flags = ALLOW_COMPACTION | ALLOW_UPDATE;
    let tops = |count: u32, update: u32| Job {
        flags: flags | update,
        source: if update == 0 { 0 } else { top },
        ..tops_of(top, bottom, count)
    };
    let built = job(
        bottom,
        0,
        0,
        Inputs::Bottom(vec![triangle(&vertices, &indices)]),
    );
    let mut made = HostList::fresh(host).unwrap();
    recorded(host, &mut made, &[tops(1, 0), built], false);
    ran(host, made);
    let (range, array, _) = top_at(top);
    let compacted = COUNTS[COMPACTED].load(Ordering::Relaxed);
    let uncompacted = COUNTS[UNCOMPACTED].load(Ordering::Relaxed);
    let mut copying = HostList::fresh(host).unwrap();
    record_copy(host, &mut copying, (copy, top), (true, None), None);
    let mut again = HostList::fresh(host).unwrap();
    record_jobs(host, &mut again, &[tops(2, 0)], false);
    submitted(&mut again);
    submitted(&mut copying);
    let (rebuilt, rebuilt_array, table) = top_at(top);
    assert_eq!((rebuilt, rebuilt_array), (range, array));
    let (copy_range, copy_array, copy_table) = top_at(copy);
    assert!(Arc::ptr_eq(&copy_table, &table) && both_hold(copy, &table));
    assert!(copy_range != range && copy_array.is_some() && copy_array != array);
    let lengths = {
        let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
        [top, copy].map(|address| book.get(&address).unwrap().range.len())
    };
    assert_eq!(lengths[0], lengths[1]);
    assert_eq!(COUNTS[COMPACTED].load(Ordering::Relaxed), compacted);
    assert_eq!(COUNTS[UNCOMPACTED].load(Ordering::Relaxed), uncompacted);
    let updates = COUNTS[TOP_UPDATES].load(Ordering::Relaxed);
    let mut updating = HostList::fresh(host).unwrap();
    recorded(host, &mut updating, &[tops(2, UPDATE)], false);
    assert_eq!(COUNTS[TOP_UPDATES].load(Ordering::Relaxed), updates + 1);
    let (refitted, refitted_array, _) = top_at(top);
    assert_eq!((refitted, refitted_array), (range, array));
    for list in [again, copying, updating] {
        ran(host, list);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A program tracing one ray from (0.25, 0.25, -1) along z through the
/// top level bound at t0, writing the distance to the triangle it meets,
/// or -1 where it meets none, at u0.
const TRACE: &str = r#"
RaytracingAccelerationStructure scene : register(t0);
RWByteAddressBuffer hit : register(u0);

[RootSignature("SRV(t0), UAV(u0)")]
[numthreads(1, 1, 1)]
void main()
{
    RayDesc ray;
    ray.Origin = float3(0.25, 0.25, -1.0);
    ray.Direction = float3(0.0, 0.0, 1.0);
    ray.TMin = 0.0;
    ray.TMax = 100.0;
    RayQuery<RAY_FLAG_FORCE_OPAQUE> query;
    query.TraceRayInline(scene, RAY_FLAG_NONE, 0xFF, ray);
    while (query.Proceed())
    {
    }
    float met = query.CommittedStatus() == COMMITTED_TRIANGLE_HIT ? query.CommittedRayT() : -1.0;
    hit.Store(0, asuint(met));
}
"#;

/// An instance of the bottom level at title address `bottom` moved
/// `along` on z, with every mask bit.
fn moved_instance(bottom: u64, along: f32) -> [u8; 64] {
    let mut moved = instance(bottom);
    moved[44..48].copy_from_slice(&along.to_le_bytes());
    moved
}

/// Runs `lists` on `host` as one submission through the submission line,
/// in their order, each closed first: the line sends what each did to the
/// book, then the card runs them, waited for, and they are let go.
fn run_in_line(host: &crate::host::Host, lists: Vec<HostList>) {
    let mut run = crate::list::handoff::Run::default();
    for mut list in lists {
        assert!(list.close().is_ok());
        run.order.push(run.sides.len());
        run.sides.push(crate::list::handoff::Side {
            host: list,
            uploads: Vec::new(),
        });
    }
    run.run(host);
    crate::list::send::wait_sent();
    assert!(host.run_now(&[]).is_ok());
    assert_eq!(host.removed(), None);
}

/// On the card, through the submission line: a dispatch tracing a ray
/// through a top level, bound before the list building that top level
/// again with its instance moved further on is sent, and sent and run
/// behind that list, meets the triangle where that build put it, as on the
/// console; its bind counts as made behind the build. With
/// `RAVANA_RT_TOPS_IN_PLACE=0` the same dispatch meets the triangle where
/// the build before put it, and its bind counts as stale too. Without the
/// PC's shader compiler it checks nothing.
#[test]
fn a_dispatch_traces_the_top_level_built_before_it_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let Some(code) = crate::pipeline::host_build::card_tests::compiled(TRACE, "cs_6_5") else {
        return;
    };
    let root: ID3D12RootSignature = unsafe { host.device().CreateRootSignature(0, &code) }.unwrap();
    let pipeline = super::positions::pipeline(host.device(), &root, &code).unwrap();
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let bottom = 0x7EE0_0000_0000_u64;
    let cases = [
        (0x7EE0_0010_0000_u64, false, 4.0_f32, 0),
        (0x7EE0_0020_0000_u64, true, 2.0, 1),
    ];
    for (top, apart, met, stale) in cases {
        let placed = |along: f32| {
            job(
                top,
                0,
                0,
                Inputs::Top(Instances {
                    at: 0,
                    count: 1,
                    read: vec![moved_instance(bottom, along)],
                }),
            )
        };
        let built = job(
            bottom,
            0,
            0,
            Inputs::Bottom(vec![triangle(&vertices, &indices)]),
        );
        let mut made = HostList::fresh(host).unwrap();
        record_jobs(host, &mut made, &[placed(1.0), built], false);
        brought_up(
            host,
            vertices.as_ptr().expose_provenance(),
            size_of_val(&vertices),
        );
        brought_up(
            host,
            indices.as_ptr().expose_provenance(),
            size_of_val(&indices),
        );
        run_in_line(host, vec![made]);
        super::TOPS_MOVED_TESTED.set(apart);
        let mut again = HostList::fresh(host).unwrap();
        record_jobs(host, &mut again, &[placed(3.0)], false);
        super::TOPS_MOVED_TESTED.set(false);
        let [_, _, behind, stale_before] = super::binds();
        let mut tracing = HostList::fresh(host).unwrap();
        let bound = super::top::bound_on(host, &mut tracing, Some(top)).unwrap();
        assert_eq!(super::binds()[2..], [behind + 1, stale_before + stale]);
        let hit = make(host, Kind::Shared, 256).unwrap();
        let newest = tracing.newest().cloned().unwrap();
        unsafe { newest.SetComputeRootSignature(&root) };
        unsafe { newest.SetPipelineState(&pipeline) };
        unsafe { newest.SetComputeRootShaderResourceView(0, bound) };
        unsafe { newest.SetComputeRootUnorderedAccessView(1, hit.gpu) };
        unsafe { newest.Dispatch(1, 1, 1) };
        run_in_line(host, vec![again, tracing]);
        let distance = unsafe { std::ptr::with_exposed_provenance::<f32>(hit.cpu).read_volatile() };
        assert!((distance - met).abs() < 1e-3, "{distance} {met}");
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A ray traced through the top level at title address `top` on `host`,
/// refit from itself first, in the same list, with its one instance of the
/// bottom level at `bottom`, by the program of `root` and `pipeline`: how
/// far it went to the triangle it met, -1 for none; and the top levels
/// updated meanwhile.
fn traced_after_a_refit(
    host: &crate::host::Host,
    (root, pipeline): (&ID3D12RootSignature, &ID3D12PipelineState),
    (top, bottom): (u64, u64),
) -> (f32, u64) {
    let refit = job(
        top,
        ALLOW_UPDATE | UPDATE,
        top,
        Inputs::Top(Instances {
            at: 0,
            count: 1,
            read: vec![instance(bottom)],
        }),
    );
    let before = COUNTS[TOP_UPDATES].load(Ordering::Relaxed);
    let mut tracing = HostList::fresh(host).unwrap();
    record_jobs(host, &mut tracing, &[refit], false);
    let updated = COUNTS[TOP_UPDATES].load(Ordering::Relaxed) - before;
    let bound = super::top::bound_on(host, &mut tracing, Some(top)).unwrap();
    let hit = make(host, Kind::Shared, 256).unwrap();
    let newest = tracing.newest().cloned().unwrap();
    unsafe { newest.SetComputeRootSignature(root) };
    unsafe { newest.SetPipelineState(pipeline) };
    unsafe { newest.SetComputeRootShaderResourceView(0, bound) };
    unsafe { newest.SetComputeRootUnorderedAccessView(1, hit.gpu) };
    unsafe { newest.Dispatch(1, 1, 1) };
    run_in_line(host, vec![tracing]);
    let distance = unsafe { std::ptr::with_exposed_provenance::<f32>(hit.cpu).read_volatile() };
    (distance, updated)
}

/// On the card, through the submission line: a top level built for
/// updates whose one instance names a bottom level the game has not built
/// yet, so the pass finds none for it; the bottom level built after; then,
/// in one list, the top level refit from itself, its instance naming that
/// bottom level now, and a ray traced through it. With the stand-in the
/// instance stood in the top level from its build, so the refit takes its
/// bottom level and the ray meets the triangle one unit along. With
/// `RAVANA_RT_STAND_IN=0` the instance named no structure at the build,
/// which DXR leaves out of every refit until a build whole, and the ray
/// meets nothing. The refit is an update both times. Without the PC's
/// shader compiler it checks nothing.
#[test]
fn an_instance_named_before_its_bottom_level_stands_for_the_refit_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let Some(code) = crate::pipeline::host_build::card_tests::compiled(TRACE, "cs_6_5") else {
        return;
    };
    let root: ID3D12RootSignature = unsafe { host.device().CreateRootSignature(0, &code) }.unwrap();
    let pipeline = super::positions::pipeline(host.device(), &root, &code).unwrap();
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let met = |base: u64, stand_in: bool| {
        super::instances::force_stand_in(Some(stand_in));
        let (bottom, top) = (base, base + 0x10_0000);
        let stood = super::instances::stood_in();
        let built = job(
            top,
            ALLOW_UPDATE,
            0,
            Inputs::Top(Instances {
                at: 0,
                count: 1,
                read: vec![instance(bottom)],
            }),
        );
        let mut first = HostList::fresh(host).unwrap();
        record_jobs(host, &mut first, &[built], false);
        run_in_line(host, vec![first]);
        let given = super::instances::stood_in().wrapping_sub(stood);
        let mut second = HostList::fresh(host).unwrap();
        let triangles = Inputs::Bottom(vec![triangle(&vertices, &indices)]);
        record_jobs(host, &mut second, &[job(bottom, 0, 0, triangles)], false);
        brought_up(
            host,
            vertices.as_ptr().expose_provenance(),
            size_of_val(&vertices),
        );
        brought_up(
            host,
            indices.as_ptr().expose_provenance(),
            size_of_val(&indices),
        );
        run_in_line(host, vec![second]);
        let (distance, updated) = traced_after_a_refit(host, (&root, &pipeline), (top, bottom));
        super::instances::force_stand_in(None);
        ((distance * 4.0).round() / 4.0, updated, given)
    };
    assert_eq!(met(0x7DB0_0000_0000, true), (1.0, 1, 1));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    let old = met(0x7DB0_1000_0000, false);
    let told = crate::removal::layer_messages(host.device());
    assert_eq!(old, (-1.0, 1, 0), "the debug layer: {told:?}");
}

/// On the card, the card past its memory target and host structures' own
/// memory with room, as all through the bank's cutscene: a moving thing's
/// bottom level asked again where the one built for updates stands, by an
/// update out of place from the one beside it and by a build, goes at its
/// call, counted, and the ray traced through the top level built after it
/// meets the triangle where the new inputs put it. With
/// `RAVANA_RT_MOVING_AT_CALL=0` each waits for a later frame, held for
/// memory, and the ray meets the older shape standing at its address.
/// Without the PC's shader compiler it checks nothing.
#[test]
fn a_moving_things_bottom_level_asked_again_is_traced_as_asked_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() || !super::frozen::ready(host) {
        return;
    }
    let Some(code) = crate::pipeline::host_build::card_tests::compiled(TRACE, "cs_6_5") else {
        return;
    };
    let root: ID3D12RootSignature = unsafe { host.device().CreateRootSignature(0, &code) }.unwrap();
    let pipeline = super::positions::pipeline(host.device(), &root, &code).unwrap();
    super::budget::forget(0, u64::MAX);
    let before = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let after = [0.0_f32, 0.0, 2.0, 1.0, 0.0, 2.0, 0.0, 1.0, 2.0];
    let indices = [0_u16, 1, 2, 0];
    let bring_up = |vertices: &[f32]| {
        brought_up(
            host,
            vertices.as_ptr().expose_provenance(),
            size_of_val(vertices),
        );
        brought_up(
            host,
            indices.as_ptr().expose_provenance(),
            size_of_val(&indices),
        );
    };
    let traced = |base: u64, update: bool| {
        let (beside, moving, top) = (base, base + 0x10_0000, base + 0x20_0000);
        let shaped = |vertices: &[f32]| Inputs::Bottom(vec![triangle(vertices, &indices)]);
        let mut made = HostList::fresh(host).unwrap();
        let built = [
            job(beside, ALLOW_UPDATE, 0, shaped(&before)),
            job(moving, ALLOW_UPDATE, 0, shaped(&before)),
        ];
        recorded(host, &mut made, &built, false);
        bring_up(&before);
        ran(host, made);
        let asked = if update {
            job(moving, ALLOW_UPDATE | UPDATE, beside, shaped(&after))
        } else {
            job(moving, ALLOW_UPDATE, 0, shaped(&after))
        };
        let named = job(
            top,
            0,
            0,
            Inputs::Top(Instances {
                at: 0,
                count: 1,
                read: vec![instance(moving)],
            }),
        );
        let given = super::budget::moving();
        super::OVER_TARGET_TESTED.set(true);
        crate::frame_begun();
        let mut tracing = HostList::fresh(host).unwrap();
        super::called(host, &mut tracing, vec![asked], false);
        super::called(host, &mut tracing, vec![named], false);
        super::OVER_TARGET_TESTED.set(false);
        let waiting = super::budget::waits_within(moving, moving + 1);
        let bound = super::top::bound_on(host, &mut tracing, Some(top)).unwrap();
        let hit = make(host, Kind::Shared, 256).unwrap();
        let newest = tracing.newest().cloned().unwrap();
        unsafe { newest.SetComputeRootSignature(&root) };
        unsafe { newest.SetPipelineState(&pipeline) };
        unsafe { newest.SetComputeRootShaderResourceView(0, bound) };
        unsafe { newest.SetComputeRootUnorderedAccessView(1, hit.gpu) };
        unsafe { newest.Dispatch(1, 1, 1) };
        bring_up(&after);
        run_in_line(host, vec![tracing]);
        super::budget::forget(base, base + 0x100_0000);
        let distance = unsafe { std::ptr::with_exposed_provenance::<f32>(hit.cpu).read_volatile() };
        (
            (distance * 4.0).round() / 4.0,
            waiting,
            super::budget::moving() - given,
        )
    };
    assert_eq!(traced(0x7DA0_0000_0000, true), (3.0, false, 1));
    assert_eq!(traced(0x7DA0_1000_0000, false), (3.0, false, 1));
    super::budget::MOVING_HELD_TESTED.set(true);
    let held = [
        traced(0x7DA0_2000_0000, true),
        traced(0x7DA0_3000_0000, false),
    ];
    super::budget::MOVING_HELD_TESTED.set(false);
    assert_eq!(held, [(1.0, true, 0), (1.0, true, 0)]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// A level is cut where one job meets another's work in place: an update
/// reading a structure a job before it in the run updates in place, and
/// an update in place of one a job before it in the run reads, begin runs
/// of their own; builds and updates into other destinations share a run.
#[test]
fn work_in_place_is_cut_apart() {
    let (x, y, z) = (0x7E80_0000_0000_u64, 0x7E80_0010_0000, 0x7E80_0020_0000);
    let update = |destination, source| {
        job(
            destination,
            ALLOW_UPDATE | UPDATE,
            source,
            Inputs::Bottom(Vec::new()),
        )
    };
    let built = |destination| job(destination, 0, 0, Inputs::Bottom(Vec::new()));
    let jobs = [update(x, x), update(y, x), built(z), update(x, x), built(z)];
    let level: Vec<&Job> = jobs.iter().collect();
    let runs: Vec<Vec<u64>> = super::apart(&level, |job| job)
        .iter()
        .map(|run| run.iter().map(|job| job.destination).collect())
        .collect();
    assert_eq!(runs, [vec![x], vec![y, z], vec![x, z]]);
    assert_eq!(super::apart(&[], |job: &Job| job).len(), 0);
}

/// While top levels are built in place, a top level built whole writes
/// the range at its address: a second one at that address begins a run of
/// its own, one at another address shares the run, and so does an update
/// reading another address. With `RAVANA_RT_TOPS_IN_PLACE=0`, or with
/// `RAVANA_ORDERED_NAMES=0`, top levels are not built in place: each takes
/// a range of its own and they share one run.
#[test]
fn top_levels_built_in_place_are_cut_apart() {
    let (x, y, z) = (0x7E90_0000_0000_u64, 0x7E90_0010_0000, 0x7E90_0020_0000);
    let instances = || {
        Inputs::Top(Instances {
            at: 0,
            count: 0,
            read: Vec::new(),
        })
    };
    let built = |destination| job(destination, 0, 0, instances());
    let jobs = [
        built(x),
        built(y),
        job(z, ALLOW_UPDATE | UPDATE, z, instances()),
        built(x),
        built(y),
    ];
    let level: Vec<&Job> = jobs.iter().collect();
    let runs = || -> Vec<Vec<u64>> {
        super::apart(&level, |job| job)
            .iter()
            .map(|run| run.iter().map(|job| job.destination).collect())
            .collect()
    };
    assert!(super::tops_in_place());
    assert_eq!(runs(), [vec![x, y, z], vec![x, y]]);
    super::TOPS_MOVED_TESTED.set(true);
    assert_eq!(runs(), [vec![x, y, z, x, y]]);
    super::TOPS_MOVED_TESTED.set(false);
    super::book::UNORDERED_TESTED.set(true);
    assert!(!super::tops_in_place());
    assert_eq!(runs(), [vec![x, y, z, x, y]]);
    super::book::UNORDERED_TESTED.set(false);
}

/// A level's builds are cut into chunks of at most 64; with the cost
/// budget also of at most 32 MiB of scratch and 8 ms of estimate, a build
/// past either alone, the level then taking its largest chunk's scratch,
/// as each chunk starts at the buffer's start once the one before ended;
/// without it every build's, in chunks of 64 alone.
#[test]
fn chunks_hold_their_count_scratch_and_estimate() {
    let mib = 1_u64 << 20;
    let sizes = [
        (10 * mib, 1_000_000),
        (10 * mib, 1_000_000),
        (20 * mib, 1_000_000),
        (40 * mib, 100),
        (mib, 7_000_000),
        (mib, 2_000_000),
    ];
    let cuts = super::chunked(&sizes, true);
    assert_eq!(cuts, [0..2, 2..3, 3..4, 4..5, 5..6]);
    assert_eq!(super::scratch_of(&sizes, &cuts, true), 40 * mib);
    let plain = super::chunked(&sizes, false);
    assert_eq!((plain.len(), plain.first()), (1, Some(&(0..6))));
    assert_eq!(super::scratch_of(&sizes, &plain, false), 82 * mib);
    let many = [(0, 0); 130];
    for costed in [true, false] {
        assert_eq!(super::chunked(&many, costed), [0..64, 64..128, 128..130]);
    }
    assert_eq!(super::chunked(&[], true).len(), 0);
}

/// On the card: a list's structure work counts the estimate of what is
/// recorded on it, a level's builds and then a copy, none of it past what
/// goes to the card only alone; the tests can give a list any, and a list
/// taken afresh holds none.
#[test]
fn a_list_counts_its_structure_work_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, copied) = (0x7EA0_0000_0000_u64, 0x7EA0_0010_0000_u64);
    let mut list = HostList::fresh(host).unwrap();
    assert_eq!(list.structure_work(), (0, false));
    let built = job(
        bottom,
        0,
        0,
        Inputs::Bottom(vec![triangle(&vertices, &indices)]),
    );
    recorded(host, &mut list, &[built], false);
    let (nanos, alone) = list.structure_work();
    assert!(nanos >= super::cost::bottom(1, false) && !alone, "{nanos}");
    copied_now(host, &mut list, (copied, bottom), false);
    assert!(list.structure_work().0 > nanos);
    list.set_structure_work(60_000_000, true);
    assert_eq!(list.structure_work(), (60_000_000, true));
    ran(host, list);
    assert_eq!(HostList::fresh(host).unwrap().structure_work(), (0, false));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The program of [`TRACE`] on `host`, its root signature and its
/// pipeline; none without the PC's shader compiler.
fn tracer(host: &crate::host::Host) -> Option<(ID3D12RootSignature, ID3D12PipelineState)> {
    let code = crate::pipeline::host_build::card_tests::compiled(TRACE, "cs_6_5")?;
    let root: ID3D12RootSignature = unsafe { host.device().CreateRootSignature(0, &code) }.unwrap();
    let pipeline = super::positions::pipeline(host.device(), &root, &code).unwrap();
    Some((root, pipeline))
}

/// A ray traced through the top level at title address `top` by a
/// dispatch recorded on `list` of `host` after what is recorded on it, by
/// the program of `root` and `pipeline`, the list then run through the
/// submission line: how far it went to the triangle it met, to a quarter,
/// -1 for none.
fn traced_on(
    host: &crate::host::Host,
    (root, pipeline): (&ID3D12RootSignature, &ID3D12PipelineState),
    mut list: HostList,
    top: u64,
) -> f32 {
    let bound = super::top::bound_on(host, &mut list, Some(top)).unwrap();
    let hit = make(host, Kind::Shared, 256).unwrap();
    let newest = list.newest().cloned().unwrap();
    unsafe { newest.SetComputeRootSignature(root) };
    unsafe { newest.SetPipelineState(pipeline) };
    unsafe { newest.SetComputeRootShaderResourceView(0, bound) };
    unsafe { newest.SetComputeRootUnorderedAccessView(1, hit.gpu) };
    unsafe { newest.Dispatch(1, 1, 1) };
    run_in_line(host, vec![list]);
    let distance = unsafe { std::ptr::with_exposed_provenance::<f32>(hit.cpu).read_volatile() };
    (distance * 4.0).round() / 4.0
}

/// On the card, through the submission line, the card past its memory
/// target: with `RAVANA_RT_AT_CALL` on, a bottom level and a top level
/// naming it one unit along, each asked by a call of its own on one list,
/// are built at their calls, nothing waiting, and a dispatch after them on
/// that list traces a ray through the top level that meets the triangle.
/// With the switch at 0 the bottom level waits for a later frame, held for
/// memory, the top level's instance names none, and the ray meets nothing.
/// Without the PC's shader compiler it checks nothing.
#[test]
fn a_structure_built_at_its_call_is_traced_by_the_next_dispatch_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() || !super::frozen::ready(host) {
        return;
    }
    let Some((root, pipeline)) = tracer(host) else {
        return;
    };
    super::budget::forget(0, u64::MAX);
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let traced = |base: u64, at_call: bool| {
        let (bottom, top) = (base, base + 0x10_0000);
        let built = job(
            bottom,
            0,
            0,
            Inputs::Bottom(vec![triangle(&vertices, &indices)]),
        );
        let named = job(
            top,
            0,
            0,
            Inputs::Top(Instances {
                at: 0,
                count: 1,
                read: vec![moved_instance(bottom, 1.0)],
            }),
        );
        super::AT_CALL_TESTED.set(at_call);
        super::OVER_TARGET_TESTED.set(true);
        crate::frame_begun();
        let mut list = HostList::fresh(host).unwrap();
        super::called(host, &mut list, vec![built], false);
        super::called(host, &mut list, vec![named], false);
        super::OVER_TARGET_TESTED.set(false);
        let waiting = super::budget::waits_within(bottom, bottom + 1);
        brought_up(
            host,
            vertices.as_ptr().expose_provenance(),
            size_of_val(&vertices),
        );
        brought_up(
            host,
            indices.as_ptr().expose_provenance(),
            size_of_val(&indices),
        );
        let met = traced_on(host, (&root, &pipeline), list, top);
        super::AT_CALL_TESTED.set(false);
        super::budget::forget(base, base + 0x100_0000);
        (met, waiting)
    };
    assert_eq!(traced(0x7DC0_0000_0000, true), (2.0, false));
    assert_eq!(traced(0x7DC0_1000_0000, false), (-1.0, true));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card, through the submission line: with `RAVANA_RT_AT_CALL` on,
/// a bottom level built for updates, asked again by an update out of place
/// from the one beside it, as the game updates a moving thing, is updated
/// where it stands, in its own range, counted as an update, and a ray
/// traced through a top level naming it meets the triangle where the
/// update put it; such an update at an address where nothing stands is
/// built whole, counted as a build. With the switch at 0 the update reads
/// the one beside it and writes a range of its own, counted as an update,
/// and so does the one where nothing stands. Without the PC's shader
/// compiler it checks nothing.
#[test]
fn an_update_at_its_call_runs_in_place_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let Some((root, pipeline)) = tracer(host) else {
        return;
    };
    let before = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let after = [0.0_f32, 0.0, 2.0, 1.0, 0.0, 2.0, 0.0, 1.0, 2.0];
    let indices = [0_u16, 1, 2, 0];
    let bring_up = |vertices: &[f32]| {
        brought_up(
            host,
            vertices.as_ptr().expose_provenance(),
            size_of_val(vertices),
        );
        brought_up(
            host,
            indices.as_ptr().expose_provenance(),
            size_of_val(&indices),
        );
    };
    let counted = || [UPDATES, BUILDS].map(|kind| COUNTS[kind].load(Ordering::Relaxed));
    let traced = |base: u64, at_call: bool, standing: bool| {
        let (beside, moving, top) = (base, base + 0x10_0000, base + 0x20_0000);
        let shaped = |vertices: &[f32]| Inputs::Bottom(vec![triangle(vertices, &indices)]);
        super::AT_CALL_TESTED.set(at_call);
        let mut made = HostList::fresh(host).unwrap();
        let mut built = vec![job(beside, ALLOW_UPDATE, 0, shaped(&before))];
        if standing {
            built.push(job(moving, ALLOW_UPDATE, 0, shaped(&before)));
        }
        recorded(host, &mut made, &built, false);
        bring_up(&before);
        ran(host, made);
        let range = at(moving).map(|(gpu, _)| gpu);
        let first = counted();
        let mut list = HostList::fresh(host).unwrap();
        let asked = job(moving, ALLOW_UPDATE | UPDATE, beside, shaped(&after));
        super::called(host, &mut list, vec![asked], false);
        let then = counted();
        let named = job(
            top,
            0,
            0,
            Inputs::Top(Instances {
                at: 0,
                count: 1,
                read: vec![instance(moving)],
            }),
        );
        super::called(host, &mut list, vec![named], false);
        bring_up(&after);
        let met = traced_on(host, (&root, &pipeline), list, top);
        let kept = at(moving).map(|(gpu, _)| gpu) == range;
        super::AT_CALL_TESTED.set(false);
        (met, kept, then[0] - first[0], then[1] - first[1])
    };
    assert_eq!(traced(0x7DD0_0000_0000, true, true), (3.0, true, 1, 0));
    assert_eq!(traced(0x7DD0_1000_0000, true, false), (3.0, false, 0, 1));
    assert_eq!(traced(0x7DD0_2000_0000, false, true), (3.0, false, 1, 0));
    assert_eq!(traced(0x7DD0_3000_0000, false, false), (3.0, false, 1, 0));
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// With `RAVANA_RT_AT_CALL` on an update starts from its destination and
/// writes it in place, whatever source its call names: it begins a run of
/// its own where a job before it in the run put a structure at its
/// destination, a build or an update, and shares the run with work at
/// other destinations. With the switch at 0 the same jobs share one run,
/// each update reading the source its call names.
#[test]
fn updates_at_their_call_are_cut_apart_by_their_destination() {
    let (x, y, z) = (0x7E78_0000_0000_u64, 0x7E78_0010_0000, 0x7E78_0020_0000);
    let update = |destination, source| {
        job(
            destination,
            ALLOW_UPDATE | UPDATE,
            source,
            Inputs::Bottom(Vec::new()),
        )
    };
    let built = |destination| job(destination, 0, 0, Inputs::Bottom(Vec::new()));
    let jobs = [built(x), update(x, y), update(y, x), built(z), update(z, z)];
    let level: Vec<&Job> = jobs.iter().collect();
    let runs = || -> Vec<Vec<u64>> {
        super::apart(&level, |job| job)
            .iter()
            .map(|run| run.iter().map(|job| job.destination).collect())
            .collect()
    };
    super::AT_CALL_TESTED.set(true);
    assert_eq!(runs(), [vec![x], vec![x, y, z], vec![z]]);
    super::AT_CALL_TESTED.set(false);
    assert_eq!(runs(), [vec![x, x, y, z, z]]);
}

/// A bottom level takes the least memory only where bottom levels do, and
/// a top level never; a top level is built for the fastest traces, its
/// fast build left out, where top levels are, and a bottom level never:
/// the host's flags otherwise.
#[test]
fn only_bottom_levels_take_the_least_memory() {
    use crate::rays::{built_flags_for, host_flags};
    for flags in [0, ALLOW_UPDATE, ALLOW_COMPACTION, 0x4, 0x8, 0x0C, 0x7F] {
        assert_eq!(
            built_flags_for(flags, false, true, true),
            host_flags(flags) | 0x10
        );
        assert_eq!(built_flags_for(flags, true, true, false), host_flags(flags));
        assert_eq!(
            built_flags_for(flags, false, false, true),
            host_flags(flags)
        );
        assert_eq!(
            built_flags_for(flags, true, false, true),
            (host_flags(flags) & !0x8) | 0x4
        );
    }
    assert_eq!(
        built_flags_for(ALLOW_UPDATE | 0x8, true, true, true),
        ALLOW_UPDATE | 0x4
    );
    assert!(!super::minimized());
}

/// On the card: bottom levels take the least memory while structure work
/// goes at its call on a card of less than 9 GiB of its own, and the sizes
/// told the title for a bottom level of 4,096 triangles are then no more
/// than with the game's flags, its scratch for a build and for an update
/// too; a top level's are the same either way, as are a bottom level's on
/// a larger card.
#[test]
fn bottom_levels_at_their_call_take_the_least_memory_on_small_cards_on_the_card() {
    use crate::rays::{Geometry, Holds, Shape, host_sizes};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let small = host
        .adapter()
        .and_then(crate::video::own_memory)
        .is_some_and(|own| own < 9 << 30);
    let bottom = |flags| Shape {
        flags,
        holds: Holds::Geometries(vec![Some(Geometry::Triangles {
            indices: 3 * 4096,
            vertices: 4096,
        })]),
    };
    let top = Shape {
        flags: 0,
        holds: Holds::Instances(4096),
    };
    for flags in [0, ALLOW_UPDATE, ALLOW_COMPACTION] {
        let plain = host_sizes(&bottom(flags)).unwrap();
        super::AT_CALL_TESTED.set(true);
        assert_eq!(super::minimized(), small);
        let least = host_sizes(&bottom(flags)).unwrap();
        let top_sizes = host_sizes(&top).unwrap();
        super::AT_CALL_TESTED.set(false);
        assert_eq!(top_sizes, host_sizes(&top).unwrap());
        if small {
            assert!(
                least.result <= plain.result
                    && least.scratch <= plain.scratch
                    && least.update <= plain.update,
                "{flags:#x}: {least:?} against {plain:?}"
            );
        } else {
            assert_eq!(least, plain);
        }
    }
}

/// On the card: a bottom level put on a list not sent yet counts among the
/// puts of lists not sent until the list is sent, or let go unsent, and a
/// top level never does; a table made with `RAVANA_RT_AT_CALL` on takes
/// room for those and [`super::book::AHEAD`] more past what the book and
/// the list's own work reach.
#[test]
fn bottom_levels_put_on_lists_not_sent_are_counted_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices = [0_u16, 1, 2, 0];
    let (bottom, other, top) = (
        0x7DE0_0000_0000_u64,
        0x7DE0_0010_0000_u64,
        0x7DE0_0020_0000_u64,
    );
    let shaped = || Inputs::Bottom(vec![triangle(&vertices, &indices)]);
    let before = super::book::unsent_puts();
    let mut first = HostList::fresh(host).unwrap();
    let jobs = [job(bottom, 0, 0, shaped()), tops_of(top, bottom, 1)];
    record_jobs(host, &mut first, &jobs, false);
    assert_eq!(super::book::unsent_puts(), before + 1);
    let second = HostList::fresh(host).unwrap();
    assert_eq!(
        super::book::reach_ahead(&second),
        super::book::reach(&second) + before + 1 + super::book::AHEAD
    );
    submitted(&mut first);
    assert_eq!(super::book::unsent_puts(), before);
    let mut unsent = HostList::fresh(host).unwrap();
    record_jobs(host, &mut unsent, &[job(other, 0, 0, shaped())], false);
    assert_eq!(super::book::unsent_puts(), before + 1);
    unsent.recycle();
    assert_eq!(super::book::unsent_puts(), before);
    for list in [first, second] {
        list.recycle();
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}
