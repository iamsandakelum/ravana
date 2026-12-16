//! DXIL operations: calls of `dx.op` functions whose first argument is
//! the operation's code. A function is named for its operation's class
//! and, when it takes several types, the type it is for, and carries the
//! attributes of its class.

use super::module::{Attributes, Block, Module, Type, TypeDef, Value};

/// A DXIL operation, by its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operation {
    /// A stage input's channel.
    LoadInput = 4,
    /// A stage output's channel.
    StoreOutput = 5,
    /// The absolute value of a float.
    FAbs = 6,
    /// A float clamped to zero to one.
    Saturate = 7,
    /// Whether a float is NaN.
    IsNaN = 8,
    /// Whether a float is infinite.
    IsInf = 9,
    /// Cosine.
    Cos = 12,
    /// Sine.
    Sin = 13,
    /// Two to the power of a float.
    Exp = 21,
    /// The fraction of a float.
    Frc = 22,
    /// The base-two logarithm.
    Log = 23,
    /// The square root.
    Sqrt = 24,
    /// The reciprocal square root.
    Rsqrt = 25,
    /// Rounds to nearest, ties to even.
    RoundNe = 26,
    /// Rounds towards negative infinity.
    RoundNi = 27,
    /// Rounds towards positive infinity.
    RoundPi = 28,
    /// Rounds towards zero.
    RoundZ = 29,
    /// Reverses the bits of an integer.
    Bfrev = 30,
    /// Counts the set bits of an integer.
    Countbits = 31,
    /// The lowest set bit.
    FirstbitLo = 32,
    /// The highest set bit, counted from the top.
    FirstbitHi = 33,
    /// The highest bit differing from the sign, counted from the top.
    FirstbitSHi = 34,
    /// The larger of two floats.
    FMax = 35,
    /// The smaller of two floats.
    FMin = 36,
    /// The larger of two signed integers.
    IMax = 37,
    /// The smaller of two signed integers.
    IMin = 38,
    /// The larger of two unsigned integers.
    UMax = 39,
    /// The smaller of two unsigned integers.
    UMin = 40,
    /// Multiply and add, without fusing.
    FMad = 46,
    /// Fused multiply and add.
    Fma = 47,
    /// A row of a constant buffer.
    CBufferLoadLegacy = 59,
    /// A texture sampled with derivatives from the quad.
    Sample = 60,
    /// A texture sampled with derivatives from the quad and a level bias.
    SampleBias = 61,
    /// A texture sampled at a level.
    SampleLevel = 62,
    /// A texture sampled with given derivatives.
    SampleGrad = 63,
    /// A depth texture compared, with derivatives from the quad.
    SampleCmp = 64,
    /// A depth texture compared at its first level.
    SampleCmpLevelZero = 65,
    /// A texel of a texture.
    TextureLoad = 66,
    /// Writes a texel of a texture.
    TextureStore = 67,
    /// An element of a typed buffer.
    BufferLoad = 68,
    /// Writes an element of a typed buffer.
    BufferStore = 69,
    /// A texture's size and levels.
    GetDimensions = 72,
    /// One channel of the four texels a sample would filter.
    TextureGather = 73,
    /// The comparisons of the four texels a sample would filter.
    TextureGatherCmp = 74,
    /// The level a sample would use.
    CalculateLod = 81,
    /// An atomic operation on a resource's memory; the old value.
    AtomicBinOp = 78,
    /// An atomic compare and exchange on a resource's memory; the old value.
    AtomicCompareExchange = 79,
    /// A thread-group barrier and memory fence.
    Barrier = 80,
    /// Discards the pixel when a condition holds.
    Discard = 82,
    /// The pixel's coverage mask.
    Coverage = 91,
    /// The thread's id in the dispatch.
    ThreadId = 93,
    /// Emits a geometry program's vertex to a stream.
    EmitStream = 97,
    /// Ends a geometry program's strip on a stream.
    CutStream = 98,
    /// The primitive's index in the draw.
    PrimitiveId = 108,
    /// The thread group's id.
    GroupId = 94,
    /// The thread's id in its group.
    ThreadIdInGroup = 95,
    /// The thread's index in its group.
    FlattenedThreadIdInGroup = 96,
    /// The lane's index in its wave.
    WaveGetLaneIndex = 111,
    /// The lanes in a wave.
    WaveGetLaneCount = 112,
    /// The active lanes for which a condition holds, as a mask.
    WaveActiveBallot = 116,
    /// Whether a condition holds in some lane of the wave.
    WaveAnyTrue = 113,
    /// Whether a condition holds in every active lane of the wave.
    WaveAllTrue = 114,
    /// A value from a given lane.
    WaveReadLaneAt = 117,
    /// A value from the first active lane.
    WaveReadLaneFirst = 118,
    /// A double made of its low and high dwords.
    MakeDouble = 101,
    /// A double's low and high dwords.
    SplitDouble = 102,
    /// A sum, product, minimum or maximum over the active lanes.
    WaveActiveOp = 119,
    /// A bitwise and, or or exclusive or over the active lanes.
    WaveActiveBit = 120,
    /// A sum or product over the active lanes below this one.
    WavePrefixOp = 121,
    /// A value from a lane of the quad.
    QuadReadLaneAt = 122,
    /// A value from the quad's lane across, down or diagonally.
    QuadOp = 123,
    /// A 32-bit float as a 16-bit one, in the low bits.
    LegacyF32ToF16 = 130,
    /// The 16-bit float in the low bits as a 32-bit one.
    LegacyF16ToF32 = 131,
    /// The active lanes for which a condition holds.
    WaveAllBitCount = 135,
    /// The active lanes below this one for which a condition holds.
    WavePrefixBitCount = 136,
    /// A pixel input's value at one vertex of the primitive.
    AttributeAtVertex = 137,
    /// Loads from a raw or structured buffer.
    RawBufferLoad = 139,
    /// Stores to a raw or structured buffer.
    RawBufferStore = 140,
    /// A dword plus the dot product of two vectors of four signed bytes,
    /// each packed in a dword.
    Dot4AddI8Packed = 163,
    /// Gives a handle the resource's properties.
    AnnotateHandle = 216,
    /// A handle to a resource bound by register.
    CreateHandleFromBinding = 217,
    /// A handle to a descriptor in a heap.
    CreateHandleFromHeap = 218,
    /// Whether this lane is a helper of its quad.
    IsHelperLane = 221,
    /// The vertices and primitives a mesh program's group writes.
    SetMeshOutputCounts = 168,
    /// A mesh program's primitive's vertex indices.
    EmitIndices = 169,
    /// A channel of a mesh program's vertex output.
    StoreVertexOutput = 171,
    /// A channel of a mesh program's primitive output.
    StorePrimitiveOutput = 172,
    /// A ray query with the ray flags every trace of it takes.
    AllocateRayQuery = 178,
    /// A ray query traces a ray through a ray-tracing structure.
    RayQueryTraceRayInline = 179,
    /// A ray query takes its next step: whether it has a candidate to
    /// decide on.
    RayQueryProceed = 180,
    /// A ray query ends its walk, its committed hit kept: its next step
    /// finds no candidate.
    RayQueryAbort = 181,
    /// A ray query takes its candidate triangle as its committed hit.
    RayQueryCommitNonOpaqueTriangleHit = 182,
    /// What a ray query's committed hit is: none, a triangle or a
    /// procedural primitive.
    RayQueryCommittedStatus = 184,
    /// Whether a ray query's candidate triangle faces the ray.
    RayQueryCandidateTriangleFrontFace = 191,
    /// Whether a ray query's committed triangle faces the ray.
    RayQueryCommittedTriangleFrontFace = 192,
    /// A barycentric of a ray query's candidate triangle.
    RayQueryCandidateTriangleBarycentrics = 193,
    /// A barycentric of a ray query's committed triangle.
    RayQueryCommittedTriangleBarycentrics = 194,
    /// The distance to a ray query's candidate triangle.
    RayQueryCandidateTriangleRayT = 199,
    /// The distance to a ray query's committed hit.
    RayQueryCommittedRayT = 200,
    /// The index of a ray query's candidate's instance.
    RayQueryCandidateInstanceIndex = 201,
    /// The id of a ray query's candidate's instance.
    RayQueryCandidateInstanceId = 202,
    /// The geometry of a ray query's candidate.
    RayQueryCandidateGeometryIndex = 203,
    /// The primitive of a ray query's candidate.
    RayQueryCandidatePrimitiveIndex = 204,
    /// The index of a ray query's committed hit's instance.
    RayQueryCommittedInstanceIndex = 207,
    /// The id of a ray query's committed hit's instance.
    RayQueryCommittedInstanceId = 208,
    /// The geometry of a ray query's committed hit.
    RayQueryCommittedGeometryIndex = 209,
    /// The primitive of a ray query's committed hit.
    RayQueryCommittedPrimitiveIndex = 210,
    /// The hit-group contribution of a ray query's candidate's instance.
    RayQueryCandidateInstanceContribution = 214,
    /// The hit-group contribution of a ray query's committed hit's
    /// instance.
    RayQueryCommittedInstanceContribution = 215,
}

