//! A graphics pipeline's fixed-function state, owned, in the PC's terms:
//! decoded from the console driver's register image and metadata for a
//! deserialized pipeline, or read from the descriptions the game passes.
//!
//! The register image's fixed part starts at 0x74 in a vertex pipeline's
//! image (word 1 = 4) and at 0xC8 in a mesh pipeline's (word 1 = 6):
//!
//! ```text
//! +0x28 PA_CL_CLIP_CNTL        +0x2c PA_SU_SC_MODE_CNTL
//! +0x38 POLY_OFFSET_CLAMP      +0x3c POLY_OFFSET_FRONT_SCALE   +0x40 POLY_OFFSET_FRONT_OFFSET
//! +0x44 DB_DEPTH_CONTROL       +0x48 DB_STENCIL_CONTROL
//! +0x4c DB_STENCILREFMASK      +0x50 DB_STENCILREFMASK_BF
//! +0x58 CB_TARGET_MASK         +0x5c CB_BLEND0_CONTROL .. +0x78 CB_BLEND7_CONTROL
//! ```
//!
//! The metadata holds the target formats (+0x10, a byte each), the sample
//! mask (+0x1c), the depth format, target count and topology (+0x24, a byte
//! each), the sample count (+0x28) and the input layout: its byte size at
//! +0x38 and from +0x4c a count, then per element a name length with the
//! NUL, the name, and the semantic index, format, slot, offset, class and
//! step rate.

use std::ffi::CString;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND, D3D12_BLEND_DESC, D3D12_BLEND_ONE, D3D12_BLEND_OP, D3D12_BLEND_OP_ADD,
    D3D12_BLEND_ZERO, D3D12_COMPARISON_FUNC, D3D12_COMPARISON_FUNC_ALWAYS,
    D3D12_COMPARISON_FUNC_LESS, D3D12_CONSERVATIVE_RASTERIZATION_MODE, D3D12_CULL_MODE,
    D3D12_CULL_MODE_BACK, D3D12_CULL_MODE_FRONT, D3D12_CULL_MODE_NONE, D3D12_DEPTH_STENCIL_DESC1,
    D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK, D3D12_DEPTH_WRITE_MASK_ALL,
    D3D12_DEPTH_WRITE_MASK_ZERO, D3D12_FILL_MODE, D3D12_FILL_MODE_SOLID, D3D12_FILL_MODE_WIREFRAME,
    D3D12_LOGIC_OP, D3D12_LOGIC_OP_NOOP, D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_STENCIL_OP, D3D12_STENCIL_OP_KEEP,
};
use windows::core::BOOL;

/// The primitives a graphics pipeline draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Topology {
    /// Not stated.
    Undefined,
    /// Points.
    Point,
    /// Lines.
    Line,
    /// Triangles.
    Triangle,
    /// Patches for tessellation.
    Patch,
    /// The console's rectangle lists: three corners of each rectangle.
    Rectangle,
    /// The console's quad lists.
    Quad,
    /// A value not known.
    Other(u32),
}

impl Topology {
    /// The topology of raw value `raw`, the PC's numbers and the console's
    /// own.
    pub(crate) const fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Undefined,
            1 => Self::Point,
            2 => Self::Line,
            3 => Self::Triangle,
            4 => Self::Patch,
            19 => Self::Rectangle,
            32 => Self::Quad,
            other => Self::Other(other),
        }
    }

    /// Its raw value.
    pub(crate) const fn raw(self) -> u32 {
        match self {
            Self::Undefined => 0,
            Self::Point => 1,
            Self::Line => 2,
            Self::Triangle => 3,
            Self::Patch => 4,
            Self::Rectangle => 19,
            Self::Quad => 32,
            Self::Other(other) => other,
        }
    }
}

/// One element of a vertex input layout.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct InputElement {
    /// The semantic name.
    pub(crate) name: CString,
    /// The semantic index.
    pub(crate) index: u32,
    /// The format, as the console numbers it.
    pub(crate) format: u32,
    /// The vertex buffer slot.
    pub(crate) slot: u32,
    /// The byte offset in the vertex, or the append value.
    pub(crate) offset: u32,
    /// Whether it steps per instance rather than per vertex.
    pub(crate) per_instance: bool,
    /// Instances per step.
    pub(crate) step_rate: u32,
}

