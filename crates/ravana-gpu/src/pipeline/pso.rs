//! PC pipelines: a compute program under the compute root signature, or a
//! vertex or mesh program with a pixel program and the fixed-function
//! state, as a pipeline state stream under the graphics root signature.
//! The console's formats become the PC's here, and state the PC refuses
//! but the console ignores is set aside.

use std::fmt::Write as _;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::time::Instant;

use ravana_shader::dxil::container::Kind;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_DEPTH_STENCIL_DESC1,
    D3D12_FEATURE_D3D12_OPTIONS13, D3D12_FEATURE_DATA_D3D12_OPTIONS13,
    D3D12_FEATURE_DATA_FORMAT_SUPPORT, D3D12_FEATURE_FORMAT_SUPPORT,
    D3D12_FORMAT_SUPPORT1_RENDER_TARGET, D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA, D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
    D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC, D3D12_PIPELINE_STATE_STREAM_DESC,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RASTERIZER_DESC, D3D12_RT_FORMAT_ARRAY, D3D12_SHADER_BYTECODE, ID3D12Device,
    ID3D12Device2, ID3D12PipelineState,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::BOOL;
use windows::core::{Interface, PCSTR};

use crate::pipeline::root::{self, Roots};
use crate::pipeline::state::{GraphicsState, Topology};
use crate::pipeline::stored;
use crate::pipeline::why::Why;

/// The console's 16-bit depth formats with stencil, which the PC makes
/// 24-bit.
const DEPTH16: [u32; 3] = [118, 119, 120];

/// Formats a render target may need a stand-in for, and the stand-in:
/// B5G5R5A1 and B4G4R4A4 as RGBA8, R9G9B9E5 as RGBA16 float.
const STAND_INS: [(u32, u32); 3] = [(86, 28), (115, 28), (67, 10)];

/// The integer formats, which never blend.
const INTEGER_FORMATS: [u32; 21] = [
    3, 4, 7, 8, 12, 14, 17, 18, 25, 30, 32, 36, 38, 42, 43, 50, 52, 57, 59, 62, 64,
];

/// The PC's blend factors that take the blend factor's alpha in colour
/// slots, which need support of their own.
const ALPHA_FACTORS: [i32; 2] = [20, 21];

/// The PC format of console format `format`: the 16-bit depth formats
/// with stencil become 24-bit ones; the rest are the PC's own.
pub(crate) const fn pc_format(format: u32) -> u32 {
    match format {
        118 => 45,
        119 => 46,
        120 => 47,
        other => other,
    }
}

/// The PC format a render target of console format `format` is drawn in:
/// the PC format, or a stand-in where the PC cannot render to it.
pub(crate) fn target_format(format: u32) -> u32 {
    static REFUSED: OnceLock<[bool; 3]> = OnceLock::new();
    let refused = REFUSED.get_or_init(|| STAND_INS.map(|(format, _)| !renders_to(format)));
    STAND_INS
        .iter()
        .zip(refused)
        .find(|((from, _), refused)| *from == format && **refused)
        .map_or(pc_format(format), |((_, to), _)| *to)
}

/// Whether the PC's device renders to `format`.
fn renders_to(format: u32) -> bool {
    let Some(host) = crate::host::host() else {
        return true;
    };
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT(format.cast_signed()),
        ..Default::default()
    };
    let asked = unsafe {
        host.device().CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            u32::try_from(size_of_val(&support)).unwrap_or(0),
        )
    };
    asked.is_ok() && support.Support1.0 & D3D12_FORMAT_SUPPORT1_RENDER_TARGET.0 != 0
}

/// Whether the device blends with the blend factor's alpha in colour
/// slots.
fn alpha_factors_supported(device: &ID3D12Device) -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS13::default();
        let asked = unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS13,
                (&raw mut options).cast(),
                u32::try_from(size_of_val(&options)).unwrap_or(0),
            )
        };
        asked.is_ok() && options.AlphaBlendFactorSupported.as_bool()
    })
}

/// The bytecode description of `code`.
const fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    }
}

