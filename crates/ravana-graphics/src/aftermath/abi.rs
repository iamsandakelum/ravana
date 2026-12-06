//! The part of NVIDIA Nsight Aftermath's C interface Ravana calls, API
//! version 2.27, from the public headers of the SDK's release 2026.3,
//! `GFSDK_Aftermath_Defines.h`, `GFSDK_Aftermath.h`,
//! `GFSDK_Aftermath_GpuCrashDump.h` and
//! `GFSDK_Aftermath_GpuCrashDumpDecoding.h`: the version, the results, the
//! flags asked for, the dump's states, the names of what a dump holds, and
//! the structures its decoder fills. The headers pack structures to eight
//! bytes, give every enumeration 32 bits and every boolean four bytes, its
//! first byte the truth. No file of the SDK is part of Ravana; the library
//! is loaded as the game runs.

use std::ffi::{c_char, c_void};

/// `GFSDK_Aftermath_Version_API`: the library refuses calls made for any
/// other version.
pub const API: u32 = 0x21B;

/// `GFSDK_Aftermath_Result_Success`.
pub const SUCCESS: u32 = 0x1;

/// `GFSDK_Aftermath_Result_NotAvailable`: the dump holds no such data.
pub const NOT_AVAILABLE: u32 = 0x2;

/// `GFSDK_Aftermath_Result_Fail`, the high bits of every failure.
pub const FAIL: u32 = 0xBAD0_0000;

/// The bits `GFSDK_Aftermath_SUCCEED` compares with [`FAIL`].
pub const FAIL_BITS: u32 = 0xFFF0_0000;

/// `GFSDK_Aftermath_Result_FAIL_VersionMismatch`.
pub const FAIL_VERSION: u32 = FAIL | 0x1;

/// `GFSDK_Aftermath_Result_FAIL_NotInitialized`.
pub const FAIL_NOT_INITIALISED: u32 = FAIL | 0x2;

/// `GFSDK_Aftermath_Result_FAIL_InvalidAdapter`: not an NVIDIA card.
pub const FAIL_ADAPTER: u32 = FAIL | 0x3;

/// `GFSDK_Aftermath_Result_FAIL_InvalidParameter`.
pub const FAIL_PARAMETER: u32 = FAIL | 0x4;

/// `GFSDK_Aftermath_Result_FAIL_ApiError`.
pub const FAIL_API: u32 = FAIL | 0x6;

/// `GFSDK_Aftermath_Result_FAIL_NvApiIncompatible`.
pub const FAIL_NVAPI: u32 = FAIL | 0x7;

/// `GFSDK_Aftermath_Result_FAIL_AlreadyInitialized`.
pub const FAIL_ALREADY: u32 = FAIL | 0x9;

/// `GFSDK_Aftermath_Result_FAIL_DriverInitFailed`.
pub const FAIL_DRIVER_START: u32 = FAIL | 0xB;

/// `GFSDK_Aftermath_Result_FAIL_DriverVersionNotSupported`.
pub const FAIL_DRIVER_VERSION: u32 = FAIL | 0xC;

/// `GFSDK_Aftermath_Result_FAIL_OutOfMemory`.
pub const FAIL_MEMORY: u32 = FAIL | 0xD;

/// `GFSDK_Aftermath_Result_FAIL_FeatureNotEnabled`.
pub const FAIL_FEATURE: u32 = FAIL | 0x10;

/// `GFSDK_Aftermath_Result_FAIL_D3dDllNotSupported`.
pub const FAIL_RUNTIME: u32 = FAIL | 0x14;

/// `GFSDK_Aftermath_Result_FAIL_D3dDllInterceptionNotSupported`: a tool
/// that intercepts Direct3D is in the process.
pub const FAIL_INTERCEPTED: u32 = FAIL | 0x15;

/// `GFSDK_Aftermath_Result_FAIL_Disabled`: forced off for the user by the
/// registry value `ForceOff` under
/// `HKEY_CURRENT_USER\Software\NVIDIA Corporation\Nsight Aftermath`.
pub const FAIL_DISABLED: u32 = FAIL | 0x16;

/// `GFSDK_Aftermath_GpuCrashDumpWatchedApiFlags_DX`.
pub const WATCH_DX: u32 = 0x1;

/// `GFSDK_Aftermath_GpuCrashDumpFeatureFlags_DeferDebugInfoCallbacks`:
/// the shaders' debug information is kept and handed over only at a dump,
/// for the shaders in it, rather than at every shader the driver builds.
pub const DEFER_DEBUG_INFO: u32 = 0x1;