/// The fixed-function state of a graphics pipeline.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GraphicsState {
    /// Blending.
    pub(crate) blend: D3D12_BLEND_DESC,
    /// The samples written.
    pub(crate) sample_mask: u32,
    /// Rasterization.
    pub(crate) rasterizer: D3D12_RASTERIZER_DESC,
    /// The depth, stencil and depth bounds tests.
    pub(crate) depth: D3D12_DEPTH_STENCIL_DESC1,
    /// The vertex input layout.
    pub(crate) inputs: Vec<InputElement>,
    /// The index that cuts strips, 0 for none.
    pub(crate) strip_cut: u32,
    /// The primitives drawn.
    pub(crate) topology: Topology,
    /// The render target formats, as the console numbers them.
    pub(crate) targets: [u32; 8],
    /// How many render targets.
    pub(crate) target_count: u32,
    /// The depth format, as the console numbers it.
    pub(crate) depth_format: u32,
    /// Samples per pixel and their quality level.
    pub(crate) samples: (u32, u32),
}

impl Default for GraphicsState {
    /// The PC's defaults for the parts a description leaves out.
    fn default() -> Self {
        Self {
            blend: D3D12_BLEND_DESC {
                AlphaToCoverageEnable: BOOL(0),
                IndependentBlendEnable: BOOL(0),
                RenderTarget: [disabled(0xF); 8],
            },
            sample_mask: u32::MAX,
            rasterizer: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_BACK,
                DepthClipEnable: BOOL(1),
                ..D3D12_RASTERIZER_DESC::default()
            },
            depth: D3D12_DEPTH_STENCIL_DESC1 {
                DepthEnable: BOOL(1),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                StencilEnable: BOOL(0),
                StencilReadMask: 0xFF,
                StencilWriteMask: 0xFF,
                FrontFace: KEEP_ALWAYS,
                BackFace: KEEP_ALWAYS,
                DepthBoundsTestEnable: BOOL(0),
            },
            inputs: Vec::new(),
            strip_cut: 0,
            topology: Topology::Undefined,
            targets: [0; 8],
            target_count: 0,
            depth_format: 0,
            samples: (1, 0),
        }
    }
}

/// A stencil face that keeps every value and always passes.
const KEEP_ALWAYS: D3D12_DEPTH_STENCILOP_DESC = D3D12_DEPTH_STENCILOP_DESC {
    StencilFailOp: D3D12_STENCIL_OP_KEEP,
    StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
    StencilPassOp: D3D12_STENCIL_OP_KEEP,
    StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
};

/// A target that does not blend and writes the channels in `mask`.
const fn disabled(mask: u8) -> D3D12_RENDER_TARGET_BLEND_DESC {
    D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: BOOL(0),
        LogicOpEnable: BOOL(0),
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_ZERO,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_ZERO,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: mask,
    }
}

impl GraphicsState {
    /// Whether it draws passes over the whole screen: triangles or
    /// rectangles into render targets, with no vertex input and no depth
    /// or stencil test.
    pub(crate) fn covers_screen(&self) -> bool {
        self.inputs.is_empty()
            && self.target_count > 0
            && matches!(self.topology, Topology::Triangle | Topology::Rectangle)
            && (self.depth_format == 0
                || (!self.depth.DepthEnable.as_bool() && !self.depth.StencilEnable.as_bool()))
    }

