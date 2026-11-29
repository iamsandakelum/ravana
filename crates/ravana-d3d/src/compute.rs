//! Compute programs compiled from HLSL with an embedded root signature, and
//! timestamp queries.

use std::ffi::CString;
use std::mem::ManuallyDrop;
use std::time::Duration;

use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
    D3D12_SHADER_BYTECODE, ID3D12PipelineState, ID3D12QueryHeap, ID3D12RootSignature,
};
use windows::core::PCSTR;

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu, MemoryKind};

/// A compute pipeline and the root signature embedded in its source.
#[derive(Debug)]
pub struct ComputeProgram {
    /// Root signature taken from the compiled code.
    root_signature: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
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
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root_signature.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let pipeline = unsafe { gpu.device().CreateComputePipelineState(&raw const desc) };
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        let pipeline = check("CreateComputePipelineState", pipeline)?;
        Ok(Self {
            root_signature,
            pipeline,
        })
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

/// Compiles HLSL with the system compiler.
///
/// # Errors
///
/// Returns [`D3dError::Compile`] with the compiler's messages.
fn compile_hlsl(source: &str, entry: &str, target: &str) -> D3dResult<Vec<u8>> {
    let entry = CString::new(entry).map_err(|_| D3dError::Range("entry point"))?;
    let target = CString::new(target).map_err(|_| D3dError::Range("target"))?;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &raw mut code,
            Some(&raw mut errors),
        )
    };
    let messages = errors.as_ref().map_or_else(Vec::new, blob_bytes);
    match (result, code) {
        (Ok(()), Some(blob)) => Ok(blob_bytes(&blob)),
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
