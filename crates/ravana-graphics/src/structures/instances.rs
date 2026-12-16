//! The host instances of top levels, made on the card as their lists run
//! (`instances.hlsl`) from the instances the title wrote: read through the
//! copy of title memory holding them, or, laid apart behind pointers or
//! with no copy, as the processor read them into upload memory. Each
//! names its bottom level by the title address it was built at, looked up
//! in the table of the bottom levels standing that the top level's list
//! fills as it is sent, from the book as the card will find it then with
//! the list's own work before the top level (`book`), and is given the
//! card address of the host structure there; one naming none is given no
//! structure and a mask of 0, and counted on the card with the address it
//! named, written in turn over the 4,096 places of a sample, which the
//! structures' report sorts and the frame's budget builds first (`budget`),
//! and counted apart where its own mask was 0 already, as no ray of the
//! title's meets it then. With `RAVANA_RT_STAND_IN`, on unless 0, one that
//! named a bottom level, by an address not 0, is given the stand-in in
//! place of no structure, a bottom level of Ravana's own of one small
//! triangle built once, counted: its mask of 0 hides it from every ray,
//! but it stays in its top level, where DXR leaves an instance of no
//! structure at a build out of every update of that top level until the
//! next whole build, so an update once its bottom level is built takes it.
//! One
//! naming a bottom level whose range's slot among the stamps does not hold
//! the stamp the book gave it names none too, as the card has not built
//! that structure yet in its order, and is counted apart, named before
//! built (`stamps`), and marks each bottom level it finds, built or not,
//! with the frame it was recorded at, in its range's slot (`stamps`), so
//! the bottom levels no top level named lately are known (`evict`). With
//! `RAVANA_RT_AT_CALL` on there is no stand-in, no stamp check and no
//! mark: an instance naming a bottom level the table does not hold names
//! no structure, its mask 0, and one it holds takes it, the book naming
//! only what a list sent before built. The
//! same pass writes the top level's instance array in the pool. A top level built so holds every bottom level the table
//! names and their copies, as any of them may be named, and so do its
//! range and its array while it is what the card finds built there last
//! (`Named`). What a table holds
//! is made again only once a bottom level in the book changed: made, ended,
//! or given another range, copy or stamp.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL, D3D12_RAYTRACING_GEOMETRY_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC_0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList4, ID3D12PipelineState,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_UNKNOWN};
use windows::core::Interface;

use super::Structure;
use super::positions::{self, Piece};
use super::slabs::{self, Range};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

#[cfg(test)]
mod tests;

/// The pass's program.
const SOURCE: &str = include_str!("instances.hlsl");

/// The threads of a group.
const GROUP: u32 = 64;

/// The most groups a dispatch runs.
const MOST_GROUPS: u32 = 65_535;

/// The places of the tally's sample, as the pass keeps them.
const PLACES: u32 = 4096;

/// Where the tally's sample starts.
const SAMPLE: usize = 16;

/// Where the tally's count of instances naming no host structure whose
/// own mask was 0 lies, past the sample.
const MASKED: usize = SAMPLE + 8 * PLACES as usize;

/// Where the tally's count of instances given the stand-in lies, beside
/// [`MASKED`].
const STOOD: usize = MASKED + 4;

/// Whether an instance that named a bottom level the pass finds none for
/// is given the stand-in, so it stays in its top level for the updates:
/// `RAVANA_RT_STAND_IN`, on unless 0.
static STAND_IN: Flag = Flag::new("RAVANA_RT_STAND_IN", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the stand-in: none as
    /// the switch says.
    static STAND_IN_FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Has the calling test's passes give the stand-in, or not, whatever
/// `RAVANA_RT_STAND_IN` says; none goes back to it.
#[cfg(test)]
pub(super) fn force_stand_in(on: Option<bool>) {
    STAND_IN_FORCED.set(on);
}

/// Whether instances naming none are given the stand-in:
/// `RAVANA_RT_STAND_IN`, or a test's word.
fn stands_in() -> bool {
    #[cfg(test)]
    if let Some(forced) = STAND_IN_FORCED.get() {
        return forced;
    }
    STAND_IN.on()
}

/// The stand-in, once built: its range; none where it could not be.
static STOOD_IN: OnceLock<Option<Arc<Range>>> = OnceLock::new();

/// The corners of the stand-in's one triangle, a thousandth of a unit
/// across at the origin.
const CORNERS: [f32; 9] = [0.0, 0.0, 0.0, 0.001, 0.0, 0.0, 0.0, 0.001, 0.0];

/// The bytes of a table's head: its count of entries, then three dwords
/// left 0.
const HEAD: u64 = 16;

/// The entries a table has room for at least.
const ROOM_LEAST: usize = 1024;

/// Changes of a bottom level in the book that the table shows, since the
/// start.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The table made last, with the count of changes it was made at.
static LAST: Mutex<Option<(u64, Arc<Standing>)>> = Mutex::new(None);

/// Bottom levels left out of a table for want of room, since the start.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// The bottom levels standing in the book, as the pass looks them up.
#[derive(Debug, Default)]
pub(super) struct Standing {
    /// For each, in the order of the title addresses, its title address
    /// and the card address of its host structure.
    names: Vec<u64>,
    /// Beside each, the pool offset of its copy of triangles, or
    /// [`positions::NONE`].
    offsets: Vec<u32>,
    /// Beside each, its range's slot among the stamps, or
    /// [`super::stamps::NO_SLOT`], and the stamp the slot holds once the
    /// card has built it.
    expect: Vec<u32>,
    /// Their ranges, which a top level built from the table holds.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "held so that the ranges a filled table names live while a top level reads it"
        )
    )]
    holds: Vec<Arc<Range>>,
    /// Their copies, which the top level's array may name.
    #[expect(
        dead_code,
        reason = "held so that the copies a filled table names live while a top level's array names them"
    )]
    copies: Vec<Arc<Piece>>,
}

