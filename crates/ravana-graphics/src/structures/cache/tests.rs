//! The cache of serialized bottom levels on the card: what a build costs
//! against a restore, a restored bottom level tracing as the one built, a
//! later session restoring from disk, and a changed input or another
//! driver refused for a build.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_DESERIALIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_SERIALIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_SERIALIZATION,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_TYPE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL, D3D12_RAYTRACING_GEOMETRY_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC_0, D3D12_RAYTRACING_GEOMETRY_FLAGS,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
    ID3D12GraphicsCommandList4, ID3D12QueryHeap, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT};
use windows::core::Interface;

use super::super::book::submitted;
use super::super::{Inputs, Instances, Job, Triangles, at, called, record_jobs};
use super::{
    Blob, COUNTS, Memory, READ, REFUSED, RESTORED, SERIALIZED, WHYS, Why, memory_most_for,
};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};

/// The sides of the grids the costs are measured on, in vertices.
const SIDES: [u32; 4] = [24, 72, 224, 708];

/// The rays a trace sends a side, on a grid over the mesh.
const RAYS: u32 = 32;

/// Traces a grid of rays straight down through the scene, writing for each
/// the distance it met a triangle at and the triangle, or all ones.
const TRACE: &str = r#"
RaytracingAccelerationStructure scene : register(t0);
RWByteAddressBuffer hits : register(u0);

[RootSignature("SRV(t0), UAV(u0)")]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    RayDesc ray;
    ray.Origin = float3(0.3 + id.x * 0.5, 50.0, 0.3 + id.y * 0.5);
    ray.Direction = float3(0.0, -1.0, 0.0);
    ray.TMin = 0.0;
    ray.TMax = 100.0;
    RayQuery<RAY_FLAG_FORCE_OPAQUE> query;
    query.TraceRayInline(scene, RAY_FLAG_NONE, 0xFF, ray);
    while (query.Proceed())
    {
    }
    bool met = query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
    uint at = 8 * (id.y * 32 + id.x);
    hits.Store2(at, uint2(met ? asuint(query.CommittedRayT()) : 0xFFFFFFFF, met ? query.CommittedPrimitiveIndex() : 0xFFFFFFFF));
}
"#;

/// A grid of `side` by `side` vertices a unit apart, with heights of its
/// own, and its 16-bit indices, two triangles a square.
fn grid(side: u16) -> (Vec<f32>, Vec<u16>) {
    let mut vertices = Vec::new();
    for z in 0..side {
        for x in 0..side {
            let height = f32::from((x * 7 + z * 13) % 11) * 0.25;
            vertices.extend([f32::from(x), height, f32::from(z)]);
        }
    }
    let mut indices = Vec::new();
    for z in 0..side - 1 {
        for x in 0..side - 1 {
            let at = z * side + x;
            indices.extend([at, at + side, at + 1, at + 1, at + side, at + side + 1]);
        }
    }
    (vertices, indices)
}

/// The test's memory at `slice` as a title address.
fn address<T>(slice: &[T]) -> u64 {
    u64::try_from(slice.as_ptr().expose_provenance()).unwrap_or(0)
}

/// A rehydrate's job at `destination` of the mesh `vertices` and `indices`,
/// opaque, built to be compacted.
fn rehydrate(destination: u64, (vertices, indices): (&[f32], &[u16])) -> Job {
    Job {
        destination,
        span: crate::rays::ALIGNMENT,
        flags: 0x2,
        source: 0,
        inputs: Ok(Inputs::Bottom(vec![Triangles {
            flags: 1,
            index_format: 57,
            vertex_format: 6,
            indices: u32::try_from(indices.len()).unwrap_or(0),
            vertices: u32::try_from(vertices.len() / 3).unwrap_or(0),
            index_buffer: address(indices),
            vertex_buffer: address(vertices),
            stride: 12,
            ..Triangles::default()
        }])),
    }
}

/// Brings the copies on the card of the test's memory `slice` up to date,
/// as a submission does.
fn brought_up<T>(host: &Host, slice: &[T]) {
    let (at, bytes) = (
        address(slice),
        u64::try_from(size_of_val(slice)).unwrap_or(0),
    );
    if let Some(copy) = crate::memory::table::find(host, at, bytes) {
        copy.refresh(at, bytes);
    }
}

