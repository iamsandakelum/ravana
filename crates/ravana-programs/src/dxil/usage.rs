//! What a module's instructions use that its shader flags and its feature
//! part must declare, found from the instructions themselves so the
//! declarations cannot drift from the code, and what a program's stage
//! and signatures add to it.

use super::module::{Constant, Module, Op, Type, TypeDef, Value};

/// Something a module may use that it must declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// 64-bit integers.
    Int64,
    /// Double-precision floats.
    Doubles,
    /// Wave operations.
    Wave,
    /// Resources from the heap by index.
    ResourceHeap,
    /// Samplers from the heap by index.
    SamplerHeap,
    /// Typed loads from views for writing, of more than one channel.
    TypedUavLoad,
    /// Native 16-bit values.
    Native16,
    /// 64-bit atomics on typed resources.
    TypedAtomic64,
    /// 64-bit atomics on resources from the heap.
    HeapAtomic64,
    /// Views whose accesses at a pixel come in primitive order.
    RasterizerOrdered,
    /// More than eight views for writing bound by register: a table of
    /// them over the whole heap.
    ManyViews,
    /// Raw or structured buffers bound by register.
    BoundBuffers,
    /// Depth and stencil tested before the pixel program runs.
    EarlyDepth,
    /// Views for writing in a stage other than pixel and compute.
    EveryStageViews,
    /// A stencil reference written by the pixel program.
    StencilExport,
    /// The pixel's barycentric coordinates, or a value at one vertex.
    Barycentrics,
    /// A viewport or render target array index a vertex program writes or
    /// a geometry program reads.
    ViewportOrLayer,
    /// Ray queries, of the card's ray-tracing tier 1.1.
    RayQuery,
}

impl Need {
    /// Every need.
    const ALL: [Self; 18] = [
        Self::Int64,
        Self::Doubles,
        Self::Wave,
        Self::ResourceHeap,
        Self::SamplerHeap,
        Self::TypedUavLoad,
        Self::Native16,
        Self::TypedAtomic64,
        Self::HeapAtomic64,
        Self::RasterizerOrdered,
        Self::ManyViews,
        Self::BoundBuffers,
        Self::EarlyDepth,
        Self::EveryStageViews,
        Self::StencilExport,
        Self::Barycentrics,
        Self::ViewportOrLayer,
        Self::RayQuery,
    ];

    /// Its bit in a [`Usage`].
    const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// Its shader flag.
    const fn shader_flag(self) -> u64 {
        match self {
            Self::Int64 => 0x10_0000,
            Self::Doubles => 0x4,
            Self::Wave => 0x8_0000,
            Self::ResourceHeap => 0x4000_0000,
            Self::SamplerHeap => 0x8000_0000,
            Self::TypedUavLoad => 0x2000,
            Self::Native16 => 0x80_0020,
            Self::TypedAtomic64 => 0x800_0000,
            Self::HeapAtomic64 => 0x1_0000_0000,
            Self::RasterizerOrdered => 0x4_0000,
            Self::ManyViews => 0x8000,
            Self::BoundBuffers => 0x10,
            Self::EarlyDepth => 0x8,
            Self::EveryStageViews => 0x1_0000,
            Self::StencilExport => 0x800,
            Self::Barycentrics => 0x40_0000,
            Self::ViewportOrLayer => 0x200,
            Self::RayQuery => 0x200_0000,
        }
    }

    /// Its flag in the features part.
    const fn feature(self) -> u64 {
        match self {
            Self::Int64 => 0x8000,
            Self::Doubles => 0x1,
            Self::Wave => 0x4000,
            Self::ResourceHeap => 0x200_0000,
            Self::SamplerHeap => 0x400_0000,
            Self::TypedUavLoad => 0x800,
            Self::Native16 => 0x4_0000,
            Self::TypedAtomic64 => 0x40_0000,
            Self::HeapAtomic64 => 0x1000_0000,
            Self::RasterizerOrdered => 0x1000,
            Self::ManyViews => 0x8,
            Self::BoundBuffers | Self::EarlyDepth => 0,
            Self::EveryStageViews => 0x4,
            Self::StencilExport => 0x200,
            Self::Barycentrics => 0x2_0000,
            Self::ViewportOrLayer => 0x2000,
            Self::RayQuery => 0x10_0000,
        }
    }
}

