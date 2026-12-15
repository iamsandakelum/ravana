//! The program builder: a DXIL module with the types every program uses,
//! the handles of the binding contract, each made once in the entry block,
//! the memory a thread group shares, and [`Program::finish`], which
//! declares what the body uses and wraps it in the container the driver
//! takes.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::binding::{
    LAST_SAMPLER, ORDERED_FIRST_SPACE, ORDERED_KINDS, OrderedTable, ROOT_CBV_BYTES, ROOT_SPACE,
    SAMPLER_SLOTS, USER_SPACE,
};
use crate::container::Tag;
use crate::dxil::container::{
    self, BoundResource, GeometryValidation, Kind, MeshValidation, NO_HASH, Validation,
};
use crate::dxil::op::{Operation, properties};
use crate::dxil::signature::{self, Component, Element, Interpolation, Semantic};
use crate::dxil::{
    Binary, Block, Bound, Cast, Counter, Entry, GeometryState, MeshOutputs, Metadata, Module, Need,
    Passes, Predicate, Signatures, Type, Usage, Value, flat_group,
};
use crate::hash::FastSet;
use crate::lower::options::LayerForms;

/// The address space of the memory a thread group shares.
const GROUP_SHARED: u32 = 3;

/// Why a program other than a compute program of whole waves of 64 lanes
/// with a dword of shared memory to spare is not paired.
const UNPAIRED: &str =
    "lane pairs: not a compute program of whole waves of 64 lanes with a shared dword to spare";

/// The dwords of memory the host gives a thread group to share.
const SHARED_DWORDS: u32 = 8192;

/// The lanes of a console wave lane pairs take.
const PAIRED_WAVE: u32 = 64;

/// The lanes of the host waves lane pairs run on.
const PAIRED_HOST: u32 = 32;

/// The most views for writing a program binds by register before it must
/// declare that it binds more.
const FEW_VIEWS: usize = 8;

/// The primitive a geometry program reads: triangles.
const TRIANGLES: u32 = 3;

/// The topology a geometry program makes: triangle strips.
const TRIANGLE_STRIP: u32 = 5;

/// The streams a geometry program emits to: the first.
const FIRST_STREAM: u32 = 1;

/// The size the user data's annotation gives until [`Program::finish`]
/// sets it: one no constant buffer has, so no other constant shares it.
const UNSIZED: u32 = u32::MAX;

/// The validation data's resource type of a sampler.
const SAMPLER_RECORD: u32 = 1;

/// The validation data's resource type of a constant buffer.
const CONSTANT_RECORD: u32 = 2;

/// The validation data's resource type of a raw buffer the program reads.
const RAW_SRV_RECORD: u32 = 4;

/// The validation data's resource type of a raw buffer the program reads
/// and writes.
const RAW_UAV_RECORD: u32 = 7;

/// The validation data's resource type of a view of a format the program
/// reads and writes.
const TYPED_UAV_RECORD: u32 = 6;

/// The register class code of views for writing in a binding.
const UAV_CLASS: u8 = 1;

/// The component type codes of floats an element may have: 16, 32 and 64
/// bits, and the normalised ones.
const FLOAT_COMPONENTS: [u32; 9] = [8, 9, 10, 11, 12, 13, 14, 15, 16];

/// The component type codes of 64-bit integers.
const WIDE_COMPONENTS: [u32; 2] = [6, 7];

/// The types every program uses, made once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Types {
    /// `void`.
    pub void: Type,
    /// `i1`.
    pub bit: Type,
    /// `i8`.
    pub byte: Type,
    /// `i32`.
    pub int: Type,
    /// `float`.
    pub float: Type,
    /// `%dx.types.Handle`.
    pub handle: Type,
    /// `%dx.types.ResBind`.
    pub binding: Type,
    /// `%dx.types.ResourceProperties`.
    pub properties: Type,
    /// `%dx.types.CBufRet.i32`.
    pub row: Type,
}

impl Types {
    /// The types in `module`.
    fn new(module: &mut Module) -> Self {
        let int = module.int(32);
        Self {
            void: module.void(),
            bit: module.int(1),
            byte: module.int(8),
            int,
            float: module.float(),
            handle: module.handle_type(),
            binding: module.binding_type(),
            properties: module.properties_type(),
            row: module.row_type(int),
        }
    }
}

/// A program's kind, with what that kind needs besides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A vertex program.
    Vertex,
    /// A pixel program.
    Pixel {
        /// Whether depth and stencil are tested before it runs.
        early_depth: bool,
    },
    /// A geometry program reading triangles and making a triangle strip.
    Geometry {
        /// The most vertices one invocation emits.
        vertices: u32,
    },
    /// A compute program.
    Compute {
        /// The thread-group size.
        threads: [u32; 3],
    },
    /// A mesh program.
    Mesh(MeshOutputs),
}

impl Shape {
    /// The program's kind.
    pub const fn kind(self) -> Kind {
        match self {
            Self::Vertex => Kind::Vertex,
            Self::Pixel { .. } => Kind::Pixel,
            Self::Geometry { .. } => Kind::Geometry,
            Self::Compute { .. } => Kind::Compute,
            Self::Mesh(_) => Kind::Mesh,
        }
    }

    /// A mesh program's outputs; none for any other.
    pub const fn mesh(self) -> Option<MeshOutputs> {
        match self {
            Self::Mesh(outputs) => Some(outputs),
            _ => None,
        }
    }

    /// The thread-group size of compute and mesh programs.
    const fn threads(self) -> Option<[u32; 3]> {
        match self {
            Self::Compute { threads } => Some(threads),
            Self::Mesh(mesh) => Some(mesh.threads),
            Self::Vertex | Self::Pixel { .. } | Self::Geometry { .. } => None,
        }
    }
}

/// How a program takes a descriptor from a heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapAccess {
    /// From the sampler heap, else from the view heap.
    pub sampler: bool,
    /// Whether the index may differ between lanes.
    pub non_uniform: bool,
    /// The resource properties the handle is annotated with.
    pub properties: [u32; 2],
    /// Whether the index is known to be inside its heap, so it needs no
    /// clamp.
    pub bounded: bool,
}

/// A class of resources bound by register.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    /// Resources the program reads.
    Srv,
    /// Views for reading and writing.
    Uav,
    /// Constant buffers.
    Cbv,
    /// Samplers.
    Sampler,
}

