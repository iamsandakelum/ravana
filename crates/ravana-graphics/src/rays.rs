//! The PC's answers for the console's ray-tracing structures, spec 15
//! 3.3.2 and 3.5.3: a structure's shape as the host sizes it, and the size
//! the host device gives it when it answers DXR.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_FEATURE_D3D12_OPTIONS5, D3D12_FEATURE_DATA_D3D12_OPTIONS5,
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, D3D12_RAYTRACING_GEOMETRY_AABBS_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_DESC_0,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
    D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
    D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES, D3D12_RAYTRACING_TIER, D3D12_RAYTRACING_TIER_1_0,
    D3D12_RAYTRACING_TIER_1_1, ID3D12Device5,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_UNKNOWN,
};
use windows::core::Interface;

use crate::host;
use ravana_core::switches::{Flag, Rule};

/// What a structure's size and place are multiples of, in bytes.
pub const ALIGNMENT: u64 = 256;

/// The build flags the host knows: update allowed, compaction allowed,
/// fast trace, fast build, least memory, an update.
const HOST_FLAGS: u32 = 0x3F;

/// The fast trace and fast build flags, which the host takes one at a time.
const FAST_TRACE_AND_BUILD: u32 = 0x0C;

/// The fast build flag.
const FAST_BUILD: u32 = 0x08;

/// The fast trace flag.
const FAST_TRACE: u32 = 0x04;

/// `RAVANA_RT_FAST_TRACE`, off unless 1: top levels are built for the
/// fastest traces. The game builds its top levels every frame, and on an
/// RTX 5070 Laptop the slower build cost more than the traces saved.
static FAST_TRACE_TOPS: Flag = Flag::new("RAVANA_RT_FAST_TRACE", Rule::OnlyIfOne);

/// The least memory flag, which builds a structure smaller at some cost to
/// its build and its traces.
const MINIMIZE_MEMORY: u32 = 0x10;

/// The update flag, which changes how a structure is built but not its
/// size, and is left out of a size's question.
const PERFORM_UPDATE: u32 = 0x20;

/// A bottom level's geometry as the host sizes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Geometry {
    /// Triangles: their indices, none when they have no index buffer, and
    /// their vertices.
    Triangles {
        /// The indices, three a triangle.
        indices: u32,
        /// The vertices.
        vertices: u32,
    },
    /// This many boxes.
    Boxes(u64),
}

impl Geometry {
    /// The primitives it holds: triangles, from the indices when it has
    /// any and else the vertices, or boxes.
    pub fn primitives(self) -> u64 {
        match self {
            Self::Triangles {
                indices: 0,
                vertices,
            } => u64::from(vertices) / 3,
            Self::Triangles { indices, .. } => u64::from(indices) / 3,
            Self::Boxes(boxes) => boxes,
        }
    }
}

/// What a structure holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Holds {
    /// A top level's instances.
    Instances(u32),
    /// A bottom level's geometries, in the game's order; a place the game
    /// left without a geometry holds none.
    Geometries(Vec<Option<Geometry>>),
}

/// A structure's shape: the console's build flags and what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shape {
    /// The console's build flags.
    pub flags: u32,
    /// What it holds.
    pub holds: Holds,
}

/// The host's build flags for the console's `flags`, spec 15 3.5.5: the
/// console's own past the host's six left out, and fast build left out
/// where fast trace is asked as well, as D3D12 takes one of the two.
pub const fn host_flags(flags: u32) -> u32 {
    let flags = flags & HOST_FLAGS;
    if flags & FAST_TRACE_AND_BUILD == FAST_TRACE_AND_BUILD {
        flags & !FAST_BUILD
    } else {
        flags
    }
}

/// The host's build flags for the console's `flags` of a top level when
/// `top`, else of a bottom level, as the host builds it: [`host_flags`],
/// a top level built for the fastest traces in place of a fast build
/// (`RAVANA_RT_FAST_TRACE`), as every ray of every traced pass walks it
/// and its build is a small part of the frame, and a bottom level with
/// the least memory where structures take it (`structures::minimized`). A
/// structure's size told the title is asked with these, so the title's own
/// memory for structures holds it as built.
pub(crate) fn built_flags(flags: u32, top: bool) -> u32 {
    built_flags_for(
        flags,
        top,
        crate::structures::minimized(),
        FAST_TRACE_TOPS.on(),
    )
}