    /// Appends every field to `out` in a fixed order, padding left out, so
    /// that equal states give equal bytes.
    pub(crate) fn canonical(&self, out: &mut Vec<u8>) {
        let mut put = |value: u32| out.extend(value.to_le_bytes());
        put(self.blend.AlphaToCoverageEnable.0.cast_unsigned());
        put(self.blend.IndependentBlendEnable.0.cast_unsigned());
        for target in &self.blend.RenderTarget {
            for value in [
                target.BlendEnable.0,
                target.LogicOpEnable.0,
                target.SrcBlend.0,
                target.DestBlend.0,
                target.BlendOp.0,
                target.SrcBlendAlpha.0,
                target.DestBlendAlpha.0,
                target.BlendOpAlpha.0,
                target.LogicOp.0,
                i32::from(target.RenderTargetWriteMask),
            ] {
                put(value.cast_unsigned());
            }
        }
        put(self.sample_mask);
        let raster = &self.rasterizer;
        for value in [
            raster.FillMode.0.cast_unsigned(),
            raster.CullMode.0.cast_unsigned(),
            raster.FrontCounterClockwise.0.cast_unsigned(),
            raster.DepthBias.cast_unsigned(),
            raster.DepthBiasClamp.to_bits(),
            raster.SlopeScaledDepthBias.to_bits(),
            raster.DepthClipEnable.0.cast_unsigned(),
            raster.MultisampleEnable.0.cast_unsigned(),
            raster.AntialiasedLineEnable.0.cast_unsigned(),
            raster.ForcedSampleCount,
            raster.ConservativeRaster.0.cast_unsigned(),
        ] {
            put(value);
        }
        let depth = &self.depth;
        for value in [
            depth.DepthEnable.0,
            depth.DepthWriteMask.0,
            depth.DepthFunc.0,
            depth.StencilEnable.0,
            i32::from(depth.StencilReadMask),
            i32::from(depth.StencilWriteMask),
            depth.DepthBoundsTestEnable.0,
        ] {
            put(value.cast_unsigned());
        }
        for face in [&depth.FrontFace, &depth.BackFace] {
            for value in [
                face.StencilFailOp.0,
                face.StencilDepthFailOp.0,
                face.StencilPassOp.0,
                face.StencilFunc.0,
            ] {
                put(value.cast_unsigned());
            }
        }
        put(u32::try_from(self.inputs.len()).unwrap_or(u32::MAX));
        for input in &self.inputs {
            let name = input.name.as_bytes();
            put(u32::try_from(name.len()).unwrap_or(u32::MAX));
            for chunk in name.chunks(4) {
                let mut word = [0_u8; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                put(u32::from_le_bytes(word));
            }
            for value in [
                input.index,
                input.format,
                input.slot,
                input.offset,
                u32::from(input.per_instance),
                input.step_rate,
            ] {
                put(value);
            }
        }
        put(self.strip_cut);
        put(self.topology.raw());
        for target in self.targets {
            put(target);
        }
        put(self.target_count);
        put(self.depth_format);
        put(self.samples.0);
        put(self.samples.1);
    }
}

/// The little-endian `u32` of `bytes` at `at`.
pub(crate) fn word(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|field| field.try_into().ok())
        .map(u32::from_le_bytes)
}

/// The `i32` of `bytes` at `at`.
fn signed(bytes: &[u8], at: usize) -> Option<i32> {
    word(bytes, at).map(u32::cast_signed)
}

/// `D3D12_BLEND_DESC` from its 0x148 bytes.
pub(crate) fn blend_from_bytes(bytes: &[u8]) -> Option<D3D12_BLEND_DESC> {
    let mut blend = D3D12_BLEND_DESC {
        AlphaToCoverageEnable: BOOL(signed(bytes, 0)?),
        IndependentBlendEnable: BOOL(signed(bytes, 4)?),
        ..D3D12_BLEND_DESC::default()
    };
    for (index, target) in blend.RenderTarget.iter_mut().enumerate() {
        let at = 8 + 40 * index;
        let field = |slot: usize| signed(bytes, at + 4 * slot);
        *target = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: BOOL(field(0)?),
            LogicOpEnable: BOOL(field(1)?),
            SrcBlend: D3D12_BLEND(field(2)?),
            DestBlend: D3D12_BLEND(field(3)?),
            BlendOp: D3D12_BLEND_OP(field(4)?),
            SrcBlendAlpha: D3D12_BLEND(field(5)?),
            DestBlendAlpha: D3D12_BLEND(field(6)?),
            BlendOpAlpha: D3D12_BLEND_OP(field(7)?),
            LogicOp: D3D12_LOGIC_OP(field(8)?),
            RenderTargetWriteMask: *bytes.get(at + 36)?,
        };
    }
    Some(blend)
}

/// `D3D12_RASTERIZER_DESC` from its 44 bytes.
pub(crate) fn rasterizer_from_bytes(bytes: &[u8]) -> Option<D3D12_RASTERIZER_DESC> {
    Some(D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE(signed(bytes, 0)?),
        CullMode: D3D12_CULL_MODE(signed(bytes, 4)?),
        FrontCounterClockwise: BOOL(signed(bytes, 8)?),
        DepthBias: signed(bytes, 12)?,
        DepthBiasClamp: f32::from_bits(word(bytes, 16)?),
        SlopeScaledDepthBias: f32::from_bits(word(bytes, 20)?),
        DepthClipEnable: BOOL(signed(bytes, 24)?),
        MultisampleEnable: BOOL(signed(bytes, 28)?),
        AntialiasedLineEnable: BOOL(signed(bytes, 32)?),
        ForcedSampleCount: word(bytes, 36)?,
        ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE(signed(bytes, 40)?),
    })
}

