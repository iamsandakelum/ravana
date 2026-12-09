//! The native programs the console's compiler stores beside a program's
//! bitcode, which the game's containers carry with the bitcode stripped.
//!
//! The `DXIL` part holds a table of blobs at +0x18; offsets are from the
//! part's start:
//!
//! ```text
//! +0x18 "XDAT", u32 count, u32, then count × { u32 kind, u32 offset, u32 size }
//! kind 0x0c  an FSSM blob
//! kind 0x0d  "XBCH", u32 version (3), u64 packed size, u64 size, zlib stream of an FSSM blob
//! FSSM       "FSSM", u32 version (0x101), u64 payload size, payload
//! payload    u64 6, then u64 record offsets: LS +0x08, HS +0x10, ES +0x18, GS +0x20,
//!            VS +0x28, PS +0x30, MS +0x48, CS +0x60; 0xDEADBEEF_DEADBEEF for none
//! record     +0x00 u64 code offset, +0x08 u64 code size, +0x14 u32 flags (bit 2
//!            a fetch call, bit 5 wave32), +0x28 u64 root layout offset, +0x30 u64
//!            resource offset, +0x38 u32 and +0x3c u32 their counts, +0x4c u32 LDS
//!            bytes, +0x50 u32 registers (bits 0-9 vector, 20-27 scalar); payload
//!            offsets; 0x54 bytes
//! layout     20 B: u32 root type, u32 table offset (dwords), u32 user SGPRs,
//!            u32 base register, u8 first user-data dword, u8 root slot, u16
//! resource   20 B: u8 kind, u8 root type, u16, u32 table offset (dwords),
//!            u32 lower bound, u32 stride, u8 descriptor dwords, u8 first
//!            user-data dword, u8 root slot, u8
//! ```
//!
//! Stage data follows the record (offsets from the record's end):
//!
//! ```text
//! PS  +0x24  32 inputs × 8 B: usage, row, mask, attribute, default, second row,
//!            parameter, flags (bit 0 flat, 3 16-bit, 4 two 16-bit rows packed);
//!            +0x124 u32 count; +0x134 u32 SPI_PS_INPUT_ADDR; +0x138 u32
//!            DB_SHADER_CONTROL; +0x148 u32 export patch dwords; +0x14c 8 patches,
//!            one per export (exp mrt<n>, numbered over the targets the
//!            program writes), of u32 code offset (dwords, -1 none) and 10
//!            variants × 10 dwords, one per colour export format by its
//!            number, the last 32_ABGR
//! VS  +0x24  32 inputs × 5 B: usage, row, mask, first VGPR, last channel;
//!            +0xc4 u32 count; +0xc8 32 outputs × 6 B: usage, row, parameter,
//!            row, slot, flags (bit 0 16-bit, 1 two 16-bit rows packed);
//!            +0x188 u32 count; +0x18c u32 SPI_SHADER_PGM_RSRC2_VS; +0x1a0
//!            u32 PA_CL_VS_OUT_CNTL; +0x1a8 u32 VGPR_COMP_CNT
//! ES  as VS; an output's parameter is its row's slot in the vertex records
//!     the program writes to the data share for the geometry program
//! GS  +0x28  u8 VGT_GS_OUT_PRIM_TYPE (0 points, 1 line strips, 2 triangle
//!            strips); +0x150 outputs as VS, +0x210 count; +0x228 u32
//!            PA_CL_VS_OUT_CNTL
//! CS  +0x24  u32 COMPUTE_PGM_RSRC2, +0x28 u32 × 3 thread-group size
//! MS  +0xc8  outputs as VS (a parameter's bit 7: per primitive), +0x188 count;
//!            +0x194 u32 PA_CL_VS_OUT_CNTL; +0x448 u16 group lanes, u16 most
//!            vertices, u16 most primitives, u8 user SGPRs, u8 topology
//! ```
//!
//! An `ACCC` part holds one compute program in another layout, `FSPX`:
//!
//! ```text
//! "FSPX", u32 version (1), u32 count, u32 size, count × { u32 kind, u32 offset, u32 size, u32 }
//! kind 0  registers: +0x0c u16 × 3 thread-group size, +0x12 u16 flags (bit 4
//!         wave32), +0x14 COMPUTE_PGM_RSRC1, +0x18 COMPUTE_PGM_RSRC2
//! kind 6  the code
//! kind 7  u32 0x403, u32, u32 code dwords, ..., 32-byte records from +0x18:
//!         0x41 a resource read (u8 kind, u8 root type, u16, u32 table offset,
//!         u32 register, u32 view, u8 descriptor dwords, u8 user-data dword,
//!         u8 root slot, ...), 0x42 a view declaration, 0x43 the hash (last)
//! ```

use crate::{ShaderError, inflate, span, span64, u16_at, u32_at, u64_at};

/// Where the `XDAT` table sits in the program part.
const XDAT: usize = 0x18;

/// The most `XDAT` or `FSPX` entries believed to occur.
const MOST_ENTRIES: usize = 64;

/// The `XDAT` kind of an FSSM blob.
const KIND_FSSM: u32 = 0x0c;

/// The `XDAT` kind of a packed FSSM blob.
const KIND_PACKED: u32 = 0x0d;

/// The packed blob version known.
const XBCH_VERSION: u32 = 3;

/// The FSSM version known.
const FSSM_VERSION: u32 = 0x101;

/// The `FSPX` version known.
const FSPX_VERSION: u32 = 1;

/// A stage slot without a program.
const ABSENT: u64 = 0xDEAD_BEEF_DEAD_BEEF;

/// The size of a program record.
const RECORD: usize = 0x54;

/// The size of a layout or resource entry.
const ENTRY: usize = 20;

/// The most inputs or outputs a stage has.
const MOST_SEMANTICS: usize = 32;

