//! A host pipeline's root signature, spec 09 3.10, built from its stages'
//! translations in stage order. A stage's user data are 32-bit constants
//! at `b0` of space 0, seen by that stage alone; the title's root views go
//! to space 1 at their slots: CBVs as root CBVs, SRVs and UAVs as tables of
//! one view, as a root descriptor has no size and a fetch past a buffer's
//! copy must read zeros, but for Ravana's own slots (the strides tables,
//! the memory directory and the faults, the tables' lists), which stay
//! root views, as all do with `RAVANA_ROOT_SRV_DIRECT` set. A pipeline one
//! of whose programs reads buffers or textures through their records takes
//! the image of the view heap, the directory, the faults and the strides
//! tables in one table of the view heap seen by every stage instead
//! ([`OWN_TABLE`]), as root views of their own would leave most of the
//! game's pipelines past 64 dwords. A pixel program's ordered views come as
//! one table of the view heap from `u0` of each of their spaces. The
//! constant buffers a program reads from its tables' entries as root
//! constant views, at their registers from `TABLE_CBVS` of space 1, come
//! after every stage's other parameters: root CBVs while the signature
//! keeps room in its 64 dwords for one table more for each stage still to
//! place, the rest of a stage's in one table of constant views, counted.
//! Its immediate samplers are static samplers of space 0 at their slots,
//! an anisotropic filter with a point mip filter blending two levels where
//! the card cannot. Both heaps are directly indexed, and graphics root
//! signatures take an input layout. Each stage keeps where its user data
//! and root views went, for the draws that bind them.

use std::ffi::c_void;

use ravana_core::switches::Text;
use ravana_programs::emit::binding::{
    DIRECTORY_SLOT, FAULTS_SLOT, IMAGE_SLOT, LISTS_SLOT, OrderedTable, ROOT_SPACE, STRIDES_SLOT,
    TABLE_CBVS, TABLE_STRIDES_SLOT, USER_SPACE,
};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::samplers::StaticSampler;
use ravana_programs::emit::translate::HostProgram;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_COMPARISON_FUNC,
    D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE, D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE,
    D3D12_DESCRIPTOR_RANGE_TYPE, D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_DESCRIPTOR_RANGE_TYPE_UAV, D3D12_DESCRIPTOR_RANGE1, D3D12_FILTER, D3D12_ROOT_CONSTANTS,
    D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE, D3D12_ROOT_DESCRIPTOR_TABLE1, D3D12_ROOT_DESCRIPTOR1,
    D3D12_ROOT_PARAMETER_TYPE, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_CBV, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
    D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER_TYPE_UAV, D3D12_ROOT_PARAMETER1,
    D3D12_ROOT_PARAMETER1_0, D3D12_ROOT_SIGNATURE_DESC1,
    D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
    D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED, D3D12_SHADER_VISIBILITY,
    D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_MESH, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_SHADER_VISIBILITY_VERTEX, D3D12_STATIC_BORDER_COLOR, D3D12_STATIC_SAMPLER_DESC,
    D3D12_TEXTURE_ADDRESS_MODE, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D12SerializeVersionedRootSignature,
};

/// Title root SRVs and UAVs bound as root views rather than one-view
/// tables, at any value.
static DIRECT: Text = Text::new("RAVANA_ROOT_SRV_DIRECT");

/// Ravana's own root SRV slots, which stay root views.
const OWN_SRVS: [u32; 4] = [STRIDES_SLOT, TABLE_STRIDES_SLOT, DIRECTORY_SLOT, LISTS_SLOT];

/// Ravana's own views a pipeline whose programs read buffers or textures
/// through their records takes in one table of the view heap, seen by every
/// stage, one descriptor each in this order, by what they give and their
/// register in the root views' space: the image of the view heap records
/// are read from, the memory directory, the fault list and the two strides
/// tables.
pub const OWN_TABLE: [(ViewKind, u32); 5] = [
    (ViewKind::Srv, IMAGE_SLOT),
    (ViewKind::Srv, DIRECTORY_SLOT),
    (ViewKind::Uav, FAULTS_SLOT),
    (ViewKind::Srv, STRIDES_SLOT),
    (ViewKind::Srv, TABLE_STRIDES_SLOT),
];

/// The dwords a root signature holds at the most.
const MOST_DWORDS: u32 = 64;

/// The table constant buffers laid out in tables of constant views for want
/// of room in their signatures, counted once per layout.
static TABLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Which stages see a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Every stage: a compute program.
    All,
    /// The vertex program.
    Vertex,
    /// The mesh program.
    Mesh,
    /// The pixel program.
    Pixel,
}