impl Operation {
    /// The class the operation's function is named for.
    pub const fn class(self) -> &'static str {
        match self {
            Self::FAbs
            | Self::Saturate
            | Self::Cos
            | Self::Sin
            | Self::Exp
            | Self::Frc
            | Self::Log
            | Self::Sqrt
            | Self::Rsqrt
            | Self::RoundNe
            | Self::RoundNi
            | Self::RoundPi
            | Self::RoundZ
            | Self::Bfrev => "unary",
            Self::IsNaN | Self::IsInf => "isSpecialFloat",
            Self::MakeDouble => "makeDouble",
            Self::SplitDouble => "splitDouble",
            Self::LoadInput => "loadInput",
            Self::StoreOutput => "storeOutput",
            Self::Discard => "discard",
            Self::Coverage => "coverage",
            Self::AttributeAtVertex => "attributeAtVertex",
            Self::IsHelperLane => "isHelperLane",
            Self::Countbits | Self::FirstbitLo | Self::FirstbitHi | Self::FirstbitSHi => {
                "unaryBits"
            }
            Self::FMax | Self::FMin | Self::IMax | Self::IMin | Self::UMax | Self::UMin => "binary",
            Self::QuadReadLaneAt => "quadReadLaneAt",
            Self::QuadOp => "quadOp",
            Self::LegacyF32ToF16 => "legacyF32ToF16",
            Self::LegacyF16ToF32 => "legacyF16ToF32",
            Self::WaveAllBitCount => "waveAllOp",
            Self::WavePrefixBitCount | Self::WavePrefixOp => "wavePrefixOp",
            Self::FMad | Self::Fma => "tertiary",
            Self::CBufferLoadLegacy => "cbufferLoadLegacy",
            Self::Sample => "sample",
            Self::SampleBias => "sampleBias",
            Self::SampleLevel => "sampleLevel",
            Self::SampleGrad => "sampleGrad",
            Self::SampleCmp => "sampleCmp",
            Self::SampleCmpLevelZero => "sampleCmpLevelZero",
            Self::TextureLoad => "textureLoad",
            Self::TextureStore => "textureStore",
            Self::BufferLoad => "bufferLoad",
            Self::BufferStore => "bufferStore",
            Self::GetDimensions => "getDimensions",
            Self::TextureGather => "textureGather",
            Self::TextureGatherCmp => "textureGatherCmp",
            Self::CalculateLod => "calculateLOD",
            Self::AtomicBinOp => "atomicBinOp",
            Self::AtomicCompareExchange => "atomicCompareExchange",
            Self::Barrier => "barrier",
            Self::EmitStream => "emitStream",
            Self::CutStream => "cutStream",
            Self::PrimitiveId => "primitiveID",
            Self::ThreadId => "threadId",
            Self::GroupId => "groupId",
            Self::ThreadIdInGroup => "threadIdInGroup",
            Self::FlattenedThreadIdInGroup => "flattenedThreadIdInGroup",
            Self::WaveGetLaneIndex => "waveGetLaneIndex",
            Self::WaveGetLaneCount => "waveGetLaneCount",
            Self::WaveActiveBallot => "waveActiveBallot",
            Self::WaveAnyTrue => "waveAnyTrue",
            Self::WaveAllTrue => "waveAllTrue",
            Self::WaveReadLaneAt => "waveReadLaneAt",
            Self::WaveReadLaneFirst => "waveReadLaneFirst",
            Self::WaveActiveOp => "waveActiveOp",
            Self::WaveActiveBit => "waveActiveBit",
            Self::RawBufferLoad => "rawBufferLoad",
            Self::RawBufferStore => "rawBufferStore",
            Self::Dot4AddI8Packed => "dot4AddPacked",
            Self::AnnotateHandle => "annotateHandle",
            Self::CreateHandleFromBinding => "createHandleFromBinding",
            Self::CreateHandleFromHeap => "createHandleFromHeap",
            Self::SetMeshOutputCounts => "setMeshOutputCounts",
            Self::EmitIndices => "emitIndices",
            Self::StoreVertexOutput => "storeVertexOutput",
            Self::StorePrimitiveOutput => "storePrimitiveOutput",
            operation => operation.ray_class(),
        }
    }

    /// The attributes of the operation's function.
    pub const fn attributes(self) -> Attributes {
        match self {
            Self::CBufferLoadLegacy
            | Self::Sample
            | Self::SampleBias
            | Self::SampleLevel
            | Self::SampleGrad
            | Self::SampleCmp
            | Self::SampleCmpLevelZero
            | Self::TextureLoad
            | Self::BufferLoad
            | Self::GetDimensions
            | Self::TextureGather
            | Self::TextureGatherCmp
            | Self::CalculateLod
            | Self::RawBufferLoad
            | Self::WaveGetLaneIndex
            | Self::IsHelperLane
            | Self::RayQueryCommittedStatus
            | Self::RayQueryCandidateTriangleFrontFace
            | Self::RayQueryCommittedTriangleFrontFace
            | Self::RayQueryCandidateTriangleBarycentrics
            | Self::RayQueryCommittedTriangleBarycentrics
            | Self::RayQueryCandidateTriangleRayT
            | Self::RayQueryCommittedRayT
            | Self::RayQueryCandidateInstanceIndex
            | Self::RayQueryCandidateInstanceId
            | Self::RayQueryCandidateGeometryIndex
            | Self::RayQueryCandidatePrimitiveIndex
            | Self::RayQueryCommittedInstanceIndex
            | Self::RayQueryCommittedInstanceId
            | Self::RayQueryCommittedGeometryIndex
            | Self::RayQueryCommittedPrimitiveIndex
            | Self::RayQueryCandidateInstanceContribution
            | Self::RayQueryCommittedInstanceContribution => Attributes::ReadOnly,
            Self::Barrier => Attributes::NoDuplicate,
            Self::WaveActiveBallot
            | Self::WaveAnyTrue
            | Self::WaveAllTrue
            | Self::WaveReadLaneAt
            | Self::WaveReadLaneFirst
            | Self::WaveActiveOp
            | Self::WaveActiveBit
            | Self::WavePrefixOp
            | Self::QuadReadLaneAt
            | Self::QuadOp
            | Self::WaveAllBitCount
            | Self::WavePrefixBitCount
            | Self::RawBufferStore
            | Self::BufferStore
            | Self::TextureStore
            | Self::AtomicBinOp
            | Self::AtomicCompareExchange
            | Self::StoreOutput
            | Self::EmitStream
            | Self::CutStream
            | Self::Discard
            | Self::SetMeshOutputCounts
            | Self::EmitIndices
            | Self::StoreVertexOutput
            | Self::StorePrimitiveOutput
            | Self::AllocateRayQuery
            | Self::RayQueryTraceRayInline
            | Self::RayQueryProceed
            | Self::RayQueryAbort
            | Self::RayQueryCommitNonOpaqueTriangleHit => Attributes::NoUnwind,
            _ => Attributes::ReadNone,
        }
    }

    /// Whether the operation's function is named for the type it is for.
    pub const fn overloaded(self) -> bool {
        !matches!(
            self,
            Self::Barrier
                | Self::GetDimensions
                | Self::WaveGetLaneIndex
                | Self::WaveGetLaneCount
                | Self::WaveActiveBallot
                | Self::WaveAnyTrue
                | Self::WaveAllTrue
                | Self::LegacyF32ToF16
                | Self::LegacyF16ToF32
                | Self::WaveAllBitCount
                | Self::WavePrefixBitCount
                | Self::Discard
                | Self::EmitStream
                | Self::CutStream
                | Self::AnnotateHandle
                | Self::CreateHandleFromBinding
                | Self::CreateHandleFromHeap
                | Self::SetMeshOutputCounts
                | Self::EmitIndices
                | Self::AllocateRayQuery
                | Self::RayQueryTraceRayInline
                | Self::RayQueryAbort
                | Self::RayQueryCommitNonOpaqueTriangleHit
        )
    }

    /// The class of a ray query's operation, every other's named in
    /// [`Self::class`]: its state's getters share one, the barycentrics'
    /// another.
    const fn ray_class(self) -> &'static str {
        match self {
            Self::AllocateRayQuery => "allocateRayQuery",
            Self::RayQueryTraceRayInline => "rayQuery_TraceRayInline",
            Self::RayQueryProceed => "rayQuery_Proceed",
            Self::RayQueryAbort => "rayQuery_Abort",
            Self::RayQueryCommitNonOpaqueTriangleHit => "rayQuery_CommitNonOpaqueTriangleHit",
            Self::RayQueryCandidateTriangleBarycentrics
            | Self::RayQueryCommittedTriangleBarycentrics => "rayQuery_StateVector",
            _ => "rayQuery_StateScalar",
        }
    }

    /// Whether it is a ray query's, which needs the card's ray-tracing
    /// tier 1.1.
    pub const fn queries_rays(self) -> bool {
        matches!(
            self,
            Self::AllocateRayQuery
                | Self::RayQueryTraceRayInline
                | Self::RayQueryProceed
                | Self::RayQueryAbort
                | Self::RayQueryCommitNonOpaqueTriangleHit
                | Self::RayQueryCommittedStatus
                | Self::RayQueryCandidateTriangleFrontFace
                | Self::RayQueryCommittedTriangleFrontFace
                | Self::RayQueryCandidateTriangleBarycentrics
                | Self::RayQueryCommittedTriangleBarycentrics
                | Self::RayQueryCandidateTriangleRayT
                | Self::RayQueryCommittedRayT
                | Self::RayQueryCandidateInstanceIndex
                | Self::RayQueryCandidateInstanceId
                | Self::RayQueryCandidateGeometryIndex
                | Self::RayQueryCandidatePrimitiveIndex
                | Self::RayQueryCommittedInstanceIndex
                | Self::RayQueryCommittedInstanceId
                | Self::RayQueryCommittedGeometryIndex
                | Self::RayQueryCommittedPrimitiveIndex
                | Self::RayQueryCandidateInstanceContribution
                | Self::RayQueryCommittedInstanceContribution
        )
    }
}