/// [`built_flags`] with `minimized` saying whether bottom levels take the
/// least memory and `fast_tops` whether top levels are built for the
/// fastest traces.
pub(crate) const fn built_flags_for(
    flags: u32,
    top: bool,
    minimized: bool,
    fast_tops: bool,
) -> u32 {
    let flags = host_flags(flags);
    if top && fast_tops {
        (flags & !FAST_BUILD) | FAST_TRACE
    } else if minimized && !top {
        flags | MINIMIZE_MEMORY
    } else {
        flags
    }
}

/// `size` up to a multiple of [`ALIGNMENT`], at least one.
pub const fn aligned(size: u64) -> u64 {
    let size = if size == 0 { 1 } else { size };
    size.div_ceil(ALIGNMENT) * ALIGNMENT
}

/// The host device as DXR's and the tier it answers, when it answers tier
/// 1.0 or more; found once.
fn answered() -> Option<&'static (ID3D12Device5, D3D12_RAYTRACING_TIER)> {
    static DXR: OnceLock<Option<(ID3D12Device5, D3D12_RAYTRACING_TIER)>> = OnceLock::new();
    DXR.get_or_init(|| {
        let device = host::host()?.device().cast::<ID3D12Device5>().ok()?;
        let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
        let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS5>()).ok()?;
        let pointer = (&raw mut data).cast::<c_void>();
        unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, pointer, size) }.ok()?;
        (data.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_0.0)
            .then_some((device, data.RaytracingTier))
    })
    .as_ref()
}

/// The host device as DXR's, when it answers tier 1.0 or more.
fn dxr() -> Option<&'static ID3D12Device5> {
    answered().map(|(device, _)| device)
}

/// The host device as DXR's when it answers tier 1.1 or more, which
/// builds the title's structures on the host and traces its rays there.
pub fn dxr_1_1() -> Option<&'static ID3D12Device5> {
    answered()
        .filter(|(_, tier)| tier.0 >= D3D12_RAYTRACING_TIER_1_1.0)
        .map(|(device, _)| device)
}

/// `geometry` as the host builds it, with 32-bit float positions and
/// 32-bit indices and no memory named, as nothing of the game's is read
/// for its size.
fn described(geometry: Geometry) -> D3D12_RAYTRACING_GEOMETRY_DESC {
    match geometry {
        Geometry::Triangles { indices, vertices } => D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    IndexFormat: if indices == 0 {
                        DXGI_FORMAT_UNKNOWN
                    } else {
                        DXGI_FORMAT_R32_UINT
                    },
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: indices / 3 * 3,
                    VertexCount: vertices,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: 0,
                        StrideInBytes: 12,
                    },
                    ..D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC::default()
                },
            },
            ..D3D12_RAYTRACING_GEOMETRY_DESC::default()
        },
        Geometry::Boxes(boxes) => D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                AABBs: D3D12_RAYTRACING_GEOMETRY_AABBS_DESC {
                    AABBCount: boxes,
                    AABBs: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: 0,
                        StrideInBytes: 32,
                    },
                },
            },
            ..D3D12_RAYTRACING_GEOMETRY_DESC::default()
        },
    }
}

/// Whether `geometries` are all triangles or all boxes, as one bottom
/// level's must be for the host.
fn one_kind(geometries: &[Option<Geometry>]) -> bool {
    let mut kinds = geometries
        .iter()
        .flatten()
        .map(|geometry| matches!(geometry, Geometry::Boxes(_)));
    kinds
        .next()
        .is_none_or(|first| kinds.all(|boxes| boxes == first))
}

/// The sizes the host device gives a structure of `shape`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSizes {
    /// Its most bytes.
    pub result: u64,
    /// The scratch of a build.
    pub scratch: u64,
    /// The scratch of an update.
    pub update: u64,
}