impl Visibility {
    /// D3D12's value for it.
    const fn shader(self) -> D3D12_SHADER_VISIBILITY {
        match self {
            Self::All => D3D12_SHADER_VISIBILITY_ALL,
            Self::Vertex => D3D12_SHADER_VISIBILITY_VERTEX,
            Self::Mesh => D3D12_SHADER_VISIBILITY_MESH,
            Self::Pixel => D3D12_SHADER_VISIBILITY_PIXEL,
        }
    }
}

/// What a view gives a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// A constant buffer.
    Cbv,
    /// A buffer to read.
    Srv,
    /// A buffer to read and write.
    Uav,
}

/// A root parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parameter {
    /// A stage's user data: `dwords` constants at `b0` of space 0.
    UserData {
        /// How many.
        dwords: u32,
        /// The stage seeing them.
        visibility: Visibility,
    },
    /// A title root view at `slot` of space 1, bound as a root view.
    Root {
        /// What it gives.
        kind: ViewKind,
        /// The title's root parameter it stands for, its register.
        slot: u32,
        /// The stage seeing it.
        visibility: Visibility,
    },
    /// A title root view at `slot` of space 1, bound as a table of one
    /// view.
    OneView {
        /// What it gives: an SRV or a UAV.
        kind: ViewKind,
        /// The title's root parameter it stands for, its register.
        slot: u32,
        /// The stage seeing it.
        visibility: Visibility,
    },
    /// A table of `count` constant views of a stage's tables' constant
    /// buffers, from register `first` of space 1, which its signature had no
    /// room to make root views of.
    Constants {
        /// The first register.
        first: u32,
        /// How many.
        count: u32,
        /// The stage seeing them.
        visibility: Visibility,
    },
    /// A table of the view heap from `u0` of each ordered table's space.
    Ordered {
        /// The tables' spaces.
        spaces: Vec<u32>,
        /// The stage seeing it.
        visibility: Visibility,
    },
    /// The table of Ravana's own views ([`OWN_TABLE`]), seen by every
    /// stage.
    Own,
}

/// Where a title root view went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootView {
    /// The title's root parameter.
    pub slot: u32,
    /// The host's root parameter.
    pub parameter: u32,
    /// Whether it is a table of one view rather than a root view.
    pub tabled: bool,
}

/// Where a constant buffer a stage reads from its tables' entry as a root
/// constant view went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableCbv {
    /// The table's root slot and the entry's number in it.
    pub entry: (u8, u32),
    /// The host's root parameter.
    pub parameter: u32,
    /// Its place among the views of its stage's table of constant views,
    /// where the signature had no room for a root view of it; none for a
    /// root view.
    pub tabled: Option<u32>,
}

/// Where one stage's bindings went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageRoots {
    /// The user data's parameter and its dwords.
    pub user: Option<(u32, u32)>,
    /// The title's root CBVs.
    pub cbvs: Vec<RootView>,
    /// The title's root SRVs.
    pub srvs: Vec<RootView>,
    /// The title's root UAVs.
    pub uavs: Vec<RootView>,
    /// The host top levels the stage's ray queries trace, root SRVs at
    /// their registers, each standing for its structure view.
    pub structures: Vec<RootView>,
    /// The host's instance arrays and pool of copies of the triangles its
    /// committed hits' corners are read from, root UAVs at their registers.
    pub copies: Vec<RootView>,
    /// The parameter of the ordered views' table.
    pub ordered: Option<u32>,
    /// The constant buffers of its tables' entries it reads as root
    /// constant views (`ravana_programs::emit::binding::TABLE_CBVS`).
    pub table_cbvs: Vec<TableCbv>,
    /// The parameter of the table of Ravana's own views ([`OWN_TABLE`]) it
    /// reads them through, where a program of its pipeline reads buffers
    /// through their records; none where it reads them as root views.
    pub own: Option<u32>,
}

/// A static sampler and the stage seeing it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sampler {
    /// The sampler as the host takes it.
    pub host: StaticSampler,
    /// Its register in space 0.
    pub register: u32,
    /// The stage seeing it.
    pub visibility: Visibility,
}

/// A root signature as Ravana lays it out.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The parameters, in order.
    pub parameters: Vec<Parameter>,
    /// The static samplers.
    pub samplers: Vec<Sampler>,
    /// Where each stage's bindings went, in stage order.
    pub stages: Vec<StageRoots>,
    /// Whether it is a graphics root signature.
    pub graphics: bool,
}

/// The parameter number of the next parameter of `parameters`.
fn next(parameters: &[Parameter]) -> u32 {
    u32::try_from(parameters.len()).unwrap_or(u32::MAX)
}