impl Class {
    /// The class's code in a binding.
    const fn code(self) -> u8 {
        match self {
            Self::Srv => 0,
            Self::Uav => 1,
            Self::Cbv => 2,
            Self::Sampler => 3,
        }
    }
}

/// A finished program: its container and what the host binds for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// The container, under its hash.
    pub container: Vec<u8>,
    /// The dwords of user data it reads.
    pub user_dwords: u32,
    /// Its immediate sampler slots.
    pub samplers: u32,
    /// Those of its sampler slots that compare, as a mask.
    pub comparisons: u64,
    /// The title's root parameters it reads as root CBVs.
    pub root_cbvs: Vec<u32>,
    /// The title's root parameters it reads as root SRVs.
    pub root_srvs: Vec<u32>,
    /// The title's root parameters it reads and writes as root UAVs.
    pub root_uavs: Vec<u32>,
    /// The root SRV registers of the host top levels its ray queries
    /// trace.
    pub structures: Vec<u32>,
    /// The root UAV registers of the host's instance arrays and pool of
    /// copies of the triangles, which its committed hits' corners are read
    /// from.
    pub copies: Vec<u32>,
    /// The wave size it needs the host to run it with, if it needs one.
    pub wave_size: Option<u32>,
    /// Why some lane of it may see a value other than the console's, one
    /// line for each such form it takes; empty where it matches the
    /// console lane for lane.
    pub inexact: Vec<&'static str>,
    /// The tables of ordered views it reads and writes, which its root
    /// signature binds as the view heap from `u0` of each one's space.
    pub ordered: Vec<OrderedTable>,
}

/// A program being built.
#[derive(Debug)]
pub struct Program {
    /// The module its body is built in.
    pub module: Module,
    /// The types every program uses.
    pub types: Types,
    /// Its kind and what that kind needs.
    shape: Shape,
    /// The entry function.
    main: Value,
    /// The entry block, where handles are made.
    pub entry: Block,
    /// What it reads.
    pub inputs: Vec<Element>,
    /// What it writes for each vertex or pixel.
    pub outputs: Vec<Element>,
    /// What a mesh program writes for each primitive.
    pub primitives: Vec<Element>,
    /// The wave size it needs, if it needs one.
    pub wave_size: Option<u32>,
    /// The forms taken whose values some lane may see differ from the
    /// console's, by why.
    pub inexact: BTreeSet<&'static str>,
    /// Whether a heap index the handle does not mark as differing between
    /// lanes, and no constant, is read from the wave's first lane before
    /// its clamp, as a pixel program for an AMD card's compiler takes it.
    pub heap_first_lane: bool,
    /// Whether every heap index but a constant is marked as differing
    /// between lanes, as an RDNA 2 card's driver needs in some programs.
    pub heap_per_lane: bool,
    /// Whether every view for writing the lowering takes from the heaps is
    /// globally coherent, as an AMD card's compute program that writes
    /// memory, meets at a barrier and reads memory takes them.
    pub coherent_views: bool,
    /// Where every view for writing the lowering takes from the heaps is
    /// also stored through once, past its last element, as an AMD card's
    /// coherent compute program under the compatibility layer takes them,
    /// the handles stored through so far; none where they are not.
    pub(crate) written: Option<FastSet<Value>>,
    /// The compatibility layer's forms its body is given as it is
    /// finished; none on Windows.
    layer: LayerForms,
    /// The view heap's slot of a view of nothing, which indices past the
    /// heap read; 0 for none.
    null_slot: u32,
    /// The dwords of user data it reads.
    user_dwords: u32,
    /// The user data's handle, once made.
    user_data: Option<Value>,
    /// The rows of user data read, by row.
    user_rows: HashMap<u32, Value>,
    /// The rows of user data read at a row plus a word the host sets to 0,
    /// by row and that word.
    hidden_rows: HashMap<(u32, Value), Value>,
    /// The user words read, by index.
    user_words: HashMap<u32, Value>,
    /// The immediate sampler handles, by slot.
    samplers: BTreeMap<u32, Value>,
    /// The immediate sampler slots that compare, as a mask.
    comparisons: u64,
    /// The title's root view handles, by class and root parameter.
    roots: BTreeMap<(Class, u32), Value>,
    /// The host top levels' handles, by root SRV register.
    structures: BTreeMap<u32, Value>,
    /// The handles of the host's instance arrays and pool of copies of the
    /// triangles, by root UAV register.
    copies: BTreeMap<u32, Value>,
    /// The dwords of the memory the thread group shares.
    shared_dwords: u32,
    /// That memory, once made.
    shared: Option<Value>,
    /// The tables of ordered views it takes, in first use, each in the
    /// register space after the one before's.
    ordered: Vec<OrderedTable>,
}

impl Program {
    /// An empty program of `shape` whose view indices past the heap read
    /// the view heap's `null_slot`, 0 for none. Its body starts in
    /// [`Program::entry`].
    pub fn new(shape: Shape, null_slot: u32) -> Self {
        let mut module = Module::new();
        let types = Types::new(&mut module);
        let main = module.entry("main");
        let entry = module.block();
        Self {
            module,
            types,
            shape,
            main,
            entry,
            inputs: Vec::new(),
            outputs: Vec::new(),
            primitives: Vec::new(),
            wave_size: None,
            inexact: BTreeSet::new(),
            heap_first_lane: false,
            heap_per_lane: false,
            coherent_views: false,
            written: None,
            layer: LayerForms::NONE,
            null_slot,
            user_dwords: 0,
            user_data: None,
            user_rows: HashMap::new(),
            hidden_rows: HashMap::new(),
            user_words: HashMap::new(),
            samplers: BTreeMap::new(),
            comparisons: 0,
            roots: BTreeMap::new(),
            structures: BTreeMap::new(),
            copies: BTreeMap::new(),
            shared_dwords: 0,
            shared: None,
            ordered: Vec::new(),
        }
    }

