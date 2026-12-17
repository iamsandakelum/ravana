//! Graphics pipelines of DXIL programs: a vertex or mesh program and a pixel
//! program drawing to one render target, of 8-bit channels unless one of
//! another format is asked for. Making one is how the driver checks the
//! programs and the values passing between them.

use std::ffi::CString;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_BLEND_ONE, D3D12_BLEND_OP_ADD, D3D12_BLEND_ZERO,
    D3D12_COLOR_WRITE_ENABLE_ALL, D3D12_COMPARISON_FUNC_ALWAYS, D3D12_CULL_MODE_NONE,
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK_ZERO,
    D3D12_FILL_MODE_SOLID, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC,
    D3D12_LOGIC_OP_NOOP, D3D12_PIPELINE_STATE_STREAM_DESC, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT, D3D12_ROOT_SIGNATURE_FLAG_NONE,
    D3D12_ROOT_SIGNATURE_FLAGS, D3D12_RT_FORMAT_ARRAY, D3D12_SHADER_BYTECODE,
    D3D12_STENCIL_OP_KEEP, ID3D12Device2, ID3D12PipelineState, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_SINT,
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32_SINT,
    DXGI_FORMAT_R32G32_UINT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32G32B32_SINT,
    DXGI_FORMAT_R32G32B32_UINT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_SINT,
    DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, PCSTR};

use crate::compute::{RootParameter, StaticSampler, serialize_root_signature};
use crate::error::check;
use crate::{D3dError, D3dResult, Gpu, TexelFormat};

/// The format of the render target the pipelines draw to.
const TARGET: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

/// The type of a vertex input's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// 32-bit floats.
    Float,
    /// Unsigned 32-bit integers.
    Unsigned,
    /// Signed 32-bit integers.
    Signed,
}

/// A value the input assembler gives a vertex program, from a vertex
/// buffer slot of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VertexInput {
    /// The semantic name.
    pub name: String,
    /// The semantic index.
    pub index: u32,
    /// The type of its values.
    pub kind: InputKind,
    /// How many values, one to four.
    pub columns: u8,
}

/// A graphics pipeline and its root signature.
#[derive(Debug)]
pub struct GraphicsProgram {
    /// The root signature.
    root_signature: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
    /// How long the runtime and the driver took to create the pipeline.
    created_in: Duration,
}

/// One part of a pipeline state stream, aligned as the runtime reads it.
#[repr(C, align(8))]
struct Subobject<T> {
    /// What the part is.
    kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE,
    /// Its value.
    value: T,
}

/// The pipeline state stream of a mesh pipeline.
#[repr(C)]
struct MeshStream {
    /// The root signature.
    root_signature: Subobject<ManuallyDrop<Option<ID3D12RootSignature>>>,
    /// The mesh program.
    mesh: Subobject<D3D12_SHADER_BYTECODE>,
    /// The pixel program.
    pixel: Subobject<D3D12_SHADER_BYTECODE>,
    /// The blending.
    blend: Subobject<D3D12_BLEND_DESC>,
    /// The samples written.
    sample_mask: Subobject<u32>,
    /// The rasteriser.
    rasterizer: Subobject<D3D12_RASTERIZER_DESC>,
    /// The depth and stencil tests.
    depth: Subobject<D3D12_DEPTH_STENCIL_DESC>,
    /// The render target formats.
    targets: Subobject<D3D12_RT_FORMAT_ARRAY>,
    /// The samples per pixel.
    samples: Subobject<DXGI_SAMPLE_DESC>,
}

/// The format of a vertex input of `columns` values of `kind`.
fn format(kind: InputKind, columns: u8) -> DXGI_FORMAT {
    let formats = match kind {
        InputKind::Float => [
            DXGI_FORMAT_R32_FLOAT,
            DXGI_FORMAT_R32G32_FLOAT,
            DXGI_FORMAT_R32G32B32_FLOAT,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
        ],
        InputKind::Unsigned => [
            DXGI_FORMAT_R32_UINT,
            DXGI_FORMAT_R32G32_UINT,
            DXGI_FORMAT_R32G32B32_UINT,
            DXGI_FORMAT_R32G32B32A32_UINT,
        ],
        InputKind::Signed => [
            DXGI_FORMAT_R32_SINT,
            DXGI_FORMAT_R32G32_SINT,
            DXGI_FORMAT_R32G32B32_SINT,
            DXGI_FORMAT_R32G32B32A32_SINT,
        ],
    };
    formats
        .get(usize::from(columns.clamp(1, 4)) - 1)
        .copied()
        .unwrap_or(DXGI_FORMAT_UNKNOWN)
}

/// The render target formats: `target` alone.
fn targets(target: DXGI_FORMAT) -> [DXGI_FORMAT; 8] {
    std::array::from_fn(|index| {
        if index == 0 {
            target
        } else {
            DXGI_FORMAT_UNKNOWN
        }
    })
}