/// Whether title root SRVs and UAVs are root views.
pub fn direct() -> bool {
    DIRECT.get().is_some()
}

/// The layout of the root signature of `stages`, each seen by its
/// visibility, a graphics one when `graphics`; title root SRVs and UAVs
/// all root views when `direct`; samplers made for a card that filters
/// anisotropically with a point mip filter when `anisotropic_point_mip`;
/// the table of Ravana's own views first where a stage reads buffers or
/// textures through their records, every stage's own views of
/// [`OWN_TABLE`] read through it.
pub fn layout(
    stages: &[(Visibility, &HostProgram)],
    graphics: bool,
    direct: bool,
    anisotropic_point_mip: bool,
) -> Layout {
    let mut parameters = Vec::new();
    let mut samplers = Vec::new();
    let mut roots = Vec::new();
    let own = if stages
        .iter()
        .any(|(_, program)| program.finished.root_srvs.contains(&IMAGE_SLOT))
    {
        parameters.push(Parameter::Own);
        Some(0)
    } else {
        None
    };
    for &(visibility, program) in stages {
        let finished = &program.finished;
        let mut stage = StageRoots {
            own,
            ..StageRoots::default()
        };
        if finished.user_dwords > 0 {
            stage.user = Some((next(&parameters), finished.user_dwords));
            parameters.push(Parameter::UserData {
                dwords: finished.user_dwords,
                visibility,
            });
        }
        for &slot in finished.root_cbvs.iter().filter(|&&slot| slot < TABLE_CBVS) {
            stage.cbvs.push(RootView {
                slot,
                parameter: next(&parameters),
                tabled: false,
            });
            parameters.push(Parameter::Root {
                kind: ViewKind::Cbv,
                slot,
                visibility,
            });
        }
        for (kind, slots, views) in [
            (ViewKind::Srv, &finished.root_srvs, &mut stage.srvs),
            (ViewKind::Uav, &finished.root_uavs, &mut stage.uavs),
        ] {
            for &slot in slots {
                if own.is_some() && OWN_TABLE.contains(&(kind, slot)) {
                    continue;
                }
                let own = match kind {
                    ViewKind::Uav => slot == FAULTS_SLOT,
                    ViewKind::Srv | ViewKind::Cbv => OWN_SRVS.contains(&slot),
                };
                let tabled = !(own || direct);
                views.push(RootView {
                    slot,
                    parameter: next(&parameters),
                    tabled,
                });
                parameters.push(if tabled {
                    Parameter::OneView {
                        kind,
                        slot,
                        visibility,
                    }
                } else {
                    Parameter::Root {
                        kind,
                        slot,
                        visibility,
                    }
                });
            }
        }
        ray_views(finished, visibility, &mut parameters, &mut stage);
        if !finished.ordered.is_empty() {
            stage.ordered = Some(next(&parameters));
            parameters.push(Parameter::Ordered {
                spaces: finished
                    .ordered
                    .iter()
                    .map(|table: &OrderedTable| table.space)
                    .collect(),
                visibility,
            });
        }
        samplers.extend(
            (0..)
                .zip(&program.static_samplers)
                .map(|(register, sampler)| Sampler {
                    host: sampler.for_host(anisotropic_point_mip),
                    register,
                    visibility,
                }),
        );
        roots.push(stage);
    }
    place_table_cbvs(stages, &mut parameters, &mut roots);
    Layout {
        parameters,
        samplers,
        stages: roots,
        graphics,
    }
}

/// The dwords `parameter` takes of a root signature.
const fn dwords(parameter: &Parameter) -> u32 {
    match parameter {
        Parameter::UserData { dwords, .. } => *dwords,
        Parameter::Root { .. } => 2,
        Parameter::OneView { .. }
        | Parameter::Constants { .. }
        | Parameter::Ordered { .. }
        | Parameter::Own => 1,
    }
}

