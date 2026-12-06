//! The metadata that makes a module a program: the DXIL and validator
//! versions, the shader model, the resources bound by register, which
//! inputs affect which outputs, and the entry point with its signatures
//! and properties.

use super::container::{Kind, MODEL, masks};
use super::module::{Metadata, Module, Type, Value};
use super::op::properties;
use super::signature::{Element, scalars};

/// The validator version the module claims: 1.6.
const VALIDATOR: (u32, u32) = (1, 6);

/// The producer named in `llvm.ident`.
const PRODUCER: &str = "ravana";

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
    /// Its signatures, for graphics programs.
    pub signatures: Option<Signatures<'a>>,
    /// The resources bound by register, as [`Module::resource_lists`]
    /// makes them.
    pub resources: Option<Metadata>,
    /// Its shader flags.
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

/// A graphics program's signatures.
#[derive(Debug, Clone, Copy)]
pub struct Signatures<'a> {
    /// What it reads.
    pub inputs: &'a [Element],
    /// What it writes for each vertex or pixel.
    pub outputs: &'a [Element],
    /// What a mesh program writes for each primitive.
    pub primitives: &'a [Element],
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

    /// The record of a ray-tracing structure the program's ray queries
    /// trace through, its element type `i32` as HLSL compilers declare one:
    /// the validator refuses a structure without one.
    pub fn acceleration_structure(&mut self, resource: Bound) -> Metadata {
        let mut fields = self.resource_head(resource);
        let element = self.md_i32s(&[0, 4]);
        fields.extend([
            Some(self.md_i32(properties::ACCELERATION_STRUCTURE)),
            Some(self.md_i32(0)),
            Some(element),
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

    /// The record of a sampler, a comparison sampler when `comparison`.
    pub fn sampler(&mut self, resource: Bound, comparison: bool) -> Metadata {
        let mut fields = self.resource_head(resource);
        fields.extend([Some(self.md_i32(u32::from(comparison))), None]);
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

    /// The entry's properties: its flags when it has any, then the
    /// geometry state, thread-group size, mesh state and wave size it has.
    fn properties(&mut self, entry: &Entry<'_>) -> Metadata {
        let mut properties = Vec::new();
        if entry.flags != 0 {
            let flags = self.i64(entry.flags);
            properties.extend([Some(self.md_i32(SHADER_FLAGS)), Some(self.md_value(flags))]);
        }
        if let Some(geometry) = entry.geometry {
            let state = self.md_i32s(&[
                geometry.input,
                geometry.vertices,
                geometry.streams,
                geometry.topology,
                geometry.instances,
            ]);
            properties.extend([Some(self.md_i32(GEOMETRY)), Some(state)]);
        }
        if let Some(threads) = entry.threads {
            let threads = self.md_i32s(&threads);
            properties.extend([Some(self.md_i32(THREADS)), Some(threads)]);
        }
        if let Some(mesh) = entry.mesh {
            let threads = Some(self.md_i32s(&mesh.threads));
            let limits = [mesh.vertices, mesh.primitives, mesh.topology, 0]
                .map(|value| Some(self.md_i32(value)));
            let mut shape = vec![threads];
            shape.extend(limits);
            let shape = self.md_node(&shape);
            properties.extend([Some(self.md_i32(MESH)), Some(shape)]);
        }
        if let Some(size) = entry.wave_size {
            let size = self.md_i32s(&[size]);
            properties.extend([Some(self.md_i32(WAVE_SIZE)), Some(size)]);
        }
        self.md_node(&properties)
    }

    /// The node of `signatures`: inputs, outputs and primitives, each
    /// null when empty.
    fn signature_node(&mut self, signatures: &Signatures<'_>) -> Metadata {
        let lists = [
            self.signature_metadata(signatures.inputs),
            self.signature_metadata(signatures.outputs),
            self.signature_metadata(signatures.primitives),
        ];
        self.md_node(&lists)
    }

    /// Which inputs of a program of `kind` with `signatures` affect which
    /// outputs, as `dx.viewIdState` holds it: the input scalars, then the
    /// output scalars and a row of masks for every input scalar, every
    /// used input affecting every used output. A geometry program adds
    /// its three empty streams; a mesh program its primitive scalars and
    /// their rows.
    fn view_id_state(&mut self, kind: Kind, signatures: &Signatures<'_>) -> Metadata {
        let inputs = scalars(signatures.inputs);
        let mut words = vec![inputs];
        let affected = |words: &mut Vec<u32>, outputs: u32| {
            words.push(outputs);
            for _ in 0..inputs {
                words.extend(masks(outputs, outputs.div_ceil(32)));
            }
        };
        affected(&mut words, scalars(signatures.outputs));
        match kind {
            Kind::Geometry => words.extend([0, 0, 0]),
            Kind::Mesh => affected(&mut words, scalars(signatures.primitives)),
            Kind::Pixel | Kind::Vertex | Kind::Compute => {}
        }
        let int = self.int(32);
        let array = self.array(words.len() as u64, int);
        let values: Vec<Value> = words.iter().map(|&word| self.i32(word)).collect();
        let state = self.aggregate(array, &values);
        let state = self.md_value(state);
        self.md_node(&[Some(state)])
    }

    /// Adds the named metadata that makes the module the program `entry`.
    pub fn describe(&mut self, entry: &Entry<'_>) {
        let producer = self.md_string(PRODUCER);
        let producer = self.md_node(&[Some(producer)]);
        let version = self.md_i32s(&[1, MODEL.1]);
        let validator = self.md_i32s(&[VALIDATOR.0, VALIDATOR.1]);
        let model = [
            Some(self.md_string(entry.kind.model_name())),
            Some(self.md_i32(MODEL.0)),
            Some(self.md_i32(MODEL.1)),
        ];
        let model = self.md_node(&model);
        let signatures = entry
            .signatures
            .map(|signatures| self.signature_node(&signatures));
        let view_ids = entry
            .signatures
            .map(|signatures| self.view_id_state(entry.kind, &signatures));
        let properties = self.properties(entry);
        let point = [
            Some(self.md_value(entry.function)),
            Some(self.md_string(entry.name)),
            signatures,
            entry.resources,
            Some(properties),
        ];
        let point = self.md_node(&point);
        self.md_named("llvm.ident", &[producer]);
        self.md_named("dx.version", &[version]);
        self.md_named("dx.valver", &[validator]);
        self.md_named("dx.shaderModel", &[model]);
        if let Some(resources) = entry.resources {
            self.md_named("dx.resources", &[resources]);
        }
        if let Some(view_ids) = view_ids {
            self.md_named("dx.viewIdState", &[view_ids]);
        }
        self.md_named("dx.entryPoints", &[point]);
    }
}