/// The render targets a pixel program exports to.
const TARGETS: usize = 8;

/// The export variants a pixel program carries per target.
const VARIANTS: usize = 10;

/// The dwords of one export variant.
const VARIANT_DWORDS: usize = 10;

/// The hardware stage a program runs as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    /// Local: a vertex program ahead of tessellation.
    Ls,
    /// Hull.
    Hs,
    /// Export: a vertex or domain program ahead of a geometry program.
    Es,
    /// Geometry, also running vertex work merged into it.
    Gs,
    /// Vertex.
    Vs,
    /// Pixel.
    Ps,
    /// Mesh.
    Ms,
    /// Compute.
    Cs,
}

impl Stage {
    /// Every stage, in FSSM slot order.
    pub const ALL: [Self; 8] = [
        Self::Ls,
        Self::Hs,
        Self::Es,
        Self::Gs,
        Self::Vs,
        Self::Ps,
        Self::Ms,
        Self::Cs,
    ];

    /// The stage's short name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ls => "LS",
            Self::Hs => "HS",
            Self::Es => "ES",
            Self::Gs => "GS",
            Self::Vs => "VS",
            Self::Ps => "PS",
            Self::Ms => "MS",
            Self::Cs => "CS",
        }
    }

    /// Where the stage's record offset sits in an FSSM payload.
    const fn slot(self) -> usize {
        match self {
            Self::Ls => 0x08,
            Self::Hs => 0x10,
            Self::Es => 0x18,
            Self::Gs => 0x20,
            Self::Vs => 0x28,
            Self::Ps => 0x30,
            Self::Ms => 0x48,
            Self::Cs => 0x60,
        }
    }

    /// The scalar register holding user-data dword `index`: merged stages,
    /// mesh programs among them, have eight system registers first.
    pub fn user_sgpr(self, index: u8) -> u16 {
        let index = u16::from(index);
        match self {
            Self::Ls | Self::Hs | Self::Es | Self::Gs | Self::Ms => index + 8,
            Self::Vs | Self::Ps | Self::Cs => index,
        }
    }
}

/// How a root parameter reaches the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootKind {
    /// Constants in the user data.
    Constants,
    /// A 64-bit buffer address.
    Descriptor,
    /// The 32-bit address of a descriptor table range.
    Table,
    /// A sampler the root signature fixes, its words in the code.
    StaticSampler,
    /// The 32-bit address of the resource heap.
    ResourceHeap,
    /// The 32-bit address of the sampler heap.
    SamplerHeap,
    /// One not known.
    Other(u32),
}

impl RootKind {
    /// The kind of raw value `raw`.
    const fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Constants,
            1 => Self::Descriptor,
            3 => Self::Table,
            4 => Self::StaticSampler,
            5 => Self::ResourceHeap,
            6 => Self::SamplerHeap,
            other => Self::Other(other),
        }
    }
}

/// What kind of descriptor a binding reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    /// A shader resource view.
    Srv,
    /// A sampler.
    Sampler,
    /// A constant buffer view.
    Cbv,
    /// An unordered access view.
    Uav,
    /// One not known.
    Other(u8),
}

impl ResourceKind {
    /// The kind of raw value `raw`.
    const fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::Srv,
            1 => Self::Sampler,
            2 => Self::Cbv,
            3 => Self::Uav,
            other => Self::Other(other),
        }
    }
}

/// A root parameter, or a table range, and the user data holding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootParameter {
    /// How it reaches the program.
    pub kind: RootKind,
    /// The range's offset within its table, in dwords.
    pub table_offset: u32,
    /// How many user-data dwords it takes.
    pub dwords: u32,
    /// The shader register of its first descriptor.
    pub base_register: u32,
    /// Its first user-data dword.
    pub user_data: u8,
    /// Its index in the root signature.
    pub slot: u8,
}

/// A descriptor range the program reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// The kind of descriptor.
    pub kind: ResourceKind,
    /// How its root parameter reaches the program.
    pub root: RootKind,
    /// The range's offset within its table, in dwords.
    pub table_offset: u32,
    /// The shader register of the first descriptor read.
    pub lower_bound: u32,
    /// The distance between descriptors, in bytes.
    pub stride: u32,
    /// The dwords of one descriptor: 4 or 8.
    pub descriptor_dwords: u8,
    /// The root parameter's first user-data dword.
    pub user_data: u8,
    /// The root parameter's index in the root signature.
    pub slot: u8,
}

/// What a signature element is, as the stage data names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Usage {
    /// A value the program defines.
    Generic,
    /// A clip distance.
    ClipDistance,
    /// A cull distance.
    CullDistance,
    /// One not decoded.
    Other(u8),
}

impl Usage {
    /// The usage of raw value `raw`.
    const fn from_raw(raw: u8) -> Self {
        match raw {
            6 => Self::Generic,
            7 => Self::ClipDistance,
            8 => Self::CullDistance,
            other => Self::Other(other),
        }
    }
}

/// A pixel program input: what interpolating attribute `attribute` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelInput {
    /// What it is.
    pub usage: Usage,
    /// Its row in the input signature.
    pub row: u8,
    /// The channels read.
    pub mask: u8,
    /// The attribute the interpolation instructions name.
    pub attribute: u8,
    /// Not interpolated.
    pub flat: bool,
    /// 16-bit values.
    pub half: bool,
    /// Two 16-bit rows in one attribute, the second `second_row`.
    pub packed: bool,
    /// The second row of a packed pair.
    pub second_row: u8,
}

/// A vertex attribute the program finds loaded: channel k in `vgpr + k`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VertexInput {
    /// What it is.
    pub usage: Usage,
    /// Its row in the input signature.
    pub row: u8,
    /// The channels loaded.
    pub mask: u8,
    /// The vector register of the first channel.
    pub vgpr: u8,
}