    /// The same, in the forms an AMD card's compiler is given: a heap
    /// index from the wave's first lane, every view for writing globally
    /// coherent, blocks that only jump on left out as the program is
    /// written, and every view for writing stored through once, as
    /// `first_lane`, `coherent`, `edges` and `written` say.
    #[must_use]
    pub fn with_heaps(
        mut self,
        (first_lane, coherent, edges, written): (bool, bool, bool, bool),
    ) -> Self {
        self.heap_first_lane = first_lane;
        self.coherent_views = coherent;
        self.module.fold_edges = edges;
        self.written = written.then(FastSet::default);
        self
    }

    /// The same, its body given the compatibility layer's `forms` as it is
    /// finished.
    #[must_use]
    pub const fn with_layer(mut self, forms: LayerForms) -> Self {
        self.layer = forms;
        self
    }

    /// The same with every heap index but a constant marked as differing
    /// between lanes where `on`, as an RDNA 2 card's driver needs in some
    /// programs.
    #[must_use]
    pub fn per_lane_heaps(mut self, on: bool) -> Self {
        self.heap_per_lane = on;
        self
    }

    /// The same with each branch on a negated bit made a branch on that
    /// bit, its ways swapped, as the module is finished, where `on`.
    #[must_use]
    pub fn plain_branches(mut self, on: bool) -> Self {
        self.module.plain_branches = on;
        self
    }

    /// The program's kind.
    pub const fn kind(&self) -> Kind {
        self.shape.kind()
    }

    /// The thread-group size of a compute or mesh program; none for
    /// another.
    pub const fn group(&self) -> Option<[u32; 3]> {
        self.shape.threads()
    }

    /// Whether the program may write a view of its own without changing
    /// when depth is tested: any but a pixel program whose test is not
    /// given before it, which a write would move after it.
    pub const fn reports_views(&self) -> bool {
        !matches!(self.shape, Shape::Pixel { early_depth: false })
    }

    /// The user words whose reads matter now, as the module's liveness
    /// finds them before it is tidied: a word read only into values nothing
    /// uses is left out.
    pub fn live_user_words(&self) -> BTreeSet<u32> {
        let live = self.module.live();
        self.user_words
            .iter()
            .filter(|&(_, &value)| match value {
                Value::Instruction(at) => live.get(at as usize).copied().unwrap_or(false),
                _ => true,
            })
            .map(|(&index, _)| index)
            .collect()
    }

    /// User word `index`, read once, in the entry block.
    pub fn user_word(&mut self, index: u32) -> Value {
        if let Some(&word) = self.user_words.get(&index) {
            return word;
        }
        self.user_dwords = self.user_dwords.max(index.saturating_add(1));
        let row = self.user_row(index / 4);
        let word = self.module.extract(self.entry, row, index % 4);
        self.user_words.insert(index, word);
        word
    }

    /// User word `index`, read once, in the entry block, from its row plus
    /// `zero`, a user word the host sets to 0
    /// ([`super::binding::HostWord::Zero`]): the same word, at a row the
    /// driver cannot know when it compiles the program.
    pub fn user_word_hidden(&mut self, index: u32, zero: Value) -> Value {
        if let Some(&word) = self.user_words.get(&index) {
            return word;
        }
        self.user_dwords = self.user_dwords.max(index.saturating_add(1));
        let row = self.hidden_row(index / 4, zero);
        let word = self.module.extract(self.entry, row, index % 4);
        self.user_words.insert(index, word);
        word
    }

    /// Discards the pixel in `block` where `mask`, a quad-mask word
    /// ([`super::binding::HostWord::QuadMask`]), leaves out its place in its
    /// 2 by 2 quad: bit `(x & 1) | (y & 1) << 1` of the render-target column
    /// x and row y its position, input element `position`, gives, both
    /// marked read. A discarded pixel goes on as a helper of its quad,
    /// writing no target, depth or view.
    pub fn discard_outside_quad(&mut self, block: Block, position: u32, mask: Value) {
        let Types {
            void,
            bit,
            byte,
            int,
            float,
            ..
        } = self.types;
        let load =
            self.module
                .operation(Operation::LoadInput, float, float, &[int, int, byte, int]);
        let element = self.module.i32(position);
        let first_row = self.module.i32(0);
        let vertex = self.module.undef(int);
        let one = self.module.i32(1);
        let mut parities = [one; 2];
        for (parity, column) in parities.iter_mut().zip(0_u8..) {
            let channel = self.module.i8(column);
            let loaded = self.module.call_operation(
                block,
                load,
                Operation::LoadInput,
                &[element, first_row, channel, vertex],
            );
            let whole = self.module.cast(block, Cast::FpToUi, loaded, int);
            *parity = self.module.binary(block, Binary::And, whole, one);
        }
        if let Some(input) = usize::try_from(position)
            .ok()
            .and_then(|index| self.inputs.get_mut(index))
        {
            input.used |= 0b11;
        }
        let below = self.module.binary(block, Binary::Shl, parities[1], one);
        let place = self.module.binary(block, Binary::Or, parities[0], below);
        let shifted = self.module.binary(block, Binary::LShr, mask, place);
        let kept = self.module.binary(block, Binary::And, shifted, one);
        let zero = self.module.i32(0);
        let left_out = self.module.compare(block, Predicate::Eq, kept, zero);
        let discard = self
            .module
            .operation(Operation::Discard, void, void, &[bit]);
        self.module
            .call_operation(block, discard, Operation::Discard, &[left_out]);
    }

    /// Row `row` of the user data, read once, in the entry block.
    fn user_row(&mut self, row: u32) -> Value {
        if let Some(&loaded) = self.user_rows.get(&row) {
            return loaded;
        }
        let (handle, load) = self.row_load();
        let at = self.module.i32(row);
        let loaded = self.module.call_operation(
            self.entry,
            load,
            Operation::CBufferLoadLegacy,
            &[handle, at],
        );
        self.user_rows.insert(row, loaded);
        loaded
    }

    /// Row `row` of the user data, read once, in the entry block, at `row`
    /// plus `zero`.
    fn hidden_row(&mut self, row: u32, zero: Value) -> Value {
        if let Some(&loaded) = self.hidden_rows.get(&(row, zero)) {
            return loaded;
        }
        let (handle, load) = self.row_load();
        let named = self.module.i32(row);
        let at = self.module.binary(self.entry, Binary::Add, named, zero);
        let loaded = self.module.call_operation(
            self.entry,
            load,
            Operation::CBufferLoadLegacy,
            &[handle, at],
        );
        self.hidden_rows.insert((row, zero), loaded);
        loaded
    }