/// The bytecode description of `code`, none when it is empty.
const fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: if code.is_empty() {
            std::ptr::null()
        } else {
            code.as_ptr().cast()
        },
        BytecodeLength: code.len(),
    }
}

/// Blending that writes the program's colour unchanged.
fn blend() -> D3D12_BLEND_DESC {
    let mut desc = D3D12_BLEND_DESC::default();
    let target = D3D12_RENDER_TARGET_BLEND_DESC {
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_ZERO,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_ZERO,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: u8::try_from(D3D12_COLOR_WRITE_ENABLE_ALL.0).unwrap_or(0xF),
        ..Default::default()
    };
    desc.RenderTarget.fill(target);
    desc
}

/// A rasteriser filling every triangle, clipping at the depth range.
fn rasterizer() -> D3D12_RASTERIZER_DESC {
    D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE_SOLID,
        CullMode: D3D12_CULL_MODE_NONE,
        DepthClipEnable: true.into(),
        ..Default::default()
    }
}

/// Depth and stencil tests switched off.
fn depth() -> D3D12_DEPTH_STENCIL_DESC {
    let face = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    D3D12_DEPTH_STENCIL_DESC {
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
        DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        FrontFace: face,
        BackFace: face,
        ..Default::default()
    }
}

/// The root signature of `parameters` and the static `samplers`, with
/// `flags` besides.
///
/// # Errors
///
/// Returns an error when the runtime refuses it.
fn root_signature(
    gpu: &Gpu,
    (parameters, samplers): (&[RootParameter], &[StaticSampler]),
    heap_indexed: bool,
    flags: D3D12_ROOT_SIGNATURE_FLAGS,
) -> D3dResult<ID3D12RootSignature> {
    let blob = serialize_root_signature(parameters, samplers, heap_indexed, flags)?;
    check("CreateRootSignature", unsafe {
        gpu.device().CreateRootSignature(0, &blob)
    })
}