/// What the table shows of `structure`: for a bottom level, the card
/// address of its host structure, its copy's pool offset, its range's slot
/// and its stamp; none for a top level.
pub(super) fn shown(structure: &Structure) -> Option<(u64, u32, u32, u32)> {
    (!structure.top).then(|| {
        let offset = structure
            .copy
            .as_ref()
            .map_or(positions::NONE, |piece| piece.offset());
        (
            structure.range.gpu(),
            offset,
            structure.range.slot(),
            structure.stamp,
        )
    })
}

/// Notes, under the book's lock, that a bottom level the table shows
/// changed.
pub(super) fn changed() {
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// The bottom levels standing in `book`, which the caller holds locked:
/// the table made last while none changed since, else one made now.
pub(super) fn standing(book: &BTreeMap<u64, Structure>) -> Arc<Standing> {
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let now = CHANGES.load(Ordering::Relaxed);
    if let Some((made_at, table)) = last.as_ref()
        && *made_at == now
    {
        return Arc::clone(table);
    }
    let bottoms: Vec<(u64, &Structure)> = book
        .iter()
        .filter(|(_, structure)| !structure.top)
        .map(|(&at, structure)| (at, structure))
        .collect();
    let made = Arc::new(Standing {
        names: bottoms
            .iter()
            .flat_map(|&(at, structure)| [at, structure.range.gpu()])
            .collect(),
        offsets: bottoms
            .iter()
            .map(|&(_, structure)| {
                structure
                    .copy
                    .as_ref()
                    .map_or(positions::NONE, |piece| piece.offset())
            })
            .collect(),
        expect: bottoms
            .iter()
            .flat_map(|&(_, structure)| [structure.range.slot(), structure.stamp])
            .collect(),
        holds: bottoms
            .iter()
            .map(|&(_, structure)| Arc::clone(&structure.range))
            .collect(),
        copies: bottoms
            .iter()
            .filter_map(|&(_, structure)| structure.copy.clone())
            .collect(),
    });
    *last = Some((now, Arc::clone(&made)));
    made
}

/// The table of the bottom levels named by what the card finds written
/// last in a piece of structure memory, a top level in its range or its
/// instances in its array, as the lists sent so far leave it; none for a
/// bottom level's. The piece holds it while it lives, so a list keeping
/// the piece for a read keeps what the card finds named there.
#[derive(Debug, Default)]
pub(super) struct Named(Mutex<Option<Arc<Fill>>>);

impl Named {
    /// The table it holds.
    pub(super) fn get(&self) -> Option<Arc<Fill>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Holds `table` in place of the one held before, which it gives back.
    pub(super) fn replace(&self, table: Option<Arc<Fill>>) -> Option<Arc<Fill>> {
        std::mem::replace(
            &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner),
            table,
        )
    }
}

/// A table of the bottom levels standing that the instance passes of a
/// list's top levels read, in upload memory the list holds until it is
/// reset, filled as the list is sent; the top levels reading it hold what
/// it was filled from once it is.
#[derive(Debug)]
pub(super) struct Fill {
    /// The upload memory.
    upload: Buffer,
    /// The entries it has room for.
    capacity: u32,
    /// What it was filled from.
    filled: OnceLock<Arc<Standing>>,
}

