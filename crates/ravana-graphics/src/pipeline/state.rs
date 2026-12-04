//! A graphics pipeline's fixed-function state as a stream's parts give
//! it, spec 09 3.2: D3D12's defaults, then what each part holds. Formats
//! are the PC's from the start: an input element's and the depth format as
//! the console's numbering maps to the PC's, a render target's as the host
//! draws into it. A state is a pass over the screen when it reads no
//! vertex input, tests no depth or stencil, draws into a target and draws
//! triangles; the console's rectangle lists do not count. Its canonical
//! bytes give every field in one order, for the pipeline's key and its
//! name in the library.

use std::ffi::CString;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND, D3D12_BLEND_DESC, D3D12_BLEND_ONE, D3D12_BLEND_OP, D3D12_BLEND_OP_ADD,
    D3D12_BLEND_ZERO, D3D12_COMPARISON_FUNC, D3D12_COMPARISON_FUNC_ALWAYS,
    D3D12_COMPARISON_FUNC_LESS, D3D12_CONSERVATIVE_RASTERIZATION_MODE, D3D12_CULL_MODE,
    D3D12_CULL_MODE_BACK, D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCIL_DESC1,
    D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK, D3D12_DEPTH_WRITE_MASK_ALL,
    D3D12_FEATURE_DATA_FORMAT_SUPPORT, D3D12_FEATURE_FORMAT_SUPPORT, D3D12_FILL_MODE,
    D3D12_FILL_MODE_SOLID, D3D12_FORMAT_SUPPORT1_RENDER_TARGET,
    D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW, D3D12_INPUT_ELEMENT_DESC, D3D12_LOGIC_OP,
    D3D12_LOGIC_OP_NOOP, D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_RT_FORMAT_ARRAY, D3D12_STENCIL_OP, D3D12_STENCIL_OP_KEEP, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::BOOL;

use crate::resource::formats::pc_format;

/// The part types the state reads, by the stream's numbering.
pub mod part {
    /// Blending.
    pub const BLEND: u32 = 8;
    /// The sample mask.
    pub const SAMPLE_MASK: u32 = 9;
    /// Rasterization.
    pub const RASTERIZER: u32 = 10;
    /// The depth and stencil tests.
    pub const DEPTH_STENCIL: u32 = 11;
    /// The vertex input layout.
    pub const INPUT_LAYOUT: u32 = 12;
    /// The index that cuts strips.
    pub const STRIP_CUT: u32 = 13;
    /// The primitives drawn.
    pub const TOPOLOGY: u32 = 14;
    /// The render target formats.
    pub const TARGETS: u32 = 15;
    /// The depth format.
    pub const DEPTH_FORMAT: u32 = 16;
    /// Samples per pixel.
    pub const SAMPLES: u32 = 17;
    /// The depth and stencil tests with the depth bounds test.
    pub const DEPTH_STENCIL_BOUNDS: u32 = 21;
}

/// The topology type of triangles.
pub const TRIANGLES: u32 = 3;

/// The console's topology type of rectangle lists: three corners of each
/// rectangle.
pub const RECTANGLES: u32 = 19;

/// The console's topology type of quad lists.
pub const QUADS: u32 = 32;

/// The most elements an input layout holds.
const MOST_ELEMENTS: u32 = 32;

/// The most bytes of a semantic name read.
const MOST_NAME: usize = 256;

/// Where a part's value starts when it holds no pointer.
const VALUE: usize = 4;

/// Where a part's value starts when it holds a pointer.
const POINTER_VALUE: usize = 8;

/// The input classification of data that steps per instance.
const PER_INSTANCE: u32 = 1;

/// One element of a vertex input layout, its name owned.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InputElement {
    /// The semantic name.
    pub name: CString,
    /// The semantic index.
    pub index: u32,
    /// The PC format.
    pub format: u32,
    /// The vertex buffer slot.
    pub slot: u32,
    /// The byte offset in the vertex, or the value that appends it.
    pub offset: u32,
    /// The classification: 0 per vertex, 1 per instance.
    pub class: u32,
    /// Instances per step.
    pub step_rate: u32,
}