/// Closes `list` and runs it on `host`'s queue, waited for, then lets it
/// go.
fn ran(host: &Host, mut list: HostList) {
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
}

/// Records on a list of its own the rehydrate of the mesh at `destination`,
/// as a call of the title's in a frame of its own, sends and runs it.
fn rehydrated(host: &Host, destination: u64, mesh: (&[f32], &[u16])) {
    rehydrated_as(host, rehydrate(destination, mesh), mesh);
}

/// Records on a list of its own the rehydrate `job` of `mesh`, as a call
/// of the title's in a frame of its own, sends and runs it.
fn rehydrated_as(host: &Host, job: Job, mesh: (&[f32], &[u16])) {
    crate::frame_begun();
    let mut list = HostList::fresh(host).unwrap();
    called(host, &mut list, vec![job], true);
    brought_up(host, mesh.0);
    brought_up(host, mesh.1);
    submitted(&mut list);
    ran(host, list);
}

/// Runs the cache's steps on a list of their own `times` times, each sent
/// and run before the next.
fn settled(host: &Host, times: u32) {
    for _ in 0..times {
        let mut list = HostList::fresh(host).unwrap();
        super::settle(host, &mut list);
        submitted(&mut list);
        ran(host, list);
    }
}

/// Runs the compactions Ravana makes on its own and the cache's steps on
/// a list of their own `times` times, as calls do, each sent and run
/// before the next.
fn settled_own(host: &Host, times: u32) {
    for _ in 0..times {
        let mut list = HostList::fresh(host).unwrap();
        super::super::compact_own(host, &mut list);
        super::settle(host, &mut list);
        submitted(&mut list);
        ran(host, list);
    }
}

/// A count of [`COUNTS`].
fn count(place: usize) -> u64 {
    COUNTS[place].load(Ordering::Relaxed)
}

/// The refusals for `why`.
fn refusals(why: Why) -> u64 {
    WHYS.iter()
        .position(|&each| each == why)
        .map_or(0, |place| count(REFUSED + place))
}

/// An instance of the bottom level at title address `bottom`, identity,
/// every mask bit.
fn instance(bottom: u64) -> [u8; 64] {
    let mut instance = [0_u8; 64];
    for at in [0, 20, 40] {
        instance[at..at + 4].copy_from_slice(&1.0_f32.to_le_bytes());
    }
    instance[51] = 0xFF;
    instance[56..].copy_from_slice(&bottom.to_le_bytes());
    instance
}

/// What rays met through a top level at `top` naming the bottom level at
/// `bottom`, built on `host`: for each ray of the grid the distance's bits
/// and the triangle, all ones for none; none without the PC's compiler.
fn traced(host: &Host, (top, bottom): (u64, u64)) -> Option<Vec<[u32; 2]>> {
    let code = crate::pipeline::host_build::card_tests::compiled(TRACE, "cs_6_5")?;
    let root: ID3D12RootSignature = unsafe { host.device().CreateRootSignature(0, &code) }.ok()?;
    let pipeline = super::super::positions::pipeline(host.device(), &root, &code).ok()?;
    let job = Job {
        destination: top,
        span: 4096,
        flags: 0,
        source: 0,
        inputs: Ok(Inputs::Top(Instances {
            at: 0,
            count: 1,
            read: vec![instance(bottom)],
        })),
    };
    let mut tops = HostList::fresh(host).unwrap();
    record_jobs(host, &mut tops, &[job], false);
    submitted(&mut tops);
    ran(host, tops);
    let hits = make(host, Kind::Shared, u64::from(RAYS * RAYS) * 8).unwrap();
    let mut tracing = HostList::fresh(host).unwrap();
    let bound = super::super::top::bound_on(host, &mut tracing, Some(top))?;
    let newest = tracing.newest().cloned()?;
    unsafe { newest.SetComputeRootSignature(&root) };
    unsafe { newest.SetPipelineState(&pipeline) };
    unsafe { newest.SetComputeRootShaderResourceView(0, bound) };
    unsafe { newest.SetComputeRootUnorderedAccessView(1, hits.gpu) };
    unsafe { newest.Dispatch(RAYS / 8, RAYS / 8, 1) };
    ran(host, tracing);
    let words = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<[u32; 2]>(hits.cpu),
            usize::try_from(RAYS * RAYS).unwrap_or(0),
        )
    };
    Some(words.to_vec())
}

