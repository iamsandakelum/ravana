//! The part of NVIDIA Streamline 2.14's C interface Ravana calls, from the
//! SDK's public `sl.h`, `sl_consts.h`, `sl_core_api.h`, `sl_core_types.h`,
//! `sl_dlss.h`, `sl_result.h` and `sl_version.h`: the chained structures,
//! each opening with the next one's address, its type and its version, and
//! the numbers of the features, buffers and modes used. Fields the SDK
//! lays out side by side are kept here as arrays and small structures of
//! the same bytes. No file of the SDK is part of Ravana; the library is
//! loaded as the game runs.

use std::ffi::{c_char, c_void};

/// The id of a structure's type, a GUID in its four parts.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    /// The GUID's first 32 bits.
    pub first: u32,
    /// Its next 16.
    pub second: u16,
    /// The 16 after.
    pub third: u16,
    /// Its last eight bytes.
    pub last: [u8; 8],
}

impl Kind {
    /// The GUID written as one 128-bit number, as its text reads.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "each part is the number's bits at its place"
    )]
    pub const fn written(guid: u128) -> Self {
        Self {
            first: (guid >> 96) as u32,
            second: (guid >> 80) as u16,
            third: (guid >> 64) as u16,
            last: (guid as u64).to_be_bytes(),
        }
    }
}

/// The opening every chained structure has.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Head {
    /// The next structure of the chain, none at its end.
    pub next: *mut Head,
    /// The structure's type.
    pub kind: Kind,
    /// The structure's version.
    pub version: usize,
}

impl Head {
    /// The opening of a structure of `kind` at `version`, at the end of
    /// its chain.
    pub const fn of(kind: Kind, version: usize) -> Self {
        Self {
            next: std::ptr::null_mut(),
            kind,
            version,
        }
    }
}

/// `sl::Preferences`.
pub const KIND_PREFERENCES: Kind = Kind::written(0x1CA1_0965_BF8E_432B_8DA1_6716_D879_FB14);

/// `sl::Resource`.
pub const KIND_RESOURCE: Kind = Kind::written(0x3A9D_70CF_2418_4B72_8391_13F8_721C_7261);

/// `sl::ResourceTag`.
pub const KIND_TAG: Kind = Kind::written(0x4C6A_5AAD_B445_496C_87FF_1AF3_845B_E653);

/// `sl::Constants`.
pub const KIND_CONSTANTS: Kind = Kind::written(0xDCD3_5AD7_4E4A_4BAD_A90C_E0C4_9EB2_3AFE);

/// `sl::ViewportHandle`.
pub const KIND_VIEWPORT: Kind = Kind::written(0x171B_6435_9B3C_4FC8_9994_FBE5_2569_AAA4);

/// `sl::FeatureVersion`.
pub const KIND_VERSIONS: Kind = Kind::written(0x6D5B_51F0_076B_486D_9995_5A56_1043_F5C1);

/// `sl::AdapterInfo`.
pub const KIND_ADAPTER: Kind = Kind::written(0x0677_315F_A746_4492_9F42_CB61_42C9_C3D4);

/// `sl::FeatureRequirements`.
pub const KIND_NEEDS: Kind = Kind::written(0x6671_4097_AC6D_4BC6_8915_1E0F_55A6_B61F);

/// `sl::DLSSOptions`.
pub const KIND_DLSS_OPTIONS: Kind = Kind::written(0x6AC8_26E4_4C61_4101_A92D_638D_4210_57B8);

/// `sl::DLSSOptimalSettings`.
pub const KIND_DLSS_SIZES: Kind = Kind::written(0xEF1D_0957_FD58_4DF7_B504_8B69_D8AA_6B76);

/// `sl::kSDKVersion` of the 2.14.16 headers: major, minor and patch in
/// 16 bits each above the magic 0xFEDC.
pub const SDK: u64 = (2 << 48) | (14 << 32) | (16 << 16) | 0xFEDC;

/// `sl::kFeatureDLSS`.
pub const DLSS: u32 = 0;

/// `sl::kBufferTypeDepth`.
pub const DEPTH_BUFFER: u32 = 0;

/// `sl::kBufferTypeMotionVectors`.
pub const MOTION_BUFFER: u32 = 1;

/// `sl::kBufferTypeScalingInputColor`.
pub const COLOUR_IN_BUFFER: u32 = 3;