impl InputElement {
    /// Whether it steps per instance.
    pub const fn per_instance(&self) -> bool {
        self.class == PER_INSTANCE
    }
}

/// The fixed-function state of a graphics pipeline.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphicsState {
    /// Blending.
    pub blend: D3D12_BLEND_DESC,
    /// The samples written.
    pub sample_mask: u32,
    /// Rasterization.
    pub rasterizer: D3D12_RASTERIZER_DESC,
    /// The depth, stencil and depth bounds tests.
    pub depth: D3D12_DEPTH_STENCIL_DESC1,
    /// The vertex input layout.
    pub inputs: Vec<InputElement>,
    /// The index that cuts strips, 0 for none.
    pub strip_cut: u32,
    /// The topology type, the console's rectangle and quad lists kept.
    pub topology: u32,
    /// The render target formats as the host draws into them.
    pub targets: [u32; 8],
    /// How many render targets.
    pub target_count: u32,
    /// The PC depth format, 0 for none.
    pub depth_format: u32,
    /// Samples per pixel and their quality level.
    pub samples: (u32, u32),
}

/// A Win32 truth from the canonical word `word`.
const fn truth(word: u32) -> BOOL {
    BOOL(word.cast_signed())
}

/// The state read back from the canonical `words`, in the order
/// [`GraphicsState::canonical`] puts them; none when they run out first.
fn read_state(words: &mut impl Iterator<Item = u32>) -> Option<GraphicsState> {
    let mut next = || words.next();
    let mut state = GraphicsState::default();
    state.blend.AlphaToCoverageEnable = truth(next()?);
    state.blend.IndependentBlendEnable = truth(next()?);
    for target in &mut state.blend.RenderTarget {
        target.BlendEnable = truth(next()?);
        target.LogicOpEnable = truth(next()?);
        target.SrcBlend = D3D12_BLEND(next()?.cast_signed());
        target.DestBlend = D3D12_BLEND(next()?.cast_signed());
        target.BlendOp = D3D12_BLEND_OP(next()?.cast_signed());
        target.SrcBlendAlpha = D3D12_BLEND(next()?.cast_signed());
        target.DestBlendAlpha = D3D12_BLEND(next()?.cast_signed());
        target.BlendOpAlpha = D3D12_BLEND_OP(next()?.cast_signed());
        target.LogicOp = D3D12_LOGIC_OP(next()?.cast_signed());
        target.RenderTargetWriteMask = u8::try_from(next()?).ok()?;
    }
    state.sample_mask = next()?;
    let raster = &mut state.rasterizer;
    raster.FillMode = D3D12_FILL_MODE(next()?.cast_signed());
    raster.CullMode = D3D12_CULL_MODE(next()?.cast_signed());
    raster.FrontCounterClockwise = truth(next()?);
    raster.DepthBias = next()?.cast_signed();
    raster.DepthBiasClamp = f32::from_bits(next()?);
    raster.SlopeScaledDepthBias = f32::from_bits(next()?);
    raster.DepthClipEnable = truth(next()?);
    raster.MultisampleEnable = truth(next()?);
    raster.AntialiasedLineEnable = truth(next()?);
    raster.ForcedSampleCount = next()?;
    raster.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE(next()?.cast_signed());
    let depth = &mut state.depth;
    depth.DepthEnable = truth(next()?);
    depth.DepthWriteMask = D3D12_DEPTH_WRITE_MASK(next()?.cast_signed());
    depth.DepthFunc = D3D12_COMPARISON_FUNC(next()?.cast_signed());
    depth.StencilEnable = truth(next()?);
    depth.StencilReadMask = u8::try_from(next()?).ok()?;
    depth.StencilWriteMask = u8::try_from(next()?).ok()?;
    depth.DepthBoundsTestEnable = truth(next()?);
    for face in [&mut depth.FrontFace, &mut depth.BackFace] {
        face.StencilFailOp = D3D12_STENCIL_OP(next()?.cast_signed());
        face.StencilDepthFailOp = D3D12_STENCIL_OP(next()?.cast_signed());
        face.StencilPassOp = D3D12_STENCIL_OP(next()?.cast_signed());
        face.StencilFunc = D3D12_COMPARISON_FUNC(next()?.cast_signed());
    }
    let count = next()?;
    for _ in 0..count {
        let length = usize::try_from(next()?).ok()?;
        let mut name = Vec::new();
        for _ in 0..length.div_ceil(4) {
            name.extend(next()?.to_le_bytes());
        }
        name.truncate(length);
        let name = CString::new(name).ok()?;
        state.inputs.push(InputElement {
            name,
            index: next()?,
            format: next()?,
            slot: next()?,
            offset: next()?,
            class: next()?,
            step_rate: next()?,
        });
    }
    state.strip_cut = next()?;
    state.topology = next()?;
    for target in &mut state.targets {
        *target = next()?;
    }
    state.target_count = next()?;
    state.depth_format = next()?;
    state.samples = (next()?, next()?);
    Some(state)
}