/// A test using the cache: the cache and an unbound memory on for its
/// thread, the structures another test left waiting to be serialized let
/// go, and all given back after.
struct Using;

impl Using {
    /// The cache and host structures' memory unbound on for this thread,
    /// nothing waiting to be serialized.
    fn begin() -> Self {
        super::forget_wanted();
        super::CACHE_TESTED.set(true);
        super::super::BOUND_TESTED.set(Some(u64::MAX));
        Self
    }
}

impl Drop for Using {
    /// Turns both off and lets go of what waits to be serialized.
    fn drop(&mut self) {
        super::forget_wanted();
        super::CACHE_TESTED.set(false);
        super::super::BOUND_TESTED.set(None);
    }
}

/// On the card: a rehydrate built once is compacted and serialized by the
/// cache's steps at later calls and kept, counted; the same mesh
/// rehydrated at another address is restored by a copy, counted, and rays
/// through a top level naming it meet every triangle at the same distance
/// as through one naming the one built.
#[test]
fn a_restored_bottom_level_traces_as_the_one_built_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let _using = Using::begin();
    let (vertices, indices) = grid(17);
    let (built, restored) = (0x7C10_0000_0000_u64, 0x7C10_0010_0000_u64);
    let before = [count(SERIALIZED), count(RESTORED)];
    rehydrated(host, built, (&vertices, &indices));
    settled(host, 2);
    assert_eq!(count(SERIALIZED), before[0] + 1);
    rehydrated(host, restored, (&vertices, &indices));
    assert_eq!(count(RESTORED), before[1] + 1);
    assert!(at(built).is_some() && at(restored).is_some());
    let (Some(first), Some(second)) = (
        traced(host, (0x7C10_0020_0000, built)),
        traced(host, (0x7C10_0030_0000, restored)),
    ) else {
        return;
    };
    let met = first.iter().filter(|hit| hit[1] != u32::MAX).count();
    assert!(met > usize::try_from(RAYS * RAYS / 2).unwrap_or(0), "{met}");
    assert_eq!(first, second);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a rehydrate that does not ask to be compacted, which
/// Ravana compacts on its own, is noted to be serialized from that
/// compaction and is, and the same mesh rehydrated again is restored and
/// traces as the one built.
#[test]
fn a_level_compacted_on_ravanas_own_is_kept_from_its_compaction_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let _using = Using::begin();
    super::super::OWN_TESTED.set(true);
    let (vertices, indices) = grid(15);
    let (built, restored) = (0x7C40_0000_0000_u64, 0x7C40_0010_0000_u64);
    let unasked = |destination| Job {
        flags: 0,
        ..rehydrate(destination, (&vertices, &indices))
    };
    let key = super::key_of(&unasked(0)).unwrap();
    let own = super::super::COUNTS[super::super::OWN_COMPACTED].load(Ordering::Relaxed);
    let before = [count(SERIALIZED), count(RESTORED)];
    rehydrated_as(host, unasked(built), (&vertices, &indices));
    assert!(
        super::WANTED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|one| one.key == key && one.own)
    );
    settled_own(host, 2);
    assert!(super::super::COUNTS[super::super::OWN_COMPACTED].load(Ordering::Relaxed) > own);
    assert_eq!(count(SERIALIZED), before[0] + 1);
    assert!(super::memory(|memory| memory.blobs.contains_key(&key)));
    rehydrated_as(host, unasked(restored), (&vertices, &indices));
    assert_eq!(count(RESTORED), before[1] + 1);
    super::super::OWN_TESTED.set(false);
    let (Some(first), Some(second)) = (
        traced(host, (0x7C40_0020_0000, built)),
        traced(host, (0x7C40_0030_0000, restored)),
    ) else {
        return;
    };
    assert_eq!(first, second);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a bottom level kept on disk is read back by the cache's