/// `sl::kBufferTypeScalingOutputColor`.
pub const COLOUR_OUT_BUFFER: u32 = 4;

/// `sl::kBufferTypeExposure`.
pub const EXPOSURE_BUFFER: u32 = 13;

/// `sl::kBufferTypeBiasCurrentColorHint`.
pub const BIAS_BUFFER: u32 = 29;

/// `sl::ResourceType::eTex2d`.
pub const TEXTURE_2D: u8 = 0;

/// `sl::ResourceLifecycle::eValidUntilEvaluate`.
pub const UNTIL_EVALUATE: u32 = 2;

/// `sl::Boolean::eFalse`.
pub const NO: u8 = 0;

/// `sl::Boolean::eTrue`.
pub const YES: u8 = 1;

/// `value` as an `sl::Boolean`.
pub const fn flag(value: bool) -> u8 {
    if value { YES } else { NO }
}

/// `sl::PreferenceFlags::eDisableCLStateTracking`.
pub const NO_STATE_TRACKING: u64 = 1;

/// `sl::PreferenceFlags::eDisableDebugText`.
pub const NO_DEBUG_TEXT: u64 = 1 << 1;

/// `sl::PreferenceFlags::eUseManualHooking`.
pub const MANUAL_HOOKS: u64 = 1 << 2;

/// `sl::PreferenceFlags::eUseDXGIFactoryProxy`.
pub const FACTORY_PROXY: u64 = 1 << 5;

/// `sl::PreferenceFlags::eUseFrameBasedResourceTagging`.
pub const TAGS_BY_FRAME: u64 = 1 << 7;

/// `sl::LogLevel::eDefault`.
pub const LEVEL_DEFAULT: u32 = 1;

/// `sl::LogLevel::eVerbose`.
pub const LEVEL_VERBOSE: u32 = 2;

/// `sl::LogType::eWarn`.
pub const LINE_WARNS: u32 = 1;

/// `sl::LogType::eError`.
pub const LINE_ERRS: u32 = 2;

/// `sl::RenderAPI::eD3D12`.
pub const D3D12: u32 = 1;

/// `sl::EngineType::eCustom`.
pub const ENGINE_OWN: u32 = 0;

/// `sl::DLSSMode::eMaxPerformance`.
pub const MODE_PERFORMANCE: u32 = 1;

/// `sl::DLSSMode::eBalanced`.
pub const MODE_BALANCED: u32 = 2;

/// `sl::DLSSMode::eMaxQuality`.
pub const MODE_QUALITY: u32 = 3;

/// `sl::DLSSMode::eUltraPerformance`.
pub const MODE_ULTRA_PERFORMANCE: u32 = 4;

/// `sl::DLSSMode::eUltraQuality`.
pub const MODE_ULTRA_QUALITY: u32 = 5;

/// `sl::DLSSMode::eDLAA`.
pub const MODE_DLAA: u32 = 6;

/// `sl::FeatureRequirementFlags::eVSyncOffRequired`.
pub const NEEDS_NO_VSYNC: u32 = 1 << 3;

/// `sl::FeatureRequirementFlags::eHardwareSchedulingRequired`.
pub const NEEDS_SCHEDULING: u32 = 1 << 4;

/// Wide folder names and how many.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Folders {
    /// The names.
    pub names: *const *const u16,
    /// How many.
    pub count: u32,
}

/// The features to load, how many, and NVIDIA's id of the application.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Loaded {
    /// The features.
    pub features: *const u32,
    /// How many.
    pub count: u32,
    /// NVIDIA's id of the application, 0 for none.
    pub application: u32,
}

/// `sl::Preferences`, version 1.
#[repr(C)]
#[derive(Debug)]
pub struct Preferences {
    /// The chain's opening.
    pub head: Head,
    /// Whether a console window shows the library's log.
    pub console: bool,
    /// How much the library logs.
    pub level: u32,
    /// The folders its plugins are looked for in.
    pub plugins: Folders,
    /// The folder its log and NGX's data go to, none for no log file.
    pub log_folder: *const u16,
    /// A memory allocator of the application's and its release, none.
    pub memory: [*const c_void; 2],
    /// The log callback: a line's type and its text.
    pub log_line: Option<unsafe extern "C" fn(u32, *const c_char)>,
    /// The preference flags.
    pub flags: u64,
    /// What it loads.
    pub load: Loaded,
    /// The engine's type.
    pub engine: u32,
    /// The engine's version.
    pub engine_version: *const c_char,
    /// The project's id, a GUID's text.
    pub project: *const c_char,
    /// The rendering interface.
    pub render_api: u32,
}