/// The compute pipeline of the PC program `cs`.
///
/// # Errors
///
/// Returns the PC's refusal.
pub(crate) fn compute(
    device: &ID3D12Device,
    roots: &Roots,
    cs: &[u8],
) -> Result<ID3D12PipelineState, Why> {
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(roots.compute.clone())),
        CS: bytecode(cs),
        ..Default::default()
    };
    let name = stored::name(&[b"compute", &root::COMPUTE_FLAGS.to_le_bytes(), cs]);
    let pipeline = stored::load_compute(&name, &desc).map_or_else(
        || {
            let started = Instant::now();
            let made: windows::core::Result<ID3D12PipelineState> =
                unsafe { device.CreateComputePipelineState(&raw const desc) };
            if let Ok(made) = &made {
                stored::keep(&name, made, started.elapsed());
            }
            made
        },
        Ok,
    );
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    pipeline.map_err(|error| Why::Host(error.message()))
}

/// The fixed-function state as the PC takes it.
#[derive(Debug, Clone)]
pub(crate) struct HostState {
    /// Blending, off where the PC cannot blend.
    pub(crate) blend: D3D12_BLEND_DESC,
    /// The samples written.
    pub(crate) sample_mask: u32,
    /// Rasterization, the depth bias in the PC depth format's units.
    pub(crate) rasterizer: D3D12_RASTERIZER_DESC,
    /// The depth, stencil and depth bounds tests, off without a depth
    /// target.
    pub(crate) depth: D3D12_DEPTH_STENCIL_DESC1,
    /// The input layout's elements, without their names.
    pub(crate) inputs: Vec<D3D12_INPUT_ELEMENT_DESC>,
    /// The strip cut value.
    pub(crate) strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    /// The primitive class.
    pub(crate) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    /// The render target formats.
    pub(crate) targets: D3D12_RT_FORMAT_ARRAY,
    /// The depth format.
    pub(crate) depth_format: DXGI_FORMAT,
    /// Samples per pixel.
    pub(crate) samples: DXGI_SAMPLE_DESC,
}

/// `state` as the PC takes it for a pipeline whose first stage is of
/// `kind`; blending with the blend factor's alpha only with
/// `alpha_factors`.
///
/// # Errors
///
/// Returns what the PC cannot express.
pub(crate) fn host_state(
    state: &GraphicsState,
    kind: Kind,
    alpha_factors: bool,
) -> Result<HostState, Why> {
    let topology = match (kind, state.topology) {
        (Kind::Mesh, _) | (_, Topology::Triangle | Topology::Rectangle) => {
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE
        }
        (_, Topology::Line) => D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE,
        (_, Topology::Point) => D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT,
        (_, Topology::Quad) => return Err(Why::State("quad lists")),
        (_, Topology::Patch) => return Err(Why::State("patches")),
        (_, Topology::Undefined | Topology::Other(_)) => {
            return Err(Why::State("a primitive class it knows"));
        }
    };
    let count = usize::try_from(state.target_count.min(8)).unwrap_or(8);
    let mut targets = D3D12_RT_FORMAT_ARRAY {
        RTFormats: [DXGI_FORMAT(0); 8],
        NumRenderTargets: u32::try_from(count).unwrap_or(8),
    };
    let mut blend = state.blend;
    let independent = blend.IndependentBlendEnable.as_bool();
    let logic = state.blend.RenderTarget[0].LogicOpEnable.as_bool();
    for index in 0..8 {
        let format = if index < count {
            state.targets[index]
        } else {
            0
        };
        targets.RTFormats[index] = DXGI_FORMAT(target_format(format).cast_signed());
        let source = if independent { index } else { 0 };
        let mut target = state.blend.RenderTarget[source];
        if format == 0 || INTEGER_FORMATS.contains(&format) {
            target.BlendEnable = BOOL(0);
        }
        if target.BlendEnable.as_bool()
            && !alpha_factors
            && (ALPHA_FACTORS.contains(&target.SrcBlend.0)
                || ALPHA_FACTORS.contains(&target.DestBlend.0))
        {
            return Err(Why::State("blending with the blend factor's alpha"));
        }
        blend.RenderTarget[index] = target;
    }
    blend.IndependentBlendEnable = BOOL(i32::from(!logic));
    let mut rasterizer = state.rasterizer;
    if DEPTH16.contains(&state.depth_format) {
        rasterizer.DepthBias = rasterizer.DepthBias.saturating_mul(256);
    }
    let mut depth = state.depth;
    if state.depth_format == 0 {
        depth.DepthEnable = BOOL(0);
        depth.StencilEnable = BOOL(0);
        depth.DepthBoundsTestEnable = BOOL(0);
    }
    let inputs = if kind == Kind::Mesh {
        Vec::new()
    } else {
        state
            .inputs
            .iter()
            .map(|input| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(input.name.as_ptr().cast()),
                SemanticIndex: input.index,
                Format: DXGI_FORMAT(pc_format(input.format).cast_signed()),
                InputSlot: input.slot,
                AlignedByteOffset: input.offset,
                InputSlotClass: if input.per_instance {
                    D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA
                } else {
                    D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA
                },
                InstanceDataStepRate: input.step_rate,
            })
            .collect()
    };
    Ok(HostState {
        blend,
        sample_mask: state.sample_mask,
        rasterizer,
        depth,
        inputs,
        strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(state.strip_cut.cast_signed()),
        topology,
        targets,
        depth_format: DXGI_FORMAT(pc_format(state.depth_format).cast_signed()),
        samples: DXGI_SAMPLE_DESC {
            Count: state.samples.0.max(1),
            Quality: state.samples.1,
        },
    })
}