/// The barrier mode that synchronises a thread group and fences its
/// shared memory.
pub const BARRIER_GROUP_SHARED: u32 = 1 | 8;

/// Resource properties of an annotated handle: a constant buffer of the
/// given size, a raw buffer for reading, one for reading and writing, or a
/// sampler.
pub mod properties {
    /// The kind code of a typed buffer.
    pub const TYPED_BUFFER: u32 = 10;
    /// The element of a typed view the lowering declares: four 32-bit
    /// floats.
    pub const FOUR_FLOATS: u32 = 0x409;
    /// The element of a texture view integer atomics and counter stores
    /// go through: one 32-bit unsigned integer.
    pub const ONE_U32: u32 = 0x105;
    /// The element of a texture view 64-bit atomics go through: one 64-bit
    /// unsigned integer.
    pub const ONE_U64: u32 = 0x107;
    /// The kind code of a raw buffer.
    pub const RAW_BUFFER: u32 = 11;
    /// The kind code of a structured buffer, whose second word is its
    /// stride.
    pub const STRUCTURED_BUFFER: u32 = 12;
    /// The kind code of a constant buffer.
    pub const CONSTANT_BUFFER: u32 = 13;
    /// The kind code of a sampler.
    pub const SAMPLER: u32 = 14;
    /// The kind code of a ray-tracing structure, read by ray queries.
    pub const ACCELERATION_STRUCTURE: u32 = 16;
    /// The flag of a sampler that compares.
    pub const COMPARISON: u32 = 1 << 15;
    /// The flag of a resource the program writes.
    pub const WRITABLE: u32 = 1 << 12;
    /// The flag of a resource for writing whose accesses at a pixel come in
    /// the order of the primitives covering it.
    pub const RASTERIZER_ORDERED: u32 = 1 << 13;
    /// The flag of a resource for writing whose accesses other groups'
    /// writes reach while the program runs.
    pub const GLOBALLY_COHERENT: u32 = 1 << 14;
}