/// Puts after `parameters` the constant buffers each of `stages` reads from
/// its tables' entries as root constant views, at its registers from
/// [`TABLE_CBVS`] on, each kept in its stage's place of `roots`: root CBVs
/// in register order while the signature keeps room for one table more for
/// each stage still to place, the rest of a stage's in one table of
/// consecutive constant views, counted.
fn place_table_cbvs(
    stages: &[(Visibility, &HostProgram)],
    parameters: &mut Vec<Parameter>,
    roots: &mut [StageRoots],
) {
    let entries: Vec<Vec<(u32, (u8, u32))>> = stages
        .iter()
        .map(|&(_, program)| {
            program
                .finished
                .root_cbvs
                .iter()
                .filter(|&&register| register >= TABLE_CBVS)
                .filter_map(|&register| {
                    let place = usize::try_from(register - TABLE_CBVS).ok()?;
                    Some((register, *program.listed.get(place)?))
                })
                .collect()
        })
        .collect();
    let mut used: u32 = parameters.iter().map(dwords).sum();
    let mut tabled = 0;
    for (at, ((&(visibility, _), stage), wanted)) in
        stages.iter().zip(roots).zip(&entries).enumerate()
    {
        let owing = entries[at + 1..]
            .iter()
            .filter(|later| !later.is_empty())
            .count();
        let owing = u32::try_from(owing).unwrap_or(u32::MAX);
        let count = u32::try_from(wanted.len()).unwrap_or(u32::MAX);
        let mut rooted = count;
        while rooted > 0 && used + 2 * rooted + u32::from(rooted < count) + owing > MOST_DWORDS {
            rooted -= 1;
        }
        for (place, &(register, entry)) in (0..).zip(wanted) {
            if place < rooted {
                stage.table_cbvs.push(TableCbv {
                    entry,
                    parameter: next(parameters),
                    tabled: None,
                });
                parameters.push(Parameter::Root {
                    kind: ViewKind::Cbv,
                    slot: register,
                    visibility,
                });
            }
        }
        used += 2 * rooted;
        if rooted < count {
            let parameter = next(parameters);
            for (place, &(_, entry)) in (0..).zip(&wanted[usize::try_from(rooted).unwrap_or(0)..]) {
                stage.table_cbvs.push(TableCbv {
                    entry,
                    parameter,
                    tabled: Some(place),
                });
            }
            parameters.push(Parameter::Constants {
                first: TABLE_CBVS + rooted,
                count: count - rooted,
                visibility,
            });
            used += 1;
            tabled += u64::from(count - rooted);
        }
    }
    if tabled > 0 {
        TABLED.fetch_add(tabled, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The table constant buffers laid out in tables of constant views for want
/// of room in their signatures so far.
pub fn tabled_cbvs() -> u64 {
    TABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The root views of the host top levels `finished` traces and of the
/// host's copies of the triangles it reads, seen by `visibility`: SRVs and
/// UAVs at their registers, put after `parameters` and kept in `stage`.
fn ray_views(
    finished: &Finished,
    visibility: Visibility,
    parameters: &mut Vec<Parameter>,
    stage: &mut StageRoots,
) {
    let views = finished
        .structures
        .iter()
        .map(|&register| (ViewKind::Srv, register))
        .chain(
            finished
                .copies
                .iter()
                .map(|&register| (ViewKind::Uav, register)),
        );
    for (kind, register) in views {
        let view = RootView {
            slot: register,
            parameter: next(parameters),
            tabled: false,
        };
        if kind == ViewKind::Srv {
            stage.structures.push(view);
        } else {
            stage.copies.push(view);
        }
        parameters.push(Parameter::Root {
            kind,
            slot: register,
            visibility,
        });
    }
}

/// The ranges of the table parameter `parameter`, empty for one that is no
/// table.
fn ranges(parameter: &Parameter) -> Vec<D3D12_DESCRIPTOR_RANGE1> {
    let volatile = D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
        | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE;
    let range = |kind: D3D12_DESCRIPTOR_RANGE_TYPE, count: u32, register: u32, space: u32| {
        D3D12_DESCRIPTOR_RANGE1 {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: register,
            RegisterSpace: space,
            Flags: volatile,
            OffsetInDescriptorsFromTableStart: 0,
        }
    };
    match parameter {
        Parameter::OneView { kind, slot, .. } => {
            let kind = if *kind == ViewKind::Uav {
                D3D12_DESCRIPTOR_RANGE_TYPE_UAV
            } else {
                D3D12_DESCRIPTOR_RANGE_TYPE_SRV
            };
            vec![range(kind, 1, *slot, ROOT_SPACE)]
        }
        Parameter::Constants { first, count, .. } => {
            vec![range(
                D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
                *count,
                *first,
                ROOT_SPACE,
            )]
        }
        Parameter::Ordered { spaces, .. } => spaces
            .iter()
            .map(|&space| range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, u32::MAX, 0, space))
            .collect(),
        Parameter::Own => (0..)
            .zip(OWN_TABLE)
            .map(|(offset, (kind, slot))| {
                let kind = if kind == ViewKind::Uav {
                    D3D12_DESCRIPTOR_RANGE_TYPE_UAV
                } else {
                    D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                };
                D3D12_DESCRIPTOR_RANGE1 {
                    OffsetInDescriptorsFromTableStart: offset,
                    ..range(kind, 1, slot, ROOT_SPACE)
                }
            })
            .collect(),
        Parameter::UserData { .. } | Parameter::Root { .. } => Vec::new(),
    }
}

/// `parameter` as D3D12 describes it, its table's ranges being `ranges`.
fn described(parameter: &Parameter, ranges: &[D3D12_DESCRIPTOR_RANGE1]) -> D3D12_ROOT_PARAMETER1 {
    let table = || D3D12_ROOT_PARAMETER1_0 {
        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
            NumDescriptorRanges: u32::try_from(ranges.len()).unwrap_or(0),
            pDescriptorRanges: ranges.as_ptr(),
        },
    };
    let (kind, contents, visibility): (D3D12_ROOT_PARAMETER_TYPE, _, _) = match parameter {
        Parameter::UserData { dwords, visibility } => (
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: USER_SPACE,
                    Num32BitValues: *dwords,
                },
            },
            *visibility,
        ),
        Parameter::Root {
            kind,
            slot,
            visibility,
        } => (
            match kind {
                ViewKind::Cbv => D3D12_ROOT_PARAMETER_TYPE_CBV,
                ViewKind::Srv => D3D12_ROOT_PARAMETER_TYPE_SRV,
                ViewKind::Uav => D3D12_ROOT_PARAMETER_TYPE_UAV,
            },
            D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: *slot,
                    RegisterSpace: ROOT_SPACE,
                    Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                },
            },
            *visibility,
        ),
        Parameter::OneView { visibility, .. }
        | Parameter::Constants { visibility, .. }
        | Parameter::Ordered { visibility, .. } => (
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            table(),
            *visibility,
        ),
        Parameter::Own => (
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            table(),
            Visibility::All,
        ),
    };
    D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: contents,
        ShaderVisibility: visibility.shader(),
    }
}