/// A stencil face that keeps every value and always passes.
const KEEP_ALWAYS: D3D12_DEPTH_STENCILOP_DESC = D3D12_DEPTH_STENCILOP_DESC {
    StencilFailOp: D3D12_STENCIL_OP_KEEP,
    StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
    StencilPassOp: D3D12_STENCIL_OP_KEEP,
    StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
};

/// A target that does not blend and writes every channel.
const UNBLENDED: D3D12_RENDER_TARGET_BLEND_DESC = D3D12_RENDER_TARGET_BLEND_DESC {
    BlendEnable: BOOL(0),
    LogicOpEnable: BOOL(0),
    SrcBlend: D3D12_BLEND_ONE,
    DestBlend: D3D12_BLEND_ZERO,
    BlendOp: D3D12_BLEND_OP_ADD,
    SrcBlendAlpha: D3D12_BLEND_ONE,
    DestBlendAlpha: D3D12_BLEND_ZERO,
    BlendOpAlpha: D3D12_BLEND_OP_ADD,
    LogicOp: D3D12_LOGIC_OP_NOOP,
    RenderTargetWriteMask: 0xF,
};

impl Default for GraphicsState {
    /// D3D12's defaults: blending one, zero and add for colour and alpha
    /// with no logic operation and every channel written, on all eight
    /// targets; every sample; solid fill, back faces culled, depth
    /// clipped; depth tested less and written, stencil masks 0xff, every
    /// stencil operation keeping and always passing; no strip cut; no
    /// topology; no targets; no depth format; one sample.
    fn default() -> Self {
        Self {
            blend: D3D12_BLEND_DESC {
                AlphaToCoverageEnable: BOOL(0),
                IndependentBlendEnable: BOOL(0),
                RenderTarget: [UNBLENDED; 8],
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
            topology: 0,
            targets: [0; 8],
            target_count: 0,
            depth_format: 0,
            samples: (1, 0),
        }
    }
}

/// The value of type `T` at `at`.
///
/// # Safety
///
/// `at` is `size_of::<T>()` readable bytes, and any bytes are a `T`.
unsafe fn value<T: Copy>(at: *const u8) -> T {
    unsafe { at.cast::<T>().read_unaligned() }
}

/// The name at `at` owned, read to its end or [`MOST_NAME`] bytes; empty
/// for no name.
///
/// # Safety
///
/// `at` is null or a string ending within readable bytes.
unsafe fn name(at: *const u8) -> CString {
    if at.is_null() {
        return CString::default();
    }
    let mut bytes = Vec::new();
    for offset in 0..MOST_NAME {
        let byte = unsafe { at.wrapping_add(offset).read() };
        if byte == 0 {
            break;
        }
        bytes.push(byte);
    }
    CString::new(bytes).unwrap_or_default()
}

/// The elements of the input layout whose description is at `at`: a
/// pointer to them and their count.
///
/// # Safety
///
/// `at` is a layout description whose elements and names are readable.
unsafe fn inputs(at: *const u8) -> Vec<InputElement> {
    let elements = unsafe { value::<*const D3D12_INPUT_ELEMENT_DESC>(at) };
    let count = unsafe { value::<u32>(at.wrapping_add(POINTER_VALUE)) };
    if elements.is_null() {
        return Vec::new();
    }
    (0..count.min(MOST_ELEMENTS))
        .map(|index| {
            let at = elements.wrapping_add(usize::try_from(index).unwrap_or(0));
            let element = unsafe { at.read_unaligned() };
            InputElement {
                name: unsafe { name(element.SemanticName.0) },
                index: element.SemanticIndex,
                format: pc_format(element.Format.0.cast_unsigned()),
                slot: element.InputSlot,
                offset: element.AlignedByteOffset,
                class: element.InputSlotClass.0.cast_unsigned(),
                step_rate: element.InstanceDataStepRate,
            }
        })
        .collect()
}

/// The depth and stencil tests of `plain`, with no depth bounds test.
const fn without_bounds(plain: D3D12_DEPTH_STENCIL_DESC) -> D3D12_DEPTH_STENCIL_DESC1 {
    D3D12_DEPTH_STENCIL_DESC1 {
        DepthEnable: plain.DepthEnable,
        DepthWriteMask: plain.DepthWriteMask,
        DepthFunc: plain.DepthFunc,
        StencilEnable: plain.StencilEnable,
        StencilReadMask: plain.StencilReadMask,
        StencilWriteMask: plain.StencilWriteMask,
        FrontFace: plain.FrontFace,
        BackFace: plain.BackFace,
        DepthBoundsTestEnable: BOOL(0),
    }
}

impl GraphicsState {
    /// Takes what the stream part of type `kind` at `part` sets; a part of
    /// another type sets nothing.
    ///
    /// # Safety
    ///
    /// `part` is a whole part of type `kind`, and what it points to is
    /// readable.
    pub unsafe fn read(&mut self, kind: u32, part: *const u8) {
        let at = part.wrapping_add(VALUE);
        match kind {
            part::BLEND => self.blend = unsafe { value(at) },
            part::SAMPLE_MASK => self.sample_mask = unsafe { value(at) },
            part::RASTERIZER => self.rasterizer = unsafe { value(at) },
            part::DEPTH_STENCIL => {
                self.depth = without_bounds(unsafe { value(at) });
            }
            part::INPUT_LAYOUT => {
                self.inputs = unsafe { inputs(part.wrapping_add(POINTER_VALUE)) };
            }
            part::STRIP_CUT => self.strip_cut = unsafe { value(at) },
            part::TOPOLOGY => self.topology = unsafe { value(at) },
            part::TARGETS => {
                let targets: D3D12_RT_FORMAT_ARRAY = unsafe { value(at) };
                self.targets = targets
                    .RTFormats
                    .map(|format| target_format(pc_format(format.0.cast_unsigned())));
                self.target_count = targets.NumRenderTargets;
            }
            part::DEPTH_FORMAT => {
                self.depth_format = pc_format(unsafe { value::<u32>(at) });
            }
            part::SAMPLES => {
                let samples: DXGI_SAMPLE_DESC = unsafe { value(at) };
                self.samples = (samples.Count, samples.Quality);
            }
            part::DEPTH_STENCIL_BOUNDS => self.depth = unsafe { value(at) },
            _ => {}
        }
    }