// SAFETY: D3D12 objects are free-threaded, and the upload memory is
// written once, as the list holding it is sent, before the card reads it.
unsafe impl Send for Fill {}
// SAFETY: as above.
unsafe impl Sync for Fill {}

impl Fill {
    /// The upload memory, which the recording list holds.
    pub(super) const fn upload(&self) -> &Buffer {
        &self.upload
    }

    /// Fills it from the bottom levels standing in `book`, which the
    /// caller holds locked, as many as it has room for, in the order of
    /// their title addresses, those left out counted; once.
    pub(super) fn fill(&self, book: &BTreeMap<u64, Structure>) {
        self.write(standing(book));
    }

    /// Writes `standing` into it, as many entries as it has room for, the
    /// rest counted as left out, and keeps it; once.
    fn write(&self, standing: Arc<Standing>) {
        if self.filled.get().is_some() {
            return;
        }
        let entries = standing.offsets.len();
        let room = usize::try_from(self.capacity).unwrap_or(0);
        let kept = entries.min(room);
        LEFT_OUT.fetch_add(
            u64::try_from(entries - kept).unwrap_or(0),
            Ordering::Relaxed,
        );
        let count = u32::try_from(kept).unwrap_or(0);
        super::write(&self.upload, 0, &count.to_le_bytes());
        let bytes = |words: &[u64]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let dwords = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let layout = Layout::of(self.capacity);
        super::write(
            &self.upload,
            layout.names,
            &bytes(&standing.names[..2 * kept]),
        );
        super::write(
            &self.upload,
            layout.offsets,
            &dwords(&standing.offsets[..kept]),
        );
        super::write(
            &self.upload,
            layout.expect,
            &dwords(&standing.expect[..2 * kept]),
        );
        let _ = self.filled.set(standing);
    }

    /// The card addresses of the bottom levels it was filled with, for the
    /// tests.
    #[cfg(test)]
    pub(super) fn ranges(&self) -> Vec<u64> {
        self.filled.get().map_or_else(Vec::new, |standing| {
            standing.holds.iter().map(|range| range.gpu()).collect()
        })
    }
}

/// Where the parts of a table lie from its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// The names, 16 bytes an entry.
    names: u64,
    /// The copies' offsets, 4 bytes an entry.
    offsets: u64,
    /// The slots and stamps, 8 bytes an entry.
    expect: u64,
    /// The bytes of the whole.
    bytes: u64,
}

impl Layout {
    /// The layout of a table with room for `capacity` entries: its head,
    /// the names, the offsets, the slots and stamps, each part on 16 bytes.
    fn of(capacity: u32) -> Self {
        let capacity = u64::from(capacity);
        let names = HEAD;
        let offsets = names + 16 * capacity;
        let expect = offsets + (4 * capacity).next_multiple_of(16);
        Self {
            names,
            offsets,
            expect,
            bytes: expect + 8 * capacity,
        }
    }
}

/// The bottom levels left out of tables for want of room since the start.
pub(super) fn left_out() -> u64 {
    LEFT_OUT.load(Ordering::Relaxed)
}

/// The bytes of the tally: its counts, its sample's places, then the
/// count of those naming none whose own mask was 0, in 16 bytes of its
/// own.
fn tally_bytes() -> u64 {
    16 + 8 * u64::from(PLACES) + 16
}

/// A table in upload memory on `host` with room for `reach` entries and a
/// quarter more, [`ROOM_LEAST`] at least, its head 0 until filled; none
/// when none can be had.
pub(super) fn table(host: &Host, reach: usize) -> Option<Fill> {
    let room = reach.saturating_add(reach / 4).max(ROOM_LEAST);
    let capacity = u32::try_from(room).ok()?;
    let upload = factory::upload(host, Layout::of(capacity).bytes)?;
    super::write(&upload, 0, &[0; 16]);
    Some(Fill {
        upload,
        capacity,
        filled: OnceLock::new(),
    })
}

/// The pass on the host device and its tally.
struct Pass {
    /// The root signature it declares.
    root: ID3D12RootSignature,
    /// Its pipeline.
    pipeline: ID3D12PipelineState,
    /// The tally, in memory the processor reads.
    tally: Buffer,
}

// SAFETY: D3D12 objects are free-threaded, and the tally is written by
// the card alone and read by the processor without a lock.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// The pass, made the first time it is asked for; none, said once, when
/// it cannot be.
static PASS: OnceLock<Option<Pass>> = OnceLock::new();

/// The pass on `host`, made the first time.
fn pass(host: &Host) -> Option<&'static Pass> {
    PASS.get_or_init(|| {
        made(host)
            .inspect_err(|error| {
                tracing::warn!(target: "d3d12", %error, "the pass making the host instances of top levels cannot be made: no top level is built");
            })
            .ok()
    })
    .as_ref()
}