/// `sl::Resource`, version 1: for Direct3D 12 the resource and its state
/// are what count, the rest asked of the resource when 0.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Resource {
    /// The chain's opening.
    pub head: Head,
    /// Its type.
    pub kind: u8,
    /// The `ID3D12Resource`.
    pub native: *mut c_void,
    /// Memory and a view, for Vulkan only.
    pub vulkan: [*mut c_void; 2],
    /// The state it is in.
    pub state: u32,
    /// Its width, height, format, levels and layers.
    pub shape: [u32; 5],
    /// Its card address, for buffers.
    pub address: u64,
    /// Creation flags and usage, for Vulkan only.
    pub vulkan_bits: [u32; 2],
    /// The library's own flags, and room kept.
    pub own: [u16; 2],
}

impl Resource {
    /// The 2D texture `native` in the PC state `state`.
    pub const fn texture(native: *mut c_void, state: u32) -> Self {
        Self {
            head: Head::of(KIND_RESOURCE, 1),
            kind: TEXTURE_2D,
            native,
            vulkan: [std::ptr::null_mut(); 2],
            state,
            shape: [0; 5],
            address: 0,
            vulkan_bits: [0; 2],
            own: [0; 2],
        }
    }
}

/// `sl::Extent`: the part of a resource that counts, all of it when
/// empty: top, left, width and height.
pub type Extent = [u32; 4];

/// `sl::ResourceTag`, version 1: a resource named as one of the buffers
/// a feature reads or writes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Tag {
    /// The chain's opening.
    pub head: Head,
    /// The resource.
    pub resource: *mut Resource,
    /// Which buffer it is.
    pub buffer: u32,
    /// How long the tag holds.
    pub lifecycle: u32,
    /// The part that counts.
    pub extent: Extent,
}

/// `sl::float4x4`: four rows of four.
pub type Matrix = [[f32; 4]; 4];

/// `sl::Constants`, version 2: one frame's camera for one viewport.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Constants {
    /// The chain's opening.
    pub head: Head,
    /// View to clip, clip to view, clip to the lens's clip, this frame's
    /// clip to the last one's, and back.
    pub matrices: [Matrix; 5],
    /// The jitter in render pixels, what the motion vectors are multiplied
    /// by, and the pinhole's offset.
    pub offsets: [[f32; 2]; 3],
    /// The camera's place, and its up, right and forward directions.
    pub axes: [[f32; 3]; 4],
    /// The near and far planes, the vertical field of view, width over
    /// height, and what marks a motion vector with no value.
    pub planes: [f32; 5],
    /// Whether depth is 1 near, the camera's motion is in the vectors, the
    /// vectors are 3D, the history starts again, the projection is
    /// orthographic, the vectors are dilated, and they carry the jitter.
    pub switches: [u8; 7],
    /// The least relative separation of objects in linear depth.
    pub separation: f32,
}

/// [`Constants::switches`]: depth 1 near.
pub const INVERTED: usize = 0;

/// The camera's motion in the vectors.
pub const CAMERA_IN_VECTORS: usize = 1;

/// The history starts again.
pub const RESET: usize = 3;

/// The vectors carry the jitter.
pub const JITTERED: usize = 6;

/// `sl::ViewportHandle`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Viewport {
    /// The chain's opening.
    pub head: Head,
    /// Its number.
    pub number: u32,
}

impl Viewport {
    /// Viewport `number`.
    pub const fn numbered(number: u32) -> Self {
        Self {
            head: Head::of(KIND_VIEWPORT, 1),
            number,
        }
    }
}

/// `sl::Version`: major, minor and build.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Version(pub [u32; 3]);

impl std::fmt::Display for Version {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, build] = self.0;
        write!(out, "{major}.{minor}.{build}")
    }
}

/// `sl::FeatureVersion`: a feature's plugin and NGX versions.
#[repr(C)]
#[derive(Debug)]
pub struct Versions {
    /// The chain's opening.
    pub head: Head,
    /// The Streamline plugin's and NGX's.
    pub pair: [Version; 2],
}