/// thread for a later session, whose memory starts empty: the first
/// rehydrate of it there is built as the file is read, counted, and the
/// next restored.
#[test]
fn a_kept_bottom_level_is_restored_in_a_later_session_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let _using = Using::begin();
    let (vertices, indices) = grid(13);
    let key = super::key_of(&rehydrate(0, (&vertices, &indices))).unwrap();
    rehydrated(host, 0x7C20_0000_0000, (&vertices, &indices));
    settled(host, 2);
    let written = Instant::now();
    while !super::disk(|disk| disk.files.contains_key(&key)) {
        assert!(written.elapsed() < Duration::from_secs(5), "never written");
        std::thread::sleep(Duration::from_millis(10));
    }
    super::forget_memory();
    let (read, restored) = (count(READ), count(RESTORED));
    rehydrated(host, 0x7C20_0010_0000, (&vertices, &indices));
    assert_eq!(count(RESTORED), restored);
    let asked = Instant::now();
    while super::memory(|memory| !memory.blobs.contains_key(&key)) {
        assert!(asked.elapsed() < Duration::from_secs(5), "never read");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(count(READ) > read);
    rehydrated(host, 0x7C20_0020_0000, (&vertices, &indices));
    assert_eq!(count(RESTORED), restored + 1);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a mesh kept, then rehydrated with one position changed,
/// has another key and is built, nothing restored; kept again unchanged,
/// a structure whose driver's matching identifier is not the device's, its
/// versioning data changed, is refused for the driver, counted, and built.
#[test]
fn a_changed_input_or_another_driver_is_built_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    let _using = Using::begin();
    let (mut vertices, indices) = grid(11);
    let key = super::key_of(&rehydrate(0, (&vertices, &indices))).unwrap();
    rehydrated(host, 0x7C30_0000_0000, (&vertices, &indices));
    settled(host, 2);
    assert!(super::memory(|memory| memory.blobs.contains_key(&key)));
    let restored = count(RESTORED);
    vertices[4] += 0.5;
    assert_ne!(
        super::key_of(&rehydrate(0, (&vertices, &indices))),
        Some(key)
    );
    rehydrated(host, 0x7C30_0010_0000, (&vertices, &indices));
    assert_eq!(count(RESTORED), restored);
    vertices[4] -= 0.5;
    super::changed_in_memory(&key, |bytes| bytes[16] ^= 0xFF);
    let driver = refusals(Why::Driver);
    rehydrated(host, 0x7C30_0020_0000, (&vertices, &indices));
    assert_eq!(
        (count(RESTORED), refusals(Why::Driver)),
        (restored, driver + 1)
    );
    assert!(at(0x7C30_0020_0000).is_some());
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// What one bottom level of `side` by `side` vertices costs on the card:
/// its build, its compaction and serialization, and its restore from
/// upload memory, each in milliseconds, with the bytes built, compacted
/// and serialized.
#[derive(Debug, Clone, Copy)]
struct Costs {
    /// Its triangles.
    triangles: u64,
    /// The build's milliseconds.
    build: f64,
    /// The restore's milliseconds.
    restore: f64,
    /// The bytes the build took.
    built: u64,
    /// The bytes serialized.
    serialized: u64,
    /// The milliseconds the processor takes to digest its vertices and
    /// indices, as its key does.
    key: f64,
}

/// The card's milliseconds over what `record` records on a list of
/// `host`'s, waited for.
#[expect(clippy::cast_precision_loss, reason = "the card's clock")]
fn timed(host: &Host, record: &dyn Fn(&ID3D12GraphicsCommandList4)) -> f64 {
    let mut heap: Option<ID3D12QueryHeap> = None;
    let desc = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: 2,
        NodeMask: 0,
    };
    unsafe {
        host.device()
            .CreateQueryHeap(&raw const desc, &raw mut heap)
    }
    .unwrap();
    let heap = heap.unwrap();
    let back = make(host, Kind::ReadBack, 16).unwrap();
    let rate = unsafe { host.queue().GetTimestampFrequency() }.unwrap() as f64;
    let list = HostList::fresh(host).unwrap();
    let list4: ID3D12GraphicsCommandList4 = list.newest().unwrap().cast().unwrap();
    let wait = [crate::list::barrier::every_access()];
    unsafe { list4.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
    record(&list4);
    unsafe { list4.ResourceBarrier(&wait) };
    unsafe { list4.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1) };
    unsafe {
        list4.ResolveQueryData(
            &heap,
            D3D12_QUERY_TYPE_TIMESTAMP,
            0,
            2,
            &back.resource,
            back.at,
        );
    }
    ran(host, list);
    let ticks = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u64>(back.cpu), 2)
    };
    (ticks[1] - ticks[0]) as f64 / rate * 1000.0
}