/// `D3D12_DEPTH_STENCIL_DESC` (52 bytes) or, with `bounds`,
/// `D3D12_DEPTH_STENCIL_DESC1` (56 bytes), from its bytes.
pub(crate) fn depth_from_bytes(bytes: &[u8], bounds: bool) -> Option<D3D12_DEPTH_STENCIL_DESC1> {
    let face = |at: usize| -> Option<D3D12_DEPTH_STENCILOP_DESC> {
        Some(D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP(signed(bytes, at)?),
            StencilDepthFailOp: D3D12_STENCIL_OP(signed(bytes, at + 4)?),
            StencilPassOp: D3D12_STENCIL_OP(signed(bytes, at + 8)?),
            StencilFunc: D3D12_COMPARISON_FUNC(signed(bytes, at + 12)?),
        })
    };
    Some(D3D12_DEPTH_STENCIL_DESC1 {
        DepthEnable: BOOL(signed(bytes, 0)?),
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK(signed(bytes, 4)?),
        DepthFunc: D3D12_COMPARISON_FUNC(signed(bytes, 8)?),
        StencilEnable: BOOL(signed(bytes, 12)?),
        StencilReadMask: *bytes.get(16)?,
        StencilWriteMask: *bytes.get(17)?,
        FrontFace: face(20)?,
        BackFace: face(36)?,
        DepthBoundsTestEnable: BOOL(if bounds { signed(bytes, 52)? } else { 0 }),
    })
}

/// The registers of a register image's fixed part.
#[derive(Debug, Clone, Copy)]
struct Registers {
    /// `PA_CL_CLIP_CNTL`.
    clip: u32,
    /// `PA_SU_SC_MODE_CNTL`.
    mode: u32,
    /// `PA_SU_POLY_OFFSET_CLAMP`.
    clamp: u32,
    /// `PA_SU_POLY_OFFSET_FRONT_SCALE`.
    scale: u32,
    /// `PA_SU_POLY_OFFSET_FRONT_OFFSET`.
    offset: u32,
    /// `DB_DEPTH_CONTROL`.
    depth: u32,
    /// `DB_STENCIL_CONTROL`.
    stencil: u32,
    /// `DB_STENCILREFMASK`.
    masks: u32,
    /// `DB_STENCILREFMASK_BF`.
    back_masks: u32,
    /// `CB_TARGET_MASK`.
    target_mask: u32,
    /// `CB_BLEND0..7_CONTROL`.
    blends: [u32; 8],
}

impl Registers {
    /// The registers of register image `packet`.
    fn of(packet: &[u8]) -> Result<Self, &'static str> {
        let base = match word(packet, 4) {
            Some(4) => 0x74,
            Some(6) => 0xC8,
            _ => return Err("a register image of an unknown kind"),
        };
        let at = |offset: usize| word(packet, base + offset).ok_or("a register image cut short");
        let mut blends = [0; 8];
        for (index, blend) in blends.iter_mut().enumerate() {
            *blend = at(0x5c + 4 * index)?;
        }
        Ok(Self {
            clip: at(0x28)?,
            mode: at(0x2c)?,
            clamp: at(0x38)?,
            scale: at(0x3c)?,
            offset: at(0x40)?,
            depth: at(0x44)?,
            stencil: at(0x48)?,
            masks: at(0x4c)?,
            back_masks: at(0x50)?,
            target_mask: at(0x58)?,
            blends,
        })
    }
}

/// The PC blend factor of hardware factor `raw`, colour slot.
fn color_factor(raw: u32) -> Result<D3D12_BLEND, &'static str> {
    match raw & 0x1F {
        value @ (0..=10 | 13..=20) => Ok(D3D12_BLEND(value.cast_signed() + 1)),
        _ => Err("a blend factor the PC lacks"),
    }
}

/// The PC blend factor of hardware factor `raw` in an alpha slot, where
/// the PC names colour factors by their alpha twins.
fn alpha_factor(raw: u32) -> Result<D3D12_BLEND, &'static str> {
    let factor = color_factor(raw)?.0;
    Ok(D3D12_BLEND(match factor {
        3 => 5,
        4 => 6,
        9 => 7,
        10 => 8,
        16 => 18,
        17 => 19,
        20 => 14,
        21 => 15,
        other => other,
    }))
}

/// The PC blend operation of hardware combination `raw`.
fn blend_op(raw: u32) -> Result<D3D12_BLEND_OP, &'static str> {
    Ok(D3D12_BLEND_OP(match raw & 7 {
        0 => 1,
        1 => 2,
        4 => 3,
        2 => 4,
        3 => 5,
        _ => return Err("a blend operation the PC lacks"),
    }))
}

