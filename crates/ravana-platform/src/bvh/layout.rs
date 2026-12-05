//! The structures the game hands the console's structure builder, spec 15
//! 7.1, laid out as the game lays them out; their sizes and offsets are
//! checked when this is built.

use std::mem::{offset_of, size_of};

/// A top level.
pub const TOP_LEVEL: u32 = 0;

/// Geometries laid out one after another.
pub const ARRAY: u32 = 0;

/// Triangles.
pub const TRIANGLES: u32 = 0;

/// A structure's build inputs.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs {
    /// [`TOP_LEVEL`], or 1 for a bottom level.
    pub kind: u32,
    /// Build flags.
    pub flags: u32,
    /// Instances, or geometries.
    pub count: u32,
    /// [`ARRAY`], or 1 for an array of pointers to them.
    pub layout: u32,
    /// The instances' address for a top level, the geometries' for a
    /// bottom level.
    pub descriptions: u64,
}

/// A bottom level's triangles.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Triangles {
    /// A 3x4 transform's address, or none.
    pub transform: u64,
    /// The index format; 0 for no index buffer.
    pub index_format: u32,
    /// The vertex format.
    pub vertex_format: u32,
    /// The indices.
    pub index_count: u32,
    /// The vertices.
    pub vertex_count: u32,
    /// The index buffer's address.
    pub index_buffer: u64,
    /// The vertex buffer's address.
    pub vertex_buffer: u64,
    /// The bytes from one vertex to the next.
    pub stride: u64,
}

/// A bottom level's boxes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Boxes {
    /// How many.
    pub count: u64,
    /// Their address.
    pub address: u64,
    /// The bytes from one box to the next.
    pub stride: u64,
}

/// A geometry as triangles: its kind says whether it is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Geometry {
    /// [`TRIANGLES`], or 1 for boxes.
    pub kind: u32,
    /// Geometry flags.
    pub flags: u32,
    /// The triangles.
    pub triangles: Triangles,
}

/// A geometry as boxes, the same bytes as [`Geometry`] read the other way.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct BoxGeometry {
    /// 1 for boxes.
    pub kind: u32,
    /// Geometry flags.
    pub flags: u32,
    /// The boxes.
    pub boxes: Boxes,
    /// What triangles would hold past the boxes.
    pub rest: [u64; 3],
}

/// A build's description.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Build {
    /// The structure's address.
    pub destination: u64,
    /// What it is built from.
    pub inputs: Inputs,
    /// The structure an update starts from.
    pub source: u64,
    /// Scratch memory's address.
    pub scratch: u64,
}

/// A size the game asks a build to write.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Postbuild {
    /// Where the answer goes.
    pub destination: u64,
    /// 0 the compacted size, 1 the tools' size, 2 the serialized size and
    /// its bottom levels, 3 the current size.
    pub kind: u32,
    /// Unused.
    pub pad: u32,
}

/// One build of a batch.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Batched {
    /// The build.
    pub build: Build,
    /// The sizes asked.
    pub postbuild_count: u32,
    /// Unused.
    pub pad: u32,
    /// The sizes asked's descriptions.
    pub postbuild: u64,
    /// The console's description of the build's stream, not read.
    pub stream: [u64; 2],
}

/// The sizes a prebuild answers.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Prebuild {
    /// The structure's most bytes.
    pub result: u64,
    /// Scratch for a build.
    pub scratch: u64,
    /// Scratch for an update.
    pub update: u64,
}

/// An instance of a top level.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Instance {
    /// A 3x4 transform.
    pub transform: [f32; 12],
    /// The id in its low 24 bits, the mask in its high 8.
    pub id_and_mask: u32,
    /// The hit groups' offset in its low 24 bits, flags in its high 8.
    pub contribution_and_flags: u32,
    /// The bottom level's address.
    pub bottom: u64,
}

/// Spec 15 case 29: the sizes and offsets of 7.1, checked when built.
const _: () = {
    assert!(size_of::<Inputs>() == 0x18);
    assert!(offset_of!(Inputs, layout) == 12);
    assert!(offset_of!(Inputs, descriptions) == 16);
    assert!(size_of::<Geometry>() == 0x38);
    assert!(size_of::<BoxGeometry>() == 0x38);
    assert!(offset_of!(Geometry, triangles) == 8);
    assert!(offset_of!(Geometry, triangles) + offset_of!(Triangles, index_format) == 16);
    assert!(offset_of!(Geometry, triangles) + offset_of!(Triangles, index_count) == 24);
    assert!(offset_of!(Geometry, triangles) + offset_of!(Triangles, vertex_count) == 28);
    assert!(offset_of!(Geometry, triangles) + offset_of!(Triangles, index_buffer) == 32);
    assert!(offset_of!(Geometry, triangles) + offset_of!(Triangles, vertex_buffer) == 40);
    assert!(offset_of!(Geometry, triangles) + offset_of!(Triangles, stride) == 48);
    assert!(offset_of!(BoxGeometry, boxes) + offset_of!(Boxes, address) == 16);
    assert!(offset_of!(BoxGeometry, boxes) + offset_of!(Boxes, stride) == 24);
    assert!(size_of::<Build>() == 0x30);
    assert!(offset_of!(Build, inputs) == 8);
    assert!(offset_of!(Build, source) == 32);
    assert!(offset_of!(Build, scratch) == 40);
    assert!(size_of::<Postbuild>() == 0x10);
    assert!(offset_of!(Postbuild, kind) == 8);
    assert!(size_of::<Batched>() == 0x50);
    assert!(offset_of!(Batched, postbuild_count) == 48);
    assert!(offset_of!(Batched, postbuild) == 56);
    assert!(offset_of!(Batched, stream) == 64);
    assert!(size_of::<Prebuild>() == 0x18);
    assert!(size_of::<Instance>() == 64);
    assert!(offset_of!(Instance, id_and_mask) == 48);
    assert!(offset_of!(Instance, contribution_and_flags) == 52);
    assert!(offset_of!(Instance, bottom) == 56);
};