/// A pipeline state stream being written: each part a type, then its
/// value at the value's alignment, the part padded to eight bytes.
#[derive(Debug, Default)]
struct Stream {
    /// The parts, in words so the stream starts eight-byte aligned.
    words: Vec<u64>,
    /// Bytes written.
    len: usize,
}

impl Stream {
    /// Appends part `kind` holding `value`.
    fn push<T: Copy>(&mut self, kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, value: T) {
        let start = self.len.next_multiple_of(8);
        let at = (start + 4).next_multiple_of(align_of::<T>().max(4));
        let end = (at + size_of::<T>()).next_multiple_of(8);
        self.words.resize(end / 8, 0);
        let bytes = self.words.as_mut_ptr().cast::<u8>();
        let kind_at = unsafe { bytes.add(start) };
        unsafe { kind_at.cast::<i32>().write_unaligned(kind.0) };
        let value_at = unsafe { bytes.add(at) };
        unsafe { value_at.cast::<T>().write_unaligned(value) };
        self.len = end;
    }

    /// The stream's description; valid while the stream lives.
    fn desc(&mut self) -> D3D12_PIPELINE_STATE_STREAM_DESC {
        D3D12_PIPELINE_STATE_STREAM_DESC {
            SizeInBytes: self.len,
            pPipelineStateSubobjectStream: self.words.as_mut_ptr().cast(),
        }
    }
}

/// The PC programs of a graphics pipeline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Programs<'a> {
    /// The vertex or mesh program.
    pub(crate) main: &'a [u8],
    /// Which of the two it is.
    pub(crate) kind: Kind,
    /// The geometry program completing rectangle lists.
    pub(crate) geometry: Option<&'a [u8]>,
    /// The pixel program.
    pub(crate) pixel: Option<&'a [u8]>,
}

