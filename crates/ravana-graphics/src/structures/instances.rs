//! The host instances of top levels, made on the card as their lists run
//! (`instances.hlsl`) from the instances the title wrote: read through the
//! copy of title memory holding them, or, laid apart behind pointers or
//! with no copy, as the processor read them into upload memory. Each
//! names its bottom level by the title address it was built at, looked up
//! in the table of the bottom levels standing in the book as the build was
//! recorded, and is given the card address of the host structure there;
//! one naming none is given no structure and a mask of 0, and counted on
//! the card with a sample of the addresses such instances named, which the
//! structures' report reads. One naming a bottom level whose range's slot
//! among the stamps does not hold the stamp the book gave it names none
//! too, as the card has not built that structure yet in its order, and is
//! counted apart, named before built (`stamps`). The same pass writes the top level's instance
//! array in the pool. A top level built so holds every bottom level the
//! table names and their copies, as any of them may be named. The table is
//! made again only once a bottom level in the book changed: made, ended,
//! or given another range or copy.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12RootSignature,
};

use super::positions::{self, Piece};
use super::slabs::Range;
use super::{BOOK, Structure};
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
const PLACES: u32 = 256;

/// Where the tally's sample starts.
const SAMPLE: usize = 16;

/// Changes of a bottom level in the book that the table shows, since the
/// start.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The table made last, with the count of changes it was made at.
static LAST: Mutex<Option<(u64, Arc<Standing>)>> = Mutex::new(None);

/// The bottom levels standing in the book, as the pass looks them up.
#[derive(Debug)]
pub(super) struct Standing {
    /// For each, in the order of the title addresses, its title address
    /// and the card address of its host structure.
    names: Vec<u64>,
    /// Beside each, the pool offset of its copy of triangles, or
    /// [`positions::NONE`].
    offsets: Vec<u32>,
    /// Beside each, its range's slot among the stamps, or
    /// [`super::stamps::NO_SLOT`], and the stamp the slot holds once the card has
    /// built it.
    expect: Vec<u32>,
    /// Their ranges, which a top level built from the table holds.
    pub(super) holds: Arc<Vec<Arc<Range>>>,
    /// Their copies, which the top level's array may name.
    pub(super) copies: Arc<Vec<Arc<Piece>>>,
}

/// What the table shows of `structure`: for a bottom level, the card
/// address of its host structure, its copy's pool offset and the stamp
/// its range's slot holds once the card has built it; none for a top
/// level.
pub(super) fn shown(structure: &Structure) -> Option<(u64, u32, u32)> {
    (!structure.top).then(|| {
        let offset = structure
            .copy
            .as_ref()
            .map_or(positions::NONE, |piece| piece.offset());
        (structure.range.gpu(), offset, structure.stamp)
    })
}

/// Notes, under the book's lock, that a bottom level the table shows
/// changed.
pub(super) fn changed() {
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// The bottom levels standing in the book now: the table made last while
/// none changed since, else one made now.
pub(super) fn standing() -> Arc<Standing> {
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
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
        holds: Arc::new(
            bottoms
                .iter()
                .map(|&(_, structure)| Arc::clone(&structure.range))
                .collect(),
        ),
        copies: Arc::new(
            bottoms
                .iter()
                .filter_map(|&(_, structure)| structure.copy.clone())
                .collect(),
        ),
    });
    drop(book);
    *last = Some((now, Arc::clone(&made)));
    made
}

/// A table of the bottom levels standing, in upload memory, which the
/// passes of one call read.
#[derive(Debug)]
pub(super) struct Table {
    /// The upload memory, which the recording list holds.
    pub(super) upload: Buffer,
    /// Its entries.
    entries: u32,
}

impl Table {
    /// The card address of its names.
    fn names(&self) -> u64 {
        self.upload.gpu
    }

    /// The card address of the copies' offsets beside them.
    fn offsets(&self) -> u64 {
        self.upload.gpu + names_bytes(self.entries)
    }

    /// The card address of the slots and stamps beside them.
    fn expect(&self) -> u64 {
        self.offsets() + offsets_bytes(self.entries)
    }
}

/// The bytes of the names of a table of `entries`, 16 at least.
fn names_bytes(entries: u32) -> u64 {
    (16 * u64::from(entries)).max(16)
}