/// The pass and its tally, zeroed, made on `host`.
///
/// # Errors
///
/// Returns the compiler's or the device's refusal.
fn made(host: &Host) -> Result<Pass, String> {
    let device = host.device();
    let code = crate::helpers::code(SOURCE, "make_instances", "cs_5_1")
        .map_err(|error| format!("make_instances: {error}"))?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &code) }.map_err(|error| error.message())?;
    let tally = factory::make(host, Kind::Shared, tally_bytes())
        .filter(|buffer| buffer.cpu != 0)
        .ok_or_else(|| String::from("no tally in memory the processor reads"))?;
    let bytes = usize::try_from(tally_bytes()).map_err(|error| error.to_string())?;
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(tally.cpu).write_bytes(0, bytes) };
    Ok(Pass {
        pipeline: positions::pipeline(device, &root, &code)?,
        root,
        tally,
    })
}

/// Whether the pass can be had on `host`.
pub(super) fn ready(host: &Host) -> bool {
    pass(host).is_some()
}

/// A top level's instances made on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Making {
    /// The card address of its instances as the title wrote them, in the
    /// copy of title memory holding them or in upload memory, on 4 bytes.
    pub(super) source: u64,
    /// How many.
    pub(super) count: u32,
    /// The card address its host instances are made at, on 16 bytes.
    pub(super) into: u64,
    /// The card address of its instance array in the pool; none without
    /// one.
    pub(super) array: Option<u64>,
}

/// Records on `list` of `host` the passes `making`, which read `table`,
/// marking the bottom levels they find with the frame now where the slots
/// can be had, and giving those naming none the stand-in with
/// `RAVANA_RT_STAND_IN`; one of no instances only writes its array's count,
/// and one of no instances and no array is passed over. With
/// `RAVANA_RT_AT_CALL` on nothing is marked, no stamp is checked and those
/// naming none name no structure, their mask 0.
pub(super) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    table: &Fill,
    making: &[Making],
) {
    let Some(pass) = pass(host) else {
        return;
    };
    unsafe { list.SetComputeRootSignature(&pass.root) };
    unsafe { list.SetPipelineState(&pass.pipeline) };
    unsafe { list.SetComputeRootShaderResourceView(2, table.upload.gpu) };
    unsafe { list.SetComputeRootUnorderedAccessView(5, pass.tally.gpu) };
    let checked = !super::at_call();
    let slots = super::stamps::address();
    let frame = slots
        .filter(|_| checked)
        .map_or(0, |_| super::stamps::mark_now());
    let slots = slots.unwrap_or(pass.tally.gpu);
    unsafe { list.SetComputeRootUnorderedAccessView(6, slots) };
    let stood = if checked && stands_in() {
        stand_in(host)
    } else {
        0
    };
    let [stood_low, stood_high] =
        [stood & u64::from(u32::MAX), stood >> 32].map(|half| u32::try_from(half).unwrap_or(0));
    for one in making {
        let (source, into) = if one.count == 0 {
            let Some(array) = one.array else {
                continue;
            };
            (table.upload.gpu, array)
        } else {
            (one.source, one.into)
        };
        let groups = one.count.div_ceil(GROUP).clamp(1, MOST_GROUPS);
        let constants = [
            one.count,
            table.capacity,
            u32::try_from(source & 15).unwrap_or(0),
            u32::from(one.array.is_some()),
            frame,
            stood_low,
            stood_high,
            u32::from(checked),
        ];
        unsafe { list.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootShaderResourceView(1, source & !15) };
        unsafe { list.SetComputeRootUnorderedAccessView(3, into) };
        unsafe { list.SetComputeRootUnorderedAccessView(4, one.array.unwrap_or(into)) };
        unsafe { list.Dispatch(groups, 1, 1) };
    }
}

/// The tally's dword at `index`, read without a lock; 0 before the pass
/// is made.
fn tally_word(index: usize) -> u32 {
    PASS.get().and_then(Option::as_ref).map_or(0, |pass| {
        let at = pass.tally.cpu + 4 * index;
        unsafe { std::ptr::with_exposed_provenance::<u32>(at).read_volatile() }
    })
}

/// The instances naming no host structure the passes counted since the
/// start, wrapping past `u32::MAX`, and the sample's places written, which
/// count the same instances as they write their addresses in turn.
pub(super) fn missed() -> (u32, u32) {
    (tally_word(0), tally_word(1))
}

