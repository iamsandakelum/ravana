//! The console's geometry formats the host builds from none of, written
//! out on the card before a build in formats it does, from `decode.hlsl`:
//! packed indices as 16-bit indices, three a triangle, and quantised
//! positions as three 32-bit floats a vertex. Each geometry's bytes are
//! read through the copy on the card holding them, its unpacked bytes
//! written into a buffer of the card's own the call's builds share.

use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12RootSignature,
};

use crate::host::Host;

#[cfg(test)]
mod tests;

/// The passes' programs.
const SOURCE: &str = include_str!("decode.hlsl");

/// The console's packed index format.
pub(super) const PACKED_INDICES: u32 = 53;

/// The console's quantised position format.
pub(super) const QUANTISED_POSITIONS: u32 = 16;

/// The bytes of a quantised geometry's head, before its vertices.
pub(super) const HEAD: u64 = 32;

/// The bytes of a quantised vertex.
pub(super) const QUANTISED_BYTES: u64 = 8;

/// The threads of a group.
const GROUP: u32 = 64;

/// The most groups a dispatch runs.
const MOST_GROUPS: u32 = 65_535;

/// The most block records a packed index buffer's head can count.
const MOST_BLOCKS: u64 = 0x1_FFFF;

/// The passes on the host device.
#[derive(Debug)]
struct Passes {
    /// The root signature both declare.
    root: ID3D12RootSignature,
    /// The pass that unpacks indices.
    indices: ID3D12PipelineState,
    /// The pass that unpacks positions.
    positions: ID3D12PipelineState,
}

/// A geometry's bytes to unpack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unpack {
    /// Whether they are positions; else indices.
    pub(super) positions: bool,
    /// The card address of a place on 16 bytes at or before them.
    pub(super) source: u64,
    /// The bytes from there to them.
    pub(super) bias: u32,
    /// The triangles, or the vertices.
    pub(super) count: u32,
    /// Whether corners 0 and 2 swap, or the bytes from one vertex to the
    /// next.
    pub(super) step: u32,
}

impl Unpack {
    /// Indices of `triangles` triangles packed at card address `at`, their
    /// corners 0 and 2 swapped when `swap`.
    pub(super) fn indices(at: u64, triangles: u32, swap: bool) -> Self {
        Self {
            positions: false,
            source: at & !15,
            bias: u32::try_from(at & 15).unwrap_or(0),
            count: triangles,
            step: u32::from(swap),
        }
    }

    /// `vertices` quantised positions `stride` bytes apart behind their
    /// head at card address `at`.
    pub(super) fn positions(at: u64, vertices: u32, stride: u32) -> Self {
        Self {
            positions: true,
            source: at & !15,
            bias: u32::try_from(at & 15).unwrap_or(0),
            count: vertices,
            step: stride,
        }
    }

    /// The bytes it writes, on 256: twelve a vertex, or twelve a pair of
    /// triangles.
    pub(super) fn bytes(&self) -> u64 {
        let count = if self.positions {
            self.count
        } else {
            self.count.div_ceil(2)
        };
        (u64::from(count) * 12).max(1).next_multiple_of(256)
    }

    /// The groups its dispatch runs; none past what one dispatch runs.
    pub(super) fn groups(&self) -> Option<u32> {
        let threads = if self.positions {
            self.count
        } else {
            self.count.div_ceil(2)
        };
        Some(threads.div_ceil(GROUP).max(1)).filter(|&groups| groups <= MOST_GROUPS)
    }
}

/// The bytes of the packed index buffer at title address `at`, from its
/// head and block records: past its triangle dwords, to the furthest a
/// block's first index and 128 corners past it reach; none when they cannot be
/// read.
pub(super) fn packed_len(at: u64) -> Option<u64> {
    let mut head = [0_u8; 8];
    read(at, &mut head)?;
    let [first, second] = [0, 4].map(|place| {
        let mut word = [0_u8; 4];
        word.copy_from_slice(&head[place..place + 4]);
        u32::from_le_bytes(word)
    });
    let blocks = u64::from(first) & MOST_BLOCKS;
    let indices = 12 + 16 * blocks + 4 * u64::from(second);
    let mut records = vec![0_u8; usize::try_from(blocks * 16).ok()?];
    read(at + 12, &mut records)?;
    let furthest = records
        .as_chunks::<16>()
        .0
        .iter()
        .map(|record| {
            let dword = |place: usize| {
                let mut word = [0_u8; 4];
                word.copy_from_slice(&record[place..place + 4]);
                u64::from(u32::from_le_bytes(word))
            };
            (((dword(0) >> 14) & 1) << 16) | (dword(4) & 0xFFFF)
        })
        .max()
        .unwrap_or(0);
    Some(indices + 2 * (furthest + 128) + 4)
}

/// Reads `out.len()` bytes of title memory at `at`; none when they cannot
/// all be.
fn read(at: u64, out: &mut [u8]) -> Option<()> {
    let at = usize::try_from(at).ok().filter(|&at| at != 0)?;
    (out.is_empty() || ravana_sys::safe::read(at, out)).then_some(())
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

impl Passes {
    /// The passes made on `host`'s device.
    ///
    /// # Errors
    ///
    /// Returns the compiler's or the device's refusal.
    fn new(host: &Host) -> Result<Self, String> {
        let device = host.device();
        let indices = ravana_d3d::compile_hlsl(SOURCE, "unpack_indices", "cs_5_1")
            .map_err(|error| format!("unpack_indices: {error}"))?;
        let positions = ravana_d3d::compile_hlsl(SOURCE, "unpack_positions", "cs_5_1")
            .map_err(|error| format!("unpack_positions: {error}"))?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, &indices) }.map_err(|error| error.message())?;
        Ok(Self {
            indices: pipeline(device, &root, &indices)?,
            positions: pipeline(device, &root, &positions)?,
            root,
        })
    }
}

/// The run's passes, made the first time on `host`'s device; none, said
/// once, when they cannot be, and geometries in the console's formats are
/// then not built.
fn passes(host: &Host) -> Option<&'static Passes> {
    static PASSES: OnceLock<Option<Passes>> = OnceLock::new();
    PASSES
        .get_or_init(|| {
            Passes::new(host)
                .inspect_err(|error| {
                    tracing::warn!(target: "d3d12", %error, "the passes that unpack the console's geometry formats cannot be made: structures holding them are not built");
                })
                .ok()
        })
        .as_ref()
}

/// Whether the passes can be had on `host`.
pub(super) fn ready(host: &Host) -> bool {
    passes(host).is_some()
}

/// Records on `list` of `host` each unpack, with the card address its
/// bytes are written to.
pub(super) fn record(host: &Host, list: &ID3D12GraphicsCommandList, unpacks: &[(Unpack, u64)]) {
    let Some(passes) = passes(host) else {
        return;
    };
    unsafe { list.SetComputeRootSignature(&passes.root) };
    let mut bound: Option<bool> = None;
    for (unpack, into) in unpacks {
        let Some(groups) = unpack.groups() else {
            continue;
        };
        if bound != Some(unpack.positions) {
            let pipeline = if unpack.positions {
                &passes.positions
            } else {
                &passes.indices
            };
            unsafe { list.SetPipelineState(pipeline) };
            bound = Some(unpack.positions);
        }
        let constants = [unpack.count, unpack.step, unpack.bias, 0];
        unsafe { list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootShaderResourceView(1, unpack.source) };
        unsafe { list.SetComputeRootUnorderedAccessView(2, *into) };
        unsafe { list.Dispatch(groups, 1, 1) };
    }
}