    /// The user data's handle and the operation reading a row of it.
    fn row_load(&mut self) -> (Value, Value) {
        let handle = self.user_data();
        let Types {
            int,
            handle: handle_type,
            row: row_type,
            ..
        } = self.types;
        let load = self.module.operation(
            Operation::CBufferLoadLegacy,
            int,
            row_type,
            &[handle_type, int],
        );
        (handle, load)
    }

    /// The user data's handle, made the first time; annotated with a size
    /// no constant buffer has until [`Program::finish`] sets it.
    fn user_data(&mut self) -> Value {
        if let Some(handle) = self.user_data {
            return handle;
        }
        let handle = self.bound(
            Class::Cbv,
            USER_SPACE,
            0,
            [properties::CONSTANT_BUFFER, UNSIZED],
        );
        self.user_data = Some(handle);
        handle
    }

    /// The root CBV of the title's root parameter `slot`, made once.
    pub fn root_cbv(&mut self, slot: u32) -> Value {
        self.root(
            Class::Cbv,
            slot,
            [properties::CONSTANT_BUFFER, ROOT_CBV_BYTES],
        )
    }

    /// The root SRV, a raw buffer, of the title's root parameter `slot`,
    /// made once.
    pub fn root_srv(&mut self, slot: u32) -> Value {
        self.root(Class::Srv, slot, [properties::RAW_BUFFER, 0])
    }

    /// The root UAV, a raw buffer, of the title's root parameter `slot`,
    /// made once.
    pub fn root_uav(&mut self, slot: u32) -> Value {
        self.root(
            Class::Uav,
            slot,
            [properties::RAW_BUFFER | properties::WRITABLE, 0],
        )
    }

    /// The root view of `class` of the title's root parameter `slot`,
    /// annotated with `described`, made once.
    fn root(&mut self, class: Class, slot: u32, described: [u32; 2]) -> Value {
        if let Some(&handle) = self.roots.get(&(class, slot)) {
            return handle;
        }
        let handle = self.bound(class, ROOT_SPACE, slot, described);
        self.roots.insert((class, slot), handle);
        handle
    }

    /// The host top level bound at the root SRV `register` of the root
    /// views' space, a ray-tracing structure, made once.
    pub fn structure(&mut self, register: u32) -> Value {
        if let Some(&handle) = self.structures.get(&register) {
            return handle;
        }
        let handle = self.bound(
            Class::Srv,
            ROOT_SPACE,
            register,
            [properties::ACCELERATION_STRUCTURE, 0],
        );
        self.structures.insert(register, handle);
        handle
    }

    /// The host's instance array or pool of copies of the triangles bound
    /// at the root UAV `register` of the root views' space, a raw buffer
    /// read only, made once.
    pub fn copies(&mut self, register: u32) -> Value {
        if let Some(&handle) = self.copies.get(&register) {
            return handle;
        }
        let handle = self.bound(
            Class::Uav,
            ROOT_SPACE,
            register,
            [properties::RAW_BUFFER | properties::WRITABLE, 0],
        );
        self.copies.insert(register, handle);
        handle
    }

    /// The immediate sampler of `slot`, made once; it compares when the
    /// slot's first use says so. None past the slots a program has.
    pub fn sampler(&mut self, slot: u32, comparison: bool) -> Option<Value> {
        if slot >= SAMPLER_SLOTS {
            return None;
        }
        if let Some(&handle) = self.samplers.get(&slot) {
            return Some(handle);
        }
        let kind = if comparison {
            properties::SAMPLER | properties::COMPARISON
        } else {
            properties::SAMPLER
        };
        let handle = self.bound(Class::Sampler, USER_SPACE, slot, [kind, 0]);
        if comparison {
            self.comparisons |= 1 << slot;
        }
        self.samplers.insert(slot, handle);
        Some(handle)
    }

    /// A handle to the resource of `class` at `register` of `space`,
    /// annotated with `described`, made in the entry block.
    fn bound(&mut self, class: Class, space: u32, register: u32, described: [u32; 2]) -> Value {
        let Types {
            void,
            bit,
            int,
            handle,
            binding,
            properties: annotation,
            ..
        } = self.types;
        let create = self.module.operation(
            Operation::CreateHandleFromBinding,
            void,
            handle,
            &[binding, int, bit],
        );
        let annotate = self.module.operation(
            Operation::AnnotateHandle,
            void,
            handle,
            &[handle, annotation],
        );
        let fields = [
            self.module.i32(register),
            self.module.i32(register),
            self.module.i32(space),
            self.module.i8(class.code()),
        ];
        let range = self.module.aggregate(binding, &fields);
        let index = self.module.i32(register);
        let uniform = self.module.bool(false);
        let created = self.module.call_operation(
            self.entry,
            create,
            Operation::CreateHandleFromBinding,
            &[range, index, uniform],
        );
        let described = self.annotation(described);
        self.module.call_operation(
            self.entry,
            annotate,
            Operation::AnnotateHandle,
            &[created, described],
        )
    }

    /// A handle, made in `block`, to the ordered view at the view heap's
    /// slot `index`, of the resource properties `described` with the
    /// rasterizer-ordered flag added: the index clamped as a heap index is,
    /// taken in the table of its kind, the first use of a kind giving it
    /// the next register space; none past the kinds a program takes.
    pub fn ordered_view(
        &mut self,
        block: Block,
        index: Value,
        described: [u32; 2],
        non_uniform: bool,
    ) -> Option<Value> {
        let [kind, element] = described;
        let code = kind & 0xFF;
        let known = self
            .ordered
            .iter()
            .position(|table| table.kind == code && table.element == element);
        if known.is_none() {
            let count = u32::try_from(self.ordered.len()).ok()?;
            if count >= ORDERED_KINDS {
                return None;
            }
            self.ordered.push(OrderedTable {
                space: ORDERED_FIRST_SPACE + count,
                kind: code,
                element,
            });
        }
        let place = known.unwrap_or(self.ordered.len() - 1);
        let space = self.ordered.get(place)?.space;
        let index = if self.null_slot == 0 {
            index
        } else {
            self.at_most(block, index, self.null_slot)
        };
        let Types {
            void,
            bit,
            int,
            handle,
            binding,
            properties: annotation,
            ..
        } = self.types;
        let create = self.module.operation(
            Operation::CreateHandleFromBinding,
            void,
            handle,
            &[binding, int, bit],
        );
        let annotate = self.module.operation(
            Operation::AnnotateHandle,
            void,
            handle,
            &[handle, annotation],
        );
        let fields = [
            self.module.i32(0),
            self.module.i32(u32::MAX),
            self.module.i32(space),
            self.module.i8(UAV_CLASS),
        ];
        let range = self.module.aggregate(binding, &fields);
        let varying = self.module.bool(non_uniform);
        let created = self.module.call_operation(
            block,
            create,
            Operation::CreateHandleFromBinding,
            &[range, index, varying],
        );
        let described = self.annotation([
            kind | properties::WRITABLE | properties::RASTERIZER_ORDERED,
            element,
        ]);
        Some(self.module.call_operation(
            block,
            annotate,
            Operation::AnnotateHandle,
            &[created, described],
        ))
    }