/// The bytes of the copies' offsets of a table of `entries`, on 16 and 16
/// at least.
fn offsets_bytes(entries: u32) -> u64 {
    (4 * u64::from(entries)).next_multiple_of(16).max(16)
}

/// The bytes of the slots and stamps of a table of `entries`, 16 at least.
fn expect_bytes(entries: u32) -> u64 {
    (8 * u64::from(entries)).max(16)
}

/// The bytes of the tally: its counts, then its sample's places.
fn tally_bytes() -> u64 {
    16 + 8 * u64::from(PLACES)
}

/// `standing` written into upload memory on `host`; none when none can be
/// had.
pub(super) fn table(host: &Host, standing: &Standing) -> Option<Table> {
    let entries = u32::try_from(standing.offsets.len()).ok()?;
    let split = names_bytes(entries);
    let after = split + offsets_bytes(entries);
    let upload = factory::upload(host, after + expect_bytes(entries))?;
    let names: Vec<u8> = standing
        .names
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    super::write(&upload, 0, &names);
    let offsets: Vec<u8> = standing
        .offsets
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    super::write(&upload, split, &offsets);
    let expect: Vec<u8> = standing
        .expect
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    super::write(&upload, after, &expect);
    Some(Table { upload, entries })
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
    let code = ravana_d3d::compile_hlsl(SOURCE, "make_instances", "cs_5_1")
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

/// Records on `list` of `host` the passes `making`, which read `table`;
/// one of no instances only writes its array's count, and one of no
/// instances and no array is passed over.
pub(super) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    table: &Table,
    making: &[Making],
) {
    let Some(pass) = pass(host) else {
        return;
    };
    unsafe { list.SetComputeRootSignature(&pass.root) };
    unsafe { list.SetPipelineState(&pass.pipeline) };
    unsafe { list.SetComputeRootShaderResourceView(2, table.names()) };
    unsafe { list.SetComputeRootShaderResourceView(3, table.offsets()) };
    unsafe { list.SetComputeRootShaderResourceView(4, table.expect()) };
    unsafe { list.SetComputeRootUnorderedAccessView(7, pass.tally.gpu) };
    let slots = super::stamps::address().unwrap_or(pass.tally.gpu);
    unsafe { list.SetComputeRootUnorderedAccessView(8, slots) };
    for one in making {
        let (source, into) = if one.count == 0 {
            let Some(array) = one.array else {
                continue;
            };
            (table.names(), array)
        } else {
            (one.source, one.into)
        };
        let groups = one.count.div_ceil(GROUP).clamp(1, MOST_GROUPS);
        let constants = [
            one.count,
            table.entries,
            u32::try_from(source & 15).unwrap_or(0),
            u32::from(one.array.is_some()),
        ];
        unsafe { list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootShaderResourceView(1, source & !15) };
        unsafe { list.SetComputeRootUnorderedAccessView(5, into) };
        unsafe { list.SetComputeRootUnorderedAccessView(6, one.array.unwrap_or(into)) };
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
/// start, wrapping past `u32::MAX`, and the groups that had one, whose
/// count numbers the sample's places in turn.
pub(super) fn missed() -> (u32, u32) {
    (tally_word(0), tally_word(1))
}

/// The instances naming a bottom level the card had not built yet in its
/// order, made to name none, that the passes counted since the start,
/// wrapping past `u32::MAX`.
pub(super) fn unbuilt() -> u32 {
    tally_word(2)
}

/// The places of the sample the groups after the first `seen` of `turns`
/// wrote, the latest last: those the pass has not written over since.
fn fresh_places(seen: u32, turns: u32) -> impl Iterator<Item = usize> {
    let fresh = turns.wrapping_sub(seen).min(PLACES);
    (0..fresh)
        .rev()
        .map(move |back| usize::try_from(turns.wrapping_sub(back + 1) % PLACES).unwrap_or(0))
}

/// The addresses the sample holds of the groups after the first `seen` of
/// `turns`, the latest last: one of each such group, those the pass has
/// not written over since.
pub(super) fn sampled(seen: u32, turns: u32) -> Vec<u64> {
    fresh_places(seen, turns)
        .map(|place| {
            let low = u64::from(tally_word(SAMPLE / 4 + 2 * place));
            let high = u64::from(tally_word(SAMPLE / 4 + 2 * place + 1));
            low | high << 32
        })
        .collect()
}