    /// Whether it draws a pass over the screen: no vertex input, no depth
    /// format or neither the depth nor the stencil test, a render target,
    /// and triangles.
    pub fn screen_pass(&self) -> bool {
        self.inputs.is_empty()
            && (self.depth_format == 0
                || (!self.depth.DepthEnable.as_bool() && !self.depth.StencilEnable.as_bool()))
            && self.target_count > 0
            && self.topology == TRIANGLES
    }

    /// Whether it tests depth bounds.
    pub fn depth_bounds(&self) -> bool {
        self.depth.DepthBoundsTestEnable.as_bool()
    }

    /// Appends every field to `out` in one order, padding left out, so
    /// that equal states give equal bytes and different ones differ.
    pub fn canonical(&self, out: &mut Vec<u8>) {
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
                input.class,
                input.step_rate,
            ] {
                put(value);
            }
        }
        put(self.strip_cut);
        put(self.topology);
        for target in self.targets {
            put(target);
        }
        put(self.target_count);
        put(self.depth_format);
        put(self.samples.0);
        put(self.samples.1);
    }

    /// The state whose canonical bytes are `bytes`, as
    /// [`GraphicsState::canonical`] writes them; none for bytes it does
    /// not write, cut short or with words over.
    pub fn from_canonical(bytes: &[u8]) -> Option<Self> {
        let (words, rest) = bytes.as_chunks::<4>();
        if !rest.is_empty() {
            return None;
        }
        let mut words = words.iter().map(|word| u32::from_le_bytes(*word));
        let state = read_state(&mut words)?;
        words.next().is_none().then_some(state)
    }

    /// The input layout as D3D12 takes it, naming the elements' own
    /// names, so valid while the state lives.
    pub fn input_layout(&self) -> Vec<D3D12_INPUT_ELEMENT_DESC> {
        self.inputs
            .iter()
            .map(|input| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::PCSTR(input.name.as_ptr().cast()),
                SemanticIndex: input.index,
                Format: DXGI_FORMAT(input.format.cast_signed()),
                InputSlot: input.slot,
                AlignedByteOffset: input.offset,
                InputSlotClass: windows::Win32::Graphics::Direct3D12::D3D12_INPUT_CLASSIFICATION(
                    input.class.cast_signed(),
                ),
                InstanceDataStepRate: input.step_rate,
            })
            .collect()
    }

    /// The render target formats as D3D12 takes them.
    pub fn target_formats(&self) -> D3D12_RT_FORMAT_ARRAY {
        D3D12_RT_FORMAT_ARRAY {
            RTFormats: self.targets.map(|format| DXGI_FORMAT(format.cast_signed())),
            NumRenderTargets: self.target_count,
        }
    }
}