impl Module {
    /// The name of `ty` in an overloaded function's name.
    fn suffix(&self, ty: Type) -> String {
        match self.definition(ty) {
            TypeDef::Half => String::from("f16"),
            TypeDef::Float => String::from("f32"),
            TypeDef::Double => String::from("f64"),
            TypeDef::Int(bits) => format!("i{bits}"),
            _ => String::from("void"),
        }
    }

    /// The function of `operation` for `overload`, giving `result` and
    /// taking `parameters` after the code; declared the first time.
    pub fn operation(
        &mut self,
        operation: Operation,
        overload: Type,
        result: Type,
        parameters: &[Type],
    ) -> Value {
        let mut name = format!("dx.op.{}", operation.class());
        if operation.overloaded() {
            name.push('.');
            name.push_str(&self.suffix(overload));
        }
        let code = self.int(32);
        let mut all = vec![code];
        all.extend_from_slice(parameters);
        let ty = self.function_type(result, &all);
        self.declare(&name, ty, operation.attributes())
    }

    /// A call in `block` of `function`, the function of `operation`, with
    /// `arguments` after the code; the constant it gives instead when it
    /// is a bit operation of a constant.
    pub fn call_operation(
        &mut self,
        block: Block,
        function: Value,
        operation: Operation,
        arguments: &[Value],
    ) -> Value {
        if let Some(folded) = self.fold_bits(operation, arguments) {
            return folded;
        }
        let code = self.i32(operation as u32);
        let mut all = vec![code];
        all.extend_from_slice(arguments);
        self.call(block, function, &all)
    }

