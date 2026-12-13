//! Compute programs, compiled from HLSL with an embedded root signature or
//! given as DXIL with a root signature of their parameters and static
//! samplers, and timestamp queries.

use std::ffi::CString;
use std::mem::ManuallyDrop;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_UNBOUNDED_DESCRIPTOR_TABLES, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile,
};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_COMPARISON_FUNC, D3D12_COMPUTE_PIPELINE_STATE_DESC,
    D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE, D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE,
    D3D12_DESCRIPTOR_RANGE_TYPE, D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_DESCRIPTOR_RANGE_TYPE_UAV, D3D12_DESCRIPTOR_RANGE1, D3D12_FILTER, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR_FLAG_NONE,
    D3D12_ROOT_DESCRIPTOR_TABLE1, D3D12_ROOT_DESCRIPTOR1,
    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_CBV,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER_TYPE_SRV,
    D3D12_ROOT_PARAMETER_TYPE_UAV, D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0,
    D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
    D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
    D3D12_ROOT_SIGNATURE_FLAGS, D3D12_SHADER_BYTECODE, D3D12_SHADER_VISIBILITY_ALL,
    D3D12_STATIC_BORDER_COLOR, D3D12_STATIC_SAMPLER_DESC, D3D12_TEXTURE_ADDRESS_MODE,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC, D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0,
    D3D12SerializeVersionedRootSignature, ID3D12PipelineState, ID3D12QueryHeap,
    ID3D12RootSignature,
};
use windows::core::PCSTR;

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu, MemoryKind};

/// A sampler a root signature holds at `s<register>` of space 0, by the
/// fields of a D3D12 static sampler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticSampler {
    /// Its register.
    pub register: u32,
    /// The D3D12 filter.
    pub filter: u32,
    /// The address modes across, down and in depth.
    pub address: [u32; 3],
    /// What is added to the level of detail.
    pub mip_lod_bias: f32,
    /// The anisotropy at most.
    pub max_anisotropy: u32,
    /// The comparison function.
    pub comparison: u32,
    /// The border colour.
    pub border: u32,
    /// The finest level of detail read.
    pub min_lod: f32,
    /// The coarsest level of detail read.
    pub max_lod: f32,
}

impl StaticSampler {
    /// The D3D12 description of the sampler, seen by every stage.
    fn desc(&self) -> D3D12_STATIC_SAMPLER_DESC {
        let code = |value: u32| i32::try_from(value).unwrap_or(0);
        let [u, v, w] = self
            .address
            .map(|mode| D3D12_TEXTURE_ADDRESS_MODE(code(mode)));
        D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER(code(self.filter)),
            AddressU: u,
            AddressV: v,
            AddressW: w,
            MipLODBias: self.mip_lod_bias,
            MaxAnisotropy: self.max_anisotropy,
            ComparisonFunc: D3D12_COMPARISON_FUNC(code(self.comparison)),
            BorderColor: D3D12_STATIC_BORDER_COLOR(code(self.border)),
            MinLOD: self.min_lod,
            MaxLOD: self.max_lod,
            ShaderRegister: self.register,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        }
    }
}

/// A compute pipeline and the root signature embedded in its source.
#[derive(Debug)]
pub struct ComputeProgram {
    /// Root signature taken from the compiled code.
    root_signature: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
    /// How long the runtime and the driver took to create the pipeline.
    created_in: Duration,
}