/// The size the card writes of `info` for the structure at `structure`.
fn written_size(
    host: &Host,
    structure: u64,
    info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC,
) -> u64 {
    let sizes = make(host, Kind::Shared, 256).unwrap();
    let asked = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
        DestBuffer: sizes.gpu,
        ..info
    };
    timed(host, &|list4| unsafe {
        list4.EmitRaytracingAccelerationStructurePostbuildInfo(&raw const asked, &[structure]);
    });
    unsafe { std::ptr::with_exposed_provenance::<u64>(sizes.cpu).read_volatile() }
}

/// The vertices and indices of a grid of `side` by `side` vertices, its
/// heights rippled.
fn mesh(side: u32) -> (Vec<f32>, Vec<u32>) {
    let mut vertices: Vec<f32> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for z in 0..side {
        for x in 0..side {
            #[expect(clippy::cast_precision_loss, reason = "a grid's coordinates")]
            vertices.extend([x as f32, ((x * 7 + z * 13) % 11) as f32 * 0.1, z as f32]);
        }
    }
    for z in 0..side - 1 {
        for x in 0..side - 1 {
            let at = z * side + x;
            indices.extend([at, at + 1, at + side, at + 1, at + side + 1, at + side]);
        }
    }
    (vertices, indices)
}

/// An upload buffer of `host`'s holding `data`.
fn uploaded<T: Copy>(host: &Host, data: &[T]) -> Buffer {
    let len = u64::try_from(size_of_val(data)).unwrap();
    let buffer = make(host, Kind::Upload, len.div_ceil(256) * 256).unwrap();
    unsafe {
        std::ptr::with_exposed_provenance_mut::<T>(buffer.cpu)
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
    }
    buffer
}

/// The bytes a 256-aligned range takes for `len`.
fn aligned(len: u64) -> u64 {
    len.div_ceil(256) * 256
}

/// A postbuild description asking `kind`, its destination filled later.
fn info_of(
    kind: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_TYPE,
) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
        DestBuffer: 0,
        InfoType: kind,
    }
}

/// The structure built at `structure` on `host`, compacted and then
/// serialized as the cache keeps it.
fn kept(host: &Host, structure: u64) -> Blob {
    let compacted_len = written_size(
        host,
        structure,
        info_of(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE),
    );
    let compacted = super::slabs::take(host, aligned(compacted_len)).unwrap();
    timed(host, &|list4| unsafe {
        list4.CopyRaytracingAccelerationStructure(
            compacted.gpu(),
            structure,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
        );
    });
    let serialized_len = written_size(
        host,
        compacted.gpu(),
        info_of(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_SERIALIZATION),
    );
    let serialized = make(host, Kind::Shared, aligned(serialized_len)).unwrap();
    timed(host, &|list4| unsafe {
        list4.CopyRaytracingAccelerationStructure(
            serialized.gpu,
            compacted.gpu(),
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_SERIALIZE,
        );
    });
    let len = usize::try_from(serialized_len).unwrap();
    let bytes = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(serialized.cpu), len)
    };
    Blob::checked(bytes.to_vec().into_boxed_slice()).unwrap()
}