/// The kind code of a raw buffer's handle.
const RAW_BUFFER: u32 = 11;

/// The flag of a handle's kind that makes it rasterizer ordered.
const ORDERED: i64 = 1 << 13;

/// The resource class of views for writing in a binding.
const UAV_CLASS: i64 = 1;

/// How many views for writing a program may bind by register without
/// declaring more.
const MANY_VIEWS: i64 = 8;

/// The kind code of a structured buffer's handle.
const STRUCTURED_BUFFER: u32 = 12;

/// The set of things a module uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage(u32);

impl Usage {
    /// Adds `need`.
    pub const fn add(&mut self, need: Need) {
        self.0 |= need.bit();
    }

    /// Whether it holds `need`.
    pub const fn has(self, need: Need) -> bool {
        self.0 & need.bit() != 0
    }

    /// The shader flags these uses need.
    pub fn shader_flags(self) -> u64 {
        Need::ALL
            .into_iter()
            .filter(|&need| self.has(need))
            .fold(0, |flags, need| flags | need.shader_flag())
    }

    /// The features part's flags these uses need.
    pub fn features(self) -> u64 {
        Need::ALL
            .into_iter()
            .filter(|&need| self.has(need))
            .fold(0, |flags, need| flags | need.feature())
    }
}

impl Module {
    /// What the module's written instructions use.
    pub fn usage(&self) -> Usage {
        let mut usage = Usage::default();
        let live = self.live();
        for (instruction, _) in self.instructions.iter().zip(live).filter(|&(_, live)| live) {
            self.note_type(&mut usage, instruction.ty);
            if let Op::Call(Value::Function(function), arguments) = &instruction.op {
                let name = self.functions[*function as usize].name.as_str();
                if name.starts_with("dx.op.wave") || name.starts_with("dx.op.quad") {
                    usage.add(Need::Wave);
                }
                if name.starts_with("dx.op.attributeAtVertex") {
                    usage.add(Need::Barycentrics);
                }
                if name.starts_with("dx.op.allocateRayQuery") || name.starts_with("dx.op.rayQuery_")
                {
                    usage.add(Need::RayQuery);
                }
                if (name.starts_with("dx.op.textureLoad") || name.starts_with("dx.op.bufferLoad"))
                    && self.writable_view(arguments.get(1))
                    && self.many_channels(arguments.get(1))
                {
                    usage.add(Need::TypedUavLoad);
                }
                if name == "dx.op.atomicBinOp.i64" || name == "dx.op.atomicCompareExchange.i64" {
                    let (kind, heap) = self.handle_origin(arguments.get(1));
                    if kind.is_some_and(|kind| !matches!(kind, RAW_BUFFER | STRUCTURED_BUFFER)) {
                        usage.add(Need::TypedAtomic64);
                    }
                    if heap {
                        usage.add(Need::HeapAtomic64);
                    }
                }
                if name == "dx.op.annotateHandle"
                    && self
                        .properties_kind(arguments)
                        .is_some_and(|kind| kind & ORDERED != 0)
                {
                    usage.add(Need::RasterizerOrdered);
                }
                if name == "dx.op.annotateHandle" && self.bound_buffer(arguments) {
                    usage.add(Need::BoundBuffers);
                }
                if name == "dx.op.createHandleFromBinding" && self.binds_many_views(arguments) {
                    usage.add(Need::ManyViews);
                }
                if name == "dx.op.createHandleFromHeap" {
                    let sampler = arguments.get(2).and_then(|&value| self.int_value(value));
                    usage.add(if sampler.is_some_and(|value| value != 0) {
                        Need::SamplerHeap
                    } else {
                        Need::ResourceHeap
                    });
                }
                for &argument in arguments {
                    self.note_type(&mut usage, self.type_of(argument));
                }
            }
            if let Op::Cast(_, value) = &instruction.op {
                self.note_type(&mut usage, self.type_of(*value));
            }
        }
        usage
    }

    /// Whether `handle` is annotated as a view for writing.
    fn writable_view(&self, handle: Option<&Value>) -> bool {
        let Some(Op::Call(_, arguments)) = handle.and_then(|&handle| self.op_of(handle)) else {
            return false;
        };
        self.properties_kind(arguments)
            .is_some_and(|kind| kind & 0x1000 != 0)
    }

