//! The copies of the host bottom levels' triangles that lifted programs
//! read their hits' corners from, and the top levels' instance arrays
//! naming each instance's copy and transform, in one pool of the card's
//! own memory kept in unordered access (`positions.hlsl`). A bottom level's
//! copy is written on the card from the inputs its build reads, after the
//! build; an update writes it again in place; a copied structure's copy is
//! moved from its source's; a top level's array, its count of instances,
//! then for each instance in its order the pool offset of the copy of the
//! bottom level it names or [`NONE`] and its object-to-world transform's
//! twelve floats, is placed from upload memory as its build reads its
//! instances. A piece of the pool is free again once nothing holds it: not
//! the book of structures, no top level whose array names it and no list
//! that wrote or bound it, until that list is reset. The pool's first
//! piece, never given out, is an array of no instances, as the pool is
//! made zeroed. `RAVANA_RT_POSITIONS_MB` sets the pool's size, 256 MiB
//! unless set; a copy that finds no room is not made, and the instances
//! naming its bottom level name none.

use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::Number;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_SHADER_BYTECODE,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12RootSignature,
};

use super::slabs::{give_range, take_range};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The passes' programs.
const SOURCE: &str = include_str!("positions.hlsl");

/// `RAVANA_RT_POSITIONS_MB`: the pool's size in MiB, 1 to 4095.
static POOL_MB: Number = Number::new("RAVANA_RT_POSITIONS_MB");

/// The pool's size in MiB unless set.
const POOL_MB_UNSET: u64 = 256;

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
    /// The buffer, in unordered access for good.
    buffer: Buffer,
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
    /// The pass placing an array.
    places: ID3D12PipelineState,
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

/// The pool's size in bytes.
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
    let places = ravana_d3d::compile_hlsl(SOURCE, "place_words", "cs_5_1")
        .map_err(|error| format!("place_words: {error}"))?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &triangles) }.map_err(|error| error.message())?;
    let size = pool_bytes();
    let buffer = factory::make(host, Kind::Unordered, size)
        .ok_or_else(|| format!("no buffer of {} MiB", size >> 20))?;
    crate::removal::name(&buffer.resource, || {
        format!("ray-tracing triangle copies, {} MiB", size >> 20)
    });
    Ok(Pool {
        buffer,
        free: Mutex::new(BTreeMap::from([(ALIGNMENT, size - ALIGNMENT)])),
        used: AtomicU64::new(0),
        triangles: pipeline(device, &root, &triangles)?,
        moves: pipeline(device, &root, &moves)?,
        places: pipeline(device, &root, &places)?,
        root,
    })
}

/// The compute pipeline of `code` over `root` on `device`.
fn pipeline(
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

/// A piece of `len` bytes of the pool on `host`, on [`ALIGNMENT`]; none
/// when the pool has no room or none can be had.
pub(super) fn take(host: &Host, len: u64) -> Option<Arc<Piece>> {
    let pool = pool(host)?;
    let len = len.max(1).next_multiple_of(ALIGNMENT);
    let start = take_range(
        &mut pool.free.lock().unwrap_or_else(PoisonError::into_inner),
        len,
    )?;
    pool.used.fetch_add(len, Ordering::Relaxed);
    Some(Arc::new(Piece { start, len }))
}

/// The card address of the pool, which lifted programs read the corners
/// from; its first piece, never given out, an instance array of no
/// instances, as the pool is made zeroed. None before it is made.
pub(super) fn address() -> Option<u64> {
    POOL.get()
        .and_then(Option::as_ref)
        .map(|pool| pool.buffer.gpu)
}

/// The card address of `piece`, once the pool is made.
pub(super) fn gpu(piece: &Piece) -> Option<u64> {
    address().map(|at| at + piece.start)
}

/// The bytes of the pool and of its pieces taken, read without its lock.
pub(super) fn figures() -> (u64, u64) {
    POOL.get().and_then(Option::as_ref).map_or((0, 0), |pool| {
        (pool.buffer.size, pool.used.load(Ordering::Relaxed))
    })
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
    unsafe { list.SetComputeRootUnorderedAccessView(4, pool.buffer.gpu) };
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
    unsafe { list.SetComputeRootShaderResourceView(1, pool.buffer.gpu) };
    unsafe { list.SetComputeRootShaderResourceView(2, pool.buffer.gpu) };
    unsafe { list.SetComputeRootShaderResourceView(3, pool.buffer.gpu) };
    unsafe { list.Dispatch(groups, 1, 1) };
}

/// Records on `list` of `host` the placing into `to` of its bytes from
/// upload memory at card address `from`.
pub(super) fn record_place(host: &Host, list: &ID3D12GraphicsCommandList, from: u64, to: &Piece) {
    let Some(pool) = pool(host) else {
        return;
    };
    let quads = to.len / ALIGNMENT;
    let (groups, threads) = spread(quads);
    let mut constants = [0_u32; 16];
    constants[0] = to.offset();
    constants[13] = threads;
    constants[15] = u32::try_from(quads).unwrap_or(0);
    bind(pool, list, &pool.places);
    unsafe { list.SetComputeRoot32BitConstants(0, 16, constants.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootShaderResourceView(1, from) };
    unsafe { list.SetComputeRootShaderResourceView(2, from) };
    unsafe { list.SetComputeRootShaderResourceView(3, from) };
    unsafe { list.Dispatch(groups, 1, 1) };
}

/// The words of `piece` as the card holds them, copied out on a list of
/// `host` that is run and let go.
#[cfg(test)]
pub(super) fn read_back(host: &Host, piece: &Piece) -> Vec<u32> {
    let Some(pool) = pool(host) else {
        return Vec::new();
    };
    let out = factory::make(host, Kind::Shared, piece.len).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &out.resource,
            0,
            &pool.buffer.resource,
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
    /// The pool's three passes compile, with the compiler's words where one
    /// does not: the pool is made only once they all do.
    #[test]
    fn passes_compile() {
        for entry in ["write_triangles", "move_quads", "place_words"] {
            let made = ravana_d3d::compile_hlsl(super::SOURCE, entry, "cs_5_1");
            assert!(made.is_ok(), "{entry}: {:?}", made.err());
        }
    }
}