/// The bit of an output's parameter that marks a per-primitive one.
const PER_PRIMITIVE: u8 = 0x80;

/// What `exp param<parameter>` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Output {
    /// What it is.
    pub usage: Usage,
    /// Its row in the output signature.
    pub row: u8,
    /// The parameter exported; for mesh programs, bit 7 marks a
    /// per-primitive one, its row then in the primitive signature.
    pub parameter: u8,
    /// 16-bit values.
    pub half: bool,
    /// Two 16-bit rows packed in one parameter.
    pub packed: bool,
}

impl Output {
    /// Whether a mesh program writes it for each primitive.
    pub const fn per_primitive(self) -> bool {
        self.parameter & PER_PRIMITIVE != 0
    }

    /// The parameter exported, the per-primitive bit cleared.
    pub const fn exported(self) -> u8 {
        self.parameter & !PER_PRIMITIVE
    }
}

/// How a pixel program hands a render target's colour to the colour
/// block, as the console's driver picks it for the target's format
/// (`SPI_SHADER_COL_FORMAT`); its number is the place of its code in the
/// target's export table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ColourExport {
    /// Nothing.
    Zero,
    /// Red as a 32-bit value.
    Red32,
    /// Red and green as 32-bit values.
    RedGreen32,
    /// Red and alpha as 32-bit values.
    RedAlpha32,
    /// Four 16-bit floats, each rounded toward zero.
    Float16,
    /// Four 16-bit unsigned normalized values.
    Unorm16,
    /// Four 16-bit signed normalized values.
    Snorm16,
    /// Four 16-bit unsigned integers.
    Uint16,
    /// Four 16-bit signed integers.
    Sint16,
    /// Four 32-bit values as the program leaves them.
    #[default]
    Full32,
}

impl ColourExport {
    /// Every format, by number.
    pub const ALL: [Self; VARIANTS] = [
        Self::Zero,
        Self::Red32,
        Self::RedGreen32,
        Self::RedAlpha32,
        Self::Float16,
        Self::Unorm16,
        Self::Snorm16,
        Self::Uint16,
        Self::Sint16,
        Self::Full32,
    ];

    /// Its number: the place of its code in a target's export table.
    pub const fn number(self) -> u8 {
        match self {
            Self::Zero => 0,
            Self::Red32 => 1,
            Self::RedGreen32 => 2,
            Self::RedAlpha32 => 3,
            Self::Float16 => 4,
            Self::Unorm16 => 5,
            Self::Snorm16 => 6,
            Self::Uint16 => 7,
            Self::Sint16 => 8,
            Self::Full32 => 9,
        }
    }

    /// Whether it hands each channel over as a 16-bit half of a dword.
    pub const fn halves(self) -> bool {
        matches!(
            self,
            Self::Float16 | Self::Unorm16 | Self::Snorm16 | Self::Uint16 | Self::Sint16
        )
    }
}

/// A colour export format for each of eight places: a pipeline's render
/// targets, or a program's exports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ColourExports(pub [ColourExport; TARGETS]);

impl ColourExports {
    /// Whether every place exports four 32-bit values, as a program does
    /// when nothing else is chosen.
    pub fn full(self) -> bool {
        self.0.iter().all(|&export| export == ColourExport::Full32)
    }

    /// The formats as one word, four bits a place, the first place's
    /// lowest.
    pub fn word(self) -> u32 {
        (0..).zip(self.0).fold(0, |word, (place, export)| {
            word | u32::from(export.number()) << (4 * place)
        })
    }
}

/// An export's code: one form for each colour export format, and the one
/// patched in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPatch {
    /// The export: `exp mrt<n>`, numbered over the render targets the
    /// program writes.
    pub target: u8,
    /// Where it goes in the code, in dwords.
    pub offset: u32,
    /// The code of each format, by its number.
    pub variants: Vec<Vec<u32>>,
    /// The format patched in.
    pub chosen: ColourExport,
}

impl ExportPatch {
    /// The code of the format patched in; none where the table lacks it.
    pub fn code(&self) -> &[u32] {
        self.variants
            .get(usize::from(self.chosen.number()))
            .map_or(&[], Vec::as_slice)
    }
}

/// A compute program's dispatch settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dispatch {
    /// `COMPUTE_PGM_RSRC2`: user registers, which system values follow
    /// them, and LDS size.
    pub rsrc2: u32,
    /// The thread-group size.
    pub threads: [u32; 3],
}

impl Dispatch {
    /// The user-data registers before the system ones.
    pub const fn user_sgprs(&self) -> u8 {
        ((self.rsrc2 >> 1) & 0x1F) as u8
    }

    /// The thread id components the hardware loads into `v0` to `v2`.
    pub const fn thread_id_vgprs(&self) -> u8 {
        ((self.rsrc2 >> 11) & 3) as u8 + 1
    }

    /// The local data share bytes per thread group.
    pub const fn lds_bytes(&self) -> u32 {
        ((self.rsrc2 >> 15) & 0x1FF) * 512
    }

    /// The SGPRs after the user ones that hold the group id's x, y and z
    /// and the thread-group info, each when the hardware loads it.
    pub(crate) fn system_sgprs(&self) -> [Option<u16>; 4] {
        let mut next = u16::from(self.user_sgprs());
        [7, 8, 9, 10].map(|bit| {
            (self.rsrc2 & (1 << bit) != 0).then(|| {
                next += 1;
                next - 1
            })
        })
    }

    /// The SGPRs the hardware initializes: the user and system ones, and
    /// the scratch offset when scratch is on.
    pub(crate) fn initialized_sgprs(&self) -> u16 {
        let systems = self.system_sgprs().iter().flatten().map(|_| 1).sum::<u16>();
        u16::from(self.user_sgprs()) + systems + u16::from(self.rsrc2 & 1 != 0)
    }
}