/// `GFSDK_Aftermath_FeatureFlags_EnableResourceTracking`: the driver keeps
/// live and recently destroyed resources, to name the one a faulting
/// address lay in.
pub const RESOURCE_TRACKING: u32 = 0x2;

/// `GFSDK_Aftermath_FeatureFlags_GenerateShaderDebugInfo`: the driver
/// builds every shader with its line tables.
pub const SHADER_DEBUG_INFO: u32 = 0x8;

/// `GFSDK_Aftermath_GpuCrashDumpDescriptionKey_ApplicationName`.
pub const APPLICATION_NAME: u32 = 0x1;

/// `GFSDK_Aftermath_GpuCrashDumpDescriptionKey_ApplicationVersion`.
pub const APPLICATION_VERSION: u32 = 0x2;

/// `GFSDK_Aftermath_CrashDump_Status_NotStarted`: no fault of the card
/// seen so far.
pub const NOT_STARTED: u32 = 0;

/// `GFSDK_Aftermath_CrashDump_Status_CollectingData`.
pub const COLLECTING: u32 = 1;

/// `GFSDK_Aftermath_CrashDump_Status_CollectingDataFailed`: no dump will
/// come.
pub const COLLECTING_FAILED: u32 = 2;

/// `GFSDK_Aftermath_CrashDump_Status_InvokingCallback`: the dump is being
/// handed over.
pub const HANDING_OVER: u32 = 3;

/// `GFSDK_Aftermath_CrashDump_Status_Finished`: the dump was handed over
/// and the hand-over returned.
pub const FINISHED: u32 = 4;

/// `GFSDK_Aftermath_CrashDump_Status_Unknown`: a driver that cannot say.
pub const STATUS_UNKNOWN: u32 = 5;

/// The members of `GFSDK_Aftermath_Device_Status`, `Active` 0 to
/// `DeviceRemovedNoGpuFault` 8.
pub const DEVICE_STATES: usize = 9;

/// `GFSDK_Aftermath_Device_Status_PageFault`.
pub const PAGE_FAULT: u32 = 3;

/// The members of `GFSDK_Aftermath_FaultType`, `Unknown` 0 to
/// `IllegalAccessError` 2.
pub const FAULT_TYPES: usize = 3;

/// The members of `GFSDK_Aftermath_AccessType`, `Unknown` 0, `Read`,
/// `Write` and `Atomic` 3.
pub const ACCESS_TYPES: usize = 4;

/// The members of `GFSDK_Aftermath_Engine`, `Unknown` 0 to `Other` 7.
pub const ENGINES: usize = 8;

/// The members of `GFSDK_Aftermath_Client`, `Unknown` 0 to `Other` 13.
pub const CLIENTS: usize = 14;

/// The numbers of `GFSDK_Aftermath_ShaderType`, `Unknown` 0 to `Task`
/// 15, hull and domain standing as tessellation's control and evaluation
/// and pixel as fragment.
pub const SHADER_TYPES: usize = 16;

/// `GFSDK_Aftermath_GpuCrashDumpDecoderFlags_SHADER_MAPPING_INFO`: shader
/// addresses mapped to lines, which needs the shaders' code.
pub const SHADER_MAPPING_INFO: u32 = 0x100;

/// `GFSDK_Aftermath_GpuCrashDumpDecoderFlags_ALL_INFO`.
pub const ALL_INFO: u32 = 0x3FFF;

/// `GFSDK_Aftermath_GpuCrashDumpFormatterFlags_UTF8_OUTPUT`.
pub const UTF8_OUTPUT: u32 = 0x2;

/// `GFSDK_Aftermath_MAX_STRING_LENGTH` and its terminating zero: the
/// bytes of every name a dump holds.
pub const NAME_BYTES: usize = 128;

/// A boolean as the headers declare one: a `bool` in a union with a
/// 32-bit number, the truth in its first byte.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Truth(pub u32);

impl Truth {
    /// Whether it holds.
    pub const fn holds(self) -> bool {
        self.0 & 0xFF != 0
    }
}

/// `GFSDK_Aftermath_GpuCrashDump_DeviceInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    /// `status`, a `GFSDK_Aftermath_Device_Status`.
    pub status: u32,
    /// `adapterReset`.
    pub adapter_reset: Truth,
    /// `engineReset`.
    pub engine_reset: Truth,
}