/// The graphics pipeline of `programs` with `state`; rectangle lists only
/// with a geometry program completing them.
///
/// # Errors
///
/// Returns what the PC cannot express, or its refusal.
pub(crate) fn graphics(
    device: &ID3D12Device,
    roots: &Roots,
    programs: Programs<'_>,
    state: &GraphicsState,
) -> Result<ID3D12PipelineState, Why> {
    let Programs {
        main,
        kind,
        geometry,
        pixel,
    } = programs;
    if state.topology == Topology::Rectangle && kind != Kind::Mesh && geometry.is_none() {
        return Err(Why::State(
            "rectangle lists unless a geometry program completes them",
        ));
    }
    let host = host_state(state, kind, alpha_factors_supported(device))?;
    let device: ID3D12Device2 = device.cast().map_err(|error| Why::Host(error.message()))?;
    let mut stream = Stream::default();
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
        roots.graphics.as_raw().cast_const(),
    );
    let main_type = if kind == Kind::Mesh {
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS
    } else {
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS
    };
    stream.push(main_type, bytecode(main));
    if let Some(geometry) = geometry {
        stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, bytecode(geometry));
    }
    if let Some(pixel) = pixel {
        stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, bytecode(pixel));
    }
    stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host.blend);
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK,
        host.sample_mask,
    );
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
        host.rasterizer,
    );
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1,
        host.depth,
    );
    if kind != Kind::Mesh {
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT,
            D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: host.inputs.as_ptr(),
                NumElements: u32::try_from(host.inputs.len()).unwrap_or(0),
            },
        );
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE,
            host.strip_cut,
        );
    }
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
        host.topology,
    );
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
        host.targets,
    );
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
        host.depth_format,
    );
    stream.push(
        D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
        host.samples,
    );
    let desc = stream.desc();
    let state = identity(&host);
    let name = stored::name(&[
        if kind == Kind::Mesh {
            b"mesh"
        } else {
            b"vertex"
        },
        &root::GRAPHICS_FLAGS.to_le_bytes(),
        main,
        geometry.unwrap_or_default(),
        pixel.unwrap_or_default(),
        state.as_bytes(),
    ]);
    if let Some(loaded) = stored::load_graphics(&name, &desc) {
        return Ok(loaded);
    }
    let started = Instant::now();
    let pipeline: windows::core::Result<ID3D12PipelineState> =
        unsafe { device.CreatePipelineState(&raw const desc) };
    if let Ok(made) = &pipeline {
        stored::keep(&name, made, started.elapsed());
    }
    pipeline.map_err(|error| Why::Host(error.message()))
}

/// Everything `host` sets, as text that names it the same in every run:
/// the input elements' names by their text, not where they lie.
fn identity(host: &HostState) -> String {
    let mut text = format!(
        "{:?} {} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        host.blend,
        host.sample_mask,
        host.rasterizer,
        host.depth,
        host.strip_cut,
        host.topology,
        host.targets,
        host.depth_format,
        host.samples
    );
    for input in &host.inputs {
        let name = unsafe { input.SemanticName.to_string() }.unwrap_or_default();
        let _ = write!(
            text,
            " {name} {} {:?} {} {} {:?} {}",
            input.SemanticIndex,
            input.Format,
            input.InputSlot,
            input.AlignedByteOffset,
            input.InputSlotClass,
            input.InstanceDataStepRate
        );
    }
    text
}

#[cfg(test)]
pub(crate) mod tests {
    use ravana_shader::dxil::container::Kind;
    use windows::Win32::Graphics::Direct3D12::D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;

    use ravana_shader::native::{Program, Stage, StageIo, Vertex};
    use ravana_shader::signature::{Signature, SignatureElement, Signatures};
    use ravana_shader::translate::translate;

    use super::{Programs, graphics, host_state, pc_format, target_format};
    use crate::pipeline::root::Roots;
    use crate::pipeline::state::tests::{metadata, packet};
    use crate::pipeline::state::{Topology, from_registers};
    use crate::pipeline::why::Why;