/// `sl::AdapterInfo`: the card a feature is asked of, by its locally
/// unique id.
#[repr(C)]
#[derive(Debug)]
pub struct Adapter {
    /// The chain's opening.
    pub head: Head,
    /// The id's bytes.
    pub luid: *const u8,
    /// How many bytes.
    pub luid_bytes: u32,
    /// A Vulkan device, none.
    pub vulkan: *mut c_void,
}

/// `sl::FeatureRequirements`, version 2, as far as its versions; the
/// Vulkan part after them is kept as room.
#[repr(C)]
#[derive(Debug)]
pub struct Needs {
    /// The chain's opening.
    pub head: Head,
    /// The requirement flags.
    pub flags: u32,
    /// Threads, viewports and tags it takes at most or needs.
    pub counts: [u32; 3],
    /// The buffer types of the tags it needs.
    pub tags: *const u32,
    /// Windows found and needed, then the driver found and needed.
    pub versions: [Version; 4],
    /// The Vulkan part, not read.
    pub vulkan: [u64; 10],
}

impl Needs {
    /// Empty, to be filled.
    pub const fn empty() -> Self {
        Self {
            head: Head::of(KIND_NEEDS, 2),
            flags: 0,
            counts: [0; 3],
            tags: std::ptr::null(),
            versions: [Version([0; 3]); 4],
            vulkan: [0; 10],
        }
    }
}

/// `sl::DLSSOptions`, version 3.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DlssOptions {
    /// The chain's opening.
    pub head: Head,
    /// The mode.
    pub mode: u32,
    /// The output's width and height.
    pub output: [u32; 2],
    /// Sharpening, the exposure the colour was drawn with, and what the
    /// exposure is multiplied by.
    pub exposure: [f32; 3],
    /// Whether the colour is high dynamic range.
    pub hdr: u8,
    /// The debug indicator's axes turned round.
    pub indicator: [u8; 2],
    /// The model for DLAA, Quality, Balanced, Performance, Ultra
    /// Performance and Ultra Quality.
    pub models: [u32; 6],
    /// Whether DLSS works out the exposure itself.
    pub own_exposure: u8,
    /// Whether alpha is upscaled too.
    pub alpha: u8,
}

impl DlssOptions {
    /// Mode `mode` for an output of `output`, model `model` for every
    /// mode, the rest as the header's defaults.
    pub const fn at(mode: u32, output: [u32; 2], model: u32) -> Self {
        Self {
            head: Head::of(KIND_DLSS_OPTIONS, 3),
            mode,
            output,
            exposure: [0.0, 1.0, 1.0],
            hdr: YES,
            indicator: [NO; 2],
            models: [model; 6],
            own_exposure: NO,
            alpha: NO,
        }
    }
}

/// `sl::DLSSOptimalSettings`: the render size DLSS wants for a mode and
/// the range it takes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DlssSizes {
    /// The chain's opening.
    pub head: Head,
    /// The size it wants.
    pub best: [u32; 2],
    /// The sharpness it would use.
    pub sharpness: f32,
    /// The least size it takes.
    pub least: [u32; 2],
    /// The most.
    pub most: [u32; 2],
}

impl DlssSizes {
    /// Empty, to be filled.
    pub const fn empty() -> Self {
        Self {
            head: Head::of(KIND_DLSS_SIZES, 1),
            best: [0; 2],
            sharpness: 0.0,
            least: [0; 2],
            most: [0; 2],
        }
    }
}

/// `sl::DLSSGOptions`.
pub const KIND_GENERATION_OPTIONS: Kind = Kind::written(0xFAC5_F1CB_2DFD_4F36_A1E6_3A9E_8652_56C5);

/// `sl::DLSSGState`.
pub const KIND_GENERATION_STATE: Kind = Kind::written(0xCC8A_C8E1_A179_44F5_97FA_E741_12F9_BC61);

/// `sl::ReflexOptions`.
pub const KIND_REFLEX_OPTIONS: Kind = Kind::written(0xF03A_F81A_6D0B_4902_A651_C496_5E21_5434);

/// `sl::kFeatureReflex`.
pub const REFLEX: u32 = 3;

/// `sl::kFeaturePCL`, the latency markers.
pub const MARKERS: u32 = 4;