    /// The record of the table of ordered views `table`, the `id`th view
    /// for writing the program declares: every view of the heap from `u0`
    /// of its space, of a structure of its element's component.
    fn ordered_record(&mut self, id: u32, table: OrderedTable) -> Metadata {
        let raw = table.kind == properties::RAW_BUFFER;
        let component = (!raw).then_some(table.element & 0xFF);
        let field = match component {
            Some(component) if FLOAT_COMPONENTS.contains(&component) => self.types.float,
            Some(component) if WIDE_COMPONENTS.contains(&component) => self.module.int(64),
            _ => self.types.int,
        };
        let name = match component {
            Some(component) => format!("class.RasterizerOrdered.{}.{component}", table.kind),
            None => String::from("struct.RasterizerOrderedByteAddressBuffer"),
        };
        let ty = self.module.structure(Some(&name), &[field]);
        let resource = Bound {
            id,
            ty,
            register: 0,
            space: table.space,
        };
        self.module.ordered_view(resource, table.kind, component)
    }

    /// The annotation constant of resource properties `described`.
    fn annotation(&mut self, [kind, extra]: [u32; 2]) -> Value {
        let fields = [self.module.i32(kind), self.module.i32(extra)];
        self.module.aggregate(self.types.properties, &fields)
    }

    /// A handle to the descriptor at `index` of a heap, made in `block` as
    /// `access` says. An index not known to be inside its heap is clamped:
    /// a sampler index to the last sampler a program reaches, a view index
    /// to the null slot when there is one; before that, where
    /// [`Program::heap_first_lane`] asks, an index not marked as differing
    /// between lanes, and no constant, is the wave's first lane's. Where
    /// [`Program::heap_per_lane`] asks, every index but a constant is
    /// marked as differing between lanes first.
    pub fn heap(&mut self, block: Block, index: Value, access: HeapAccess) -> Value {
        let access = HeapAccess {
            non_uniform: access.non_uniform
                || (self.heap_per_lane && self.module.int_value(index).is_none()),
            ..access
        };
        let index = if self.heap_first_lane
            && !access.non_uniform
            && self.module.int_value(index).is_none()
        {
            let int = self.types.int;
            let first = self
                .module
                .operation(Operation::WaveReadLaneFirst, int, int, &[int]);
            self.module
                .call_operation(block, first, Operation::WaveReadLaneFirst, &[index])
        } else {
            index
        };
        let limit = if access.bounded {
            None
        } else if access.sampler {
            Some(LAST_SAMPLER)
        } else {
            (self.null_slot != 0).then_some(self.null_slot)
        };
        let index = match limit {
            Some(limit) => self.at_most(block, index, limit),
            None => index,
        };
        let Types {
            void,
            bit,
            int,
            handle,
            properties: annotation,
            ..
        } = self.types;
        let create = self.module.operation(
            Operation::CreateHandleFromHeap,
            void,
            handle,
            &[int, bit, bit],
        );
        let annotate = self.module.operation(
            Operation::AnnotateHandle,
            void,
            handle,
            &[handle, annotation],
        );
        let sampler = self.module.bool(access.sampler);
        let non_uniform = self.module.bool(access.non_uniform);
        let created = self.module.call_operation(
            block,
            create,
            Operation::CreateHandleFromHeap,
            &[index, sampler, non_uniform],
        );
        let described = self.annotation(access.properties);
        self.module.call_operation(
            block,
            annotate,
            Operation::AnnotateHandle,
            &[created, described],
        )
    }

    /// A handle to the view at `index` of the view heap, made in `block`
    /// as `access` says, its index clamped to the null slot, or to the
    /// last index where there is none, by a minimum the clean-up keeps
    /// apart, so no other handle takes the same index value.
    pub fn heap_apart(&mut self, block: Block, index: Value, access: HeapAccess) -> Value {
        let limit = if self.null_slot == 0 {
            u32::MAX
        } else {
            self.null_slot
        };
        let clamped = self.at_most(block, index, limit);
        if let Value::Instruction(at) = clamped {
            self.module.keep_apart(at);
        }
        self.heap(
            block,
            clamped,
            HeapAccess {
                bounded: true,
                ..access
            },
        )
    }

    /// The unsigned `value` clamped to at most `limit`, in `block` unless
    /// it is a constant.
    fn at_most(&mut self, block: Block, value: Value, limit: u32) -> Value {
        if let Some(known) = self.module.int_value(value) {
            let known = u32::try_from(known & 0xFFFF_FFFF).unwrap_or(u32::MAX);
            return self.module.i32(known.min(limit));
        }
        let int = self.types.int;
        let minimum = self
            .module
            .operation(Operation::UMin, int, int, &[int, int]);
        let limit = self.module.i32(limit);
        self.module
            .call_operation(block, minimum, Operation::UMin, &[value, limit])
    }

    /// The dwords of the memory the thread group shares, so far.
    pub const fn shared_dwords(&self) -> u32 {
        self.shared_dwords
    }

    /// Adds `dwords` to the memory the thread group shares, giving the
    /// first of them; none once that memory is made, its size then fixed.
    pub fn reserve_shared(&mut self, dwords: u32) -> Option<u32> {
        if self.shared.is_some() {
            return None;
        }
        let first = self.shared_dwords;
        self.shared_dwords = first.checked_add(dwords)?;
        Some(first)
    }