/// `GFSDK_Aftermath_GpuCrashDump_PageFaultInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PageFaultInfo {
    /// `faultingGpuVA`: the card address the fault was at.
    pub address: u64,
    /// `faultType`, a `GFSDK_Aftermath_FaultType`.
    pub fault: u32,
    /// `accessType`, a `GFSDK_Aftermath_AccessType`.
    pub access: u32,
    /// `engine`, a `GFSDK_Aftermath_Engine`.
    pub engine: u32,
    /// `client`, a `GFSDK_Aftermath_Client`.
    pub client: u32,
    /// `resourceInfoCount`: the resources the tracking found at the
    /// address.
    pub resources: u32,
}

/// `GFSDK_Aftermath_GpuCrashDump_ResourceInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceInfo {
    /// `gpuVa`: where the resource starts on the card.
    pub address: u64,
    /// `size`, in bytes.
    pub size: u64,
    /// `width`.
    pub width: u32,
    /// `height`.
    pub height: u32,
    /// `depth`.
    pub depth: u32,
    /// `mipLevels`.
    pub levels: u32,
    /// `format`, a `DXGI_FORMAT`.
    pub format: u32,
    /// `apiResource`: the resource's address in the process, once its
    /// details were told the tracking; dangling once it was destroyed.
    pub resource: u64,
    /// `debugName`: the name it was given, ending in a zero.
    pub name: [u8; NAME_BYTES],
    /// `bIsBufferHeap`.
    pub buffer_heap: Truth,
    /// `bIsStaticTextureHeap`.
    pub texture_heap: Truth,
    /// `bIsRenderTargetOrDepthStencilViewHeap`.
    pub target_heap: Truth,
    /// `bPlacedResource`.
    pub placed: Truth,
    /// `bWasDestroyed`.
    pub destroyed: Truth,
    /// `residency`, a `GFSDK_Aftermath_ResourceResidency`.
    pub residency: u32,
    /// `createDestroyTickCount`.
    pub ticks: u32,
    /// `createTick`.
    pub created: u64,
    /// `destroyTick`.
    pub destroyed_at: u64,
    /// `lastMakeResidentTick`.
    pub resident_at: u64,
    /// `lastEvictTick`.
    pub evicted_at: u64,
}

impl Default for ResourceInfo {
    /// All zeros, as the decoder is handed it to fill.
    fn default() -> Self {
        Self {
            address: 0,
            size: 0,
            width: 0,
            height: 0,
            depth: 0,
            levels: 0,
            format: 0,
            resource: 0,
            name: [0; NAME_BYTES],
            buffer_heap: Truth(0),
            texture_heap: Truth(0),
            target_heap: Truth(0),
            placed: Truth(0),
            destroyed: Truth(0),
            residency: 0,
            ticks: 0,
            created: 0,
            destroyed_at: 0,
            resident_at: 0,
            evicted_at: 0,
        }
    }
}

/// `GFSDK_Aftermath_GpuCrashDump_ShaderInfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShaderInfo {
    /// `shaderHash`: the driver's hash of the shader's machine code.
    pub hash: u64,
    /// `shaderDebugInfoUid`.
    pub debug_info: u64,
    /// `isInternal`: one of the driver's own.
    pub internal: Truth,
    /// `shaderType`, a `GFSDK_Aftermath_ShaderType`.
    pub kind: u32,
}

/// `GFSDK_Aftermath_ShaderDebugInfoIdentifier`.
pub type Identifier = [u64; 2];

/// `PFN_GFSDK_Aftermath_GpuCrashDumpCb` and
/// `PFN_GFSDK_Aftermath_ShaderDebugInfoCb`: the data, its size and the
/// user's pointer, the data valid for the call alone.
pub type DataCallback = unsafe extern "C" fn(*const c_void, u32, *mut c_void);

/// `PFN_GFSDK_Aftermath_AddGpuCrashDumpDescription`: a key and its text.
pub type AddDescription = unsafe extern "C" fn(u32, *const c_char);

/// `PFN_GFSDK_Aftermath_GpuCrashDumpDescriptionCb`.
pub type DescriptionCallback = unsafe extern "C" fn(AddDescription, *mut c_void);

/// `GFSDK_Aftermath_EnableGpuCrashDumps(apiVersion, watchedApis, flags,
/// gpuCrashDumpCb, shaderDebugInfoCb, descriptionCb, resolveMarkerCb,
/// pUserData)`.
pub type EnableGpuCrashDumps = unsafe extern "C" fn(
    u32,
    u32,
    u32,
    Option<DataCallback>,
    Option<DataCallback>,
    Option<DescriptionCallback>,
    *const c_void,
    *mut c_void,
) -> u32;