/// `sl::kFeatureDLSS_G`.
pub const GENERATION: u32 = 1000;

/// `sl::kBufferTypeHUDLessColor`.
pub const HUDLESS_BUFFER: u32 = 2;

/// `sl::kBufferTypeUIColorAndAlpha`.
pub const INTERFACE_BUFFER: u32 = 23;

/// `sl::kBufferTypeBackbuffer`: tagged with no resource, its extent the part
/// of the back buffer the picture fills; frame generation copies the rest
/// to generated frames unchanged.
pub const BACK_BUFFER: u32 = 53;

/// `sl::ResourceLifecycle::eValidUntilPresent`.
pub const UNTIL_PRESENT: u32 = 1;

/// `sl::DLSSGMode::eOff`.
pub const GENERATION_OFF: u32 = 0;

/// `sl::DLSSGMode::eOn`.
pub const GENERATION_ON: u32 = 1;

/// `sl::DLSSGFlags::eRetainResourcesWhenOff`.
pub const GENERATION_KEEPS_WHEN_OFF: u32 = 1 << 3;

/// `sl::ReflexMode::eLowLatency`.
pub const REFLEX_LOW_LATENCY: u32 = 1;

/// `sl::ReflexMode::eLowLatencyWithBoost`: the card's clocks held up too.
pub const REFLEX_LOW_LATENCY_BOOST: u32 = 2;

/// `sl::PCLMarker::eSimulationStart`.
pub const SIMULATION_START: u32 = 0;

/// `sl::PCLMarker::eSimulationEnd`.
pub const SIMULATION_END: u32 = 1;

/// `sl::PCLMarker::eRenderSubmitStart`.
pub const RENDER_SUBMIT_START: u32 = 2;

/// `sl::PCLMarker::eRenderSubmitEnd`.
pub const RENDER_SUBMIT_END: u32 = 3;

/// `sl::PCLMarker::ePresentStart`.
pub const PRESENT_START: u32 = 4;

/// `sl::PCLMarker::ePresentEnd`.
pub const PRESENT_END: u32 = 5;

/// `sl::Boolean::eInvalid`.
pub const UNSET: u8 = 2;

/// `PFunOnAPIErrorCallback`: what a present returned, passed by reference.
pub type PresentFailed = unsafe extern "C" fn(*const i32);

/// `sl::DLSSGOptions`, version 5.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GenerationOptions {
    /// The chain's opening.
    pub head: Head,
    /// The mode.
    pub mode: u32,
    /// Frames generated for each rendered one.
    pub generated: u32,
    /// The flags.
    pub flags: u32,
    /// The dynamic resolution's width and height, none.
    pub dynamic: [u32; 2],
    /// The swap chain's back buffers.
    pub back_buffers: u32,
    /// The motion vectors' and depth's width and height, asked of their
    /// tags when 0.
    pub inputs: [u32; 2],
    /// The colour's width and height.
    pub colour: [u32; 2],
    /// The colour's, motion vectors', depth's, frame without its interface's
    /// and interface's formats, asked of their tags when 0.
    pub formats: [u32; 5],
    /// Told what a present that failed returned.
    pub failed: Option<PresentFailed>,
    /// Whether the camera's matrices come from Reflex, unset.
    pub reflex_matrices: u8,
    /// How the generation's work shares the queue.
    pub parallelism: u32,
    /// Whether the interface is put back over generated frames.
    pub recompose: u8,
    /// The frame rate dynamic generation aims at, none.
    pub target_rate: f32,
}

impl GenerationOptions {
    /// Mode `mode`, one frame generated, the rest as the header's defaults.
    pub const fn of(mode: u32) -> Self {
        Self {
            head: Head::of(KIND_GENERATION_OPTIONS, 5),
            mode,
            generated: 1,
            flags: 0,
            dynamic: [0; 2],
            back_buffers: 0,
            inputs: [0; 2],
            colour: [0; 2],
            formats: [0; 5],
            failed: None,
            reflex_matrices: UNSET,
            parallelism: 0,
            recompose: NO,
            target_rate: 0.0,
        }
    }
}