    /// The memory the thread group shares, an array of its dwords, made
    /// the first time.
    pub fn shared(&mut self) -> Value {
        if let Some(shared) = self.shared {
            return shared;
        }
        let array = self
            .module
            .array(u64::from(self.shared_dwords), self.types.int);
        let shared = self.module.global("lds", array, GROUP_SHARED, None);
        self.shared = Some(shared);
        shared
    }

    /// The program, lowered for waves of 64 lanes, rewritten for host
    /// waves of 32 whose threads each run console lanes n and n + 32: it
    /// then needs waves of 32 and declares half the console's threads in
    /// one row, and a group of several console waves takes one dword of
    /// shared memory past the program's, where its host waves count
    /// themselves behind a barrier of `mode`: in an array of its own where
    /// the program's is made.
    ///
    /// # Errors
    ///
    /// Refuses a program other than a compute program of whole waves of 64
    /// lanes, one of several console waves a group using all the shared
    /// memory the host gives, and what the rewrite refuses.
    pub fn pair_lanes(&mut self, mode: u32) -> Result<(), &'static str> {
        let Shape::Compute { threads } = self.shape else {
            return Err(UNPAIRED);
        };
        let group: u32 = threads.iter().map(|&count| count.max(1)).product();
        if self.wave_size != Some(PAIRED_WAVE) || !group.is_multiple_of(PAIRED_WAVE) {
            return Err(UNPAIRED);
        }
        let counter = if group > PAIRED_WAVE {
            if self.shared_dwords >= SHARED_DWORDS {
                return Err(UNPAIRED);
            }
            let (shared, dword) = if self.shared.is_some() {
                let array = self.module.array(1, self.types.int);
                (self.module.global("pairs", array, GROUP_SHARED, None), 0)
            } else {
                let dword = self.shared_dwords;
                self.shared_dwords += 1;
                (self.shared(), dword)
            };
            Some(Counter {
                shared,
                dword,
                mode,
            })
        } else {
            None
        };
        self.module.pair_lanes(counter)?;
        self.shape = Shape::Compute {
            threads: [group / 2, 1, 1],
        };
        self.wave_size = Some(PAIRED_HOST);
        Ok(())
    }

    /// The root parameters of the root views of `class`, ascending.
    fn slots(&self, class: Class) -> Vec<u32> {
        self.roots
            .keys()
            .filter(|&&(of, _)| of == class)
            .map(|&(_, slot)| slot)
            .collect()
    }

    /// The immediate sampler slots: up to the highest used.
    fn sampler_slots(&self) -> u32 {
        self.samplers
            .last_key_value()
            .map_or(0, |(&slot, _)| slot + 1)
    }

    /// The finished program: the body tidied by `passes`, given the
    /// compatibility layer's forms it was told, what it still uses
    /// declared, and the module wrapped in the container the driver takes,
    /// under its hash. The body's last blocks must have ended.
    pub fn finish(mut self, passes: Passes) -> Finished {
        let kind = self.kind();
        if kind == Kind::Pixel {
            settle_packed_inputs(&mut self.inputs);
        }
        let user_bytes = self.user_dwords.saturating_mul(4).next_multiple_of(16);
        if self.user_data.is_some() {
            let placeholder = self.annotation([properties::CONSTANT_BUFFER, UNSIZED]);
            let sized = [
                self.module.i32(properties::CONSTANT_BUFFER),
                self.module.i32(user_bytes),
            ];
            self.module.rewrite_aggregate(placeholder, &sized);
        }
        self.module.tidy(passes);
        if passes.contains(Passes::GATES) && kind != Kind::Pixel {
            self.module.gate();
        }
        if self.layer.keeps(LayerForms::INTEGER_LOADS) {
            self.module.integer_loads();
        }
        if self.layer.keeps(LayerForms::FLAT_GROUPS)
            && let Shape::Compute { threads } = self.shape
            && self
                .wave_size
                .is_some_and(|lanes| flat_group(threads, lanes))
            && self.module.flat_threads(threads)
        {
            self.shape = Shape::Compute {
                threads: [threads.iter().product(), 1, 1],
            };
        }
        if self.layer.keeps(LayerForms::ONE_RETURN) {
            self.module.one_return();
        }
        if self.layer.keeps(LayerForms::ONE_LATCH) {
            self.module.one_latch();
            self.module.keep_latches = true;
        }
        if self.module.plain_branches {
            self.module.branch_on_plain_bits();
        }
        let resources = self.resource_lists(user_bytes);
        let usage = self.usage();
        self.describe(resources, usage.shader_flags());
        let program = container::program(kind, &self.module.bitcode());
        let features = container::features(usage.features());
        let inputs = signature::part(&self.inputs, true);
        let outputs = signature::part(&self.outputs, false);
        let primitives = signature::part(&self.primitives, false);
        let validation = self.validation();
        let mut parts = vec![
            (Tag::SFI0, features.as_slice()),
            (Tag::ISG1, inputs.as_slice()),
            (Tag::OSG1, outputs.as_slice()),
        ];
        if kind == Kind::Mesh {
            parts.push((Tag::PSG1, primitives.as_slice()));
        }
        parts.extend([
            (Tag::PSV0, validation.as_slice()),
            (Tag::HASH, NO_HASH.as_slice()),
            (Tag::DXIL, program.as_slice()),
        ]);
        Finished {
            container: container::build(&parts),
            user_dwords: self.user_dwords,
            samplers: self.sampler_slots(),
            comparisons: self.comparisons,
            root_cbvs: self.slots(Class::Cbv),
            root_srvs: self.slots(Class::Srv),
            root_uavs: self.slots(Class::Uav),
            structures: self.structures.keys().copied().collect(),
            copies: self.copies.keys().copied().collect(),
            wave_size: self.wave_size,
            inexact: self.inexact.iter().copied().collect(),
            ordered: self.ordered,
        }
    }

    /// What a geometry program's entry says of the primitives it takes
    /// and makes.
    const fn geometry(&self) -> Option<GeometryState> {
        match self.shape {
            Shape::Geometry { vertices } => Some(GeometryState {
                input: TRIANGLES,
                vertices,
                streams: FIRST_STREAM,
                topology: TRIANGLE_STRIP,
                instances: 1,
            }),
            Shape::Vertex | Shape::Pixel { .. } | Shape::Compute { .. } | Shape::Mesh(_) => None,
        }
    }

    /// Adds the metadata that makes the module the program: its
    /// signatures unless it computes, `resources`, `flags` and the entry's
    /// properties.
    fn describe(&mut self, resources: Option<Metadata>, flags: u64) {
        let kind = self.kind();
        let geometry = self.geometry();
        let (threads, mesh) = match self.shape {
            Shape::Compute { threads } => (Some(threads), None),
            Shape::Mesh(mesh) => (None, Some(mesh)),
            Shape::Vertex | Shape::Pixel { .. } | Shape::Geometry { .. } => (None, None),
        };
        let signatures = (kind != Kind::Compute).then_some(Signatures {
            inputs: &self.inputs,
            outputs: &self.outputs,
            primitives: &self.primitives,
        });
        self.module.describe(&Entry {
            function: self.main,
            name: "main",
            kind,
            signatures,
            resources,
            flags,
            threads,
            wave_size: self.wave_size,
            mesh,
            geometry,
        });
    }

    /// The `PSV0` part.
    fn validation(&self) -> Vec<u8> {
        let mesh = match self.shape {
            Shape::Mesh(mesh) => Some(MeshValidation {
                group_shared: if self
                    .shared
                    .is_some_and(|shared| self.module.declares(shared))
                {
                    self.shared_dwords.saturating_mul(4)
                } else {
                    0
                },
                vertices: u16::try_from(mesh.vertices).unwrap_or(u16::MAX),
                primitives: u16::try_from(mesh.primitives).unwrap_or(u16::MAX),
                topology: u8::try_from(mesh.topology).unwrap_or(u8::MAX),
            }),
            Shape::Vertex
            | Shape::Pixel { .. }
            | Shape::Geometry { .. }
            | Shape::Compute { .. } => None,
        };
        let geometry = self.geometry().map(|geometry| GeometryValidation {
            input: geometry.input,
            topology: geometry.topology,
            streams: geometry.streams,
            vertices: u16::try_from(geometry.vertices).unwrap_or(u16::MAX),
        });
        let sampled = self.inputs.iter().any(|input| {
            matches!(
                input.interpolation,
                Interpolation::LinearSample | Interpolation::NoPerspectiveSample
            ) || input.semantic == Semantic::SampleIndex
        });
        container::validation(&Validation {
            kind: self.kind(),
            threads: self.shape.threads().unwrap_or_default(),
            wave_size: self.wave_size,
            resources: &self.bindings(),
            inputs: &self.inputs,
            outputs: &self.outputs,
            primitives: &self.primitives,
            writes_special: self.writes_special(),
            sample_frequency: sampled,
            mesh,
            geometry,
        })
    }

    /// The resource lists the entry names, none when the program binds
    /// nothing by register: the user data of `user_bytes` first among the
    /// constant buffers, then the root CBVs; the immediate samplers; the
    /// root SRVs; the root UAVs.
    fn resource_lists(&mut self, user_bytes: u32) -> Option<Metadata> {
        let int = self.types.int;
        let mut cbvs = Vec::new();
        if self.user_data.is_some() {
            let dwords = self.user_dwords.next_multiple_of(4);
            let array = self.module.array(u64::from(dwords), int);
            let ty = self.module.structure(Some("UserData"), &[array]);
            let resource = Bound {
                id: 0,
                ty,
                register: 0,
                space: USER_SPACE,
            };
            cbvs.push(self.module.constant_buffer(resource, user_bytes));
        }
        let root_cbvs = self.slots(Class::Cbv);
        if !root_cbvs.is_empty() {
            let array = self.module.array(u64::from(ROOT_CBV_BYTES / 4), int);
            let ty = self.module.structure(Some("RootCbv"), &[array]);
            for slot in root_cbvs {
                let resource = Bound {
                    id: list_index(&cbvs),
                    ty,
                    register: slot,
                    space: ROOT_SPACE,
                };
                cbvs.push(self.module.constant_buffer(resource, ROOT_CBV_BYTES));
            }
        }
        let comparisons = self.comparisons;
        let state = self.module.structure(Some("struct.SamplerState"), &[int]);
        let samplers: Vec<Metadata> = (0..self.sampler_slots())
            .map(|slot| {
                let resource = Bound {
                    id: slot,
                    ty: state,
                    register: slot,
                    space: USER_SPACE,
                };
                self.module
                    .sampler(resource, comparisons & (1 << slot) != 0)
            })
            .collect();
        let read = self
            .module
            .structure(Some("struct.ByteAddressBuffer"), &[int]);
        let mut srvs: Vec<Metadata> = (0..)
            .zip(self.slots(Class::Srv))
            .map(|(id, slot)| {
                self.module.raw_buffer_srv(Bound {
                    id,
                    ty: read,
                    register: slot,
                    space: ROOT_SPACE,
                })
            })
            .collect();
        if !self.structures.is_empty() {
            let traced = self
                .module
                .structure(Some("struct.RaytracingAccelerationStructure"), &[int]);
            let registers: Vec<u32> = self.structures.keys().copied().collect();
            for register in registers {
                let record = self.module.acceleration_structure(Bound {
                    id: list_index(&srvs),
                    ty: traced,
                    register,
                    space: ROOT_SPACE,
                });
                srvs.push(record);
            }
        }
        let uavs = self.uav_records();
        if cbvs.is_empty() && samplers.is_empty() && srvs.is_empty() && uavs.is_empty() {
            return None;
        }
        Some(self.module.resource_lists(&srvs, &uavs, &cbvs, &samplers))
    }

    /// The records of the unordered views: the title's root UAVs, the
    /// host's copies of the triangles and the ordered tables, numbered in
    /// that order.
    fn uav_records(&mut self) -> Vec<Metadata> {
        let int = self.types.int;
        let written = self
            .module
            .structure(Some("struct.RWByteAddressBuffer"), &[int]);
        let mut uavs: Vec<Metadata> = (0..)
            .zip(self.slots(Class::Uav))
            .map(|(id, slot)| {
                self.module.raw_buffer_uav(Bound {
                    id,
                    ty: written,
                    register: slot,
                    space: ROOT_SPACE,
                })
            })
            .collect();
        let copies: Vec<u32> = self.copies.keys().copied().collect();
        for register in copies {
            let record = self.module.raw_buffer_uav(Bound {
                id: list_index(&uavs),
                ty: written,
                register,
                space: ROOT_SPACE,
            });
            uavs.push(record);
        }
        let tables = self.ordered.clone();
        for table in tables {
            let record = self.ordered_record(list_index(&uavs), table);
            uavs.push(record);
        }
        uavs
    }

    /// The resources bound by register as the validation data lists them:
    /// constant buffers, the user data first, then samplers, raw buffers
    /// read, and raw buffers read and written.
    fn bindings(&self) -> Vec<BoundResource> {
        let record = |class, space, register, kind| BoundResource {
            class,
            space,
            lower: register,
            upper: register,
            kind,
        };
        let user = self
            .user_data
            .map(|_| record(CONSTANT_RECORD, USER_SPACE, 0, properties::CONSTANT_BUFFER));
        let cbvs = self.slots(Class::Cbv).into_iter().map(|slot| {
            record(
                CONSTANT_RECORD,
                ROOT_SPACE,
                slot,
                properties::CONSTANT_BUFFER,
            )
        });
        let samplers = (0..self.sampler_slots())
            .map(|slot| record(SAMPLER_RECORD, USER_SPACE, slot, properties::SAMPLER));
        let srvs = self
            .slots(Class::Srv)
            .into_iter()
            .map(|slot| record(RAW_SRV_RECORD, ROOT_SPACE, slot, properties::RAW_BUFFER));
        let structures = self.structures.keys().map(|&register| {
            record(
                RAW_SRV_RECORD,
                ROOT_SPACE,
                register,
                properties::ACCELERATION_STRUCTURE,
            )
        });
        let uavs = self
            .slots(Class::Uav)
            .into_iter()
            .chain(self.copies.keys().copied())
            .map(|slot| record(RAW_UAV_RECORD, ROOT_SPACE, slot, properties::RAW_BUFFER));
        let ordered = self.ordered.iter().map(|table| BoundResource {
            class: if table.kind == properties::RAW_BUFFER {
                RAW_UAV_RECORD
            } else {
                TYPED_UAV_RECORD
            },
            space: table.space,
            lower: 0,
            upper: u32::MAX,
            kind: table.kind,
        });
        user.into_iter()
            .chain(cbvs)
            .chain(samplers)
            .chain(srvs)
            .chain(structures)
            .chain(uavs)
            .chain(ordered)
            .collect()
    }

    /// What the program must declare: what its instructions use, and what
    /// its stage, signatures and root views add.
    fn usage(&self) -> Usage {
        let mut usage = self.module.usage();
        let kind = self.kind();
        let any = |elements: &[Element], semantics: &[Semantic]| {
            elements
                .iter()
                .any(|element| semantics.contains(&element.semantic))
        };
        let layers = [
            Semantic::ViewportArrayIndex,
            Semantic::RenderTargetArrayIndex,
        ];
        let views = self
            .roots
            .keys()
            .filter(|&&(class, _)| class == Class::Uav)
            .count()
            + self.copies.len();
        let needs = [
            (
                Need::EarlyDepth,
                matches!(self.shape, Shape::Pixel { early_depth: true }),
            ),
            (
                Need::EveryStageViews,
                views > 0 && !matches!(kind, Kind::Pixel | Kind::Compute),
            ),
            (Need::ManyViews, views > FEW_VIEWS),
            (
                Need::BoundBuffers,
                self.roots
                    .keys()
                    .any(|&(class, _)| matches!(class, Class::Srv | Class::Uav)),
            ),
            (
                Need::StencilExport,
                kind == Kind::Pixel && any(&self.outputs, &[Semantic::StencilRef]),
            ),
            (
                Need::Barycentrics,
                kind == Kind::Pixel && any(&self.inputs, &[Semantic::Barycentrics]),
            ),
            (
                Need::ViewportOrLayer,
                match kind {
                    Kind::Vertex => any(&self.outputs, &layers),
                    Kind::Geometry => any(&self.inputs, &layers),
                    Kind::Pixel | Kind::Compute | Kind::Mesh => false,
                },
            ),
        ];
        for (need, holds) in needs {
            if holds {
                usage.add(need);
            }
        }
        usage
    }

    /// Whether a pixel program writes depth, or a vertex or geometry
    /// program the position.
    fn writes_special(&self) -> bool {
        let semantics: &[Semantic] = match self.kind() {
            Kind::Pixel => &[
                Semantic::Depth,
                Semantic::DepthLessEqual,
                Semantic::DepthGreaterEqual,
            ],
            Kind::Vertex | Kind::Geometry => &[Semantic::Position],
            Kind::Compute | Kind::Mesh => &[],
        };
        self.outputs
            .iter()
            .any(|output| semantics.contains(&output.semantic))
    }
}