impl GraphicsProgram {
    /// Creates the pipeline of vertex program `vertex` and pixel program
    /// `pixel`, DXIL containers, under a root signature of `parameters`,
    /// the vertex program reading `inputs`; with `heap_indexed`, the
    /// programs may take resources from the descriptor heap by index.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn vertex(
        gpu: &Gpu,
        vertex: &[u8],
        pixel: &[u8],
        inputs: &[VertexInput],
        parameters: &[RootParameter],
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        Self::stages(
            gpu,
            [vertex, &[], pixel],
            inputs,
            (parameters, &[]),
            (heap_indexed, TARGET),
        )
    }

    /// Creates the pipeline of vertex program `vertex`, reading no inputs,
    /// and pixel program `pixel`, DXIL containers, drawing into a render
    /// target of `target`, under a root signature of `parameters`.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn vertex_into(
        gpu: &Gpu,
        [vertex, pixel]: [&[u8]; 2],
        parameters: &[RootParameter],
        target: TexelFormat,
    ) -> D3dResult<Self> {
        Self::stages(
            gpu,
            [vertex, &[], pixel],
            &[],
            (parameters, &[]),
            (false, target.dxgi()),
        )
    }

    /// As [`GraphicsProgram::vertex`], the root signature holding
    /// `samplers` as static samplers.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn vertex_sampled(
        gpu: &Gpu,
        [vertex, pixel]: [&[u8]; 2],
        inputs: &[VertexInput],
        parameters: &[RootParameter],
        samplers: &[StaticSampler],
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        Self::stages(
            gpu,
            [vertex, &[], pixel],
            inputs,
            (parameters, samplers),
            (heap_indexed, TARGET),
        )
    }

    /// Creates the pipeline of vertex program `vertex`, geometry program
    /// `geometry` and pixel program `pixel`, DXIL containers, as
    /// [`GraphicsProgram::vertex`] does.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn geometry(
        gpu: &Gpu,
        [vertex, geometry, pixel]: [&[u8]; 3],
        inputs: &[VertexInput],
        parameters: &[RootParameter],
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        Self::stages(
            gpu,
            [vertex, geometry, pixel],
            inputs,
            (parameters, &[]),
            (heap_indexed, TARGET),
        )
    }

    /// Creates the pipeline of the vertex, geometry and pixel programs
    /// `programs`, an empty geometry program standing for none, drawing
    /// into a render target of the format `target`.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    fn stages(
        gpu: &Gpu,
        [vertex, geometry, pixel]: [&[u8]; 3],
        inputs: &[VertexInput],
        bound: (&[RootParameter], &[StaticSampler]),
        (heap_indexed, target): (bool, DXGI_FORMAT),
    ) -> D3dResult<Self> {
        let root_signature = root_signature(
            gpu,
            bound,
            heap_indexed,
            D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
        )?;
        let names = inputs
            .iter()
            .map(|input| CString::new(input.name.as_str()))
            .collect::<Result<Vec<CString>, _>>()
            .map_err(|_| D3dError::Range("a vertex input's name"))?;
        let elements: Vec<D3D12_INPUT_ELEMENT_DESC> = inputs
            .iter()
            .zip(&names)
            .zip(0_u32..)
            .map(|((input, name), slot)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: input.index,
                Format: format(input.kind, input.columns),
                InputSlot: slot,
                AlignedByteOffset: 0,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            })
            .collect();
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root_signature.clone())),
            VS: bytecode(vertex),
            GS: bytecode(geometry),
            PS: bytecode(pixel),
            BlendState: blend(),
            SampleMask: u32::MAX,
            RasterizerState: rasterizer(),
            DepthStencilState: depth(),
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: elements.as_ptr(),
                NumElements: u32::try_from(elements.len())
                    .map_err(|_| D3dError::Range("vertex inputs"))?,
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            RTVFormats: targets(target),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let started = Instant::now();
        let pipeline = unsafe { gpu.device().CreateGraphicsPipelineState(&raw const desc) };
        let created_in = started.elapsed();
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        Ok(Self {
            root_signature,
            pipeline: check("CreateGraphicsPipelineState", pipeline)?,
            created_in,
        })
    }

    /// Creates the pipeline of mesh program `mesh` and pixel program
    /// `pixel`, DXIL containers, under a root signature of `parameters`;
    /// with `heap_indexed`, the programs may take resources from the
    /// descriptor heap by index.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn mesh(
        gpu: &Gpu,
        mesh: &[u8],
        pixel: &[u8],
        parameters: &[RootParameter],
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        Self::mesh_sampled(gpu, [mesh, pixel], (parameters, &[]), heap_indexed)
    }

    /// As [`GraphicsProgram::mesh`], the root signature holding `samplers`
    /// as static samplers besides `parameters`.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn mesh_sampled(
        gpu: &Gpu,
        [mesh, pixel]: [&[u8]; 2],
        bound: (&[RootParameter], &[StaticSampler]),
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        Self::mesh_stream(gpu, [mesh, pixel], bound, (heap_indexed, TARGET))
    }

    /// As [`GraphicsProgram::mesh`], its programs taking nothing from the
    /// heap and its pixel program drawing into a render target of
    /// `target`.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    pub fn mesh_into(
        gpu: &Gpu,
        [mesh, pixel]: [&[u8]; 2],
        parameters: &[RootParameter],
        target: TexelFormat,
    ) -> D3dResult<Self> {
        Self::mesh_stream(
            gpu,
            [mesh, pixel],
            (parameters, &[]),
            (false, target.dxgi()),
        )
    }

    /// The pipeline of mesh program `mesh` and pixel program `pixel`, DXIL
    /// containers, under a root signature of `bound`'s parameters and
    /// static samplers, the programs taking resources from the descriptor
    /// heap by index where `heap_indexed`, drawing into a render target of
    /// `target`.
    ///
    /// # Errors
    ///
    /// Returns an error when the runtime or driver refuses the pipeline.
    fn mesh_stream(
        gpu: &Gpu,
        [mesh, pixel]: [&[u8]; 2],
        bound: (&[RootParameter], &[StaticSampler]),
        (heap_indexed, target): (bool, DXGI_FORMAT),
    ) -> D3dResult<Self> {
        let root_signature =
            root_signature(gpu, bound, heap_indexed, D3D12_ROOT_SIGNATURE_FLAG_NONE)?;
        let device: ID3D12Device2 = check("ID3D12Device2", gpu.device().cast())?;
        let stream = MeshStream {
            root_signature: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
                value: ManuallyDrop::new(Some(root_signature.clone())),
            },
            mesh: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,
                value: bytecode(mesh),
            },
            pixel: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
                value: bytecode(pixel),
            },
            blend: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
                value: blend(),
            },
            sample_mask: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK,
                value: u32::MAX,
            },
            rasterizer: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
                value: rasterizer(),
            },
            depth: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
                value: depth(),
            },
            targets: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                value: D3D12_RT_FORMAT_ARRAY {
                    RTFormats: targets(target),
                    NumRenderTargets: 1,
                },
            },
            samples: Subobject {
                kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
                value: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
            },
        };
        let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
            SizeInBytes: size_of::<MeshStream>(),
            pPipelineStateSubobjectStream: (&raw const stream).cast_mut().cast(),
        };
        let started = Instant::now();
        let pipeline = unsafe { device.CreatePipelineState(&raw const desc) };
        let created_in = started.elapsed();
        drop(ManuallyDrop::into_inner(stream.root_signature.value));
        Ok(Self {
            root_signature,
            pipeline: check("CreatePipelineState", pipeline)?,
            created_in,
        })
    }

    /// How long the runtime and the driver took to create the pipeline,
    /// its programs compiled for the card among it.
    pub fn created_in(&self) -> Duration {
        self.created_in
    }

    /// The root signature.
    pub(crate) fn root_signature(&self) -> &ID3D12RootSignature {
        &self.root_signature
    }

    /// The pipeline.
    pub fn pipeline(&self) -> &ID3D12PipelineState {
        &self.pipeline
    }
}