/// `sl::DLSSGState`, version 4.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GenerationState {
    /// The chain's opening.
    pub head: Head,
    /// The card memory it estimates it takes, in bytes.
    pub card_bytes: u64,
    /// Its status flags, 0 when all is well.
    pub status: u32,
    /// The least width or height it runs at.
    pub least_side: u32,
    /// Frames it presented since it was last asked.
    pub presented: u32,
    /// The most frames it generates for each rendered one.
    pub most_generated: u32,
    /// Room kept.
    pub kept: u8,
    /// Whether vertical sync can run with it.
    pub vsync: u8,
    /// The fence its processing of a present's inputs signals.
    pub inputs_fence: *mut c_void,
    /// The value it signalled for the last present.
    pub inputs_value: u64,
    /// Whether dynamic generation runs here.
    pub dynamic: u8,
}

impl GenerationState {
    /// Empty, to be filled.
    pub const fn empty() -> Self {
        Self {
            head: Head::of(KIND_GENERATION_STATE, 4),
            card_bytes: 0,
            status: 0,
            least_side: 0,
            presented: 0,
            most_generated: 0,
            kept: 0,
            vsync: 0,
            inputs_fence: std::ptr::null_mut(),
            inputs_value: 0,
            dynamic: 0,
        }
    }
}

/// `sl::ReflexOptions`, version 1.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ReflexOptions {
    /// The chain's opening.
    pub head: Head,
    /// The mode.
    pub mode: u32,
    /// A frame limit in microseconds, none.
    pub limit_us: u32,
    /// Whether the markers tune it.
    pub tune_by_markers: bool,
    /// The key its latency flash watches, none.
    pub key: u16,
    /// The thread that sends that key, none.
    pub thread: u32,
}

impl ReflexOptions {
    /// `mode`, [`REFLEX_LOW_LATENCY`] or [`REFLEX_LOW_LATENCY_BOOST`],
    /// nothing else.
    pub const fn of(mode: u32) -> Self {
        Self {
            head: Head::of(KIND_REFLEX_OPTIONS, 1),
            mode,
            limit_us: 0,
            tune_by_markers: false,
            key: 0,
            thread: 0,
        }
    }
}

/// An `sl::FrameToken`, which only the library reads.
pub type Token = c_void;

/// `sl::Result::eWarnOutOfVRAM`: the feature ran and recorded its work, and
/// the card's memory was found over its budget after.
pub const WARN_OUT_OF_VRAM: i32 = 39;

/// The name `sl_result.h` gives the `sl::Result` `code`.
pub const fn result(code: i32) -> &'static str {
    match code {
        0 => "eOk",
        1 => "eErrorIO",
        2 => "eErrorDriverOutOfDate",
        3 => "eErrorOSOutOfDate",
        4 => "eErrorOSDisabledHWS",
        5 => "eErrorDeviceNotCreated",
        6 => "eErrorNoSupportedAdapterFound",
        7 => "eErrorAdapterNotSupported",
        8 => "eErrorNoPlugins",
        9 => "eErrorVulkanAPI",
        10 => "eErrorDXGIAPI",
        11 => "eErrorD3DAPI",
        12 => "eErrorNRDAPI",
        13 => "eErrorNVAPI",
        14 => "eErrorReflexAPI",
        15 => "eErrorNGXFailed",
        16 => "eErrorJSONParsing",
        17 => "eErrorMissingProxy",
        18 => "eErrorMissingResourceState",
        19 => "eErrorInvalidIntegration",
        20 => "eErrorMissingInputParameter",
        21 => "eErrorNotInitialized",
        22 => "eErrorComputeFailed",
        23 => "eErrorInitNotCalled",
        24 => "eErrorExceptionHandler",
        25 => "eErrorInvalidParameter",
        26 => "eErrorMissingConstants",
        27 => "eErrorDuplicatedConstants",
        28 => "eErrorMissingOrInvalidAPI",
        29 => "eErrorCommonConstantsMissing",
        30 => "eErrorUnsupportedInterface",
        31 => "eErrorFeatureMissing",
        32 => "eErrorFeatureNotSupported",
        33 => "eErrorFeatureMissingHooks",
        34 => "eErrorFeatureFailedToLoad",
        35 => "eErrorFeatureWrongPriority",
        36 => "eErrorFeatureMissingDependency",
        37 => "eErrorFeatureManagerInvalidState",
        38 => "eErrorInvalidState",
        39 => "eWarnOutOfVRAM",
        _ => "an unknown result",
    }
}