/// The addresses instances naming no host structure named since the
/// sample's places written stood at `seen`, the latest last, at most a
/// place's worth of each, with `seen` moved to the places written now.
pub(super) fn named_since(seen: &mut u32) -> Vec<u64> {
    let (_, turns) = missed();
    let named = sampled(*seen, turns);
    *seen = turns;
    named
}

/// Of the instances naming no host structure, those whose own mask was 0
/// already, so that no ray of the title's met them, that the passes
/// counted since the start, wrapping past `u32::MAX`.
pub(super) fn masked() -> u32 {
    tally_word(MASKED / 4)
}

/// The instances naming a bottom level the card had not built yet in its
/// order, made to name none, that the passes counted since the start,
/// wrapping past `u32::MAX`.
pub(super) fn unbuilt() -> u32 {
    tally_word(2)
}

/// The instances naming none that named a bottom level and were given the
/// stand-in, that the passes counted since the start, wrapping past
/// `u32::MAX`.
pub(super) fn stood_in() -> u32 {
    tally_word(STOOD / 4)
}

/// The card address of the stand-in on `host`, built the first time; 0
/// where it cannot be, said once.
pub(super) fn stand_in(host: &Host) -> u64 {
    STOOD_IN
        .get_or_init(|| {
            let made = build_stand_in(host);
            if made.is_none() {
                tracing::warn!(target: "d3d12", "the stand-in bottom level could not be built: instances naming none name no structure, and updates of their top levels leave them out");
            }
            made
        })
        .as_ref()
        .map_or(0, |range| range.gpu())
}

/// A bottom level of the one triangle of [`CORNERS`] built on `host` on a
/// list of its own and waited for; none where the card answers no DXR 1.1
/// or refuses it.
fn build_stand_in(host: &Host) -> Option<Arc<Range>> {
    let device = crate::rays::dxr_1_1()?;
    let corners = factory::upload(host, 256)?;
    let bytes: Vec<u8> = CORNERS
        .iter()
        .flat_map(|corner| corner.to_le_bytes())
        .collect();
    super::write(&corners, 0, &bytes);
    let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: DXGI_FORMAT_UNKNOWN,
                VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                IndexCount: 0,
                VertexCount: 3,
                IndexBuffer: 0,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: corners.gpu,
                    StrideInBytes: 12,
                },
            },
        },
    };
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(0),
        NumDescs: 1,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
            pGeometryDescs: &raw const geometry,
        },
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        device.GetRaytracingAccelerationStructurePrebuildInfo(&raw const inputs, &raw mut info);
    };
    let size = info
        .ResultDataMaxSizeInBytes
        .max(1)
        .div_ceil(slabs::ALIGNMENT)
        * slabs::ALIGNMENT;
    let range = slabs::take(host, size)?;
    let scratch = slabs::scratch(host, info.ScratchDataSizeInBytes.max(slabs::ALIGNMENT))?;
    let mut list = crate::list::host::HostList::fresh(host).ok()?;
    let built = list
        .list()
        .cast::<ID3D12GraphicsCommandList4>()
        .ok()
        .map(|list4| {
            let description = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: range.gpu(),
                Inputs: inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.gpu,
            };
            unsafe { list4.BuildRaytracingAccelerationStructure(&raw const description, None) };
            let wait = [crate::list::barrier::every_access()];
            unsafe { list4.ResourceBarrier(&wait) };
        });
    let ran =
        built.is_some() && list.close().is_ok() && host.run_now(&[list.command_list()]).is_ok();
    list.recycle();
    slabs::scratch_back(scratch);
    factory::give_back(corners);
    ran.then_some(range)
}

/// The instances whose transform held a word not finite or past 1e10,
/// made to name none with their transform zeros, that the passes counted
/// since the start, wrapping past `u32::MAX`.
pub(super) fn unbounded() -> u32 {
    tally_word(3)
}

/// The places of the sample written after the first `seen` of `turns`,
/// the latest last: those the pass has not written over since.
fn fresh_places(seen: u32, turns: u32) -> impl Iterator<Item = usize> {
    let fresh = turns.wrapping_sub(seen).min(PLACES);
    (0..fresh)
        .rev()
        .map(move |back| usize::try_from(turns.wrapping_sub(back + 1) % PLACES).unwrap_or(0))
}

/// The addresses the sample holds of the places written after the first
/// `seen` of `turns`, the latest last: those the pass has not written over
/// since.
pub(super) fn sampled(seen: u32, turns: u32) -> Vec<u64> {
    fresh_places(seen, turns)
        .map(|place| {
            let low = u64::from(tally_word(SAMPLE / 4 + 2 * place));
            let high = u64::from(tally_word(SAMPLE / 4 + 2 * place + 1));
            low | high << 32
        })
        .collect()
}
