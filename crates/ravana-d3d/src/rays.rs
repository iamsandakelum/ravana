//! Ray-tracing structures for programs that trace rays: a bottom level of
//! triangles and a top level of one instance of it, built on the card and
//! kept while programs trace the top level.

use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, D3D12_RAYTRACING_GEOMETRY_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC_0, D3D12_RAYTRACING_GEOMETRY_FLAG_NONE,
    D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE, D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
    D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_UAV_BARRIER, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12Device5, ID3D12GraphicsCommandList4, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use crate::error::check;
use crate::{Buffer, D3dError, D3dResult, Gpu, MemoryKind};

/// The bytes of a top level's instance.
const INSTANCE_BYTES: u64 = 64;

/// A top level of one instance of a bottom level of triangles, with what
/// both were built from, kept while programs trace it.
#[derive(Debug)]
pub struct TopLevel {
    /// The top level, in the structures' state.
    top: ID3D12Resource,
    /// The bottom level and the scratch both were built with.
    _structures: [ID3D12Resource; 3],
    /// The positions and the instance they were built from.
    _inputs: [Buffer; 2],
}

impl TopLevel {
    /// A top level of one instance, at the identity with every mask bit
    /// set, of a bottom level of `triangles`, each three positions of three
    /// floats, all opaque, built on `gpu`.
    ///
    /// # Errors
    ///
    /// Returns an error when the card answers no DXR or refuses a buffer or
    /// a build.
    pub fn of_triangles(gpu: &mut Gpu, triangles: &[[f32; 9]]) -> D3dResult<Self> {
        Self::of_geometries(gpu, &[(triangles, true)])
    }

    /// A top level of one instance, at the identity with every mask bit
    /// set, of a bottom level of a geometry for each of `geometries`, in
    /// order: its triangles, each three positions of three floats, and
    /// whether they are opaque, built on `gpu`. A query sees a triangle's
    /// geometry by its place here and the triangle by its place in it.
    ///
    /// # Errors
    ///
    /// Returns an error when the card answers no DXR or refuses a buffer or
    /// a build.
    pub fn of_geometries(gpu: &mut Gpu, geometries: &[(&[[f32; 9]], bool)]) -> D3dResult<Self> {
        let device: ID3D12Device5 = check("cast", gpu.device().cast())?;
        let floats: Vec<u8> = geometries
            .iter()
            .flat_map(|(triangles, _)| triangles.iter().flatten())
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let bytes =
            u64::try_from(floats.len().max(12)).map_err(|_| D3dError::Range("positions"))?;
        let positions = Buffer::committed(gpu, MemoryKind::Upload, bytes, false)?;
        if !positions.write(0, &floats) {
            return Err(D3dError::Range("triangle positions"));
        }
        let mut start = positions.gpu_address();
        let mut descriptions = Vec::with_capacity(geometries.len());
        for &(triangles, opaque) in geometries {
            let vertices =
                u32::try_from(triangles.len() * 3).map_err(|_| D3dError::Range("vertices"))?;
            descriptions.push(D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: if opaque {
                    D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE
                } else {
                    D3D12_RAYTRACING_GEOMETRY_FLAG_NONE
                },
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        Transform3x4: 0,
                        IndexFormat: DXGI_FORMAT_UNKNOWN,
                        VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                        IndexCount: 0,
                        VertexCount: vertices,
                        IndexBuffer: 0,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: start,
                            StrideInBytes: 12,
                        },
                    },
                },
            });
            start += 12 * u64::from(vertices);
        }
        let count = u32::try_from(descriptions.len()).map_err(|_| D3dError::Range("geometries"))?;
        let bottom_inputs = inputs(
            false,
            count,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: descriptions.as_ptr(),
            },
        );
        let bottom_sizes = sizes(&device, &bottom_inputs);
        let bottom = made(
            gpu,
            bottom_sizes.ResultDataMaxSizeInBytes,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        )?;
        let instance = Buffer::committed(gpu, MemoryKind::Upload, INSTANCE_BYTES, false)?;
        if !instance.write(0, &instance_bytes(unsafe { bottom.GetGPUVirtualAddress() })) {
            return Err(D3dError::Range("instance"));
        }
        let top_inputs = inputs(
            true,
            1,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: instance.gpu_address(),
            },
        );
        let top_sizes = sizes(&device, &top_inputs);
        let top = made(
            gpu,
            top_sizes.ResultDataMaxSizeInBytes,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        )?;
        let bottom_scratch = made(
            gpu,
            bottom_sizes.ScratchDataSizeInBytes,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )?;
        let top_scratch = made(
            gpu,
            top_sizes.ScratchDataSizeInBytes,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )?;
        built(
            gpu,
            &[
                (bottom_inputs, &bottom, &bottom_scratch),
                (top_inputs, &top, &top_scratch),
            ],
        )?;
        Ok(Self {
            top,
            _structures: [bottom, bottom_scratch, top_scratch],
            _inputs: [positions, instance],
        })
    }

    /// Its card address, which a root view gives programs.
    pub fn gpu_address(&self) -> u64 {
        unsafe { self.top.GetGPUVirtualAddress() }
    }
}

/// Builds on `gpu` each structure of `builds`, its inputs, where it goes
/// and its scratch, in order, each waited for before the next.
///
/// # Errors
///
/// Returns an error when the list takes no builds or does not run.
fn built(
    gpu: &mut Gpu,
    builds: &[(
        D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
        &ID3D12Resource,
        &ID3D12Resource,
    )],
) -> D3dResult<()> {
    let mut cast = Ok(());
    gpu.run(|commands| {
        let list: ID3D12GraphicsCommandList4 = match commands.list().cast() {
            Ok(list) => list,
            Err(error) => {
                cast = Err(error);
                return;
            }
        };
        for (inputs, into, scratch) in builds {
            let description = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: unsafe { into.GetGPUVirtualAddress() },
                Inputs: *inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: unsafe { scratch.GetGPUVirtualAddress() },
            };
            unsafe { list.BuildRaytracingAccelerationStructure(&raw const description, None) };
            unsafe { list.ResourceBarrier(&[every_access()]) };
        }
    })?;
    check("cast", cast)
}

/// The inputs of a structure of `count` items, a top level's or a bottom
/// level's.
fn inputs(
    top: bool,
    count: u32,
    items: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: if top {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        },
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
        NumDescs: count,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: items,
    }
}

/// The sizes `device` gives a structure of `inputs`.
fn sizes(
    device: &ID3D12Device5,
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &raw mut info) };
    info
}

/// A buffer of the card's own memory of `size` bytes that shaders may
/// write, in `state`.
fn made(gpu: &Gpu, size: u64, state: D3D12_RESOURCE_STATES) -> D3dResult<ID3D12Resource> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    let mut resource: Option<ID3D12Resource> = None;
    check("CreateCommittedResource", unsafe {
        gpu.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            state,
            None,
            &raw mut resource,
        )
    })?;
    resource.ok_or(D3dError::Range("structure buffer"))
}

/// The 64 bytes of an instance of the bottom level at card address
/// `bottom`: the identity transform, id 0, every mask bit, no flags.
fn instance_bytes(bottom: u64) -> [u8; 64] {
    let mut bytes = [0_u8; 64];
    for at in [0, 20, 40] {
        bytes[at..at + 4].copy_from_slice(&1.0_f32.to_le_bytes());
    }
    bytes[51] = 0xFF;
    bytes[56..].copy_from_slice(&bottom.to_le_bytes());
    bytes
}

/// A wait for every unordered access, structure builds among them.
fn every_access() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: ManuallyDrop::new(None),
            }),
        },
    }
}
