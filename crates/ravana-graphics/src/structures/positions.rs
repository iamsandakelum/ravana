//! The copies of the host bottom levels' triangles that lifted programs
//! read their hits' corners from, and the top levels' instance arrays
//! naming each instance's copy and transform, in one pool of the card's
//! own memory kept in unordered access (`positions.hlsl`). A bottom level's
//! copy is written on the card from the inputs its build reads, after the
//! build; an update writes it again in place; a copied structure's copy is
//! moved from its source's; a top level's array, its count of instances,
//! then for each instance in its order the pool offset of the copy of the
//! bottom level it names or [`NONE`] and its object-to-world transform's
//! twelve floats, is written by the pass making its host instances
//! (`instances`). A piece of the pool is free again once nothing holds it: not
//! the book of structures, no top level whose array names it and no list
//! that wrote or bound it, until that list is reset; an instance array
//! holds the table of the bottom levels whose copies the array the card
//! finds written in it last names. The pool's first
//! piece, never given out, is an array of no instances, as its memory is
//! made zeroed. The pool is a buffer reserved whole and given memory 4
//! MiB at a time as its pieces need it (`reserved`): always to a
//! sixteenth of the card's line, past that while the card's use stays
//! under it; `RAVANA_RT_POSITIONS_MB` sets the most it may take, 1024 MiB
//! unless set. A copy that finds no room is not made, and the instances
//! naming its bottom level name none. Pieces are cut first fit from the
//! pool's start, so what is taken lies low, and at most once a second the
//! memory past the last piece taken and a chunk more goes back, two chunks
//! at least, unless `RAVANA_RT_POSITIONS_TRIM=0` ([`trim`]).

use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_SHADER_BYTECODE,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12RootSignature,
};

use super::reserved::{CHUNK, Reserved};
use super::slabs::{give_range, take_range};
use crate::host::Host;

/// The passes' programs.
const SOURCE: &str = include_str!("positions.hlsl");

/// `RAVANA_RT_POSITIONS_MB`: the most the pool may take in MiB, 1 to
/// 4095.
static POOL_MB: Number = Number::new("RAVANA_RT_POSITIONS_MB");

/// The most the pool may take in MiB unless set.
const POOL_MB_UNSET: u64 = 1024;