/// `sampler` as D3D12 describes a static sampler.
fn static_sampler(sampler: &Sampler) -> D3D12_STATIC_SAMPLER_DESC {
    let code = |value: u32| value.cast_signed();
    let fields = &sampler.host;
    let [u, v, w] = fields
        .address
        .map(|mode| D3D12_TEXTURE_ADDRESS_MODE(code(mode)));
    D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER(code(fields.filter)),
        AddressU: u,
        AddressV: v,
        AddressW: w,
        MipLODBias: fields.mip_lod_bias,
        MaxAnisotropy: fields.max_anisotropy,
        ComparisonFunc: D3D12_COMPARISON_FUNC(code(fields.comparison)),
        BorderColor: D3D12_STATIC_BORDER_COLOR(code(fields.border)),
        MinLOD: fields.min_lod,
        MaxLOD: fields.max_lod,
        ShaderRegister: sampler.register,
        RegisterSpace: USER_SPACE,
        ShaderVisibility: sampler.visibility.shader(),
    }
}

/// The text a blob holds, for the serializer's messages.
fn text(blob: &ID3DBlob) -> String {
    String::from_utf8_lossy(&bytes(blob))
        .trim_end_matches(['\0', '\n', '\r'])
        .to_string()
}

/// The bytes a blob holds.
fn bytes(blob: &ID3DBlob) -> Vec<u8> {
    let pointer: *const c_void = unsafe { blob.GetBufferPointer() };
    let length = unsafe { blob.GetBufferSize() };
    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) }.to_vec()
}

impl Layout {
    /// The dwords its parameters take of a root signature's 64.
    pub fn dwords(&self) -> u32 {
        self.parameters.iter().map(dwords).sum()
    }

    /// Whether it holds static samplers.
    pub fn has_samplers(&self) -> bool {
        !self.samplers.is_empty()
    }

