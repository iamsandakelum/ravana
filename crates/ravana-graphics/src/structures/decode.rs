//! What the host's builds read, written out on the card before them from
//! `decode.hlsl`: the console's geometry formats the host builds from none
//! of, packed indices as 16-bit indices, three a triangle, and quantised
//! positions as three 32-bit floats a vertex, and the title's own 16 and
//! 32-bit indices and float positions, copied. A triangle naming a vertex
//! at or past the geometry's count is written 0 0 0 and a vertex with a
//! component not finite or past 1e10 as three NaNs, an inactive triangle,
//! so no build is given an index past its vertices nor a position it
//! cannot bound, either of which can keep the card's builder from ever
//! ending. Each geometry's bytes are read through the copy on the card
//! holding them, what is written put into a buffer of the card's own the
//! call's builds share.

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
    /// The root signature they all declare.
    root: ID3D12RootSignature,
    /// The passes, as [`Pass`] orders them.
    pipelines: [ID3D12PipelineState; 5],
}

/// The passes' entry points, as [`Pass`] orders them.
const ENTRIES: [&str; 5] = [
    "unpack_indices",
    "unpack_positions",
    "copy_indices16",
    "copy_indices32",
    "copy_positions",
];

/// What a pass reads and writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    /// The console's packed indices, written as 16-bit indices.
    Packed,
    /// The console's quantised positions, written as three floats a vertex.
    Quantised,
    /// 16-bit indices, copied.
    Indices16,
    /// 32-bit indices, copied.
    Indices32,
    /// Three 32-bit floats a vertex, copied.
    Floats,
}

/// A geometry's bytes to write out before its build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unpack {
    /// The pass that writes them.
    pub(super) pass: Pass,
    /// The card address of a place on 16 bytes at or before them.
    pub(super) source: u64,
    /// The bytes from there to them.
    pub(super) bias: u32,
    /// The triangles, or the vertices.
    pub(super) count: u32,
    /// Whether corners 0 and 2 swap, or the bytes from one vertex to the
    /// next.
    pub(super) step: u32,
    /// The geometry's vertices, which no index written reaches.
    pub(super) limit: u32,
}

impl Unpack {
    /// Indices of `triangles` triangles packed at card address `at`, their
    /// corners 0 and 2 swapped when `swap`, under `vertices`.
    pub(super) fn indices(at: u64, triangles: u32, swap: bool, vertices: u32) -> Self {
        Self::of(Pass::Packed, at, triangles, u32::from(swap), vertices)
    }

    /// `vertices` quantised positions `stride` bytes apart behind their
    /// head at card address `at`.
    pub(super) fn positions(at: u64, vertices: u32, stride: u32) -> Self {
        Self::of(Pass::Quantised, at, vertices, stride, 0)
    }

    /// The indices of `triangles` triangles of `bytes` bytes each at card
    /// address `at`, copied under `vertices`.
    pub(super) fn copied_indices(at: u64, triangles: u32, bytes: u64, vertices: u32) -> Self {
        let pass = if bytes == 4 {
            Pass::Indices32
        } else {
            Pass::Indices16
        };
        Self::of(pass, at, triangles, 0, vertices)
    }

    /// `vertices` positions of three floats `stride` bytes apart at card
    /// address `at`, copied.
    pub(super) fn copied_floats(at: u64, vertices: u32, stride: u32) -> Self {
        Self::of(Pass::Floats, at, vertices, stride, 0)
    }

    /// What `pass` writes of `count` triangles or vertices at card address
    /// `at`, with `step` and `limit` as the pass takes them.
    fn of(pass: Pass, at: u64, count: u32, step: u32, limit: u32) -> Self {
        Self {
            pass,
            source: at & !15,
            bias: u32::try_from(at & 15).unwrap_or(0),
            count,
            step,
            limit,
        }
    }

    /// Whether it writes positions; else indices.
    pub(super) const fn writes_positions(&self) -> bool {
        matches!(self.pass, Pass::Quantised | Pass::Floats)
    }

    /// Its threads: a vertex each, a triangle each of 32-bit indices, a
    /// pair of triangles each of 16-bit ones.
    const fn threads(&self) -> u32 {
        match self.pass {
            Pass::Packed | Pass::Indices16 => self.count.div_ceil(2),
            Pass::Quantised | Pass::Indices32 | Pass::Floats => self.count,
        }
    }

    /// The bytes it writes, on 256: twelve a thread.
    pub(super) fn bytes(&self) -> u64 {
        (u64::from(self.threads()) * 12)
            .max(1)
            .next_multiple_of(256)
    }

    /// The groups its dispatch runs; none past what one dispatch runs.
    pub(super) fn groups(&self) -> Option<u32> {
        Some(self.threads().div_ceil(GROUP).max(1)).filter(|&groups| groups <= MOST_GROUPS)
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
        let codes = ENTRIES
            .iter()
            .map(|entry| {
                ravana_d3d::compile_hlsl(SOURCE, entry, "cs_5_1")
                    .map_err(|error| format!("{entry}: {error}"))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, &codes[0]) }.map_err(|error| error.message())?;
        let pipelines = codes
            .iter()
            .map(|code| pipeline(device, &root, code))
            .collect::<Result<Vec<_>, String>>()?;
        let pipelines = pipelines
            .try_into()
            .map_err(|_| String::from("not every pass was made"))?;
        Ok(Self { root, pipelines })
    }
}

impl Pass {
    /// Its place in [`ENTRIES`].
    const fn place(self) -> usize {
        match self {
            Self::Packed => 0,
            Self::Quantised => 1,
            Self::Indices16 => 2,
            Self::Indices32 => 3,
            Self::Floats => 4,
        }
    }
}

/// The run's passes, made the first time on `host`'s device; none, said
/// once, when they cannot be, and geometries with indices or with the
/// console's or float positions are then not built.
fn passes(host: &Host) -> Option<&'static Passes> {
    static PASSES: OnceLock<Option<Passes>> = OnceLock::new();
    PASSES
        .get_or_init(|| {
            Passes::new(host)
                .inspect_err(|error| {
                    tracing::warn!(target: "d3d12", %error, "the passes that write out what host builds read cannot be made: structures with indices or with the console's or float positions are not built");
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
    let mut bound: Option<Pass> = None;
    for (unpack, into) in unpacks {
        let Some(groups) = unpack.groups() else {
            continue;
        };
        if bound != Some(unpack.pass) {
            unsafe { list.SetPipelineState(&passes.pipelines[unpack.pass.place()]) };
            bound = Some(unpack.pass);
        }
        let constants = [unpack.count, unpack.step, unpack.bias, unpack.limit];
        unsafe { list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootShaderResourceView(1, unpack.source) };
        unsafe { list.SetComputeRootUnorderedAccessView(2, *into) };
        unsafe { list.Dispatch(groups, 1, 1) };
    }
}