/// Whether the pool gives back the memory past the pieces taken:
/// `RAVANA_RT_POSITIONS_TRIM`, on unless 0.
static TRIMS: Flag = Flag::new("RAVANA_RT_POSITIONS_TRIM", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread keeps the pool's memory past its
    /// pieces, as `RAVANA_RT_POSITIONS_TRIM=0` has it; off for every other
    /// test.
    pub(super) static UNTRIMMED_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The memory kept past the last piece taken when the pool gives back.
const TRIM_SLACK: u64 = CHUNK;

/// The least memory the pool gives back at once.
const TRIM_LEAST: u64 = 2 * CHUNK;

/// The milliseconds between the pool's looks at what it may give back.
const TRIM_EVERY_MS: u64 = 1_000;

/// When the pool last looked at what it may give back, by the room's
/// clock.
static TRIM_LOOKED: AtomicU64 = AtomicU64::new(0);

/// The bytes the pool gave back since the start.
static TRIMMED: AtomicU64 = AtomicU64::new(0);

/// What a piece's place and size are multiples of.
const ALIGNMENT: u64 = 16;

/// An instance's dword where its bottom level has no copy.
pub(super) const NONE: u32 = u32::MAX;

/// The threads of a group.
const GROUP: u32 = 64;

/// The most groups a dispatch runs.
const MOST_GROUPS: u32 = 1024;

/// A piece of the pool, free again once dropped.
#[derive(Debug)]
pub(super) struct Piece {
    /// Its bytes from the pool's start.
    start: u64,
    /// Its bytes.
    len: u64,
    /// For a top level's instance array, the table of the bottom levels
    /// whose copies the array the card finds written in it last names.
    named: super::instances::Named,
}

impl Piece {
    /// Its bytes from the pool's start, as a lifted program reads them.
    pub(super) fn offset(&self) -> u32 {
        u32::try_from(self.start).unwrap_or(NONE)
    }

    /// Its bytes.
    pub(super) const fn len(&self) -> u64 {
        self.len
    }

    /// For a top level's instance array, the table of the bottom levels
    /// whose copies the array the card finds written in it last names,
    /// which it holds.
    pub(super) const fn named(&self) -> &super::instances::Named {
        &self.named
    }
}

impl Drop for Piece {
    fn drop(&mut self) {
        if let Some(Some(pool)) = POOL.get() {
            give_range(
                &mut pool.free.lock().unwrap_or_else(PoisonError::into_inner),
                self.start,
                self.len,
            );
            pool.used.fetch_sub(self.len, Ordering::Relaxed);
        }
    }
}

/// The pool, its free pieces and its passes.
struct Pool {
    /// The reserved buffer, in unordered access for good, given memory as
    /// its pieces need it.
    memory: Reserved,
    /// Its free pieces, by start.
    free: Mutex<BTreeMap<u64, u64>>,
    /// The bytes of its pieces taken.
    used: AtomicU64,
    /// The root signature the passes declare.
    root: ID3D12RootSignature,
    /// The pass writing a geometry's triangles.
    triangles: ID3D12PipelineState,
    /// The pass moving a copy.
    moves: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded, and the free pieces are kept
// behind a lock.
unsafe impl Send for Pool {}
// SAFETY: as above.
unsafe impl Sync for Pool {}

/// The pool, made the first time it is asked for; none, said once, when
/// it cannot be.
static POOL: OnceLock<Option<Pool>> = OnceLock::new();

/// The pool on `host`, made the first time.
fn pool(host: &Host) -> Option<&'static Pool> {
    POOL.get_or_init(|| {
        made(host)
            .inspect_err(|error| {
                tracing::warn!(target: "d3d12", %error, "the pool of the structures' triangle copies cannot be made: lifted programs see no corners of their hits");
            })
            .ok()
    })
    .as_ref()
}

/// The most bytes the pool may take.
fn pool_bytes() -> u64 {
    POOL_MB
        .get()
        .and_then(|mb| u64::try_from(mb).ok())
        .filter(|mb| (1..4096).contains(mb))
        .unwrap_or(POOL_MB_UNSET)
        << 20
}

/// The pool and its passes made on `host`.
///
/// # Errors
///
/// Returns the compiler's or the device's refusal.
fn made(host: &Host) -> Result<Pool, String> {
    let device = host.device();
    let triangles = ravana_d3d::compile_hlsl(SOURCE, "write_triangles", "cs_5_1")
        .map_err(|error| format!("write_triangles: {error}"))?;
    let moves = ravana_d3d::compile_hlsl(SOURCE, "move_quads", "cs_5_1")
        .map_err(|error| format!("move_quads: {error}"))?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &triangles) }.map_err(|error| error.message())?;
    let memory = Reserved::new(host, pool_bytes(), "ray-tracing triangle copies")?;
    Ok(Pool {
        memory,
        free: Mutex::new(BTreeMap::from([(ALIGNMENT, CHUNK - ALIGNMENT)])),
        used: AtomicU64::new(0),
        triangles: pipeline(device, &root, &triangles)?,
        moves: pipeline(device, &root, &moves)?,
        root,
    })
}

/// The compute pipeline of `code` over `root` on `device`.
pub(super) fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    code: &[u8],
) -> Result<ID3D12PipelineState, String> {
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(description.pRootSignature));
    made.map_err(|error| error.message())
}

/// A piece of `len` bytes of the pool on `host`, on [`ALIGNMENT`], the
/// pool given memory for it where it has no room and may grow; none when
/// it may not or the pool cannot be had.
pub(super) fn take(host: &Host, len: u64) -> Option<Arc<Piece>> {
    let pool = pool(host)?;
    let len = len.max(1).next_multiple_of(ALIGNMENT);
    loop {
        let seen = pool.memory.mapped();
        let taken = take_range(
            &mut pool.free.lock().unwrap_or_else(PoisonError::into_inner),
            len,
        );
        if let Some(start) = taken {
            pool.used.fetch_add(len, Ordering::Relaxed);
            return Some(Arc::new(Piece {
                start,
                len,
                named: super::instances::Named::default(),
            }));
        }
        let (from, bytes) = pool.memory.grow(host, len, seen)?;
        if bytes > 0 {
            give_range(
                &mut pool.free.lock().unwrap_or_else(PoisonError::into_inner),
                from,
                bytes,
            );
        }
    }
}