/// The PC stencil operation of hardware operation `raw`.
fn stencil_op(raw: u32) -> Result<D3D12_STENCIL_OP, &'static str> {
    Ok(D3D12_STENCIL_OP(match raw & 0xF {
        0 => 1,
        1 => 2,
        3 | 4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        _ => return Err("a stencil operation the PC lacks"),
    }))
}

/// The PC comparison of hardware comparison `raw`.
fn comparison(raw: u32) -> D3D12_COMPARISON_FUNC {
    D3D12_COMPARISON_FUNC((raw & 7).cast_signed() + 1)
}

/// The blending the target mask and blend controls describe.
fn blend_of(registers: &Registers) -> Result<D3D12_BLEND_DESC, &'static str> {
    let mut blend = D3D12_BLEND_DESC {
        AlphaToCoverageEnable: BOOL(0),
        IndependentBlendEnable: BOOL(1),
        ..D3D12_BLEND_DESC::default()
    };
    for (index, target) in blend.RenderTarget.iter_mut().enumerate() {
        let mask = u8::try_from((registers.target_mask >> (4 * index)) & 0xF).unwrap_or(0xF);
        let control = registers.blends[index];
        if control & (1 << 30) == 0 {
            *target = disabled(mask);
            continue;
        }
        let (alpha_source, alpha_op, alpha_destination) = if control & (1 << 29) == 0 {
            (control, control >> 5, control >> 8)
        } else {
            (control >> 16, control >> 21, control >> 24)
        };
        *target = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: BOOL(1),
            LogicOpEnable: BOOL(0),
            SrcBlend: color_factor(control)?,
            DestBlend: color_factor(control >> 8)?,
            BlendOp: blend_op(control >> 5)?,
            SrcBlendAlpha: alpha_factor(alpha_source)?,
            DestBlendAlpha: alpha_factor(alpha_destination)?,
            BlendOpAlpha: blend_op(alpha_op)?,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: mask,
        };
    }
    Ok(blend)
}

/// The rasterization the clip and mode registers describe, for a target
/// of `samples` samples.
fn rasterizer_of(
    registers: &Registers,
    samples: u32,
) -> Result<D3D12_RASTERIZER_DESC, &'static str> {
    let mode = registers.mode;
    let cull = match mode & 3 {
        0 => D3D12_CULL_MODE_NONE,
        1 => D3D12_CULL_MODE_FRONT,
        2 => D3D12_CULL_MODE_BACK,
        _ => return Err("both faces culled"),
    };
    let fill = if mode & 0x18 == 0 {
        D3D12_FILL_MODE_SOLID
    } else {
        let (front, back) = ((mode >> 5) & 7, (mode >> 8) & 7);
        match (front, back) {
            (2, 2) => D3D12_FILL_MODE_SOLID,
            (1, 1) => D3D12_FILL_MODE_WIREFRAME,
            _ => return Err("a polygon mode the PC lacks"),
        }
    };
    let clip = match (registers.clip >> 26) & 3 {
        0 => true,
        3 => false,
        _ => return Err("depth clipped at one plane only"),
    };
    let biased = mode & (3 << 11) != 0;
    let offset = f32::from_bits(registers.offset);
    let slope = f32::from_bits(registers.scale) / 16.0;
    let clamp = f32::from_bits(registers.clamp);
    if biased && !(offset.is_finite() && slope.is_finite() && clamp.is_finite()) {
        return Err("a depth bias that is not a number");
    }
    let bias = if biased && offset.abs() < 2_147_483_520.0 {
        offset.round()
    } else {
        0.0
    };
    Ok(D3D12_RASTERIZER_DESC {
        FillMode: fill,
        CullMode: cull,
        FrontCounterClockwise: BOOL(i32::from(mode & 4 == 0)),
        DepthBias: bias_value(bias),
        DepthBiasClamp: if biased { clamp } else { 0.0 },
        SlopeScaledDepthBias: if biased { slope } else { 0.0 },
        DepthClipEnable: BOOL(i32::from(clip)),
        MultisampleEnable: BOOL(i32::from(samples > 1)),
        AntialiasedLineEnable: BOOL(0),
        ForcedSampleCount: 0,
        ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE(0),
    })
}

/// A whole-valued float within the `i32` range as an `i32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is whole and within range"
)]
fn bias_value(value: f32) -> i32 {
    value as i32
}

