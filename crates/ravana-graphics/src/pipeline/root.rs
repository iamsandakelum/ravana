//! A host pipeline's root signature, spec 09 3.10, built from its stages'
//! translations in stage order. A stage's user data are 32-bit constants
//! at `b0` of space 0, seen by that stage alone; the title's root views go
//! to space 1 at their slots: CBVs as root CBVs, SRVs and UAVs as tables of
//! one view, as a root descriptor has no size and a fetch past a buffer's
//! copy must read zeros, but for Ravana's own slots (the strides tables,
//! the memory directory and the faults), which stay root views, as all do
//! with `RAVANA_ROOT_SRV_DIRECT` set. A pixel program's ordered views come
//! as one table of the view heap from `u0` of each of their spaces. Its
//! immediate samplers are static samplers of space 0 at their slots, an
//! anisotropic filter with a point mip filter blending two levels where the
//! card cannot. Both heaps are directly indexed, and graphics root
//! signatures take an input layout. Each stage keeps where its user data
//! and root views went, for the draws that bind them.

use std::ffi::c_void;

use ravana_core::switches::Text;
use ravana_programs::emit::binding::{
    DIRECTORY_SLOT, FAULTS_SLOT, LISTS_SLOT, OrderedTable, ROOT_SPACE, STRIDES_SLOT,
    TABLE_STRIDES_SLOT, USER_SPACE,
};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::samplers::StaticSampler;
use ravana_programs::emit::translate::HostProgram;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_COMPARISON_FUNC,
    D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE, D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE,
    D3D12_DESCRIPTOR_RANGE_TYPE, D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    D3D12_DESCRIPTOR_RANGE1, D3D12_FILTER, D3D12_ROOT_CONSTANTS,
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
    /// A table of the view heap from `u0` of each ordered table's space.
    Ordered {
        /// The tables' spaces.
        spaces: Vec<u32>,
        /// The stage seeing it.
        visibility: Visibility,
    },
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
/// anisotropically with a point mip filter when `anisotropic_point_mip`.
pub fn layout(
    stages: &[(Visibility, &HostProgram)],
    graphics: bool,
    direct: bool,
    anisotropic_point_mip: bool,
) -> Layout {
    let mut parameters = Vec::new();
    let mut samplers = Vec::new();
    let mut roots = Vec::new();
    for &(visibility, program) in stages {
        let finished = &program.finished;
        let mut stage = StageRoots::default();
        if finished.user_dwords > 0 {
            stage.user = Some((next(&parameters), finished.user_dwords));
            parameters.push(Parameter::UserData {
                dwords: finished.user_dwords,
                visibility,
            });
        }
        for &slot in &finished.root_cbvs {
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
    Layout {
        parameters,
        samplers,
        stages: roots,
        graphics,
    }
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
        Parameter::Ordered { spaces, .. } => spaces
            .iter()
            .map(|&space| range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, u32::MAX, 0, space))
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
        Parameter::OneView { visibility, .. } | Parameter::Ordered { visibility, .. } => (
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            table(),
            *visibility,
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

    use super::{Layout, Parameter, RootView, ViewKind, Visibility, layout};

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
        }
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