/// The size the host device gives a structure of `shape`, up to a
/// multiple of [`ALIGNMENT`], spec 15 3.5.3; none as [`host_sizes`] says.
pub fn host_size(shape: &Shape) -> Option<u64> {
    host_sizes(shape).map(|sizes| sizes.result)
}

/// The sizes the host device gives a structure of `shape`, its most bytes
/// and the scratch of a build and of an update, each up to a multiple of
/// [`ALIGNMENT`]; none when the host device answers no DXR, or for a
/// bottom level of triangles and boxes together, which it does not build.
pub fn host_sizes(shape: &Shape) -> Option<HostSizes> {
    if let Holds::Geometries(geometries) = &shape.holds
        && !one_kind(geometries)
    {
        return None;
    }
    let device = dxr()?;
    let geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC> = match &shape.holds {
        Holds::Instances(_) => Vec::new(),
        Holds::Geometries(geometries) => geometries
            .iter()
            .flatten()
            .copied()
            .map(described)
            .collect(),
    };
    let (kind, count, descriptions) = match &shape.holds {
        Holds::Instances(instances) => (
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            *instances,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: 0 },
        ),
        Holds::Geometries(_) => (
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            u32::try_from(geometries.len()).ok()?,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: geometries.as_ptr(),
            },
        ),
    };
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: kind,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(
            i32::try_from(
                built_flags(shape.flags, matches!(shape.holds, Holds::Instances(_)))
                    & !PERFORM_UPDATE,
            )
            .ok()?,
        ),
        NumDescs: count,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: descriptions,
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        device.GetRaytracingAccelerationStructurePrebuildInfo(&raw const inputs, &raw mut info);
    }
    Some(HostSizes {
        result: aligned(info.ResultDataMaxSizeInBytes),
        scratch: aligned(info.ScratchDataSizeInBytes),
        update: aligned(info.UpdateScratchDataSizeInBytes),
    })
}

#[cfg(test)]
mod tests {
    use super::{Geometry, aligned, host_flags, one_kind};

    /// Spec 15 3.5.5's flags: the console's own bit past the host's six
    /// goes, and fast build goes where fast trace is asked as well, so
    /// 0x7F gives 0x37 and 0x0C gives 0x04.
    #[test]
    fn flags_the_host_takes() {
        assert_eq!(host_flags(0x7F), 0x37);
        assert_eq!(host_flags(0x0C), 0x04);
        assert_eq!(host_flags(0x08), 0x08);
        assert_eq!(host_flags(0x22), 0x22);
    }

    /// Spec 15 case 32's sizes: up to a multiple of 256, never below it,
    /// so 70,000 is told as 70,144 and 100 as 256.
    #[test]
    fn sizes_align() {
        assert_eq!(aligned(70_000), 70_144);
        assert_eq!(aligned(100), 256);
        assert_eq!(aligned(0), 256);
        assert_eq!(aligned(256), 256);
        assert_eq!(aligned(132_224), 132_352);
    }

    /// A bottom level holds geometries of one kind, places left empty
    /// aside.
    #[test]
    fn one_kind_a_level() {
        let triangles = Some(Geometry::Triangles {
            indices: 3,
            vertices: 3,
        });
        let boxes = Some(Geometry::Boxes(2));
        assert!(one_kind(&[]));
        assert!(one_kind(&[triangles, None, triangles]));
        assert!(one_kind(&[None, boxes, boxes]));
        assert!(!one_kind(&[triangles, boxes]));
    }

    /// Triangles count from their indices when they have any, else from
    /// their vertices; boxes count one each.
    #[test]
    fn primitives_count() {
        assert_eq!(
            Geometry::Triangles {
                indices: 1_800,
                vertices: 9
            }
            .primitives(),
            600
        );
        assert_eq!(
            Geometry::Triangles {
                indices: 0,
                vertices: 1_203
            }
            .primitives(),
            401
        );
        assert_eq!(Geometry::Boxes(5).primitives(), 5);
    }
}