/// A vertex program's attributes, outputs and starting registers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vertex {
    /// The attributes loaded for it.
    pub inputs: Vec<VertexInput>,
    /// What its parameter exports write.
    pub outputs: Vec<Output>,
    /// The user-data registers it starts with.
    pub user_sgprs: u8,
    /// Whether it calls a fetch program, which loads its attributes.
    pub fetch: bool,
    /// The vector registers loaded before it starts, less one: 0 for the
    /// vertex index alone, 3 for the instance index in `v3` too.
    pub vgpr_components: u8,
    /// `PA_CL_VS_OUT_CNTL`: the clip and cull distances its positions carry.
    pub clip_control: u32,
}

/// A mesh program's outputs and limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mesh {
    /// What its parameter exports write.
    pub outputs: Vec<Output>,
    /// `PA_CL_VS_OUT_CNTL`: the clip and cull distances its positions carry.
    pub clip_control: u32,
    /// The thread-group size in lanes.
    pub threads: u32,
    /// The most vertices a group emits.
    pub most_vertices: u32,
    /// The most primitives a group emits.
    pub most_primitives: u32,
    /// The primitive topology: 1 lines, 2 triangles.
    pub topology: u8,
    /// The user-data registers it starts with, after eight system ones.
    pub user_sgprs: u8,
}

/// A program's inputs and outputs, where its stage data is read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StageIo {
    /// Not read.
    #[default]
    None,
    /// A vertex program's.
    Vertex(Vertex),
    /// A pixel program's.
    Pixel {
        /// What it interpolates.
        inputs: Vec<PixelInput>,
        /// `SPI_PS_INPUT_ADDR`: the system values loaded into its registers.
        input_address: u32,
        /// `DB_SHADER_CONTROL`: depth export and discarding.
        shader_control: u32,
        /// Its exports' code, by format.
        patches: Vec<ExportPatch>,
    },
    /// A compute program's.
    Compute(Dispatch),
    /// A mesh program's.
    Mesh(Mesh),
    /// A geometry program's.
    Geometry(Geometry),
}

/// A geometry program's outputs and the primitives it makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Geometry {
    /// What its vertices carry to the pixel program, as a vertex program's
    /// parameter exports.
    pub outputs: Vec<Output>,
    /// `PA_CL_VS_OUT_CNTL`: the clip and cull distances its positions carry.
    pub clip_control: u32,
    /// `VGT_GS_OUT_PRIM_TYPE`: 0 points, 1 line strips, 2 triangle strips.
    pub primitive: u8,
}

/// A native program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The hardware stage it runs as.
    pub stage: Stage,
    /// Runs 64 lanes to a wave, rather than 32.
    pub wave64: bool,
    /// The vector registers it uses.
    pub vgprs: u16,
    /// The scalar registers it uses.
    pub sgprs: u16,
    /// The local data share bytes it uses.
    pub lds_bytes: u32,
    /// Where the root signature's parameters arrive.
    pub layout: Vec<RootParameter>,
    /// The descriptors it reads.
    pub bindings: Vec<Binding>,
    /// Its inputs and outputs.
    pub io: StageIo,
    /// Its RDNA2 machine code.
    pub code: Vec<u8>,
}

/// The block size, in bytes, in which the console allocates group shared
/// memory. Its register counts 512-byte units, but the GPU allocates whole
/// 1 KiB blocks.
const LDS_GRANULE: u32 = 1024;

impl Program {
    /// The group shared memory the console gives one thread group of the
    /// program, in bytes. The console allocates it in 1 KiB blocks. A
    /// compute program gets at least what its record and its dispatch
    /// register ask for, rounded up. A mesh program gets its record's size,
    /// rounded up. Other programs get their record's size.
    pub fn lds_allocated(&self) -> u32 {
        match &self.io {
            StageIo::Compute(dispatch) => self
                .lds_bytes
                .max(dispatch.lds_bytes())
                .next_multiple_of(LDS_GRANULE),
            StageIo::Mesh(_) => self.lds_bytes.next_multiple_of(LDS_GRANULE),
            _ => self.lds_bytes,
        }
    }

    /// The code with each render target's export made for the format
    /// chosen for it, four 32-bit values unless [`Program::export_as`]
    /// chose another, as the console's driver patches it when it builds a
    /// pipeline.
    pub fn patched_code(&self) -> Vec<u8> {
        let mut code = self.code.clone();
        if let StageIo::Pixel { patches, .. } = &self.io {
            for patch in patches {
                let start = patch.offset as usize * 4;
                let bytes = patch.code().iter().flat_map(|word| word.to_le_bytes());
                for (slot, byte) in code.iter_mut().skip(start).zip(bytes) {
                    *slot = byte;
                }
            }
        }
        code
    }

    /// Chooses each export's format from `exports`, by export.
    pub fn export_as(&mut self, exports: ColourExports) {
        if let StageIo::Pixel { patches, .. } = &mut self.io {
            for patch in patches {
                if let Some(&export) = exports.0.get(usize::from(patch.target)) {
                    patch.chosen = export;
                }
            }
        }
    }

    /// The format chosen for export `target`, `exp mrt<target>`: four
    /// 32-bit values where the program patches none.
    pub fn export_of(&self, target: u8) -> ColourExport {
        match &self.io {
            StageIo::Pixel { patches, .. } => patches
                .iter()
                .find(|patch| patch.target == target)
                .map_or(ColourExport::Full32, |patch| patch.chosen),
            _ => ColourExport::Full32,
        }
    }
}