impl ComputeProgram {
    /// Compiles `source` (entry point `main`, with a `[RootSignature]`
    /// attribute) for `cs_5_1` and creates its pipeline.
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Compile`] with the compiler's messages, or an API
    /// error when the root signature or pipeline is refused.
    pub fn compile(gpu: &Gpu, source: &str) -> D3dResult<Self> {
        let code = compile_hlsl(source, "main", "cs_5_1")?;
        let root_signature: ID3D12RootSignature = check("CreateRootSignature", unsafe {
            gpu.device().CreateRootSignature(0, &code)
        })?;
        Self::create(gpu, root_signature, &code)
    }

    /// Creates the pipeline of `code`, a DXIL container, under a root
    /// signature of `parameters`; with `heap_indexed`, the program may take
    /// resources and samplers from the descriptor heaps by index.
    ///
    /// # Errors
    ///
    /// Returns [`D3dError::Compile`] with the serializer's messages, or an
    /// API error when the root signature or pipeline is refused.
    pub fn from_dxil(
        gpu: &Gpu,
        code: &[u8],
        parameters: &[RootParameter],
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        Self::from_dxil_sampled(gpu, code, parameters, &[], heap_indexed)
    }

    /// As [`ComputeProgram::from_dxil`], the root signature holding
    /// `samplers` as static samplers.
    ///
    /// # Errors
    ///
    /// As [`ComputeProgram::from_dxil`].
    pub fn from_dxil_sampled(
        gpu: &Gpu,
        code: &[u8],
        parameters: &[RootParameter],
        samplers: &[StaticSampler],
        heap_indexed: bool,
    ) -> D3dResult<Self> {
        let blob = serialize_root_signature(
            parameters,
            samplers,
            heap_indexed,
            D3D12_ROOT_SIGNATURE_FLAG_NONE,
        )?;
        let root_signature: ID3D12RootSignature = check("CreateRootSignature", unsafe {
            gpu.device().CreateRootSignature(0, &blob)
        })?;
        Self::create(gpu, root_signature, code)
    }

    /// Creates the pipeline of `code` under `root_signature`.
    ///
    /// # Errors
    ///
    /// Returns an API error when the pipeline is refused.
    fn create(gpu: &Gpu, root_signature: ID3D12RootSignature, code: &[u8]) -> D3dResult<Self> {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root_signature.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let started = Instant::now();
        let pipeline = unsafe { gpu.device().CreateComputePipelineState(&raw const desc) };
        let created_in = started.elapsed();
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        let pipeline = check("CreateComputePipelineState", pipeline)?;
        Ok(Self {
            root_signature,
            pipeline,
            created_in,
        })
    }

    /// How long the runtime and the driver took to create the pipeline,
    /// the program compiled for the card among it.
    pub fn created_in(&self) -> Duration {
        self.created_in
    }

    /// The root signature.
    pub(crate) fn root_signature(&self) -> &ID3D12RootSignature {
        &self.root_signature
    }

    /// The pipeline.
    pub(crate) fn pipeline(&self) -> &ID3D12PipelineState {
        &self.pipeline
    }
}

/// A root parameter of a program given as DXIL, in register space 0 unless
/// it names another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootParameter {
    /// `count` 32-bit constants at `b<register>`.
    Constants {
        /// The register.
        register: u32,
        /// How many constants.
        count: u32,
    },
    /// A constant buffer at `b<register>`.
    Cbv(u32),
    /// A buffer to read at `t<register>`.
    Srv(u32),
    /// A buffer to read and write at `u<register>`.
    Uav(u32),
    /// A root view of `kind` at `register` of register space `space`.
    View {
        /// What the program does with it.
        kind: RootView,
        /// The register.
        register: u32,
        /// The register space.
        space: u32,
    },
    /// A table of one view of `kind` at `register` of register space
    /// `space`, bound from a slot of the view heap: a buffer view gives a
    /// fetch past its end zeros, where a root view's has no end.
    OneView {
        /// What the program does with it.
        kind: RootView,
        /// The register.
        register: u32,
        /// The register space.
        space: u32,
    },
    /// A table of every view of the resource heap to read and write, from
    /// `u0` of each of `count` register spaces from `first`.
    HeapViews {
        /// The first register space.
        first: u32,
        /// How many register spaces.
        count: u32,
    },
}

/// What a root view gives a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RootView {
    /// A constant buffer, at `b<register>`.
    Cbv,
    /// A buffer to read, at `t<register>`.
    Srv,
    /// A buffer to read and write, at `u<register>`.
    Uav,
}

/// The root parameter `parameter` as the runtime describes it, a table's
/// ranges being `ranges`.
fn root_parameter(
    parameter: RootParameter,
    ranges: &[D3D12_DESCRIPTOR_RANGE1],
) -> D3D12_ROOT_PARAMETER1 {
    let descriptor = |register: u32, space: u32| D3D12_ROOT_PARAMETER1_0 {
        Descriptor: D3D12_ROOT_DESCRIPTOR1 {
            ShaderRegister: register,
            RegisterSpace: space,
            Flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE,
        },
    };
    let (kind, contents) = match parameter {
        RootParameter::Constants { register, count } => (
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: register,
                    RegisterSpace: 0,
                    Num32BitValues: count,
                },
            },
        ),
        RootParameter::Cbv(register) => (D3D12_ROOT_PARAMETER_TYPE_CBV, descriptor(register, 0)),
        RootParameter::Srv(register) => (D3D12_ROOT_PARAMETER_TYPE_SRV, descriptor(register, 0)),
        RootParameter::Uav(register) => (D3D12_ROOT_PARAMETER_TYPE_UAV, descriptor(register, 0)),
        RootParameter::View {
            kind,
            register,
            space,
        } => (
            match kind {
                RootView::Cbv => D3D12_ROOT_PARAMETER_TYPE_CBV,
                RootView::Srv => D3D12_ROOT_PARAMETER_TYPE_SRV,
                RootView::Uav => D3D12_ROOT_PARAMETER_TYPE_UAV,
            },
            descriptor(register, space),
        ),
        RootParameter::HeapViews { .. } | RootParameter::OneView { .. } => (
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                    NumDescriptorRanges: u32::try_from(ranges.len()).unwrap_or(0),
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
        ),
    };
    D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: contents,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// The ranges of a table of every view of the resource heap to read and
/// write, from `u0` of each of `count` register spaces from `first`: all
/// start at the table's start and run to the heap's end, their views
/// written while the table is bound.
#[must_use]
pub(crate) fn heap_views(first: u32, count: u32) -> Vec<D3D12_DESCRIPTOR_RANGE1> {
    (first..first.saturating_add(count))
        .map(|space| D3D12_DESCRIPTOR_RANGE1 {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: u32::MAX,
            BaseShaderRegister: 0,
            RegisterSpace: space,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
            OffsetInDescriptorsFromTableStart: 0,
        })
        .collect()
}

/// The range of a table of one view of `kind` at `register` of register
/// space `space`.
fn one_view(kind: RootView, register: u32, space: u32) -> D3D12_DESCRIPTOR_RANGE1 {
    let range: D3D12_DESCRIPTOR_RANGE_TYPE = match kind {
        RootView::Cbv => D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
        RootView::Srv => D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        RootView::Uav => D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    };
    D3D12_DESCRIPTOR_RANGE1 {
        RangeType: range,
        NumDescriptors: 1,
        BaseShaderRegister: register,
        RegisterSpace: space,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
            | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
        OffsetInDescriptorsFromTableStart: 0,
    }
}

/// Serializes the root signature of `parameters` and the static
/// `samplers`, with `flags` besides.
///
/// # Errors
///
/// Returns [`D3dError::Compile`] with the serializer's messages.
pub(crate) fn serialize_root_signature(
    parameters: &[RootParameter],
    samplers: &[StaticSampler],
    heap_indexed: bool,
    flags: D3D12_ROOT_SIGNATURE_FLAGS,
) -> D3dResult<Vec<u8>> {
    let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> =
        samplers.iter().map(StaticSampler::desc).collect();
    let ranges: Vec<Vec<D3D12_DESCRIPTOR_RANGE1>> = parameters
        .iter()
        .map(|&parameter| match parameter {
            RootParameter::HeapViews { first, count } => heap_views(first, count),
            RootParameter::OneView {
                kind,
                register,
                space,
            } => vec![one_view(kind, register, space)],
            _ => Vec::new(),
        })
        .collect();
    let roots: Vec<D3D12_ROOT_PARAMETER1> = parameters
        .iter()
        .zip(&ranges)
        .map(|(&parameter, ranges)| root_parameter(parameter, ranges))
        .collect();
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: u32::try_from(roots.len()).unwrap_or(0),
                pParameters: roots.as_ptr(),
                NumStaticSamplers: u32::try_from(samplers.len()).unwrap_or(0),
                pStaticSamplers: if samplers.is_empty() {
                    std::ptr::null()
                } else {
                    samplers.as_ptr()
                },
                Flags: if heap_indexed {
                    D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                        | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED
                        | flags
                } else {
                    flags
                },
            },
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let result = unsafe {
        D3D12SerializeVersionedRootSignature(&raw const desc, &raw mut blob, Some(&raw mut errors))
    };
    match (result, blob) {
        (Ok(()), Some(blob)) => Ok(blob_bytes(&blob)),
        _ => Err(D3dError::Compile(
            errors.as_ref().map_or_else(String::new, |errors| {
                String::from_utf8_lossy(&blob_bytes(errors)).into_owned()
            }),
        )),
    }
}

/// The system compiler's turn, which every call of it takes first.
static COMPILING: Mutex<()> = Mutex::new(());

/// The system compiler's turn: the compiler faults now and then when two
/// threads compile at once, so a caller of it holds this meanwhile.
pub fn compiling() -> MutexGuard<'static, ()> {
    COMPILING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Compiles HLSL with the system compiler, allowing tables of views over
/// a whole heap, in the compiler's turn, which its blobs are copied out of
/// and let go in too: letting one go while another thread compiles faults
/// in the compiler as two compiles at once do.
///
/// # Errors
///
/// Returns [`D3dError::Compile`] with the compiler's messages.
pub fn compile_hlsl(source: &str, entry: &str, target: &str) -> D3dResult<Vec<u8>> {
    let entry = CString::new(entry).map_err(|_| D3dError::Range("entry point"))?;
    let target = CString::new(target).map_err(|_| D3dError::Range("target"))?;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let turn = compiling();
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3 | D3DCOMPILE_ENABLE_UNBOUNDED_DESCRIPTOR_TABLES,
            0,
            &raw mut code,
            Some(&raw mut errors),
        )
    };
    let messages = errors.take().as_ref().map_or_else(Vec::new, blob_bytes);
    let compiled = code.take().as_ref().map(blob_bytes);
    drop(turn);
    match (result, compiled) {
        (Ok(()), Some(bytes)) => Ok(bytes),
        _ => Err(D3dError::Compile(
            String::from_utf8_lossy(&messages).into_owned(),
        )),
    }
}

/// The bytes a blob holds.
fn blob_bytes(blob: &ID3DBlob) -> Vec<u8> {
    let pointer = unsafe { blob.GetBufferPointer() };
    let size = unsafe { blob.GetBufferSize() };
    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec()
}

/// A set of GPU timestamps and the buffer they are resolved into.
#[derive(Debug)]
pub struct Timestamps {
    /// Query heap.
    heap: ID3D12QueryHeap,
    /// Readback buffer of one `u64` per timestamp.
    readback: Buffer,
    /// Number of timestamps.
    count: u32,
    /// Ticks per second.
    frequency: u64,
}

impl Timestamps {
    /// Creates `count` timestamps.
    ///
    /// # Errors
    ///
    /// Returns an error when the query heap or readback buffer is refused.
    pub fn new(gpu: &Gpu, count: u32) -> D3dResult<Self> {
        let desc = D3D12_QUERY_HEAP_DESC {
            Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
            Count: count,
            NodeMask: 0,
        };
        let mut heap: Option<ID3D12QueryHeap> = None;
        check("CreateQueryHeap", unsafe {
            gpu.device().CreateQueryHeap(&raw const desc, &raw mut heap)
        })?;
        let heap = heap.ok_or(D3dError::Range("query heap"))?;
        let readback = Buffer::committed(gpu, MemoryKind::Readback, u64::from(count) * 8, false)?;
        Ok(Self {
            heap,
            readback,
            count,
            frequency: gpu.timestamp_frequency().max(1),
        })
    }

    /// Time between timestamps `first` and `last`, once resolved.
    pub fn between(&self, first: u32, last: u32) -> Option<Duration> {
        let start = self.tick(first)?;
        let end = self.tick(last)?;
        let ticks = u128::from(end.checked_sub(start)?);
        let nanos = ticks * 1_000_000_000 / u128::from(self.frequency);
        Some(Duration::from_nanos(u64::try_from(nanos).ok()?))
    }

    /// The resolved tick value of timestamp `index`.
    fn tick(&self, index: u32) -> Option<u64> {
        let mut bytes = [0_u8; 8];
        let offset = usize::try_from(index).ok()? * 8;
        self.readback
            .read(offset, &mut bytes)
            .then(|| u64::from_le_bytes(bytes))
    }

    /// Query heap.
    pub(crate) fn heap(&self) -> &ID3D12QueryHeap {
        &self.heap
    }

    /// Readback buffer.
    pub(crate) fn readback(&self) -> &Buffer {
        &self.readback
    }

    /// Number of timestamps.
    pub(crate) fn count(&self) -> u32 {
        self.count
    }
}