    /// Whether an annotated `handle`'s element has more than one channel,
    /// as a typed load through a view for writing needs the further
    /// formats for; a view of one 32-bit channel needs none. True where
    /// the element cannot be read.
    fn many_channels(&self, handle: Option<&Value>) -> bool {
        let Some(Op::Call(_, arguments)) = handle.and_then(|&handle| self.op_of(handle)) else {
            return true;
        };
        let Some(&Value::Constant(at)) = arguments.get(2) else {
            return true;
        };
        let Some((_, Constant::Aggregate(fields))) = self.constants.get(at as usize) else {
            return true;
        };
        fields
            .get(1)
            .and_then(|&element| self.int_value(element))
            .is_none_or(|element| (element >> 8) & 0xFF != 1)
    }

    /// Whether an `annotateHandle` call with `arguments` makes a raw or
    /// structured buffer of a handle bound by register.
    fn bound_buffer(&self, arguments: &[Value]) -> bool {
        let raw = self
            .properties_kind(arguments)
            .and_then(|kind| u32::try_from(kind & 0xFF).ok())
            .is_some_and(|kind| matches!(kind, RAW_BUFFER | STRUCTURED_BUFFER));
        let bound = match arguments.get(1).and_then(|&handle| self.op_of(handle)) {
            Some(Op::Call(Value::Function(function), _)) => {
                self.functions[*function as usize].name == "dx.op.createHandleFromBinding"
            }
            _ => false,
        };
        raw && bound
    }

    /// Whether a `createHandleFromBinding` call with `arguments` binds a
    /// range of more than eight views for writing.
    fn binds_many_views(&self, arguments: &[Value]) -> bool {
        let Some(&Value::Constant(at)) = arguments.get(1) else {
            return false;
        };
        let Some((_, Constant::Aggregate(fields))) = self.constants.get(at as usize) else {
            return false;
        };
        let field = |index: usize| {
            fields
                .get(index)
                .and_then(|&value| self.int_value(value))
                .map(|value| value & 0xFFFF_FFFF)
        };
        matches!(
            (field(0), field(1), field(3)),
            (Some(lower), Some(upper), Some(UAV_CLASS)) if upper >= lower + MANY_VIEWS
        )
    }

    /// The kind and flags an `annotateHandle` call with `arguments` gives.
    pub(super) fn properties_kind(&self, arguments: &[Value]) -> Option<i64> {
        let Some(&Value::Constant(at)) = arguments.get(2) else {
            return None;
        };
        let Some((_, Constant::Aggregate(fields))) = self.constants.get(at as usize) else {
            return None;
        };
        fields.first().and_then(|&kind| self.int_value(kind))
    }

    /// The resource kind an annotated `handle` is given, without its flags,
    /// and whether the handle comes from the heap.
    fn handle_origin(&self, handle: Option<&Value>) -> (Option<u32>, bool) {
        let Some(Op::Call(_, arguments)) = handle.and_then(|&handle| self.op_of(handle)) else {
            return (None, false);
        };
        let kind = match arguments.get(2) {
            Some(&Value::Constant(at)) => match self.constants.get(at as usize) {
                Some((_, Constant::Aggregate(fields))) => fields
                    .first()
                    .and_then(|&kind| self.int_value(kind))
                    .and_then(|kind| u32::try_from(kind & 0xFF).ok()),
                _ => None,
            },
            _ => None,
        };
        let heap = matches!(
            arguments.get(1).and_then(|&created| self.op_of(created)),
            Some(Op::Call(Value::Function(function), _))
                if self.functions[*function as usize].name == "dx.op.createHandleFromHeap"
        );
        (kind, heap)
    }

    /// Notes in `usage` what a value of type `ty` needs.
    fn note_type(&self, usage: &mut Usage, ty: Type) {
        match self.definition(ty) {
            TypeDef::Int(64) => usage.add(Need::Int64),
            TypeDef::Double => usage.add(Need::Doubles),
            TypeDef::Half | TypeDef::Int(16) => usage.add(Need::Native16),
            _ => {}
        }
    }
}
