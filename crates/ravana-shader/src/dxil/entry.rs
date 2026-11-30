//! The metadata that makes a module a program: the DXIL and validator
//! versions, the shader model, the resources bound by register, and the
//! entry point with its properties.

use super::container::{Kind, MODEL};
use super::module::{Metadata, Module, Type, Value};
use super::op::properties;

/// The validator version the module claims: 1.8, whose validation data
/// names the entry point.
const VALIDATOR: (u32, u32) = (1, 8);

/// The tag of the shader flags property.
const SHADER_FLAGS: u32 = 0;

/// The tag of the thread-group size property.
const THREADS: u32 = 4;

/// The tag of the wave size property.
const WAVE_SIZE: u32 = 11;

/// The tag of a mesh program's properties.
const MESH: u32 = 9;

/// The tag of a geometry program's properties.
const GEOMETRY: u32 = 1;

/// What makes a module a program.
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    /// The entry function.
    pub function: Value,
    /// Its name.
    pub name: &'a str,
    /// The program's kind.
    pub kind: Kind,
    /// Its input, output and patch constant signatures, for graphics
    /// programs.
    pub signatures: Option<Metadata>,
    /// The resources bound by register, as [`Module::resource_lists`]
    /// makes them.
    pub resources: Option<Metadata>,
    /// Shader flags beyond those the module's instructions show.
    pub flags: u64,
    /// The thread-group size of compute and mesh programs.
    pub threads: Option<[u32; 3]>,
    /// The wave size the program needs, if it needs one.
    pub wave_size: Option<u32>,
    /// A mesh program's thread-group size and output limits.
    pub mesh: Option<MeshOutputs>,
    /// A geometry program's primitives and limits.
    pub geometry: Option<GeometryState>,
}

/// What a geometry program takes and makes, as its entry's properties
/// give it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeometryState {
    /// The primitive it reads: 1 points, 2 lines, 3 triangles.
    pub input: u32,
    /// The most vertices one invocation emits.
    pub vertices: u32,
    /// The streams it emits to, as a mask.
    pub streams: u32,
    /// The topology it makes: 1 points, 3 line strips, 5 triangle strips.
    pub topology: u32,
    /// How many times it runs for each primitive.
    pub instances: u32,
}

/// A mesh program's thread-group size and output limits, as its entry's
/// properties give them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshOutputs {
    /// The thread-group size.
    pub threads: [u32; 3],
    /// The most vertices a group writes.
    pub vertices: u32,
    /// The most primitives a group writes.
    pub primitives: u32,
    /// The primitive topology: 1 lines, 2 triangles.
    pub topology: u32,
}

/// A resource bound by register, as the resource lists record it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    /// Its index among the resources of its class.
    pub id: u32,
    /// The named struct type of the resource, such as
    /// `struct.RWByteAddressBuffer`.
    pub ty: Type,
    /// Its register.
    pub register: u32,
    /// Its register space.
    pub space: u32,
}

impl Module {
    /// The tuple of `values`, each an `i32`.
    fn md_i32s(&mut self, values: &[u32]) -> Metadata {
        let operands: Vec<Option<Metadata>> = values
            .iter()
            .map(|&value| Some(self.md_i32(value)))
            .collect();
        self.md_node(&operands)
    }

    /// The fields every resource record starts with: id, an undefined
    /// pointer to its type, no name, space, register, one register.
    fn resource_head(&mut self, resource: Bound) -> Vec<Option<Metadata>> {
        let pointer = self.pointer(resource.ty, 0);
        let undef = self.undef(pointer);
        vec![
            Some(self.md_i32(resource.id)),
            Some(self.md_value(undef)),
            Some(self.md_string("")),
            Some(self.md_i32(resource.space)),
            Some(self.md_i32(resource.register)),
            Some(self.md_i32(1)),
        ]
    }

    /// The record of a raw buffer the program reads.
    pub fn raw_buffer_srv(&mut self, resource: Bound) -> Metadata {
        let mut fields = self.resource_head(resource);
        fields.extend([
            Some(self.md_i32(properties::RAW_BUFFER)),
            Some(self.md_i32(0)),
            None,
        ]);
        self.md_node(&fields)
    }

    /// The record of a raw buffer the program reads and writes.
    pub fn raw_buffer_uav(&mut self, resource: Bound) -> Metadata {
        let mut fields = self.resource_head(resource);
        let no = self.bool(false);
        let no = self.md_value(no);
        fields.extend([
            Some(self.md_i32(properties::RAW_BUFFER)),
            Some(no),
            Some(no),
            Some(no),
            None,
        ]);
        self.md_node(&fields)
    }