/// The depth and stencil tests the depth, stencil and mask registers
/// describe.
fn depth_of(registers: &Registers) -> Result<D3D12_DEPTH_STENCIL_DESC1, &'static str> {
    let control = registers.depth;
    let stencil = control & 1 != 0;
    let face = |ops: u32, func: u32| -> Result<D3D12_DEPTH_STENCILOP_DESC, &'static str> {
        if !stencil {
            return Ok(KEEP_ALWAYS);
        }
        Ok(D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: stencil_op(ops)?,
            StencilDepthFailOp: stencil_op(ops >> 8)?,
            StencilPassOp: stencil_op(ops >> 4)?,
            StencilFunc: comparison(func),
        })
    };
    let front = face(registers.stencil, control >> 8)?;
    let two_sided = control & 0x80 != 0;
    let back = if two_sided {
        face(registers.stencil >> 12, control >> 20)?
    } else {
        front
    };
    let read = u8::try_from((registers.masks >> 8) & 0xFF).unwrap_or(0xFF);
    let write = u8::try_from((registers.masks >> 16) & 0xFF).unwrap_or(0xFF);
    if stencil && two_sided && (registers.back_masks ^ registers.masks) & 0x00FF_FF00 != 0 {
        return Err("stencil masks that differ by face");
    }
    Ok(D3D12_DEPTH_STENCIL_DESC1 {
        DepthEnable: BOOL(i32::from(control & 2 != 0)),
        DepthWriteMask: if control & 4 == 0 {
            D3D12_DEPTH_WRITE_MASK_ZERO
        } else {
            D3D12_DEPTH_WRITE_MASK_ALL
        },
        DepthFunc: comparison(control >> 4),
        StencilEnable: BOOL(i32::from(stencil)),
        StencilReadMask: if stencil { read } else { 0xFF },
        StencilWriteMask: if stencil { write } else { 0xFF },
        FrontFace: front,
        BackFace: back,
        DepthBoundsTestEnable: BOOL(i32::from(control & 8 != 0)),
    })
}

/// The input layout a deserialized pipeline's metadata holds.
fn inputs_of(metadata: &[u8]) -> Result<Vec<InputElement>, &'static str> {
    let cut = "an input layout cut short";
    let size = usize::try_from(word(metadata, 0x38).ok_or(cut)?).map_err(|_| cut)?;
    let count = word(metadata, 0x4c).ok_or(cut)?;
    let end = 0x4c_usize.checked_add(size).ok_or(cut)?;
    if end > metadata.len() || count > 32 {
        return Err(cut);
    }
    let mut at = 0x50;
    let mut inputs = Vec::new();
    for _ in 0..count {
        let length = usize::try_from(word(metadata, at).ok_or(cut)?).map_err(|_| cut)?;
        let name = metadata.get(at + 4..at + 4 + length).ok_or(cut)?;
        let name = name.split(|&byte| byte == 0).next().unwrap_or_default();
        let name = CString::new(name).map_err(|_| cut)?;
        at += 4 + length;
        let field = |slot: usize| word(metadata, at + 4 * slot).ok_or(cut);
        inputs.push(InputElement {
            name,
            index: field(0)?,
            format: field(1)?,
            slot: field(2)?,
            offset: field(3)?,
            per_instance: field(4)? == 1,
            step_rate: field(5)?,
        });
        at += 24;
    }
    if at > end {
        return Err(cut);
    }
    Ok(inputs)
}