/// The card address of the pool, which lifted programs read the corners
/// from; its first piece, never given out, an instance array of no
/// instances, as the pool is made zeroed. None before it is made.
pub(super) fn address() -> Option<u64> {
    POOL.get()
        .and_then(Option::as_ref)
        .map(|pool| pool.memory.gpu())
}

/// The card address of `piece`, once the pool is made.
pub(super) fn gpu(piece: &Piece) -> Option<u64> {
    address().map(|at| at + piece.start)
}

/// The bytes of the pool's memory and of its pieces taken, read without
/// its locks.
pub(super) fn figures() -> (u64, u64) {
    POOL.get().and_then(Option::as_ref).map_or((0, 0), |pool| {
        (pool.memory.mapped(), pool.used.load(Ordering::Relaxed))
    })
}

/// The bytes of the pool's memory no piece takes, read without its locks;
/// none before it is made.
pub(super) fn spare() -> u64 {
    let (mapped, used) = figures();
    mapped.saturating_sub(used)
}

/// Gives back on `host`, at most once every [`TRIM_EVERY_MS`], the pool's
/// memory past its last piece taken and [`TRIM_SLACK`], when that is
/// [`TRIM_LEAST`] or more ([`trim_now`]); nothing with
/// `RAVANA_RT_POSITIONS_TRIM=0`.
pub(super) fn trim(host: &Host) {
    let now = crate::resource::room::now_ms();
    let looked = TRIM_LOOKED.load(Ordering::Relaxed);
    if now < looked.saturating_add(TRIM_EVERY_MS)
        || TRIM_LOOKED
            .compare_exchange(looked, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    trim_now(host);
}

/// Gives back on `host` the pool's memory past its last piece taken and
/// [`TRIM_SLACK`], kept to the next chunk, when that is [`TRIM_LEAST`] or
/// more: the free bytes there are taken out of the free pieces first, so
/// none is cut from them meanwhile; counted. The bytes given back; none
/// with `RAVANA_RT_POSITIONS_TRIM=0` or before the pool is made.
pub(super) fn trim_now(host: &Host) -> u64 {
    if !trims() {
        return 0;
    }
    let Some(Some(pool)) = POOL.get() else {
        return 0;
    };
    let given = pool.memory.shrink(host, |mapped| {
        let mut free = pool.free.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((&start, &len)) = free.iter().next_back() else {
            return mapped;
        };
        let keep = start
            .saturating_add(TRIM_SLACK)
            .next_multiple_of(CHUNK)
            .max(CHUNK);
        if start + len != mapped || keep.saturating_add(TRIM_LEAST) > mapped {
            return mapped;
        }
        free.remove(&start);
        if keep > start {
            free.insert(start, keep - start);
        }
        keep
    });
    TRIMMED.fetch_add(given, Ordering::Relaxed);
    given
}

/// Whether the pool gives back memory past its pieces: the switch, and in
/// a test unless its thread turned it off.
fn trims() -> bool {
    #[cfg(test)]
    if UNTRIMMED_TESTED.get() {
        return false;
    }
    TRIMS.on()
}

/// The bytes the pool gave back since the start.
pub(super) fn trimmed() -> u64 {
    TRIMMED.load(Ordering::Relaxed)
}

/// The triangles of `geometry` as its build reads them.
fn triangles_of(geometry: &D3D12_RAYTRACING_GEOMETRY_DESC) -> u32 {
    let triangles = unsafe { geometry.Anonymous.Triangles };
    if triangles.IndexCount == 0 {
        triangles.VertexCount / 3
    } else {
        triangles.IndexCount / 3
    }
}

/// The bytes of the copy of a bottom level of `geometries`: its head,
/// then 36 a triangle.
pub(super) fn copy_bytes(geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> u64 {
    let triangles: u64 = geometries
        .iter()
        .map(|geometry| u64::from(triangles_of(geometry)))
        .sum();
    let count = u64::try_from(geometries.len()).unwrap_or(u64::MAX);
    4 * (count + 2) + 36 * triangles
}

/// The groups of a dispatch over `items` and the items a thread steps by.
fn spread(items: u64) -> (u32, u32) {
    let groups = u32::try_from(items.div_ceil(u64::from(GROUP)))
        .unwrap_or(MOST_GROUPS)
        .clamp(1, MOST_GROUPS);
    (groups, groups * GROUP)
}

/// Binds the passes' root signature and `pipeline` on `list`, and the
/// pool as their target.
fn bind(pool: &Pool, list: &ID3D12GraphicsCommandList, pipeline: &ID3D12PipelineState) {
    unsafe { list.SetComputeRootSignature(&pool.root) };
    unsafe { list.SetPipelineState(pipeline) };
    unsafe { list.SetComputeRootUnorderedAccessView(4, pool.memory.gpu()) };
}

/// Records on `list` of `host` the writes of the copy of a bottom level
/// of `geometries` into `piece`, one dispatch a geometry, reading what
/// its build reads.
pub(super) fn record_triangles(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    piece: &Piece,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
) {
    let Some(pool) = pool(host) else {
        return;
    };
    bind(pool, list, &pool.triangles);
    let count = u32::try_from(geometries.len()).unwrap_or(0);
    let mut first = 0_u32;
    for (place, geometry) in geometries.iter().enumerate() {
        let described = unsafe { geometry.Anonymous.Triangles };
        let triangles = triangles_of(geometry);
        let (groups, threads) = spread(u64::from(triangles));
        let vertices = described.VertexBuffer.StartAddress;
        let index_bytes = match described.IndexFormat.0 {
            57 => 2,
            42 => 4,
            _ => 0,
        };
        let [vertices, indices, transform] =
            [vertices, described.IndexBuffer, described.Transform3x4]
                .map(|address| if address == 0 { vertices } else { address });
        let bias = |address: u64| u32::try_from(address & 15).unwrap_or(0);
        let constants: [u32; 16] = [
            piece.offset(),
            first,
            triangles,
            u32::try_from(place).unwrap_or(0),
            count,
            described.VertexFormat.0.cast_unsigned(),
            u32::try_from(described.VertexBuffer.StrideInBytes).unwrap_or(0),
            described.VertexCount.max(1),
            bias(vertices),
            index_bytes,
            bias(indices),
            u32::from(described.Transform3x4 != 0),
            bias(transform),
            threads,
            0,
            0,
        ];
        unsafe { list.SetComputeRoot32BitConstants(0, 16, constants.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootShaderResourceView(1, vertices & !15) };
        unsafe { list.SetComputeRootShaderResourceView(2, indices & !15) };
        unsafe { list.SetComputeRootShaderResourceView(3, transform & !15) };
        unsafe { list.Dispatch(groups, 1, 1) };
        first += triangles;
    }
}

/// Records on `list` of `host` the move of the copy in `from` into `to`,
/// of its size.
pub(super) fn record_move(host: &Host, list: &ID3D12GraphicsCommandList, from: &Piece, to: &Piece) {
    let Some(pool) = pool(host) else {
        return;
    };
    let quads = from.len.min(to.len) / ALIGNMENT;
    let (groups, threads) = spread(quads);
    let mut constants = [0_u32; 16];
    constants[0] = to.offset();
    constants[13] = threads;
    constants[14] = from.offset();
    constants[15] = u32::try_from(quads).unwrap_or(0);
    bind(pool, list, &pool.moves);
    unsafe { list.SetComputeRoot32BitConstants(0, 16, constants.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootShaderResourceView(1, pool.memory.gpu()) };
    unsafe { list.SetComputeRootShaderResourceView(2, pool.memory.gpu()) };
    unsafe { list.SetComputeRootShaderResourceView(3, pool.memory.gpu()) };
    unsafe { list.Dispatch(groups, 1, 1) };
}

/// The words of `piece` as the card holds them, copied out on a list of
/// `host` that is run and let go.
#[cfg(test)]
pub(super) fn read_back(host: &Host, piece: &Piece) -> Vec<u32> {
    let Some(pool) = pool(host) else {
        return Vec::new();
    };
    let shared = crate::memory::factory::Kind::Shared;
    let out = crate::memory::factory::make(host, shared, piece.len).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &out.resource,
            0,
            pool.memory.resource(),
            piece.start,
            piece.len,
        );
    };
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let words = usize::try_from(piece.len / 4).unwrap_or(0);
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u32>(out.cpu), words) }
        .to_vec()
}