/// What a bottom level of a grid of `side` by `side` vertices costs on
/// `host`, built fast to trace and to be compacted as rehydrates are.
fn costs(host: &Host, side: u32) -> Costs {
    let device = crate::rays::dxr_1_1().unwrap();
    let (vertices, indices) = mesh(side);
    let key = digested(&vertices, &indices);
    let vertex_buffer = uploaded(host, &vertices);
    let index_buffer = uploaded(host, &indices);
    let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(1),
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: DXGI_FORMAT_R32_UINT,
                VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                IndexCount: u32::try_from(indices.len()).unwrap(),
                VertexCount: u32::try_from(vertices.len() / 3).unwrap(),
                IndexBuffer: index_buffer.gpu,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: vertex_buffer.gpu,
                    StrideInBytes: 12,
                },
            },
        },
    };
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(0x4 | 0x2),
        NumDescs: 1,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
            pGeometryDescs: &raw const geometry,
        },
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        device.GetRaytracingAccelerationStructurePrebuildInfo(&raw const inputs, &raw mut info);
    }
    let target = super::slabs::take(host, aligned(info.ResultDataMaxSizeInBytes)).unwrap();
    let scratch = super::slabs::scratch(host, info.ScratchDataSizeInBytes.max(256)).unwrap();
    let build = timed(host, &|list4| {
        let description = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
            DestAccelerationStructureData: target.gpu(),
            Inputs: inputs,
            SourceAccelerationStructureData: 0,
            ScratchAccelerationStructureData: scratch.gpu,
        };
        unsafe { list4.BuildRaytracingAccelerationStructure(&raw const description, None) };
    });
    let blob = kept(host, target.gpu());
    let upload = uploaded(host, blob.bytes());
    let restored = super::slabs::take(host, aligned(blob.restored())).unwrap();
    let restore = timed(host, &|list4| unsafe {
        list4.CopyRaytracingAccelerationStructure(
            restored.gpu(),
            upload.gpu,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_DESERIALIZE,
        );
    });
    Costs {
        triangles: u64::try_from(indices.len() / 3).unwrap_or(0),
        build,
        restore,
        built: info.ResultDataMaxSizeInBytes,
        serialized: blob.len(),
        key,
    }
}

/// The processor's milliseconds to digest `vertices` and `indices` as a
/// key reads them, copied through pieces as the title's memory is read.
fn digested(vertices: &[f32], indices: &[u32]) -> f64 {
    let started = Instant::now();
    let mut hasher = blake3::Hasher::new();
    let mut piece = vec![0_u8; 256 << 10];
    let vertices = unsafe {
        std::slice::from_raw_parts(vertices.as_ptr().cast::<u8>(), size_of_val(vertices))
    };
    let indices =
        unsafe { std::slice::from_raw_parts(indices.as_ptr().cast::<u8>(), size_of_val(indices)) };
    for chunk in vertices
        .chunks(piece.len())
        .chain(indices.chunks(piece.len()))
    {
        piece[..chunk.len()].copy_from_slice(chunk);
        hasher.update(&piece[..chunk.len()]);
    }
    std::hint::black_box(hasher.finalize());
    started.elapsed().as_secs_f64() * 1000.0
}

/// On the card: a bottom level of grids from a thousand triangles to a
/// million, built fast to trace and compacted as rehydrates are, takes
/// several times longer to build than to restore from its serialized
/// bytes, which hold about what it takes compacted; the costs are told.
#[test]
#[expect(clippy::print_stderr, reason = "the costs measured, for the report")]
fn a_restore_costs_a_fraction_of_a_build_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if crate::rays::dxr_1_1().is_none() {
        return;
    }
    for side in SIDES {
        let costs = costs(host, side);
        eprintln!(
            "{} triangles: build {:.3} ms into {} KiB, restore {:.3} ms from {} KiB, key {:.3} ms",
            costs.triangles,
            costs.build,
            costs.built >> 10,
            costs.restore,
            costs.serialized >> 10,
            costs.key
        );
        assert!(costs.serialized < costs.built, "{costs:?}");
        assert!(costs.restore < costs.build, "{costs:?}");
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// Kept in memory past what the PC's memory tier keeps, the least lately
/// used go first: of 300 blobs of 1 MiB a PC of 16 GiB or less keeps the
/// newest 128 MiB, a larger one all of them, and a switch set wins.
#[test]
fn memory_held_to_its_tier() {
    use ravana_sys::memory::Tier;
    for (tier, asked, kept) in [
        (Tier::Small, None, 128_u64 << 20),
        (Tier::Limited, None, 300 << 20),
        (Tier::Large, None, 300 << 20),
        (Tier::Large, Some(64), 64 << 20),
    ] {
        let most = memory_most_for(tier, asked);
        let mut memory = Memory::default();
        for at in 0..300_u32 {
            let mut key = [0_u8; 32];
            key[..4].copy_from_slice(&at.to_le_bytes());
            let blob = Blob {
                bytes: vec![0_u8; 1 << 20].into_boxed_slice(),
                restored: 1,
            };
            memory.remember(key, std::sync::Arc::new(blob), most);
        }
        assert_eq!(memory.bytes, kept, "{tier:?} {asked:?}");
        let mut newest = [0_u8; 32];
        newest[..4].copy_from_slice(&299_u32.to_le_bytes());
        assert!(memory.recall(&newest).is_some());
    }
}
