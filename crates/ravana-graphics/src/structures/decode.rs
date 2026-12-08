//! What the host's builds read, written out on the card before them from
//! `decode.hlsl`: the console's geometry formats the host builds from none
//! of, packed indices as 16-bit indices, three a triangle, and quantised
//! positions as three 32-bit floats a vertex, and the title's own 16 and
//! 32-bit indices and 32 and 16-bit float positions, copied, and a held
//! build's inputs copied as their bytes lie (`frozen`). A triangle
//! naming a vertex at or past the geometry's count is written 0 0 0. A
//! vertex with a component not finite or past 1e6 is written as three
//! NaNs, an inactive triangle, for a structure that takes no updates, and
//! as the geometry's first vertex, or the origin, for one built for
//! updates and for an update, as DXR forbids a triangle turning active or
//! inactive in an update; so no build is given an index past its vertices
//! nor a position it cannot bound, either of which can keep the card's
//! builder from ever ending. Each geometry's bytes are read through the
//! copy on the card holding them, never past the bytes the copy was found
//! to hold, what is written put into a buffer of the card's own the call's
//! builds share.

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
    pipelines: [ID3D12PipelineState; 7],
}

/// The passes' entry points, as [`Pass`] orders them.
const ENTRIES: [&str; 7] = [
    "unpack_indices",
    "unpack_positions",
    "copy_indices16",
    "copy_indices32",
    "copy_positions",
    "copy_halves",
    "copy_bytes",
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
    /// Two or three 16-bit floats a vertex, written as three 32-bit floats.
    Halves,
    /// Bytes as they lie, copied a dword a thread.
    Bytes,
}

/// The bit of a pass's mode asking a vertex out of bounds be kept, as the
/// geometry's first vertex or the origin, not made NaN.
const KEEP: u32 = 1;

/// The bit of a pass's mode telling two 16-bit floats a vertex.
const TWO: u32 = 2;

/// The mode bit [`KEEP`] when `keep`, else none.
const fn kept(keep: bool) -> u32 {
    if keep { KEEP } else { 0 }
}

/// What a pass reads: `len` bytes of a copy on the card from card address
/// `at`, which the copy holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Read {
    /// The card address.
    pub(super) at: u64,
    /// The bytes.
    pub(super) len: u64,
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
    /// How a vertex out of bounds is written, [`KEEP`], and whether a
    /// vertex is two 16-bit floats, [`TWO`].
    pub(super) mode: u32,
    /// The bytes from `source` the pass may read, on 4.
    pub(super) length: u32,
}

impl Unpack {
    /// Indices of `triangles` triangles packed in `read`, their corners 0
    /// and 2 swapped when `swap`, under `vertices`.
    pub(super) fn indices(read: Read, triangles: u32, swap: bool, vertices: u32) -> Self {
        Self::of(
            Pass::Packed,
            read,
            (triangles, u32::from(swap), vertices),
            0,
        )
    }

    /// `vertices` quantised positions `stride` bytes apart behind their
    /// head in `read`, kept when `keep`.
    pub(super) fn positions(read: Read, vertices: u32, stride: u32, keep: bool) -> Self {
        Self::of(Pass::Quantised, read, (vertices, stride, 0), kept(keep))
    }

    /// The indices of `triangles` triangles of `bytes` bytes each in
    /// `read`, copied under `vertices`.
    pub(super) fn copied_indices(read: Read, triangles: u32, bytes: u64, vertices: u32) -> Self {
        let pass = if bytes == 4 {
            Pass::Indices32
        } else {
            Pass::Indices16
        };
        Self::of(pass, read, (triangles, 0, vertices), 0)
    }

    /// `vertices` positions of three floats `stride` bytes apart in `read`,
    /// copied, kept when `keep`.
    pub(super) fn copied_floats(read: Read, vertices: u32, stride: u32, keep: bool) -> Self {
        Self::of(Pass::Floats, read, (vertices, stride, 0), kept(keep))
    }

    /// The bytes of `read` as they lie, copied a dword a thread from the
    /// start of where they are written; none of more than 4 GiB.
    pub(super) fn copied_bytes(read: Read) -> Option<Self> {
        let dwords = u32::try_from(read.len.div_ceil(4)).ok()?;
        Some(Self::of(Pass::Bytes, read, (dwords, 0, 0), 0))
    }

    /// `vertices` positions of 16-bit floats `stride` bytes apart in `read`,
    /// two a vertex when `two`, else three, written as three 32-bit floats,
    /// kept when `keep`.
    pub(super) fn copied_halves(
        read: Read,
        vertices: u32,
        stride: u32,
        (two, keep): (bool, bool),
    ) -> Self {
        let mode = kept(keep) | if two { TWO } else { 0 };
        Self::of(Pass::Halves, read, (vertices, stride, 0), mode)
    }

    /// What `pass` writes of `count` triangles or vertices from `read`,
    /// with `step`, `limit` and `mode` as the pass takes them.
    fn of(pass: Pass, read: Read, (count, step, limit): (u32, u32, u32), mode: u32) -> Self {
        let bias = read.at & 15;
        let length = bias.saturating_add(read.len).next_multiple_of(4);
        Self {
            pass,
            source: read.at & !15,
            bias: u32::try_from(bias).unwrap_or(0),
            count,
            step,
            limit,
            mode,
            length: u32::try_from(length).unwrap_or(u32::MAX - 3),
        }
    }

    /// The bytes it may read: from the first it reads to the end of what
    /// it may.
    pub(super) fn read(&self) -> Read {
        Read {
            at: self.source + u64::from(self.bias),
            len: u64::from(self.length.saturating_sub(self.bias)),
        }
    }

    /// It reading the same bytes where they lie from card address `at`.
    pub(super) fn read_at(&self, at: u64) -> Self {
        let read = Read {
            at,
            len: self.read().len,
        };
        Self::of(
            self.pass,
            read,
            (self.count, self.step, self.limit),
            self.mode,
        )
    }

    /// Whether it writes positions; else indices.
    pub(super) const fn writes_positions(&self) -> bool {
        matches!(self.pass, Pass::Quantised | Pass::Floats | Pass::Halves)
    }

    /// Its threads: a vertex each, a triangle each of 32-bit indices, a
    /// pair of triangles each of 16-bit ones.
    const fn threads(&self) -> u32 {
        match self.pass {
            Pass::Packed | Pass::Indices16 => self.count.div_ceil(2),
            Pass::Quantised | Pass::Indices32 | Pass::Floats | Pass::Halves | Pass::Bytes => {
                self.count
            }
        }
    }

    /// The bytes it writes, on 256: twelve a thread, four for bytes copied.
    pub(super) fn bytes(&self) -> u64 {
        let each = if self.pass == Pass::Bytes { 4 } else { 12 };
        (u64::from(self.threads()) * each)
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
            Self::Halves => 5,
            Self::Bytes => 6,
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
        let constants = [
            unpack.count,
            unpack.step,
            unpack.bias,
            unpack.limit,
            unpack.mode,
            unpack.length,
        ];
        unsafe { list.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootShaderResourceView(1, unpack.source) };
        unsafe { list.SetComputeRootUnorderedAccessView(2, *into) };
        unsafe { list.Dispatch(groups, 1, 1) };
    }
}
