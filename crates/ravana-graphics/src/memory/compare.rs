//! The card's compare: one group of 64 threads hashes each 64 KiB piece of
//! a copy, bit for bit as the watch's processor hash does, so the card can
//! store what a copy holds before a submission's lists (mode 0) and flag,
//! after them, the pieces whose hash changed (mode 1, or 2 storing the new
//! hash too), each result word the folded hash shifted up by one beside
//! the flag. The program is compiled once with the system's compiler,
//! its root signature inside it.

use std::ffi::{CString, c_void};
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12RootSignature,
};
use windows::core::Interface;

use crate::host::Host;

/// The compare program: constants, the copy, its hashes, the results and
/// the jobs of the batched form.
const SOURCE: &str = r#"
#define ROOT "RootFlags(0), RootConstants(num32BitConstants=6, b0), SRV(t0), UAV(u0), UAV(u1), SRV(t1)"
cbuffer Constants : register(b0)
{
    uint mode;
    uint first_piece;
    uint skew;
    uint size;
    uint result_base;
    uint batched;
};
ByteAddressBuffer copy : register(t0);
RWByteAddressBuffer hashes : register(u0);
RWByteAddressBuffer results : register(u1);
ByteAddressBuffer jobs : register(t1);
groupshared uint4 partial[64];
static const uint4 SEEDS = uint4(0x9E3779B9, 0x85EBCA6B, 0xC2B2AE35, 0x27D4EB2F);
static const uint4 MULTIPLIERS = uint4(0x01000193, 0x9E3779B1, 0x85EBCA77, 0xC2B2AE3D);
uint4 mix(uint4 state, uint4 value)
{
    uint4 product = (state ^ value) * MULTIPLIERS;
    return product.yzwx ^ (product >> 15);
}
[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint piece = first_piece + group.x;
    uint result = result_base + group.x * 4;
    if (batched != 0)
    {
        uint2 job = jobs.Load2(group.x * 8);
        piece = job.x;
        result = job.y;
    }
    uint edge = piece * 65536;
    uint lo = edge > skew ? edge - skew : 0;
    uint hi = min(edge + 65536 - skew, size);
    lo = lo & ~15u;
    hi = min((hi + 15) & ~15u, size);
    uint4 state = SEEDS + thread;
    uint at = lo + thread * 16;
    for (; at + 7 * 1024 + 16 <= hi; at += 8 * 1024)
    {
        uint4 v0 = copy.Load4(at);
        uint4 v1 = copy.Load4(at + 1024);
        uint4 v2 = copy.Load4(at + 2048);
        uint4 v3 = copy.Load4(at + 3072);
        uint4 v4 = copy.Load4(at + 4096);
        uint4 v5 = copy.Load4(at + 5120);
        uint4 v6 = copy.Load4(at + 6144);
        uint4 v7 = copy.Load4(at + 7168);
        state = mix(state, v0);
        state = mix(state, v1);
        state = mix(state, v2);
        state = mix(state, v3);
        state = mix(state, v4);
        state = mix(state, v5);
        state = mix(state, v6);
        state = mix(state, v7);
    }
    for (; at + 16 <= hi; at += 1024)
    {
        state = mix(state, copy.Load4(at));
    }
    partial[thread] = state;
    GroupMemoryBarrierWithGroupSync();
    if (thread != 0)
    {
        return;
    }
    uint4 hash = partial[0];
    for (uint lane = 1; lane < 64; lane++)
    {
        hash = mix(hash, partial[lane]);
    }
    if (mode == 0)
    {
        hashes.Store4(piece * 16, hash);
        return;
    }
    uint4 stored = hashes.Load4(piece * 16);
    uint differs = any(stored != hash) ? 1u : 0u;
    uint folded = (hash.x ^ (hash.y * 3) ^ (hash.z * 5) ^ (hash.w * 7)) & 0x7FFFFFFFu;
    results.Store(result, (folded << 1) | differs);
    if (mode == 2)
    {
        hashes.Store4(piece * 16, hash);
    }
}
"#;

/// The most groups one dispatch may have along a dimension.
const MOST_GROUPS: u32 = 65_535;

/// `D3DCOMPILE_OPTIMIZATION_LEVEL3`.
const OPTIMISE: u32 = 1 << 15;

/// `D3DCompile`.
type Compile = unsafe extern "system" fn(
    *const c_void,
    usize,
    *const u8,
    *const c_void,
    *const c_void,
    *const u8,
    *const u8,
    u32,
    u32,
    *mut *mut c_void,
    *mut *mut c_void,
) -> i32;