/// The native programs of a program part: a `DXIL` part's `XDAT` table, or
/// an `ACCC` part's `FSPX` program; none for a PC program.
///
/// # Errors
///
/// Returns a [`ShaderError`] when the part or a blob in it is damaged.
pub fn programs(part: &[u8]) -> Result<Vec<Program>, ShaderError> {
    if part.starts_with(b"FSPX") {
        return Ok(vec![fspx(part)?]);
    }
    if span(part, XDAT, 4) != Some(b"XDAT") {
        return Ok(Vec::new());
    }
    let count = u32_at(part, XDAT + 4)? as usize;
    if count > MOST_ENTRIES {
        return Err(ShaderError::Malformed("too many XDAT entries"));
    }
    let mut found = Vec::new();
    for index in 0..count {
        let at = XDAT + 12 + 12 * index;
        let kind = u32_at(part, at)?;
        if kind != KIND_FSSM && kind != KIND_PACKED {
            continue;
        }
        let blob = span(
            part,
            u32_at(part, at + 4)? as usize,
            u32_at(part, at + 8)? as usize,
        )
        .ok_or(ShaderError::Malformed("an XDAT entry runs past the part"))?;
        if kind == KIND_PACKED {
            found.extend(fssm(&unpack(blob)?)?);
        } else {
            found.extend(fssm(blob)?);
        }
    }
    Ok(found)
}

/// The FSSM blob an `XBCH` blob packs.
fn unpack(blob: &[u8]) -> Result<Vec<u8>, ShaderError> {
    if !blob.starts_with(b"XBCH") {
        return Err(ShaderError::Malformed("a packed program lacks its magic"));
    }
    let version = u32_at(blob, 4)?;
    if version != XBCH_VERSION {
        return Err(ShaderError::Version {
            what: "XBCH",
            version,
        });
    }
    let stream = span64(blob, 0x18, u64_at(blob, 8)?).ok_or(ShaderError::Malformed(
        "a packed program runs past its blob",
    ))?;
    let size = usize::try_from(u64_at(blob, 16)?)
        .map_err(|_| ShaderError::Malformed("a packed program claims to be too large"))?;
    inflate(stream, size, false)
}

/// The programs of an FSSM blob.
fn fssm(blob: &[u8]) -> Result<Vec<Program>, ShaderError> {
    if !blob.starts_with(b"FSSM") {
        return Err(ShaderError::Malformed("a program blob lacks its magic"));
    }
    let version = u32_at(blob, 4)?;
    if version != FSSM_VERSION {
        return Err(ShaderError::Version {
            what: "FSSM",
            version,
        });
    }
    let payload = blob.get(0x10..).unwrap_or(&[]);
    if u64_at(blob, 8)? != payload.len() as u64 {
        return Err(ShaderError::Malformed("an FSSM payload's size disagrees"));
    }
    if u64_at(payload, 0)? != 6 {
        return Err(ShaderError::Malformed(
            "an FSSM payload has an unknown slot count",
        ));
    }
    let mut found = Vec::new();
    for stage in Stage::ALL {
        let at = u64_at(payload, stage.slot())?;
        if at != ABSENT {
            found.push(record(payload, stage, at)?);
        }
    }
    Ok(found)
}

/// The program whose record is at `at` in `payload`.
fn record(payload: &[u8], stage: Stage, at: u64) -> Result<Program, ShaderError> {
    let start = usize::try_from(at)
        .map_err(|_| ShaderError::Malformed("a program record is out of reach"))?;
    let record = span(payload, start, RECORD).ok_or(ShaderError::Malformed(
        "a program record runs past its blob",
    ))?;
    let code = span64(payload, u64_at(record, 0)?, u64_at(record, 8)?).ok_or(
        ShaderError::Malformed("a program's code runs past its blob"),
    )?;
    let registers = u32_at(record, 0x50)?;
    let flags = u32_at(record, 0x14)?;
    let table = |offset_at: usize, count_at: usize| -> Result<&[u8], ShaderError> {
        let count = u32_at(record, count_at)? as usize;
        if count == 0 {
            return Ok(&[]);
        }
        span64(payload, u64_at(record, offset_at)?, (ENTRY * count) as u64).ok_or(
            ShaderError::Malformed("a program's tables run past its blob"),
        )
    };
    let layout = table(0x28, 0x38)?
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .map(|entry| RootParameter {
            kind: RootKind::from_raw(le32(entry, 0)),
            table_offset: le32(entry, 4),
            dwords: le32(entry, 8),
            base_register: le32(entry, 12),
            user_data: entry[16],
            slot: entry[17],
        })
        .collect();
    let bindings = table(0x30, 0x3c)?
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .map(|entry| Binding {
            kind: ResourceKind::from_raw(entry[0]),
            root: RootKind::from_raw(entry[1].into()),
            table_offset: le32(entry, 4),
            lower_bound: le32(entry, 8),
            stride: le32(entry, 12),
            descriptor_dwords: entry[16],
            user_data: entry[17],
            slot: entry[18],
        })
        .collect();
    let stage_data = payload.get(start + RECORD..).unwrap_or(&[]);
    let lds_bytes = u32_at(record, 0x4c)?;
    let io = match stage {
        Stage::Ps => pixel(stage_data, code.len())?,
        Stage::Vs | Stage::Es => vertex(stage_data, flags)?,
        Stage::Cs => StageIo::Compute(Dispatch {
            rsrc2: u32_at(stage_data, 0x24)?,
            threads: [
                u32_at(stage_data, 0x28)?,
                u32_at(stage_data, 0x2c)?,
                u32_at(stage_data, 0x30)?,
            ],
        }),
        Stage::Ms => mesh(stage_data)?,
        Stage::Gs => geometry(stage_data)?,
        Stage::Ls | Stage::Hs => StageIo::None,
    };
    Ok(Program {
        stage,
        wave64: flags & (1 << 5) == 0,
        vgprs: (registers & 0x3FF) as u16,
        sgprs: ((registers >> 20) & 0xFF) as u16,
        lds_bytes,
        layout,
        bindings,
        io,
        code: code.to_vec(),
    })
}