    /// An output or input element `name` of `system_value` at register 0.
    fn element(name: &str, system_value: u32) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: 0,
            system_value,
            component: 3,
            register: Some(0),
            mask: 0xF,
            used: 0xF,
            precision: 0,
        }
    }

    /// A program of `stage` and `io` running `words`.
    fn program(stage: Stage, io: StageIo, words: &[u32]) -> Program {
        Program {
            stage,
            wave64: false,
            vgprs: 4,
            sgprs: 4,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io,
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        }
    }

    /// A vertex program writing its position and a pixel program writing
    /// render target 0, both translated from console code.
    pub(crate) fn translated_pair() -> (Vec<u8>, Vec<u8>) {
        let vertex = program(
            Stage::Vs,
            StageIo::Vertex(Vertex {
                inputs: Vec::new(),
                outputs: Vec::new(),
                user_sgprs: 0,
                fetch: false,
                vgpr_components: 0,
                clip_control: 0,
            }),
            &[0xF800_08CF, 0, 0xBF81_0000],
        );
        let pixel = program(
            Stage::Ps,
            StageIo::Pixel {
                inputs: Vec::new(),
                input_address: 0,
                shader_control: 0,
                patches: Vec::new(),
            },
            &[0xF800_180F, 0, 0xBF81_0000],
        );
        let outputs = |element: SignatureElement| Signatures {
            output: Signature {
                elements: vec![element],
            },
            ..Signatures::default()
        };
        let vertex = translate(&vertex, &outputs(element("SV_Position", 1))).unwrap();
        let pixel = translate(&pixel, &outputs(element("SV_Target", 64))).unwrap();
        (vertex.container, pixel.container)
    }

    /// The PC builds a vertex and pixel pipeline under the shared graphics
    /// root signature with a decoded register image: blending, depth and
    /// stencil, an input layout the vertex program does not read, and a
    /// 16-bit depth target made 24-bit. Skipped without a Direct3D 12
    /// device.
    #[test]
    fn builds_graphics_pipelines() {
        let (vertex, pixel) = translated_pair();
        let Some(host) = crate::host::card() else {
            return;
        };
        let roots = Roots::new(host.device()).unwrap();
        let blend = 1 << 30 | 4 | 5 << 8;
        let control = 1 | 2 | 4 | 3 << 4 | 7 << 8;
        let image = packet(&[
            (0x2c, 2),
            (0x44, control),
            (0x48, 3 << 4),
            (0x58, 0xF),
            (0x5c, blend),
        ]);
        let mut state = from_registers(&image, &metadata()).unwrap();
        state.depth_format = 118;
        let programs = Programs {
            main: &vertex,
            kind: Kind::Vertex,
            geometry: None,
            pixel: Some(&pixel),
        };
        let made = graphics(host.device(), &roots, programs, &state);
        assert!(made.is_ok(), "{made:?}");
        let depthless = graphics(
            host.device(),
            &roots,
            Programs {
                pixel: None,
                ..programs
            },
            &crate::pipeline::state::GraphicsState {
                depth_format: 0,
                ..state.clone()
            },
        );
        assert!(depthless.is_ok(), "{depthless:?}");
        let rectangles = crate::pipeline::state::GraphicsState {
            topology: Topology::Rectangle,
            ..state
        };
        assert_eq!(
            graphics(host.device(), &roots, programs, &rectangles).err(),
            Some(Why::State(
                "rectangle lists unless a geometry program completes them"
            ))
        );
    }

    /// Integer targets and targets without a format do not blend, 16-bit
    /// depth biases scale to 24 bits, and rectangle lists draw triangles.
    #[test]
    fn host_state_fixes() {
        let blend = 1 << 30 | 4 | 5 << 8;
        let image = packet(&[
            (0x2c, 1 << 11),
            (0x40, 2.0_f32.to_bits()),
            (0x5c, blend),
            (0x60, blend),
        ]);
        let mut state = from_registers(&image, &metadata()).unwrap();
        state.targets[0] = 30;
        state.target_count = 2;
        state.targets[1] = 28;
        state.depth_format = 118;
        let host = host_state(&state, Kind::Vertex, true).unwrap();
        assert!(!host.blend.RenderTarget[0].BlendEnable.as_bool());
        assert!(host.blend.RenderTarget[1].BlendEnable.as_bool());
        assert!(!host.blend.RenderTarget[2].BlendEnable.as_bool());
        assert_eq!(host.rasterizer.DepthBias, 512);
        assert_eq!(host.depth_format.0, 45);
        assert_eq!(host.topology, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE);
        assert_eq!(host.inputs.len(), 2);
        assert_eq!(host.targets.NumRenderTargets, 2);
        let mesh = host_state(&state, Kind::Mesh, true).unwrap();
        assert_eq!(mesh.inputs.len(), 0);
        state.topology = Topology::Rectangle;
        assert_eq!(
            host_state(&state, Kind::Vertex, true).unwrap().topology,
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE
        );
        assert_eq!((pc_format(119), pc_format(28)), (46, 28));
        assert_eq!(target_format(28), 28);
    }
}