    /// The root signature serialized at version 1.1.
    ///
    /// # Errors
    ///
    /// Returns the serializer's messages when it refuses the layout.
    pub fn serialize(&self) -> Result<Vec<u8>, String> {
        let tables: Vec<Vec<D3D12_DESCRIPTOR_RANGE1>> =
            self.parameters.iter().map(ranges).collect();
        let parameters: Vec<D3D12_ROOT_PARAMETER1> = self
            .parameters
            .iter()
            .zip(&tables)
            .map(|(parameter, ranges)| described(parameter, ranges))
            .collect();
        let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> =
            self.samplers.iter().map(static_sampler).collect();
        let mut flags = D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
            | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED;
        if self.graphics {
            flags |= D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT;
        }
        let description = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                    NumParameters: u32::try_from(parameters.len()).unwrap_or(0),
                    pParameters: parameters.as_ptr(),
                    NumStaticSamplers: u32::try_from(samplers.len()).unwrap_or(0),
                    pStaticSamplers: samplers.as_ptr(),
                    Flags: flags,
                },
            },
        };
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        let made = unsafe {
            D3D12SerializeVersionedRootSignature(
                &raw const description,
                &raw mut blob,
                Some(&raw mut error),
            )
        };
        match (made, blob) {
            (Ok(()), Some(blob)) => Ok(bytes(&blob)),
            (made, _) => Err(error.as_ref().map_or_else(
                || made.err().map_or_else(String::new, |error| error.message()),
                text,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_programs::dxil::container::Kind;
    use ravana_programs::emit::binding::OrderedTable;
    use ravana_programs::emit::program::Finished;
    use ravana_programs::emit::samplers::StaticSampler;
    use ravana_programs::emit::translate::HostProgram;

    use ravana_programs::emit::binding::TABLE_CBVS;

    use super::{
        Layout, OWN_TABLE, Parameter, RootView, TableCbv, ViewKind, Visibility, layout, ranges,
    };

    /// A program reading `user` dwords of user data and the root views
    /// given, with `samplers` immediate samplers.
    fn program(user: u32, views: [&[u32]; 3], samplers: usize) -> HostProgram {
        let sampler = StaticSampler::decode([0, 0, 0x04F0_0000, 0], false);
        HostProgram {
            kind: Kind::Pixel,
            finished: Finished {
                container: Vec::new(),
                user_dwords: user,
                samplers: u32::try_from(samplers).unwrap_or(0),
                comparisons: 0,
                root_cbvs: views[0].to_vec(),
                root_srvs: views[1].to_vec(),
                root_uavs: views[2].to_vec(),
                structures: Vec::new(),
                copies: Vec::new(),
                wave_size: None,
                inexact: Vec::new(),
                ordered: Vec::new(),
            },
            user_words: Vec::new(),
            sampler_words: Vec::new(),
            static_samplers: vec![sampler; samplers],
            views: Vec::new(),
            structures: Vec::new(),
            lift: None,
            listed: Vec::new(),
            list_reads: Some(Vec::new()),
            record_reads: Vec::new(),
            image_reads: Vec::new(),
            effects: None,
        }
    }

    /// The constant buffers a program reads from its tables' entries as
    /// root constant views come after every stage's other parameters, at
    /// their registers, each standing for its entry: root CBVs while the
    /// signature keeps a dword for each later stage's table, the rest of a
    /// stage's in one table of constant views from the first left over.
    #[test]
    fn lays_table_constants_out_as_root_views_while_they_fit() {
        let registers = [TABLE_CBVS, 2, TABLE_CBVS + 1];
        let mut roomy = program(8, [&registers, &[], &[]], 0);
        roomy.listed = vec![(2, 0), (3, 1)];
        let mut pixel = program(49, [&[TABLE_CBVS], &[], &[]], 0);
        pixel.listed = vec![(4, 2)];
        let laid = layout(
            &[(Visibility::Vertex, &roomy), (Visibility::Pixel, &pixel)],
            true,
            false,
            false,
        );
        let root = |slot: u32, visibility: Visibility| Parameter::Root {
            kind: ViewKind::Cbv,
            slot,
            visibility,
        };
        assert_eq!(
            laid.parameters[2..],
            [
                Parameter::UserData {
                    dwords: 49,
                    visibility: Visibility::Pixel,
                },
                root(TABLE_CBVS, Visibility::Vertex),
                root(TABLE_CBVS + 1, Visibility::Vertex),
                Parameter::Constants {
                    first: TABLE_CBVS,
                    count: 1,
                    visibility: Visibility::Pixel,
                },
            ]
        );
        assert_eq!(
            laid.stages[0].cbvs,
            [RootView {
                slot: 2,
                parameter: 1,
                tabled: false,
            }]
        );
        let entry = |entry: (u8, u32), parameter: u32, tabled: Option<u32>| TableCbv {
            entry,
            parameter,
            tabled,
        };
        assert_eq!(
            laid.stages[0].table_cbvs,
            [entry((2, 0), 3, None), entry((3, 1), 4, None)]
        );
        assert_eq!(laid.stages[1].table_cbvs, [entry((4, 2), 5, Some(0))]);
        assert_eq!(laid.dwords(), 64);
        assert!(laid.serialize().is_ok());
        let mut crowded = program(
            60,
            [&[TABLE_CBVS, TABLE_CBVS + 1, TABLE_CBVS + 2], &[], &[]],
            0,
        );
        crowded.listed = vec![(2, 0), (2, 1), (5, 0)];
        let laid = layout(&[(Visibility::All, &crowded)], false, false, false);
        assert_eq!(
            laid.stages[0].table_cbvs,
            [
                entry((2, 0), 1, None),
                entry((2, 1), 2, Some(0)),
                entry((5, 0), 2, Some(1)),
            ]
        );
        assert_eq!(
            laid.parameters[2],
            Parameter::Constants {
                first: TABLE_CBVS + 1,
                count: 2,
                visibility: Visibility::All,
            }
        );
        assert_eq!(laid.dwords(), 63);
        assert!(laid.serialize().is_ok());
    }

    /// Stage by stage: user data, root CBVs, SRVs as one-view tables but
    /// for Ravana's own, UAVs the same but for the faults, each stage
    /// keeping its parameters; samplers at their slots per stage.
    #[test]
    fn lays_out_stages() {
        let vertex = program(8, [&[2], &[3, 254], &[]], 0);
        let pixel = program(4, [&[], &[255, 5], &[253, 1]], 2);
        let made = layout(
            &[(Visibility::Vertex, &vertex), (Visibility::Pixel, &pixel)],
            true,
            false,
            false,
        );
        let expected = vec![
            Parameter::UserData {
                dwords: 8,
                visibility: Visibility::Vertex,
            },
            Parameter::Root {
                kind: ViewKind::Cbv,
                slot: 2,
                visibility: Visibility::Vertex,
            },
            Parameter::OneView {
                kind: ViewKind::Srv,
                slot: 3,
                visibility: Visibility::Vertex,
            },
            Parameter::Root {
                kind: ViewKind::Srv,
                slot: 254,
                visibility: Visibility::Vertex,
            },
            Parameter::UserData {
                dwords: 4,
                visibility: Visibility::Pixel,
            },
            Parameter::Root {
                kind: ViewKind::Srv,
                slot: 255,
                visibility: Visibility::Pixel,
            },
            Parameter::OneView {
                kind: ViewKind::Srv,
                slot: 5,
                visibility: Visibility::Pixel,
            },
            Parameter::Root {
                kind: ViewKind::Uav,
                slot: 253,
                visibility: Visibility::Pixel,
            },
            Parameter::OneView {
                kind: ViewKind::Uav,
                slot: 1,
                visibility: Visibility::Pixel,
            },
        ];
        assert_eq!(made.parameters, expected);
        assert_eq!(made.stages[0].user, Some((0, 8)));
        assert_eq!(
            made.stages[0].srvs,
            [
                RootView {
                    slot: 3,
                    parameter: 2,
                    tabled: true
                },
                RootView {
                    slot: 254,
                    parameter: 3,
                    tabled: false
                }
            ]
        );
        assert_eq!(made.stages[1].user, Some((4, 4)));
        assert_eq!(made.stages[1].uavs[1].parameter, 8);
        assert_eq!(made.samplers.len(), 2);
        assert_eq!(made.samplers[1].register, 1);
        assert_eq!(made.samplers[1].visibility, Visibility::Pixel);
        assert!(made.serialize().is_ok());
    }

    /// A pipeline one of whose programs reads buffers through their records
    /// takes Ravana's own views of every stage in one table first, seen by
    /// every stage: the image, the directory, the faults and both strides
    /// tables, a descriptor each at its place; no stage lays them out as root
    /// views, its other views laid out as before. A pipeline reading no
    /// records has none.
    #[test]
    fn lays_own_views_out_in_one_table_where_records_are_read() {
        let vertex = program(8, [&[2], &[246, 254, 247, 3], &[253]], 0);
        let pixel = program(4, [&[], &[255, 252, 5], &[1]], 0);
        let made = layout(
            &[(Visibility::Vertex, &vertex), (Visibility::Pixel, &pixel)],
            true,
            false,
            false,
        );
        let expected = vec![
            Parameter::Own,
            Parameter::UserData {
                dwords: 8,
                visibility: Visibility::Vertex,
            },
            Parameter::Root {
                kind: ViewKind::Cbv,
                slot: 2,
                visibility: Visibility::Vertex,
            },
            Parameter::Root {
                kind: ViewKind::Srv,
                slot: 247,
                visibility: Visibility::Vertex,
            },
            Parameter::OneView {
                kind: ViewKind::Srv,
                slot: 3,
                visibility: Visibility::Vertex,
            },
            Parameter::UserData {
                dwords: 4,
                visibility: Visibility::Pixel,
            },
            Parameter::OneView {
                kind: ViewKind::Srv,
                slot: 5,
                visibility: Visibility::Pixel,
            },
            Parameter::OneView {
                kind: ViewKind::Uav,
                slot: 1,
                visibility: Visibility::Pixel,
            },
        ];
        assert_eq!(made.parameters, expected);
        assert_eq!(made.stages[0].own, Some(0));
        assert_eq!(made.stages[1].own, Some(0));
        assert_eq!(made.stages[0].user, Some((1, 8)));
        assert!(made.stages[1].srvs.iter().all(|view| view.slot == 5));
        assert_eq!(made.dwords(), 1 + 8 + 2 + 2 + 1 + 4 + 1 + 1);
        let table: Vec<(u32, u32, u32)> = ranges(&Parameter::Own)
            .iter()
            .map(|range| {
                (
                    range.BaseShaderRegister,
                    range.RegisterSpace,
                    range.OffsetInDescriptorsFromTableStart,
                )
            })
            .collect();
        assert_eq!(
            table,
            [
                (246, 1, 0),
                (254, 1, 1),
                (253, 1, 2),
                (255, 1, 3),
                (252, 1, 4)
            ]
        );
        assert_eq!(OWN_TABLE[2], (ViewKind::Uav, 253));
        assert!(made.serialize().is_ok());
        let plain = program(8, [&[], &[254, 255], &[253]], 0);
        let unowned = layout(&[(Visibility::All, &plain)], false, false, false);
        assert_eq!(unowned.stages[0].own, None);
        assert!(!unowned.parameters.contains(&Parameter::Own));
    }

    /// With root views direct, every title root view is a root view; an
    /// anisotropic sampler with a point mip filter blends two levels on a
    /// card that cannot.
    #[test]
    fn direct_views_and_host_samplers() {
        let compute = program(0, [&[], &[3], &[4]], 1);
        let made = layout(&[(Visibility::All, &compute)], false, true, false);
        assert!(
            made.parameters
                .iter()
                .all(|parameter| matches!(parameter, Parameter::Root { .. }))
        );
        assert_eq!(made.samplers[0].host.filter & 0x55, 0x55);
        let kept = layout(&[(Visibility::All, &compute)], false, true, true);
        assert_eq!(kept.samplers[0].host.filter & 0x55, 0x54);
        assert!(made.serialize().is_ok());
    }

    /// The host top levels and the copies of the triangles a stage reads
    /// stay root views at their registers, SRVs and UAVs, each standing in
    /// the stage's roots, and the signature serializes.
    #[test]
    fn structures_and_copies_are_root_views() {
        let mut compute = program(0, [&[], &[], &[]], 0);
        compute.finished.structures = vec![248];
        compute.finished.copies = vec![240, 244];
        let made = layout(&[(Visibility::All, &compute)], false, false, false);
        assert_eq!(
            made.parameters,
            [
                Parameter::Root {
                    kind: ViewKind::Srv,
                    slot: 248,
                    visibility: Visibility::All,
                },
                Parameter::Root {
                    kind: ViewKind::Uav,
                    slot: 240,
                    visibility: Visibility::All,
                },
                Parameter::Root {
                    kind: ViewKind::Uav,
                    slot: 244,
                    visibility: Visibility::All,
                },
            ]
        );
        let copies: Vec<(u32, u32, bool)> = made.stages[0]
            .copies
            .iter()
            .map(|view| (view.slot, view.parameter, view.tabled))
            .collect();
        assert_eq!(copies, [(240, 1, false), (244, 2, false)]);
        assert!(made.serialize().is_ok());
    }

    /// Ordered views come as one table of their spaces, and a layout the
    /// serializer refuses gives its messages.
    #[test]
    fn ordered_tables_and_refusals() {
        let mut pixel = program(0, [&[], &[], &[]], 0);
        pixel.finished.ordered = vec![
            OrderedTable {
                space: 2,
                kind: 2,
                element: 0,
            },
            OrderedTable {
                space: 3,
                kind: 3,
                element: 0,
            },
        ];
        let made = layout(&[(Visibility::Pixel, &pixel)], true, false, false);
        assert_eq!(
            made.parameters,
            [Parameter::Ordered {
                spaces: vec![2, 3],
                visibility: Visibility::Pixel
            }]
        );
        assert_eq!(made.stages[0].ordered, Some(0));
        assert!(made.serialize().is_ok());
        let crowded = Layout {
            parameters: vec![
                Parameter::UserData {
                    dwords: 64,
                    visibility: Visibility::All,
                };
                2
            ],
            samplers: Vec::new(),
            stages: Vec::new(),
            graphics: false,
        };
        assert!(crowded.serialize().is_err_and(|error| !error.is_empty()));
    }
}