/// The compare program made for the card: its root signature and
/// pipeline.
#[derive(Debug)]
pub struct Kit {
    /// The root signature the program carries.
    root: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
}

/// The kit, made once; `None` remembered when it cannot be made.
static KIT: OnceLock<Option<Kit>> = OnceLock::new();

/// The compiled program's bytes, through System32's compiler, copied out of
/// its blob and the blobs let go in the compiler's turn, as letting one go
/// while another thread compiles faults in the compiler; `None`, told, when
/// it cannot be had.
pub(crate) fn compiled() -> Option<Vec<u8>> {
    let module = ravana_sys::library::load_system32("d3dcompiler_47.dll")?;
    let address = ravana_sys::library::procedure(module, "D3DCompile")?;
    let compile = unsafe { std::mem::transmute::<usize, Compile>(address) };
    let entry = CString::new("main").ok()?;
    let target = CString::new("cs_5_1").ok()?;
    let name = CString::new("compare").ok()?;
    let mut code: *mut c_void = std::ptr::null_mut();
    let mut errors: *mut c_void = std::ptr::null_mut();
    let turn = ravana_d3d::compiling();
    let result = unsafe {
        compile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            name.as_ptr().cast(),
            std::ptr::null(),
            std::ptr::null(),
            entry.as_ptr().cast(),
            target.as_ptr().cast(),
            OPTIMISE,
            0,
            &raw mut code,
            &raw mut errors,
        )
    };
    if !errors.is_null() {
        drop(unsafe { windows::Win32::Graphics::Direct3D::ID3DBlob::from_raw(errors) });
    }
    let blob = (!code.is_null())
        .then(|| unsafe { windows::Win32::Graphics::Direct3D::ID3DBlob::from_raw(code) });
    let bytes = blob.as_ref().map(|blob| {
        let pointer = unsafe { blob.GetBufferPointer() };
        let length = unsafe { blob.GetBufferSize() };
        unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) }.to_vec()
    });
    drop(blob);
    drop(turn);
    if result < 0 || bytes.is_none() {
        tracing::warn!(target: "d3d12", result = format_args!("{result:#x}"), "the card's compare program did not compile");
        return None;
    }
    bytes
}

/// The kit for `host`'s device, made the first time it is asked for.
pub fn kit(host: &Host) -> Option<&'static Kit> {
    KIT.get_or_init(|| {
        let code = compiled()?;
        let bytes = code.as_slice();
        let device = host.device();
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, bytes) }.ok()?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        };
        let made = unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(std::mem::ManuallyDrop::into_inner(
            description.pRootSignature,
        ));
        match made {
            Ok(pipeline) => Some(Kit { root, pipeline }),
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, "the card's compare program was refused");
                None
            }
        }
    })
    .as_ref()
}

/// One pass of the compare over pieces of one copy.
#[derive(Debug, Clone, Copy)]
pub struct Pass {
    /// 0 store the hashes, 1 flag the pieces that changed, 2 flag and
    /// store.
    pub mode: u32,
    /// The first piece.
    pub first: u32,
    /// How many pieces.
    pub count: u32,
    /// Where the copy starts inside its piece 0.
    pub skew: u32,
    /// The bytes hashed at most: the copy rounded up to 16.
    pub size: u32,
    /// The byte offset of the first piece's result word.
    pub result: u32,
}

/// Records `pass` on `list` over the copy at card address `copy`, its
/// hashes at `hashes` and the results at `results`, dispatches cut at the
/// card's most groups.
///
/// # Safety
///
/// The three addresses are buffers the pass reads and writes, in states
/// their uses take.
pub unsafe fn record(
    kit: &Kit,
    list: &ID3D12GraphicsCommandList,
    pass: Pass,
    (copy, hashes, results): (u64, u64, u64),
) {
    unsafe { list.SetComputeRootSignature(&kit.root) };
    unsafe { list.SetPipelineState(&kit.pipeline) };
    unsafe { list.SetComputeRootShaderResourceView(1, copy) };
    unsafe { list.SetComputeRootUnorderedAccessView(2, hashes) };
    unsafe { list.SetComputeRootUnorderedAccessView(3, results) };
    unsafe { list.SetComputeRootShaderResourceView(4, copy) };
    let mut done = 0;
    while done < pass.count {
        let groups = (pass.count - done).min(MOST_GROUPS);
        let constants = [
            pass.mode,
            pass.first + done,
            pass.skew,
            pass.size,
            pass.result + done * 4,
            0,
        ];
        unsafe { list.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0) };
        unsafe { list.Dispatch(groups, 1, 1) };
        done += groups;
    }
}