    /// The record of every view of the resource heap from `u0` of the
    /// space of `resource`, rasterizer ordered, of kind code `kind` and,
    /// when typed, of component type `component`.
    pub fn ordered_view(&mut self, resource: Bound, kind: u32, component: Option<u32>) -> Metadata {
        let array = self.array(0, resource.ty);
        let pointer = self.pointer(array, 0);
        let undef = self.undef(pointer);
        let no = self.bool(false);
        let no = self.md_value(no);
        let yes = self.bool(true);
        let yes = self.md_value(yes);
        let element = component.map(|component| self.md_i32s(&[0, component]));
        let fields = [
            Some(self.md_i32(resource.id)),
            Some(self.md_value(undef)),
            Some(self.md_string("")),
            Some(self.md_i32(resource.space)),
            Some(self.md_i32(resource.register)),
            Some(self.md_i32(u32::MAX)),
            Some(self.md_i32(kind)),
            Some(no),
            Some(no),
            Some(yes),
            element,
        ];
        self.md_node(&fields)
    }

    /// The record of a constant buffer of `bytes` bytes.
    pub fn constant_buffer(&mut self, resource: Bound, bytes: u32) -> Metadata {
        let mut fields = self.resource_head(resource);
        fields.extend([Some(self.md_i32(bytes)), None]);
        self.md_node(&fields)
    }

    /// The resource lists of a program: shader resources, unordered access
    /// resources, constant buffers and samplers, each left out when empty.
    pub fn resource_lists(
        &mut self,
        srvs: &[Metadata],
        uavs: &[Metadata],
        cbvs: &[Metadata],
        samplers: &[Metadata],
    ) -> Metadata {
        let lists: Vec<Option<Metadata>> = [srvs, uavs, cbvs, samplers]
            .into_iter()
            .map(|list| {
                (!list.is_empty()).then(|| {
                    let items: Vec<Option<Metadata>> = list.iter().copied().map(Some).collect();
                    self.md_node(&items)
                })
            })
            .collect();
        self.md_node(&lists)
    }

    /// Adds the named metadata that makes the module the program `entry`.
    pub fn describe(&mut self, entry: &Entry<'_>) {
        let version = self.md_i32s(&[1, MODEL.1]);
        let validator = self.md_i32s(&[VALIDATOR.0, VALIDATOR.1]);
        let model = [
            Some(self.md_string(entry.kind.model_name())),
            Some(self.md_i32(MODEL.0)),
            Some(self.md_i32(MODEL.1)),
        ];
        let model = self.md_node(&model);
        let flags = entry.flags | self.usage().shader_flags();
        let flags = self.i64(flags);
        let mut properties = vec![Some(self.md_i32(SHADER_FLAGS)), Some(self.md_value(flags))];
        if let Some(threads) = entry.threads {
            properties.push(Some(self.md_i32(THREADS)));
            properties.push(Some(self.md_i32s(&threads)));
        }
        if let Some(size) = entry.wave_size {
            properties.push(Some(self.md_i32(WAVE_SIZE)));
            properties.push(Some(self.md_i32s(&[size])));
        }
        if let Some(mesh) = entry.mesh {
            let threads = Some(self.md_i32s(&mesh.threads));
            let limits = [mesh.vertices, mesh.primitives, mesh.topology, 0]
                .map(|value| Some(self.md_i32(value)));
            let mut shape = vec![threads];
            shape.extend(limits);
            properties.push(Some(self.md_i32(MESH)));
            properties.push(Some(self.md_node(&shape)));
        }
        if let Some(geometry) = entry.geometry {
            let state = self.md_i32s(&[
                geometry.input,
                geometry.vertices,
                geometry.streams,
                geometry.topology,
                geometry.instances,
            ]);
            properties.push(Some(self.md_i32(GEOMETRY)));
            properties.push(Some(state));
        }
        let properties = self.md_node(&properties);
        let point = [
            Some(self.md_value(entry.function)),
            Some(self.md_string(entry.name)),
            entry.signatures,
            entry.resources,
            Some(properties),
        ];
        let point = self.md_node(&point);
        self.md_named("dx.version", &[version]);
        self.md_named("dx.valver", &[validator]);
        self.md_named("dx.shaderModel", &[model]);
        if let Some(resources) = entry.resources {
            self.md_named("dx.resources", &[resources]);
        }
        self.md_named("dx.entryPoints", &[point]);
    }
}