    /// `%dx.types.Handle`: a resource handle.
    pub fn handle_type(&mut self) -> Type {
        let byte = self.int(8);
        let pointer = self.pointer(byte, 0);
        self.structure(Some("dx.types.Handle"), &[pointer])
    }

    /// `%dx.types.ResBind`: a register range, its space and resource class.
    pub fn binding_type(&mut self) -> Type {
        let int = self.int(32);
        let byte = self.int(8);
        self.structure(Some("dx.types.ResBind"), &[int, int, int, byte])
    }

    /// `%dx.types.ResourceProperties`: a resource's kind and flags.
    pub fn properties_type(&mut self) -> Type {
        let int = self.int(32);
        self.structure(Some("dx.types.ResourceProperties"), &[int, int])
    }

    /// `%dx.types.ResRet.<element>`: four values loaded and a status.
    pub fn result_type(&mut self, element: Type) -> Type {
        let name = format!("dx.types.ResRet.{}", self.suffix(element));
        let status = self.int(32);
        self.structure(Some(&name), &[element, element, element, element, status])
    }

    /// `%dx.types.CBufRet.<element>`: a constant buffer row of 32-bit
    /// values.
    pub fn row_type(&mut self, element: Type) -> Type {
        let name = format!("dx.types.CBufRet.{}", self.suffix(element));
        self.structure(Some(&name), &[element, element, element, element])
    }

    /// `%dx.types.Dimensions`: a texture's size and levels.
    pub fn dimensions_type(&mut self) -> Type {
        let int = self.int(32);
        self.structure(Some("dx.types.Dimensions"), &[int, int, int, int])
    }

    /// `%dx.types.fouri32`: four 32-bit integers.
    pub fn four_type(&mut self) -> Type {
        let int = self.int(32);
        self.structure(Some("dx.types.fouri32"), &[int, int, int, int])
    }
}