/// The state of a deserialized graphics pipeline: its register image
/// `packet` and its `metadata`.
///
/// # Errors
///
/// Returns what the PC cannot express, or what does not read.
pub(crate) fn from_registers(
    packet: &[u8],
    metadata: &[u8],
) -> Result<GraphicsState, &'static str> {
    let registers = Registers::of(packet)?;
    let cut = "pipeline metadata cut short";
    let byte = |at: usize| metadata.get(at).copied().ok_or(cut);
    let mut targets = [0_u32; 8];
    for (index, target) in targets.iter_mut().enumerate() {
        *target = u32::from(byte(0x10 + index)?);
    }
    let count = word(metadata, 0x28).ok_or(cut)?;
    let samples = if matches!(count, 1 | 2 | 4 | 8) {
        count
    } else {
        1
    };
    let target_count = u32::from(byte(0x25)?);
    if target_count > 8 {
        return Err("more than eight render targets");
    }
    let depth_format = u32::from(byte(0x24)?);
    let mut depth = depth_of(&registers)?;
    if depth_format == 0 {
        depth.DepthEnable = BOOL(0);
        depth.StencilEnable = BOOL(0);
        depth.DepthBoundsTestEnable = BOOL(0);
    }
    Ok(GraphicsState {
        blend: blend_of(&registers)?,
        sample_mask: word(metadata, 0x1c).ok_or(cut)?,
        rasterizer: rasterizer_of(&registers, samples)?,
        depth,
        inputs: inputs_of(metadata)?,
        strip_cut: 0,
        topology: Topology::from_raw(u32::from(byte(0x26)?)),
        targets,
        target_count,
        depth_format,
        samples: (samples, 0),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_ONE, D3D12_BLEND_SRC_ALPHA, D3D12_CULL_MODE_BACK,
        D3D12_CULL_MODE_NONE, D3D12_FILL_MODE_SOLID, D3D12_STENCIL_OP_REPLACE,
    };

    use super::{GraphicsState, InputElement, Topology, from_registers, word};

    /// A vertex pipeline's register image with `fixed` words written from
    /// the fixed part's start.
    pub(crate) fn packet(fixed: &[(usize, u32)]) -> Vec<u8> {
        let mut out = vec![0_u8; 0x184];
        out[0..4].copy_from_slice(&0x4005_d808_u32.to_le_bytes());
        out[4..8].copy_from_slice(&4_u32.to_le_bytes());
        for &(offset, value) in fixed {
            out[0x74 + offset..0x74 + offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        out
    }

    /// Pipeline metadata: one RGBA8 target, D32 depth, triangles, one
    /// sample, and a layout of `POSITION` and `TEXCOORD1`.
    pub(crate) fn metadata() -> Vec<u8> {
        let mut out = vec![0_u8; 0x4c];
        out[0x10] = 28;
        out[0x1c..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        out[0x24..0x27].copy_from_slice(&[40, 1, 3]);
        out[0x28..0x2c].copy_from_slice(&1_u32.to_le_bytes());
        let mut layout = 2_u32.to_le_bytes().to_vec();
        for (name, words) in [
            ("POSITION", [0_u32, 6, 0, 0, 0, 0]),
            ("TEXCOORD", [1, 28, 1, 12, 1, 1]),
        ] {
            layout.extend(u32::try_from(name.len() + 1).unwrap().to_le_bytes());
            layout.extend(name.bytes().chain([0]));
            for value in words {
                layout.extend(value.to_le_bytes());
            }
        }
        let size = u32::try_from(layout.len()).unwrap();
        out[0x38..0x3c].copy_from_slice(&size.to_le_bytes());
        out.extend(layout);
        out
    }

    /// An alpha-blended target, back faces culled, depth less-equal with
    /// writes, and a stencil that replaces on pass decode as the PC takes
    /// them.
    #[test]
    fn decodes_registers() {
        let blend = 1 << 30 | 4 | 5 << 8;
        let control = 1 | 2 | 4 | 3 << 4 | 7 << 8;
        let stencil = 3 << 4;
        let image = packet(&[
            (0x2c, 2),
            (0x44, control),
            (0x48, stencil),
            (0x4c, 0x00FF_0F00),
            (0x58, 0xF),
            (0x5c, blend),
        ]);
        let state = from_registers(&image, &metadata()).unwrap();
        let target = state.blend.RenderTarget[0];
        assert!(target.BlendEnable.as_bool());
        assert_eq!(target.SrcBlend, D3D12_BLEND_SRC_ALPHA);
        assert_eq!(target.DestBlend, D3D12_BLEND_INV_SRC_ALPHA);
        assert_eq!(target.SrcBlendAlpha, D3D12_BLEND_SRC_ALPHA);
        assert_eq!(target.RenderTargetWriteMask, 0xF);
        assert!(!state.blend.RenderTarget[1].BlendEnable.as_bool());
        assert_eq!(state.blend.RenderTarget[1].RenderTargetWriteMask, 0);
        assert_eq!(state.rasterizer.CullMode, D3D12_CULL_MODE_BACK);
        assert!(state.rasterizer.FrontCounterClockwise.as_bool());
        assert_eq!(state.rasterizer.FillMode, D3D12_FILL_MODE_SOLID);
        assert!(state.rasterizer.DepthClipEnable.as_bool());
        assert_eq!(state.depth.DepthFunc.0, 4);
        assert!(state.depth.StencilEnable.as_bool());
        assert_eq!(
            state.depth.FrontFace.StencilPassOp,
            D3D12_STENCIL_OP_REPLACE
        );
        assert_eq!(state.depth.FrontFace.StencilFunc.0, 8);
        assert_eq!(
            (state.depth.StencilReadMask, state.depth.StencilWriteMask),
            (0x0F, 0xFF)
        );
        assert_eq!(state.topology, Topology::Triangle);
        assert_eq!((state.targets[0], state.target_count), (28, 1));
        assert_eq!(state.depth_format, 40);
        assert_eq!(state.inputs.len(), 2);
        assert_eq!(state.inputs[1].name.to_str().unwrap(), "TEXCOORD");
        assert_eq!((state.inputs[1].index, state.inputs[1].offset), (1, 12));
        assert!(state.inputs[1].per_instance);
    }

    /// Separate alpha blending maps colour factors in alpha slots to their
    /// alpha twins; a depth bias applies only when enabled.
    #[test]
    fn decodes_alpha_and_bias() {
        let blend = 1 << 30 | 1 << 29 | 1 | 2 << 16 | 3 << 24;
        let bias = 1 << 11;
        let image = packet(&[
            (0x2c, bias),
            (0x38, 0.5_f32.to_bits()),
            (0x3c, 32.0_f32.to_bits()),
            (0x40, (-3.0_f32).to_bits()),
            (0x5c, blend),
        ]);
        let state = from_registers(&image, &metadata()).unwrap();
        let target = state.blend.RenderTarget[0];
        assert_eq!(target.SrcBlend, D3D12_BLEND_ONE);
        assert_eq!(target.SrcBlendAlpha.0, 5);
        assert_eq!(target.DestBlendAlpha.0, 6);
        assert_eq!(state.rasterizer.CullMode, D3D12_CULL_MODE_NONE);
        assert_eq!(state.rasterizer.DepthBias, -3);
        assert!((state.rasterizer.SlopeScaledDepthBias - 2.0).abs() < f32::EPSILON);
        let unbiased = packet(&[(0x40, (-3.0_f32).to_bits())]);
        assert_eq!(
            from_registers(&unbiased, &metadata())
                .unwrap()
                .rasterizer
                .DepthBias,
            0
        );
    }

    /// What the PC cannot express, and cut data, is refused.
    #[test]
    fn refuses_what_the_pc_lacks() {
        let both = packet(&[(0x2c, 3)]);
        assert_eq!(from_registers(&both, &metadata()), Err("both faces culled"));
        let ones = packet(&[(0x44, 1), (0x48, 2)]);
        assert!(from_registers(&ones, &metadata()).is_err());
        let factor = packet(&[(0x5c, 1 << 30 | 0x19)]);
        assert!(from_registers(&factor, &metadata()).is_err());
        let image = packet(&[]);
        let meta = metadata();
        for len in 0..meta.len() {
            assert!(from_registers(&image, &meta[..len]).is_err());
        }
        assert!(from_registers(&image[..0x60], &meta).is_err());
    }

    /// Equal states give equal canonical bytes, different ones differ.
    #[test]
    fn canonical_bytes() {
        let first = from_registers(&packet(&[]), &metadata()).unwrap();
        let mut second = first.clone();
        let (mut one, mut two) = (Vec::new(), Vec::new());
        first.canonical(&mut one);
        second.canonical(&mut two);
        assert_eq!(one, two);
        second.targets[0] = 10;
        two.clear();
        second.canonical(&mut two);
        assert_ne!(one, two);
        assert_eq!(word(&one, 0), Some(0));
        let default = GraphicsState::default();
        assert_eq!(default.sample_mask, u32::MAX);
    }

    /// Passes over the whole screen: no vertex input, no depth or stencil
    /// test, render targets, triangles or rectangles.
    #[test]
    fn covers_screen() {
        let screen = GraphicsState {
            target_count: 1,
            topology: Topology::Rectangle,
            ..GraphicsState::default()
        };
        assert!(screen.covers_screen());
        let mut tested = screen.clone();
        tested.depth_format = 40;
        assert!(!tested.covers_screen());
        tested.depth.DepthEnable = windows::core::BOOL(0);
        assert!(tested.covers_screen());
        let fed = GraphicsState {
            inputs: vec![InputElement {
                name: c"POSITION".to_owned(),
                index: 0,
                format: 71,
                slot: 0,
                offset: 0,
                per_instance: false,
                step_rate: 0,
            }],
            ..screen.clone()
        };
        assert!(!fed.covers_screen());
        let lines = GraphicsState {
            topology: Topology::Line,
            ..screen.clone()
        };
        assert!(!lines.covers_screen());
        let untargeted = GraphicsState {
            target_count: 0,
            ..screen
        };
        assert!(!untargeted.covers_screen());
    }
}