/// The `size`-byte entries of stage data at `at`, their count at `count_at`.
fn semantics(data: &[u8], at: usize, size: usize, count_at: usize) -> Result<&[u8], ShaderError> {
    let count = u32_at(data, count_at)? as usize;
    if count > MOST_SEMANTICS {
        return Err(ShaderError::Malformed("too many inputs or outputs"));
    }
    span(data, at, size * count).ok_or(ShaderError::Malformed("stage data runs past its blob"))
}

/// A pixel program's stage data.
fn pixel(data: &[u8], code_len: usize) -> Result<StageIo, ShaderError> {
    let inputs = semantics(data, 0x24, 8, 0x124)?
        .as_chunks::<8>()
        .0
        .iter()
        .map(|entry| PixelInput {
            usage: Usage::from_raw(entry[0]),
            row: entry[1],
            mask: entry[2] & 0xF,
            attribute: entry[3],
            flat: entry[7] & 1 != 0,
            half: entry[7] & 8 != 0,
            packed: entry[7] & 0x10 != 0,
            second_row: entry[5],
        })
        .collect();
    let size = u32_at(data, 0x148)? as usize;
    if size > VARIANT_DWORDS {
        return Err(ShaderError::Malformed("an export patch is too long"));
    }
    let mut patches = Vec::new();
    for target in 0..TARGETS {
        let at = 0x14c + target * (4 + VARIANTS * VARIANT_DWORDS * 4);
        let offset = u32_at(data, at)?;
        if offset == u32::MAX {
            continue;
        }
        if (offset as usize + size) * 4 > code_len {
            return Err(ShaderError::Malformed(
                "an export patch lies outside the code",
            ));
        }
        let variants = (0..VARIANTS)
            .map(|number| {
                let variant = at + 4 + number * VARIANT_DWORDS * 4;
                (0..size)
                    .map(|index| u32_at(data, variant + 4 * index))
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<_, _>>()?;
        patches.push(ExportPatch {
            target: u8::try_from(target).unwrap_or(u8::MAX),
            offset,
            variants,
            chosen: ColourExport::Full32,
        });
    }
    Ok(StageIo::Pixel {
        inputs,
        input_address: u32_at(data, 0x134)?,
        shader_control: u32_at(data, 0x138)?,
        patches,
    })
}

/// A vertex program's inputs.
fn vertex_inputs(data: &[u8]) -> Result<Vec<VertexInput>, ShaderError> {
    Ok(semantics(data, 0x24, 5, 0xc4)?
        .as_chunks::<5>()
        .0
        .iter()
        .map(|entry| VertexInput {
            usage: Usage::from_raw(entry[0]),
            row: entry[1],
            mask: entry[2] & 0xF,
            vgpr: entry[3],
        })
        .collect())
}

/// A vertex program's stage data, its record's flags `flags`.
fn vertex(data: &[u8], flags: u32) -> Result<StageIo, ShaderError> {
    let resources = u32_at(data, 0x18c)?;
    Ok(StageIo::Vertex(Vertex {
        inputs: vertex_inputs(data)?,
        outputs: outputs(data)?,
        user_sgprs: ((resources >> 1) & 0x1F) as u8,
        fetch: flags & (1 << 2) != 0,
        vgpr_components: (u32_at(data, 0x1a8)? & 3) as u8,
        clip_control: u32_at(data, 0x1a0)?,
    }))
}

/// A vertex or mesh program's parameter outputs.
fn outputs(data: &[u8]) -> Result<Vec<Output>, ShaderError> {
    outputs_at(data, 0xc8, 0x188)
}

/// The parameter outputs in a table at `at` whose count is at `count_at`.
fn outputs_at(data: &[u8], at: usize, count_at: usize) -> Result<Vec<Output>, ShaderError> {
    Ok(semantics(data, at, 6, count_at)?
        .as_chunks::<6>()
        .0
        .iter()
        .map(|entry| Output {
            usage: Usage::from_raw(entry[0]),
            row: entry[1],
            parameter: entry[2],
            half: entry[5] & 1 != 0,
            packed: entry[5] & 2 != 0,
        })
        .collect())
}

/// A geometry program's stage data.
fn geometry(data: &[u8]) -> Result<StageIo, ShaderError> {
    Ok(StageIo::Geometry(Geometry {
        outputs: outputs_at(data, 0x150, 0x210)?,
        clip_control: u32_at(data, 0x228)?,
        primitive: *data
            .get(0x28)
            .ok_or(ShaderError::Malformed("stage data runs past its blob"))?,
    }))
}

/// A mesh program's stage data.
fn mesh(data: &[u8]) -> Result<StageIo, ShaderError> {
    let half = |at: usize| u16_at(data, 0x448 + at).map(u32::from);
    Ok(StageIo::Mesh(Mesh {
        outputs: outputs(data)?,
        clip_control: u32_at(data, 0x194)?,
        threads: half(0)?,
        most_vertices: half(2)?,
        most_primitives: half(4)?,
        topology: *data
            .get(0x44f)
            .ok_or(ShaderError::Malformed("stage data runs past its blob"))?,
        user_sgprs: *data
            .get(0x44e)
            .ok_or(ShaderError::Malformed("stage data runs past its blob"))?,
    }))
}

/// The little-endian `u32` at `at` of an entry already cut to size.
fn le32(entry: &[u8], at: usize) -> u32 {
    entry
        .get(at..at + 4)
        .and_then(|bytes| bytes.first_chunk::<4>())
        .map_or(0, |bytes| u32::from_le_bytes(*bytes))
}

/// The compute program of an `ACCC` part's `FSPX` data.
fn fspx(part: &[u8]) -> Result<Program, ShaderError> {
    let version = u32_at(part, 4)?;
    if version != FSPX_VERSION {
        return Err(ShaderError::Version {
            what: "FSPX",
            version,
        });
    }
    let count = u32_at(part, 8)? as usize;
    if count > MOST_ENTRIES {
        return Err(ShaderError::Malformed("too many FSPX entries"));
    }
    let entry = |kind: u32| -> Result<&[u8], ShaderError> {
        for index in 0..count {
            let at = 0x10 + 16 * index;
            if u32_at(part, at)? == kind {
                return span(
                    part,
                    u32_at(part, at + 4)? as usize,
                    u32_at(part, at + 8)? as usize,
                )
                .ok_or(ShaderError::Malformed("an FSPX entry runs past the part"));
            }
        }
        Err(ShaderError::Malformed("an FSPX entry is missing"))
    };
    let registers = entry(0)?;
    let code = entry(6)?;
    let metadata = entry(7)?;
    if u32_at(metadata, 8)? as usize * 4 != code.len() {
        return Err(ShaderError::Malformed("an FSPX program's size disagrees"));
    }
    let wave64 = u16_at(registers, 0x12)? & (1 << 4) == 0;
    let granules = (u32_at(registers, 0x14)? & 0x3F) + 1;
    let vgprs = (granules * if wave64 { 4 } else { 8 }).min(256);
    let rsrc2 = u32_at(registers, 0x18)?;
    let threads = [
        u32::from(u16_at(registers, 0x0c)?),
        u32::from(u16_at(registers, 0x0e)?),
        u32::from(u16_at(registers, 0x10)?),
    ];
    let dispatch = Dispatch { rsrc2, threads };
    let (layout, bindings) = fspx_records(metadata)?;
    Ok(Program {
        stage: Stage::Cs,
        wave64,
        vgprs: u16::try_from(vgprs).unwrap_or(256),
        sgprs: 0,
        lds_bytes: dispatch.lds_bytes(),
        layout,
        bindings,
        io: StageIo::Compute(dispatch),
        code: code.to_vec(),
    })
}

/// The resources an `FSPX` program's metadata records, and the root
/// parameters they arrive through.
fn fspx_records(metadata: &[u8]) -> Result<(Vec<RootParameter>, Vec<Binding>), ShaderError> {
    let mut layout: Vec<RootParameter> = Vec::new();
    let mut bindings = Vec::new();
    for entry in metadata.get(0x18..).unwrap_or(&[]).as_chunks::<32>().0 {
        match entry[0] {
            0x41 => {}
            0x42 => continue,
            0x43 => break,
            _ => return Err(ShaderError::Malformed("an FSPX record of an unknown kind")),
        }
        let root = RootKind::from_raw(entry[5].into());
        let binding = Binding {
            kind: ResourceKind::from_raw(entry[4]),
            root,
            table_offset: le32(entry, 8),
            lower_bound: le32(entry, 12),
            stride: 0,
            descriptor_dwords: entry[20],
            user_data: entry[21],
            slot: entry[22],
        };
        let dwords = match root {
            RootKind::Table => 1,
            RootKind::Descriptor => 2,
            RootKind::Constants => u32::from(entry[20]),
            RootKind::StaticSampler => 0,
            _ => {
                return Err(ShaderError::Malformed(
                    "an FSPX resource of an unknown root kind",
                ));
            }
        };
        if dwords > 0
            && !layout
                .iter()
                .any(|parameter| parameter.slot == binding.slot)
        {
            layout.push(RootParameter {
                kind: root,
                table_offset: 0,
                dwords,
                base_register: binding.lower_bound,
                user_data: binding.user_data,
                slot: binding.slot,
            });
        }
        bindings.push(binding);
    }
    Ok((layout, bindings))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        ABSENT, ColourExport, ColourExports, FSSM_VERSION, Program, RECORD, Stage, StageIo,
        TARGETS, VARIANT_DWORDS, VARIANTS, XBCH_VERSION, programs,
    };
    use crate::tests::pack;

    /// The stage data a test program carries: no semantics, no patches.
    fn stage_data() -> Vec<u8> {
        let mut data = vec![0; 0x14c + TARGETS * (4 + VARIANTS * VARIANT_DWORDS * 4)];
        for target in 0..TARGETS {
            let at = 0x14c + target * (4 + VARIANTS * VARIANT_DWORDS * 4);
            data[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        }
        data
    }

    /// Stage data whose export 0 is patched over `size` dwords at dword
    /// `offset`, form n's dword d being 16 × n + d.
    fn patched_stage_data(offset: u32, size: u32) -> Vec<u8> {
        let mut data = stage_data();
        data[0x148..0x14c].copy_from_slice(&size.to_le_bytes());
        data[0x14c..0x150].copy_from_slice(&offset.to_le_bytes());
        for number in 0..VARIANTS {
            for dword in 0..size as usize {
                let place = 0x150 + (number * VARIANT_DWORDS + dword) * 4;
                let word = u32::try_from(number * 16 + dword).unwrap();
                data[place..place + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        data
    }

    /// An FSSM blob of `(stage, code)` programs; the pixel one wave32.
    pub(crate) fn fssm(programs: &[(Stage, &[u8])]) -> Vec<u8> {
        fssm_with(programs, &stage_data())
    }

    /// An FSSM blob of `(stage, code)` programs, each with the stage data
    /// `data`; the pixel one wave32.
    fn fssm_with(programs: &[(Stage, &[u8])], data: &[u8]) -> Vec<u8> {
        let mut payload = 6_u64.to_le_bytes().to_vec();
        payload.resize(0x68, 0);
        for stage in Stage::ALL {
            let slot = stage.slot();
            payload[slot..slot + 8].copy_from_slice(&ABSENT.to_le_bytes());
        }
        for &(stage, code) in programs {
            let record = payload.len();
            payload[stage.slot()..stage.slot() + 8].copy_from_slice(&(record as u64).to_le_bytes());
            let code_at = record + RECORD + data.len();
            payload.extend((code_at as u64).to_le_bytes());
            payload.extend((code.len() as u64).to_le_bytes());
            payload.extend([0; 4]);
            let flags: u32 = if stage == Stage::Ps { 1 << 5 } else { 0 };
            payload.extend(flags.to_le_bytes());
            payload.resize(record + 0x50, 0);
            payload.extend((0x18_u32 | 0x1E << 20).to_le_bytes());
            payload.extend(data);
            payload.extend(code);
        }
        let mut blob = b"FSSM".to_vec();
        blob.extend(FSSM_VERSION.to_le_bytes());
        blob.extend((payload.len() as u64).to_le_bytes());
        blob.extend(payload);
        blob
    }

    /// A program part whose `XDAT` table lists `blobs` of `(kind, data)`.
    pub(crate) fn part(blobs: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = vec![0; 0x18];
        out.extend(b"XDAT");
        out.extend(u32::try_from(blobs.len()).unwrap().to_le_bytes());
        out.extend(0x24_u32.to_le_bytes());
        let mut offset = out.len() + 12 * blobs.len();
        for (kind, blob) in blobs {
            for value in [
                *kind,
                u32::try_from(offset).unwrap(),
                u32::try_from(blob.len()).unwrap(),
            ] {
                out.extend(value.to_le_bytes());
            }
            offset += blob.len();
        }
        for (_, blob) in blobs {
            out.extend(*blob);
        }
        out
    }

    /// Plain and packed blobs give their programs, stage and wave included.
    #[test]
    fn reads_programs() {
        let vertex = [1_u8, 2, 3, 4, 5, 6, 7, 8];
        let pixel = [9_u8, 10, 11, 12];
        let blob = fssm(&[(Stage::Vs, &vertex), (Stage::Ps, &pixel)]);
        let mut packed = b"XBCH".to_vec();
        let stream = pack(&blob, false);
        packed.extend(XBCH_VERSION.to_le_bytes());
        packed.extend((stream.len() as u64).to_le_bytes());
        packed.extend((blob.len() as u64).to_le_bytes());
        packed.extend(stream);
        for data in [
            part(&[(0x0c, &blob)]),
            part(&[(0x07, &[0; 4]), (0x0d, &packed)]),
        ] {
            let found = programs(&data).unwrap();
            assert_eq!(found.len(), 2);
            assert_eq!((found[0].stage, found[0].wave64), (Stage::Vs, true));
            assert_eq!((found[1].stage, found[1].wave64), (Stage::Ps, false));
            assert_eq!(found[0].code, vertex);
            assert_eq!(found[1].code, pixel);
            assert_eq!((found[0].vgprs, found[0].sgprs), (24, 30));
            assert!(
                matches!(found[1].io, StageIo::Pixel { ref patches, .. } if patches.is_empty())
            );
        }
    }

    /// A pixel program's export table gives each of its ten forms by
    /// number; the code holds the form of four 32-bit values until another
    /// is chosen for the export, and an export no patch names keeps four
    /// 32-bit values.
    #[test]
    fn reads_every_export_form() {
        let code: Vec<u8> = (0..8_u32).flat_map(u32::to_le_bytes).collect();
        let blob = fssm_with(&[(Stage::Ps, &code)], &patched_stage_data(2, 3));
        let mut program = programs(&part(&[(0x0c, &blob)])).unwrap().remove(0);
        let StageIo::Pixel { patches, .. } = &program.io else {
            panic!("not a pixel program");
        };
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].variants.len(), VARIANTS);
        assert_eq!(patches[0].variants[4], [64, 65, 66]);
        let words = |program: &Program| -> Vec<u32> {
            program
                .patched_code()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_le_bytes(*word))
                .collect()
        };
        assert_eq!(words(&program), [0, 1, 144, 145, 146, 5, 6, 7]);
        let mut exports = ColourExports::default();
        exports.0[0] = ColourExport::Float16;
        program.export_as(exports);
        assert_eq!(words(&program), [0, 1, 64, 65, 66, 5, 6, 7]);
        assert_eq!(program.export_of(0), ColourExport::Float16);
        assert_eq!(program.export_of(1), ColourExport::Full32);
    }

    /// Each form's number is its place in the table, those of halves are
    /// the five 16-bit ones, and a set of forms is told as a word of four
    /// bits a place, full only where every place takes four 32-bit values.
    #[test]
    fn numbers_the_forms() {
        for (number, form) in (0_u8..).zip(ColourExport::ALL) {
            assert_eq!(form.number(), number);
            assert_eq!(form.halves(), (4..=8).contains(&number));
        }
        let mut exports = ColourExports::default();
        assert!(exports.full());
        assert_eq!(exports.word(), 0x9999_9999);
        exports.0[0] = ColourExport::Float16;
        exports.0[7] = ColourExport::Zero;
        assert!(!exports.full());
        assert_eq!(exports.word(), 0x0999_9994);
    }

    /// Damaged blobs are refused without panicking.
    #[test]
    fn refuses_damage() {
        let blob = fssm(&[(Stage::Cs, &[0; 8])]);
        let data = part(&[(0x0c, &blob)]);
        for len in 0..data.len() {
            let _ = programs(&data[..len]);
        }
        let mut bad = data.clone();
        bad[0x30 + 4] = 0x02;
        assert!(programs(&bad).is_err());
        assert_eq!(programs(&[0; 64]).unwrap(), Vec::new());
    }
}