/// `GFSDK_Aftermath_DX12_Initialize(version, flags, pDx12Device)`.
pub type Initialize = unsafe extern "C" fn(u32, u32, *mut c_void) -> u32;

/// `GFSDK_Aftermath_DX12_UpdateResourceInfo(pApiResource)`.
pub type UpdateResourceInfo = unsafe extern "C" fn(*mut c_void) -> u32;

/// `GFSDK_Aftermath_GetCrashDumpStatus(pOutStatus)`.
pub type GetCrashDumpStatus = unsafe extern "C" fn(*mut u32) -> u32;

/// `GFSDK_Aftermath_GetShaderDebugInfoIdentifier(apiVersion,
/// pShaderDebugInfo, shaderDebugInfoSize, pIdentifier)`.
pub type GetShaderDebugInfoIdentifier =
    unsafe extern "C" fn(u32, *const c_void, u32, *mut Identifier) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_CreateDecoder(apiVersion, pGpuCrashDump,
/// gpuCrashDumpSize, pDecoder)`.
pub type CreateDecoder = unsafe extern "C" fn(u32, *const c_void, u32, *mut *mut c_void) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_DestroyDecoder(decoder)`.
pub type DestroyDecoder = unsafe extern "C" fn(*mut c_void) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GetDeviceInfo(decoder, pDeviceInfo)`.
pub type GetDeviceInfo = unsafe extern "C" fn(*mut c_void, *mut DeviceInfo) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GetPageFaultInfo(decoder,
/// pPageFaultInfo)`.
pub type GetPageFaultInfo = unsafe extern "C" fn(*mut c_void, *mut PageFaultInfo) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GetPageFaultResourceInfo(decoder,
/// resourceInfoCount, pResourceInfo)`.
pub type GetPageFaultResourceInfo =
    unsafe extern "C" fn(*mut c_void, u32, *mut ResourceInfo) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GetActiveShadersInfoCount(decoder,
/// pShaderCount)`.
pub type GetActiveShadersInfoCount = unsafe extern "C" fn(*mut c_void, *mut u32) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GetActiveShadersInfo(decoder,
/// shaderInfoBufferCount, pShaderInfo)`.
pub type GetActiveShadersInfo = unsafe extern "C" fn(*mut c_void, u32, *mut ShaderInfo) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GenerateJSON(decoder, decoderFlags,
/// formatFlags, shaderDebugInfoLookupCb, shaderLookupCb,
/// shaderSourceDebugInfoLookupCb, pUserData, pJsonSize)`.
pub type GenerateJson = unsafe extern "C" fn(
    *mut c_void,
    u32,
    u32,
    *const c_void,
    *const c_void,
    *const c_void,
    *mut c_void,
    *mut u32,
) -> u32;

/// `GFSDK_Aftermath_GpuCrashDump_GetJSON(decoder, jsonBufferSize, pJson)`.
pub type GetJson = unsafe extern "C" fn(*mut c_void, u32, *mut c_char) -> u32;

/// The library's functions Ravana calls, by the names it exports them.
pub const EXPORTS: [&str; 14] = [
    "GFSDK_Aftermath_EnableGpuCrashDumps",
    "GFSDK_Aftermath_DX12_Initialize",
    "GFSDK_Aftermath_DX12_UpdateResourceInfo",
    "GFSDK_Aftermath_GetCrashDumpStatus",
    "GFSDK_Aftermath_GetShaderDebugInfoIdentifier",
    "GFSDK_Aftermath_GpuCrashDump_CreateDecoder",
    "GFSDK_Aftermath_GpuCrashDump_DestroyDecoder",
    "GFSDK_Aftermath_GpuCrashDump_GetDeviceInfo",
    "GFSDK_Aftermath_GpuCrashDump_GetPageFaultInfo",
    "GFSDK_Aftermath_GpuCrashDump_GetPageFaultResourceInfo",
    "GFSDK_Aftermath_GpuCrashDump_GetActiveShadersInfoCount",
    "GFSDK_Aftermath_GpuCrashDump_GetActiveShadersInfo",
    "GFSDK_Aftermath_GpuCrashDump_GenerateJSON",
    "GFSDK_Aftermath_GpuCrashDump_GetJSON",
];