/// The formats a texture the host draws into or writes may need a stand-in
/// for, spec 07 3.1, and each one's stand-in: B5G5R5A1 and B4G4R4A4 as
/// RGBA8, R9G9B9E5 as RGBA16 float.
pub const STAND_INS: [(u32, u32); 3] = [(86, 28), (115, 28), (67, 10)];

/// The format the host draws a render target of PC format `format` in:
/// its stand-in where the host's card refuses it as a render target or a
/// typed UAV, probed once each once the card is made; else the format.
pub fn target_format(format: u32) -> u32 {
    static REFUSED: OnceLock<[bool; 3]> = OnceLock::new();
    let refused = match (REFUSED.get(), crate::host::made()) {
        (Some(refused), _) => *refused,
        (None, Some(host)) => {
            *REFUSED.get_or_init(|| STAND_INS.map(|(from, _)| refuses(host.device(), from)))
        }
        (None, None) => [false; 3],
    };
    STAND_INS
        .iter()
        .zip(refused)
        .find(|&(&(from, _), refused)| from == format && refused)
        .map_or(format, |(&(_, to), _)| to)
}

/// Whether `device` refuses `format` as a render target or a typed UAV.
pub fn refuses(device: &ID3D12Device, format: u32) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT(format.cast_signed()),
        ..Default::default()
    };
    let size = u32::try_from(size_of_val(&support)).unwrap_or(0);
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            size,
        )
    };
    let wanted =
        D3D12_FORMAT_SUPPORT1_RENDER_TARGET.0 | D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0;
    asked.is_err() || support.Support1.0 & wanted != wanted
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DEPTH_STENCIL_DESC, D3D12_INPUT_CLASSIFICATION, D3D12_INPUT_ELEMENT_DESC,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::{BOOL, GUID, Interface, PCSTR};

    use super::{GraphicsState, InputElement, part};
    use crate::object::{Object, S_OK, release};
    use crate::pipeline::{Pipeline, StreamHead, create_stream};

    /// A part of `kind` holding `value` from its value's start, padded to
    /// eight bytes.
    fn part_of<T: Copy>(kind: u32, value: T, pointer: bool) -> Vec<u64> {
        let at = if pointer { 8 } else { 4 };
        let bytes = (at + size_of::<T>()).next_multiple_of(8);
        let mut words = vec![0_u64; bytes / 8];
        let base = words.as_mut_ptr().cast::<u8>();
        unsafe { base.cast::<u32>().write_unaligned(kind) };
        unsafe { base.wrapping_add(at).cast::<T>().write_unaligned(value) };
        words
    }

    /// Spec 09 case 2: the title's stream of 0x2b0 bytes, a mesh shader, a
    /// pixel shader, empty domain, hull and geometry slots, triangles and
    /// one RGBA8 target, gives the mesh and pixel shaders, triangles and
    /// one target of format 28.
    #[test]
    fn reads_the_titles_stream() {
        let mesh = [0x3A_u8; 48];
        let pixel = [0x3B_u8; 40];
        let mut parts: Vec<u64> = Vec::new();
        parts.extend(part_of(0, 0x7171_usize, true));
        parts.extend(part_of(24, (mesh.as_ptr(), mesh.len()), true));
        parts.extend(part_of(2, (pixel.as_ptr(), pixel.len()), true));
        for empty in [3, 4, 5] {
            parts.extend(part_of(empty, (std::ptr::null::<u8>(), 0_usize), true));
        }
        parts.extend(part_of(part::BLEND, GraphicsState::default().blend, false));
        parts.extend(part_of(part::SAMPLE_MASK, u32::MAX, false));
        parts.extend(part_of(
            part::RASTERIZER,
            GraphicsState::default().rasterizer,
            false,
        ));
        parts.extend(part_of(
            part::DEPTH_STENCIL_BOUNDS,
            GraphicsState::default().depth,
            false,
        ));
        parts.extend(part_of(part::SAMPLES, (1_u32, 0_u32), false));
        parts.extend(part_of(
            part::INPUT_LAYOUT,
            (std::ptr::null::<u8>(), 0_u32),
            true,
        ));
        parts.extend(part_of(part::TOPOLOGY, 3_u32, false));
        let mut targets = [0_u32; 9];
        targets[0] = 28;
        targets[8] = 1;
        parts.extend(part_of(part::TARGETS, targets, false));
        parts.extend(part_of(part::DEPTH_FORMAT, 0_u32, false));
        assert_eq!(parts.len() * 8, 0x2B0);
        let head = StreamHead {
            size: 0x2B0,
            at: parts.as_ptr().cast(),
        };
        let id: GUID = windows::Win32::Graphics::Direct3D12::ID3D12PipelineState::IID;
        let mut made = std::ptr::null_mut();
        let created = unsafe {
            create_stream(
                std::ptr::null_mut(),
                &raw const head,
                &raw const id,
                &raw mut made,
            )
        };
        assert_eq!(created, S_OK);
        let pipeline = unsafe { Object::<Pipeline>::state(made) };
        let stages: Vec<&str> = pipeline
            .stages()
            .iter()
            .map(|shader| shader.stage)
            .collect();
        assert_eq!(stages, ["mesh", "pixel"]);
        assert_eq!(pipeline.root(), 0x7171);
        let state = pipeline.record().state().cloned().unwrap_or_default();
        assert_eq!(state.topology, 3);
        assert_eq!((state.target_count, state.targets[0]), (1, 28));
        assert!(state.screen_pass() && !pipeline.record().screen());
        assert_eq!(unsafe { release::<Pipeline>(made) }, 0);
    }

    /// The defaults are D3D12's, and the empty state is no screen pass.
    #[test]
    fn starts_from_the_defaults() {
        let state = GraphicsState::default();
        assert_eq!(state.sample_mask, u32::MAX);
        assert!(state.depth.DepthEnable.as_bool());
        assert_eq!(state.depth.DepthFunc.0, 2);
        assert_eq!(state.rasterizer.CullMode.0, 3);
        assert!(state.rasterizer.DepthClipEnable.as_bool());
        assert_eq!(state.blend.RenderTarget[7].RenderTargetWriteMask, 0xF);
        assert_eq!(state.samples, (1, 0));
        assert!(!state.screen_pass());
    }

    /// Parts set their fields: a depth-stencil part turns depth bounds off,
    /// its depth-bounds form sets them, a layout's names are owned and its
    /// formats the PC's.
    #[test]
    fn reads_parts() {
        let mut state = GraphicsState::default();
        let mut desc1 = state.depth;
        desc1.DepthBoundsTestEnable = BOOL(1);
        desc1.DepthEnable = BOOL(0);
        let bounds = part_of(part::DEPTH_STENCIL_BOUNDS, desc1, false);
        unsafe { state.read(part::DEPTH_STENCIL_BOUNDS, bounds.as_ptr().cast()) };
        assert!(state.depth_bounds());
        let plain = D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: BOOL(1),
            ..Default::default()
        };
        let depth = part_of(part::DEPTH_STENCIL, plain, false);
        unsafe { state.read(part::DEPTH_STENCIL, depth.as_ptr().cast()) };
        assert!(!state.depth_bounds());
        assert!(state.depth.DepthEnable.as_bool());
        let name = c"TEXCOORD";
        let elements = [D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: 2,
            Format: DXGI_FORMAT(118),
            InputSlot: 3,
            AlignedByteOffset: u32::MAX,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION(1),
            InstanceDataStepRate: 1,
        }];
        let layout = part_of(part::INPUT_LAYOUT, (elements.as_ptr(), 1_u32), true);
        unsafe { state.read(part::INPUT_LAYOUT, layout.as_ptr().cast()) };
        assert_eq!(
            state.inputs,
            [InputElement {
                name: c"TEXCOORD".to_owned(),
                index: 2,
                format: 45,
                slot: 3,
                offset: u32::MAX,
                class: 1,
                step_rate: 1,
            }]
        );
        assert!(state.inputs[0].per_instance());
        let samples = part_of(part::SAMPLES, (4_u32, 1_u32), false);
        unsafe { state.read(part::SAMPLES, samples.as_ptr().cast()) };
        assert_eq!(state.samples, (4, 1));
        let topology = part_of(part::TOPOLOGY, 19_u32, false);
        unsafe { state.read(part::TOPOLOGY, topology.as_ptr().cast()) };
        assert_eq!(state.topology, 19);
        let format = part_of(part::DEPTH_FORMAT, 120_u32, false);
        unsafe { state.read(part::DEPTH_FORMAT, format.as_ptr().cast()) };
        assert_eq!(state.depth_format, 47);
        let unknown = part_of(99, 7_u32, false);
        let before = state.clone();
        unsafe { state.read(99, unknown.as_ptr().cast()) };
        assert_eq!(state, before);
    }

    /// A pass over the screen: no input, no depth test or stencil, a
    /// target, triangles; rectangle lists do not count.
    #[test]
    fn finds_screen_passes() {
        let screen = GraphicsState {
            target_count: 1,
            topology: 3,
            depth_format: 40,
            ..GraphicsState::default()
        };
        assert!(!screen.screen_pass());
        let mut untested = screen.clone();
        untested.depth.DepthEnable = BOOL(0);
        assert!(untested.screen_pass());
        untested.depth.StencilEnable = BOOL(1);
        assert!(!untested.screen_pass());
        let no_depth = GraphicsState {
            depth_format: 0,
            ..screen.clone()
        };
        assert!(no_depth.screen_pass());
        let rectangles = GraphicsState {
            topology: 19,
            ..no_depth.clone()
        };
        assert!(!rectangles.screen_pass());
        let untargeted = GraphicsState {
            target_count: 0,
            ..no_depth.clone()
        };
        assert!(!untargeted.screen_pass());
        let fed = GraphicsState {
            inputs: vec![InputElement {
                name: c"POSITION".to_owned(),
                index: 0,
                format: 6,
                slot: 0,
                offset: 0,
                class: 0,
                step_rate: 0,
            }],
            ..no_depth
        };
        assert!(!fed.screen_pass());
    }

    /// Equal states give equal canonical bytes; a target format, a name or
    /// the depth bounds test changes them.
    #[test]
    fn canonical_bytes() {
        let first = GraphicsState {
            target_count: 1,
            targets: [28, 0, 0, 0, 0, 0, 0, 0],
            inputs: vec![InputElement {
                name: c"POSITION".to_owned(),
                index: 0,
                format: 6,
                slot: 0,
                offset: 0,
                class: 0,
                step_rate: 0,
            }],
            ..GraphicsState::default()
        };
        let bytes = |state: &GraphicsState| {
            let mut out = Vec::new();
            state.canonical(&mut out);
            out
        };
        assert_eq!(bytes(&first), bytes(&first.clone()));
        let mut second = first.clone();
        second.targets[0] = 10;
        assert_ne!(bytes(&first), bytes(&second));
        let mut third = first.clone();
        third.inputs[0].name = c"POSITIOM".to_owned();
        assert_ne!(bytes(&first), bytes(&third));
        let mut fourth = first.clone();
        fourth.depth.DepthBoundsTestEnable = BOOL(1);
        assert_ne!(bytes(&first), bytes(&fourth));
    }

    /// Canonical bytes read back into the state that wrote them, names of
    /// odd lengths and negative and fractional depth bias included; bytes cut
    /// short, with a word over, not whole words or with a write mask past a
    /// byte do not read.
    #[test]
    fn canonical_bytes_read_back() {
        let mut state = GraphicsState {
            target_count: 2,
            targets: [28, 10, 0, 0, 0, 0, 0, 0],
            depth_format: 40,
            samples: (4, 1),
            strip_cut: 1,
            topology: 19,
            sample_mask: 0x0F,
            inputs: vec![
                InputElement {
                    name: c"COLOR".to_owned(),
                    index: 1,
                    format: 28,
                    slot: 2,
                    offset: u32::MAX,
                    class: 1,
                    step_rate: 3,
                },
                InputElement {
                    name: c"TEXCOORD".to_owned(),
                    index: 0,
                    format: 16,
                    slot: 0,
                    offset: 12,
                    class: 0,
                    step_rate: 0,
                },
            ],
            ..GraphicsState::default()
        };
        state.blend.IndependentBlendEnable = BOOL(1);
        state.blend.RenderTarget[1].BlendEnable = BOOL(1);
        state.blend.RenderTarget[1].RenderTargetWriteMask = 0x7;
        state.rasterizer.DepthBias = -3;
        state.rasterizer.SlopeScaledDepthBias = 1.5;
        state.depth.StencilEnable = BOOL(1);
        state.depth.StencilReadMask = 0x3C;
        state.depth.DepthBoundsTestEnable = BOOL(1);
        let mut bytes = Vec::new();
        state.canonical(&mut bytes);
        assert_eq!(GraphicsState::from_canonical(&bytes), Some(state));
        assert_eq!(
            GraphicsState::from_canonical(&bytes[..bytes.len() - 4]),
            None
        );
        assert_eq!(
            GraphicsState::from_canonical(&bytes[..bytes.len() - 1]),
            None
        );
        let mut over = bytes.clone();
        over.extend([0; 4]);
        assert_eq!(GraphicsState::from_canonical(&over), None);
        let mut wide = bytes;
        wide[11 * 4..12 * 4].copy_from_slice(&0x1FF_u32.to_le_bytes());
        assert_eq!(GraphicsState::from_canonical(&wide), None);
    }
}