#[cfg(test)]
mod tests {
    /// The pool's two passes compile, with the compiler's words where one
    /// does not: the pool is made only once both do.
    #[test]
    fn passes_compile() {
        for entry in ["write_triangles", "move_quads"] {
            let made = ravana_d3d::compile_hlsl(super::SOURCE, entry, "cs_5_1");
            assert!(made.is_ok(), "{entry}: {:?}", made.err());
        }
    }

    /// On the card: a piece larger than all the pool's memory gives the pool
    /// more, a chunk at a time, and words copied into the whole piece, into
    /// the new memory too, read back as written; the debug layer, when it is
    /// on, says nothing.
    #[test]
    fn the_pool_grows_as_pieces_need() {
        use std::sync::PoisonError;

        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let Some(pool) = super::pool(host) else {
            return;
        };
        let (before, _) = super::figures();
        let piece = super::take(host, before + 4096).unwrap();
        let (after, _) = super::figures();
        assert!(after >= before + piece.len(), "{before} {after}");
        assert_eq!(after % super::CHUNK, 0);
        let words = usize::try_from(piece.len() / 4).unwrap();
        let written: Vec<u32> = (0..words)
            .map(|word| u32::try_from(word).unwrap() ^ 0x5A5A_0000)
            .collect();
        let upload = crate::memory::factory::upload(host, piece.len()).unwrap();
        let into = std::ptr::with_exposed_provenance_mut::<u32>(upload.cpu);
        unsafe { into.copy_from_nonoverlapping(written.as_ptr(), words) };
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        unsafe {
            list.list().CopyBufferRegion(
                pool.memory.resource(),
                piece.start,
                &upload.resource,
                0,
                piece.len(),
            );
        };
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        list.recycle();
        assert_eq!(super::read_back(host, &piece), written);
        crate::memory::factory::give_back(upload);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }

    /// On the card: memory the pool took for a piece goes back once the
    /// piece is let go, two chunks at least, a whole number of chunks left,
    /// counted; a piece taken after takes memory again, and words written
    /// into all of it read back as written. With
    /// `RAVANA_RT_POSITIONS_TRIM=0` the memory stays.
    #[test]
    fn the_pool_gives_back_what_its_pieces_let_go() {
        use std::sync::PoisonError;

        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let Some(pool) = super::pool(host) else {
            return;
        };
        let grown = |bytes: u64| {
            let (before, _) = super::figures();
            let piece = super::take(host, before + bytes).unwrap();
            let (after, _) = super::figures();
            drop(piece);
            (before, after)
        };
        super::UNTRIMMED_TESTED.set(true);
        let (before, after) = grown(3 * super::CHUNK);
        let kept = super::trim_now(host);
        super::UNTRIMMED_TESTED.set(false);
        assert_eq!((kept, super::figures().0), (0, after));
        assert!(after >= before + 3 * super::CHUNK, "{before} {after}");
        let trimmed = super::trimmed();
        let given = super::trim_now(host);
        let (left, _) = super::figures();
        assert!(given >= 2 * super::CHUNK, "{given}");
        assert_eq!(left, after - given);
        assert_eq!(left % super::CHUNK, 0);
        assert_eq!(super::trimmed(), trimmed + given);
        let piece = super::take(host, left + 4096).unwrap();
        assert!(super::figures().0 >= left + piece.len());
        let words = usize::try_from(piece.len() / 4).unwrap();
        let written: Vec<u32> = (0..words)
            .map(|word| u32::try_from(word).unwrap() ^ 0x3C3C_0000)
            .collect();
        let upload = crate::memory::factory::upload(host, piece.len()).unwrap();
        let into = std::ptr::with_exposed_provenance_mut::<u32>(upload.cpu);
        unsafe { into.copy_from_nonoverlapping(written.as_ptr(), words) };
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        unsafe {
            list.list().CopyBufferRegion(
                pool.memory.resource(),
                piece.start,
                &upload.resource,
                0,
                piece.len(),
            );
        };
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        list.recycle();
        assert_eq!(super::read_back(host, &piece), written);
        crate::memory::factory::give_back(upload);
        drop(piece);
        super::trim_now(host);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }
}