/// The id the next record of `list` takes: its place in the list.
fn list_index(list: &[Metadata]) -> u32 {
    u32::try_from(list.len()).unwrap_or(u32::MAX)
}

/// Gives each unread value a pixel program defines the interpolation of
/// the read ones packed on its row, when they agree and it can take it;
/// on a row nothing reads, the constant mode where an element there is
/// constant: elements on one row interpolate alike, and an integer or a
/// system value only takes the constant mode.
pub(crate) fn settle_packed_inputs(inputs: &mut [Element]) {
    for at in 0..inputs.len() {
        let element = &inputs[at];
        let Some((row, _)) = element.start else {
            continue;
        };
        if element.semantic != Semantic::Arbitrary || element.used != 0 {
            continue;
        }
        let float = element.component == Component::F32;
        let mut modes = inputs
            .iter()
            .filter(|other| other.used != 0 && other.start.is_some_and(|(on, _)| on == row))
            .map(|other| other.interpolation);
        let Some(mode) = modes.next() else {
            let pinned = inputs.iter().any(|other| {
                other.start.is_some_and(|(on, _)| on == row)
                    && other.interpolation == Interpolation::Constant
            });
            if pinned {
                inputs[at].interpolation = Interpolation::Constant;
            }
            continue;
        };
        if modes.all(|other| other == mode) && (mode == Interpolation::Constant || float) {
            inputs[at].interpolation = mode;
        }
    }
}
