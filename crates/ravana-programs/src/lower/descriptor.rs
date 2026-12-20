//! Descriptors: where the words of a descriptor an instruction reads come
//! from, made into the handle the host binds and the bytes its address
//! adds to an access. A descriptor built around a root descriptor is the
//! root view the host binds at that parameter in space 1; one loaded from
//! a table or a heap is the view at its index in the host's heap, which
//! keeps the title's order, or the raw twin of that slot.

use super::attempt::Attempt;
use super::operand::inline;
use super::options::{AmdForms, HostFacts};
use super::reads::{self, IndexSource, PickedIndex, PickedRead, TableRead, ViewNeed};
use super::slots::HeapSlot;
use crate::dxil::op::{Operation, properties};
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::emit::binding::{
    HostWord, LISTS_SLOT, MOST_TABLE_CBVS, REPORT_BYTES, REPORTS, TABLE_CBVS, report_slot,
};
use crate::emit::program::HeapAccess;
use crate::front::ir::{Def, Op, Site, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};
use crate::native::{Binding, ResourceKind, RootKind, RootParameter};
use crate::trace::{Address, Base, Role, Source};

/// Why a program with more kinds of ordered views than the host's tables
/// hold is refused.
pub(super) const ORDERED_KINDS: &str = "more kinds of ordered views than the host's tables hold";

/// Why a descriptor built around anything but a root parameter is refused.
const CODE_TABLE: &str = "a descriptor built around a table in the code";

/// Why a write through a root SRV is refused.
const SRV_WRITE: &str = "a write through a root SRV";

/// Why a root view the access cannot use raw or as a constant buffer is
/// refused.
const TYPED_ROOT: &str = "a typed root view";

/// Why a resource descriptor made of constants is refused.
const CONSTANT_RESOURCE: &str = "a constant resource descriptor";

/// Why a descriptor loaded from anything but a table or a heap is refused.
pub(super) const OUTSIDE_HEAPS: &str = "a descriptor outside the heaps";

/// Why a check on made-up views cannot give a program a view read from a
/// place no table or heap gives.
const UNPLACED: &str = "a view read outside the tables and heaps";

/// Why a check on made-up views cannot give a program an ordered view.
const ORDERED_READ: &str = "an ordered view";

/// The bytes of a console view descriptor, as a shift.
pub(super) const VIEW_SHIFT: u32 = 5;

/// The bytes of a console sampler descriptor, as a shift.
pub(super) const SAMPLER_SHIFT: u32 = 4;

/// The bytes of a constant buffer a handle declares.
const CONSTANT_BYTES: u32 = 65_536;

/// The root SRV slot of the stride table: a dword for each heap slot, the
/// bytes of the elements of the buffer view there, 0 for no buffer.
const STRIDES: u32 = 255;

/// The root SRV slot of the tables' stride table: the same words, for the
/// views tables hold.
const TABLE_STRIDES: u32 = 252;

/// The last heap slot the stride table has a word for.
const LAST_STRIDE: u32 = (1 << 21) - 1;

/// The bits of a stride word that hold the stride.
const STRIDE_BITS: u32 = (1 << 30) - 1;

/// How far below a root view the structure builder reaches, in bytes.
const BUILDER_BELOW: u32 = 16 << 20;

/// The span around a root view the structure builder reaches, from
/// [`BUILDER_BELOW`] below it, in bytes.
const BUILDER_SPAN: u32 = 80 << 20;

/// The code of an atomic add, as the host's atomics take it.
const ADD: u32 = 0;

/// What a heap index is picked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    /// A sampler of the sampler heap.
    Sampler,
    /// A view the program reaches through its handle, whose reads past the
    /// title slots it reports where the host takes reports.
    Reported,
    /// A view's index read for something else, as the host's stride word
    /// beside it, or chosen by a join or a condition, reported nowhere, so
    /// that no lane is counted twice.
    Unreported,
}

/// Why a sample whose sampler the trace does not follow is refused.
const UNTRACKED_SAMPLER: &str = "an untracked sampler";

/// Why a sampler built around an address is refused.
const BUILT_SAMPLER: &str = "a sampler built around an address";

/// Why a program of more immediate samplers than the host binds is
/// refused.
const SAMPLER_SLOTS: &str = "more than 64 immediate sampler slots";

/// What an access needs of the resource it goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Need {
    /// Bytes, written as well as read when `unordered`.
    Raw {
        /// Whether the access writes, or the view is one for writing.
        unordered: bool,
    },
    /// Elements of `stride` bytes, written as well as read when
    /// `unordered`.
    Structured {
        /// The bytes of an element.
        stride: u32,
        /// Whether the access writes, or the view is one for writing.
        unordered: bool,
    },
    /// Rows of a constant buffer.
    Constant,
    /// Elements of the view's format, as four floats, written as well as
    /// read when `unordered`.
    Typed {
        /// Whether the access writes, or the view is one for writing.
        unordered: bool,
    },
    /// Elements of a view of one unsigned 32-bit channel, as integers,
    /// written as well as read when `unordered`.
    TypedWord {
        /// Whether the access writes, or the view is one for writing.
        unordered: bool,
    },
    /// Texels of a texture of the kind code `kind`, as `element`, written
    /// as well as read when `unordered`.
    Texture {
        /// The texture kind code.
        kind: u32,
        /// Whether the access writes, or the view is one for writing.
        unordered: bool,
        /// The element the texels are read and written as.
        element: u32,
        /// Whether accesses at a pixel come in the order of the primitives
        /// covering it.
        ordered: bool,
    },
}

/// The samplers an instruction samples with: one, or a choice among
/// immediate samplers by an index control flow gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Samplers {
    /// One sampler.
    One(dxil::Value),
    /// The sampler at `index` of `handles`.
    Chosen {
        /// The index, by the path control flow came.
        index: dxil::Value,
        /// The static samplers, by index.
        handles: Vec<dxil::Value>,
    },
}

/// A resource an access goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Resource {
    /// Its handle.
    pub(super) handle: dxil::Value,
    /// The bytes its descriptor's address adds to the access's offset,
    /// made in the current block; none when it adds none.
    pub(super) offset: Option<dxil::Value>,
}

impl<'a> Attempt<'a> {
    /// Where the words of the descriptor the instruction being lowered
    /// reads as `role` come from; none when the trace does not follow it.
    pub(super) fn descriptor(&self, role: Role) -> Option<&'a Source> {
        let place = *self.descriptors.get(&(self.site, role))?;
        let trace = self.trace;
        trace
            .descriptors
            .get(place)
            .map(|descriptor| &descriptor.source)
    }

    /// The binding the program declares for the resource `source` gives:
    /// for a descriptor built around a root descriptor, that root
    /// descriptor's; for one chosen by flow, a condition or the lanes, its
    /// first choice's, or at a lane join the first choice's that has one.
    pub(super) fn used(&self, source: &Source) -> Option<Binding> {
        match source {
            Source::Built { address, .. } => self.root_binding(self.root_parameter(address)?),
            Source::Join { edges, .. } => edges.first().and_then(|edge| self.used(edge)),
            Source::Select { set, .. } | Source::Lanes { set, .. } => self.used(set),
            Source::LaneJoin { edges, .. } => {
                edges.iter().flatten().find_map(|edge| self.used(edge))
            }
            Source::Loaded { load, first } | Source::Fetched { load, first } => {
                self.table_binding(*load, *first)
            }
            Source::Constant(_) => None,
        }
    }

    /// The binding of the table entry a descriptor loaded by `load` from
    /// its dword `first` lies in: of the bindings of the load's table, the
    /// one starting latest at or before that dword. None for a load from
    /// anything but a table.
    pub(super) fn table_binding(&self, load: Site, first: u32) -> Option<Binding> {
        let address = self.trace.accesses.get(&load)?;
        let parameter = self.root_parameter(address)?;
        if parameter.kind != RootKind::Table {
            return None;
        }
        let dword = (address.offset / 4).checked_add(first)?;
        self.native
            .bindings
            .iter()
            .filter(|binding| {
                binding.root == RootKind::Table
                    && binding.user_data == parameter.user_data
                    && binding.table_offset <= dword
            })
            .max_by_key(|binding| binding.table_offset)
            .copied()
    }

    /// Whether the scalar load at `load` reads from the view heap.
    pub(super) fn heap_loaded(&self, load: Site) -> bool {
        self.trace
            .accesses
            .get(&load)
            .and_then(|address| self.root_parameter(address))
            .is_some_and(|parameter| parameter.kind == RootKind::ResourceHeap)
    }

    /// The resource `source` gives an access needing `need`: a constant
    /// buffer a table's entry holds that is read as a root constant view
    /// through that view ([`Attempt::listed_view`]).
    ///
    /// # Errors
    ///
    /// Refuses a descriptor built around anything but a root descriptor,
    /// a root view the access needs another kind of, a write through a
    /// root SRV, a root view a program with a spilled table reaches by
    /// address, a resource descriptor made of constants, and descriptors
    /// loaded from memory or chosen by control flow or a condition.
    pub(super) fn resource(
        &mut self,
        source: &'a Source,
        need: Need,
    ) -> Result<Resource, &'static str> {
        if need == Need::Constant
            && let Some(handle) = self.listed_view(source)
        {
            return Ok(Resource {
                handle,
                offset: None,
            });
        }
        match source {
            Source::Built { address, .. } => self.root_view(address, need),
            Source::Constant(_) => Err(CONSTANT_RESOURCE),
            Source::Loaded { load, first } => Ok(Resource {
                handle: self.loaded(*load, *first, need)?,
                offset: None,
            }),
            Source::Fetched { .. }
            | Source::Join { .. }
            | Source::LaneJoin { .. }
            | Source::Select { .. }
            | Source::Lanes { .. } => Ok(Resource {
                handle: self.joined_view(source, need)?,
                offset: None,
            }),
        }
    }

    /// The sampler the instruction being lowered samples with, one that
    /// compares where `comparison`: for constant words, the static sampler
    /// of the slot those words and whether it compares take, slots counted
    /// by first use; for words loaded from a table or the sampler heap, the
    /// sampler at their index in the host's sampler heap.
    ///
    /// # Errors
    ///
    /// Refuses an untracked sampler, more immediate samplers than the host
    /// binds, a sampler built around an address, and samplers loaded from
    /// memory or chosen by control flow or a condition, and returns why
    /// the heap index cannot be had.
    pub(super) fn sampler(&mut self, comparison: bool) -> Result<dxil::Value, &'static str> {
        let source = self.descriptor(Role::Sampler).ok_or(UNTRACKED_SAMPLER)?;
        match source {
            Source::Constant(words) => {
                let words = words
                    .get(..4)
                    .and_then(|words| <[u32; 4]>::try_from(words).ok())
                    .ok_or(UNTRACKED_SAMPLER)?;
                self.immediate_sampler(words, comparison)
            }
            Source::Loaded { load, first } => self.heap_sampler(*load, *first, comparison),
            Source::Built { .. } => Err(BUILT_SAMPLER),
            Source::Fetched { .. }
            | Source::Join { .. }
            | Source::LaneJoin { .. }
            | Source::Select { .. }
            | Source::Lanes { .. } => self.joined_sampler(source, comparison),
        }
    }

    /// The samplers the instruction being lowered samples with, comparing
    /// where `comparison`: immediate samplers control flow joins, one
    /// where they agree, else a choice among the distinct ones by the
    /// position each path's words take; otherwise the one sampler.
    ///
    /// # Errors
    ///
    /// As [`Attempt::sampler`], and returns why a choice cannot be made.
    pub(super) fn samplers(&mut self, comparison: bool) -> Result<Samplers, &'static str> {
        let source = self.descriptor(Role::Sampler).ok_or(UNTRACKED_SAMPLER)?;
        let mut found = Vec::new();
        if matches!(source, Source::Join { .. }) && immediate_leaves(source, 0, &mut found) {
            let mut distinct: Vec<[u32; 4]> = Vec::new();
            for words in found {
                if !distinct.contains(&words) {
                    distinct.push(words);
                }
            }
            let handles = distinct
                .iter()
                .map(|&words| self.immediate_sampler(words, comparison))
                .collect::<Result<Vec<_>, _>>()?;
            if let [one] = handles[..] {
                return Ok(Samplers::One(one));
            }
            self.choices.push(distinct);
            let choice = self.choices.len() - 1;
            let index = self.choice_index(source, choice, 0)?;
            return Ok(Samplers::Chosen { index, handles });
        }
        Ok(Samplers::One(self.sampler(comparison)?))
    }

    /// The static sampler of the immediate sampler `words`, comparing where
    /// `comparison`: that of the slot the pair was given, or of the next
    /// slot when it is new.
    ///
    /// # Errors
    ///
    /// Refuses more immediate samplers than the host binds.
    fn immediate_sampler(
        &mut self,
        words: [u32; 4],
        comparison: bool,
    ) -> Result<dxil::Value, &'static str> {
        let pair = (words, comparison);
        let slot = self
            .sampler_slots
            .iter()
            .position(|&slot| slot == pair)
            .unwrap_or_else(|| {
                self.sampler_slots.push(pair);
                self.sampler_slots.len() - 1
            });
        u32::try_from(slot)
            .ok()
            .and_then(|slot| self.out.sampler(slot, comparison))
            .ok_or(SAMPLER_SLOTS)
    }

    /// The sampler at the index in the host's sampler heap of the
    /// descriptor the scalar load at `load` reads from its dword `first`,
    /// one that compares where `comparison`, made once a block, or once for
    /// the program where [`Attempt::heap_slot`] makes its slot so.
    ///
    /// # Errors
    ///
    /// As [`Attempt::heap_slot`].
    fn heap_sampler(
        &mut self,
        load: Site,
        first: u32,
        comparison: bool,
    ) -> Result<dxil::Value, &'static str> {
        let kind = if comparison {
            properties::SAMPLER | properties::COMPARISON
        } else {
            properties::SAMPLER
        };
        let described = [kind, 0];
        let key = (self.current, load, first, described);
        if let Some(&made) = self.heap_handles.get(&key) {
            return Ok(made);
        }
        let slot = self.heap_slot(load, first, Pick::Sampler)?;
        let access = HeapAccess {
            sampler: true,
            non_uniform: self.per_lane_load(load),
            properties: described,
            bounded: false,
        };
        let handle = self.slot_handle(slot, access, false);
        self.heap_handles.insert(key, handle);
        self.note_read(load, first, ViewNeed::Sampler { comparison });
        Ok(handle)
    }

    /// The root parameter a built descriptor's `address` counts from.
    fn root_parameter(&self, address: &Address) -> Option<RootParameter> {
        let Base::Parameter(place) = address.base else {
            return None;
        };
        self.native.layout.get(place).copied()
    }

    /// The binding the program declares for the root descriptor
    /// `parameter`: the one at its user data.
    fn root_binding(&self, parameter: RootParameter) -> Option<Binding> {
        if parameter.kind != RootKind::Descriptor {
            return None;
        }
        self.native
            .bindings
            .iter()
            .find(|binding| {
                binding.root == RootKind::Descriptor && binding.user_data == parameter.user_data
            })
            .copied()
    }

    /// The root view a descriptor built around `address` names, for an
    /// access needing `need`: an SRV read raw as a root SRV; a UAV read or
    /// written raw as a root UAV; in a program with a spilled table, either
    /// reached by address in title memory. Its offset is the address's
    /// constant and computed parts, with the root bias of a root UAV.
    ///
    /// # Errors
    ///
    /// Refuses an address in no root parameter, a parameter other than a
    /// root descriptor, a write through a root SRV, and any other pairing;
    /// returns why a computed part or the guard is missing.
    fn root_view(&mut self, address: &Address, need: Need) -> Result<Resource, &'static str> {
        let parameter = self.root_parameter(address).ok_or(CODE_TABLE)?;
        if parameter.kind != RootKind::Descriptor {
            return Err(TYPED_ROOT);
        }
        let kind = self.root_binding(parameter).map(|binding| binding.kind);
        if self.spilled && matches!(kind, Some(ResourceKind::Srv | ResourceKind::Uav)) {
            if kind == Some(ResourceKind::Srv) && matches!(need, Need::Raw { unordered: true }) {
                return Err(SRV_WRITE);
            }
            if !matches!(need, Need::Raw { .. }) {
                return Err(TYPED_ROOT);
            }
            return self.root_by_address(address, u32::from(parameter.slot), need);
        }
        let slot = u32::from(parameter.slot);
        let handle = match (kind, need) {
            (Some(ResourceKind::Srv), Need::Raw { unordered: false }) => self.out.root_srv(slot),
            (Some(ResourceKind::Srv), Need::Raw { unordered: true }) => return Err(SRV_WRITE),
            (Some(ResourceKind::Uav), Need::Raw { .. }) => self.out.root_uav(slot),
            (Some(ResourceKind::Cbv) | None, Need::Constant) => self.out.root_cbv(slot),
            _ => return Err(TYPED_ROOT),
        };
        let mut offset = (address.offset != 0).then(|| self.int(address.offset));
        if let Some(computed) = address.computed {
            let computed = self.number(computed)?;
            offset = Some(self.plus(offset, computed));
        }
        if kind == Some(ResourceKind::Uav) {
            let bias = self.host_word(HostWord::RootViewSkew, slot, 0);
            offset = Some(self.plus(offset, bias));
        }
        Ok(Resource { handle, offset })
    }

    /// Whether `source` names a root view a program with a spilled table
    /// reaches by address: a descriptor built around a root SRV or UAV.
    pub(super) fn by_address(&self, source: &Source) -> bool {
        let Source::Built { address, .. } = source else {
            return false;
        };
        self.spilled
            && self
                .root_parameter(address)
                .filter(|parameter| parameter.kind == RootKind::Descriptor)
                .and_then(|parameter| self.root_binding(parameter))
                .is_some_and(|binding| {
                    matches!(binding.kind, ResourceKind::Srv | ResourceKind::Uav)
                })
    }

    /// The root view at root slot `slot` a descriptor built around `address`
    /// names, reached in title memory: the host's title address of the
    /// view plus the address's constant and computed parts, the offset's
    /// sign reaching the high dword, looked up in the memory directory; an
    /// offset outside the structure builder's bounds, 16 MiB below to 64
    /// MiB above the view, reaches address 0. The copy found holds the
    /// whole access.
    ///
    /// # Errors
    ///
    /// Returns why a computed part or the guard is missing.
    fn root_by_address(
        &mut self,
        address: &Address,
        slot: u32,
        need: Need,
    ) -> Result<Resource, &'static str> {
        let mut offset = self.int(address.offset);
        if let Some(computed) = address.computed {
            let computed = self.number(computed)?;
            offset = self.binary(Binary::Add, offset, computed);
        }
        let low = self.host_word(HostWord::RootAddressLow, slot, 0);
        let high = self.host_word(HostWord::RootAddressHigh, slot, 0);
        let view = self.join(low, high);
        let long = self.out.module.int(64);
        let wide = self.out.module.cast(self.current, Cast::SExt, offset, long);
        let reached = self.binary(Binary::Add, view, wide);
        let below = self.int(BUILDER_BELOW);
        let shifted = self.binary(Binary::Add, offset, below);
        let span = self.int(BUILDER_SPAN);
        let outside = self.compare(Predicate::UGe, shifted, span);
        let nowhere = self.out.module.i64(0);
        let reached = self.select(outside, nowhere, reached);
        let address = self.split(reached);
        let guard = self.guard()?;
        let store = matches!(need, Need::Raw { unordered: true });
        let (handle, byte, _) = self.memory_lookup(address, guard, store);
        Ok(Resource {
            handle,
            offset: Some(byte),
        })
    }

    /// Whether each lane loads its own descriptor at the descriptor load
    /// `load`: one a waterfall loop serves, or one in the body of a walk
    /// stepping through its triangles or of a capped walk of the 64-bit
    /// form ([`Attempt::site_in_stepped_body`]).
    pub(super) fn per_lane_load(&self, load: Site) -> bool {
        self.trace.waterfall.loads.contains(&load) || self.site_in_stepped_body(load)
    }

    /// The handle of the view a descriptor loaded by `load` from its dword
    /// `first` names, for an access needing `need`: made once a block, or
    /// once for the program where [`Attempt::heap_slot`] makes its slot so,
    /// from the descriptor's heap index, or the raw twin of that slot where
    /// the host keeps raw twins and the access reads raw bytes, or a
    /// constant buffer from the view heap; an ordered view at that index of
    /// the table of its kind; for a texture read through its record
    /// ([`Attempt::image_entry`]), the view its record picks.
    ///
    /// # Errors
    ///
    /// Refuses a load from anything but a table or a heap and more kinds of
    /// ordered views than the host's tables hold, and returns why the index
    /// cannot be had.
    pub(super) fn loaded(
        &mut self,
        load: Site,
        first: u32,
        need: Need,
    ) -> Result<dxil::Value, &'static str> {
        let mut described = self.coherent_described(Self::described(need));
        if matches!(need, Need::Raw { unordered: true }) && self.coherent_entry(load, first) {
            described[0] |= properties::GLOBALLY_COHERENT;
        }
        let key = (self.current, load, first, described);
        if let Some(&made) = self.heap_handles.get(&key) {
            return Ok(made);
        }
        if self.image_entry(load, first, need) {
            let handle = self.image_handle((load, first), need, described)?;
            self.heap_handles.insert(key, handle);
            return Ok(handle);
        }
        let slot = self.heap_slot(load, first, Pick::Reported)?;
        let slot = self.buffer_slot(load, first, slot, need)?;
        let non_uniform = self.per_lane_load(load);
        if let Need::Texture { ordered: true, .. } = need {
            reads::unseen(ORDERED_READ);
            let handle = self
                .out
                .ordered_view(self.current, slot.index, described, non_uniform)
                .ok_or(ORDERED_KINDS)?;
            self.heap_handles.insert(key, handle);
            return Ok(handle);
        }
        let twinned = self.host.raw_twins != 0
            && match need {
                Need::Raw { .. } => true,
                Need::Constant => self.heap_loaded(load),
                Need::Typed { .. }
                | Need::TypedWord { .. }
                | Need::Texture { .. }
                | Need::Structured { .. } => false,
            };
        let access = HeapAccess {
            sampler: false,
            non_uniform,
            properties: described,
            bounded: false,
        };
        let handle = self.slot_handle(slot, access, twinned);
        if self.out.written.is_some() && described[0] & properties::WRITABLE != 0 {
            self.written_too(handle, need);
        }
        self.heap_handles.insert(key, handle);
        self.note_read(load, first, ViewNeed::of(need));
        Ok(handle)
    }

    /// `slot`, the heap slot of the view a descriptor loaded by `load` from
    /// its dword `first` names, for a buffer access needing `need` through a
    /// view picked from the heap on an AMD card that keeps such accesses to
    /// buffer slots: the view of nothing where the host's stride table
    /// gives the slot 0, as for a texture, a sampler or an empty slot, made
    /// in the current block. Constant buffers' slots have a word of their
    /// own there. A view a table holds, which the table's entry declares a
    /// buffer, any other access, card or heap without a slot of nothing
    /// keeps `slot`.
    ///
    /// # Errors
    ///
    /// As [`Attempt::heap_index`].
    fn buffer_slot(
        &mut self,
        load: Site,
        first: u32,
        slot: HeapSlot,
        need: Need,
    ) -> Result<HeapSlot, &'static str> {
        let buffer = matches!(
            need,
            Need::Raw { .. }
                | Need::Typed { .. }
                | Need::TypedWord { .. }
                | Need::Structured { .. }
        );
        let null_slot = self.host.null_slot;
        if !buffer
            || null_slot == 0
            || !self.host.takes(&self.switches, AmdForms::BUFFER_SLOTS)
            || !self.heap_loaded(load)
        {
            return Ok(slot);
        }
        let word = self.view_word(load, first)?;
        let zero = self.int(0);
        let empty = self.compare(Predicate::Eq, word, zero);
        let nothing = self.int(null_slot);
        Ok(HeapSlot {
            index: self.select(empty, nothing, slot.index),
            early: None,
            bounded: slot.bounded,
        })
    }

    /// Stores through `handle`, a heap handle of a view for writing taken
    /// for an access needing `need`, past the view's last element, where
    /// the card drops the store, once a handle, in the current block: the
    /// D3D12-to-Vulkan layer's translator then counts the view as written,
    /// as it is, rather than as one the program only reads. Textures are
    /// left as they are.
    fn written_too(&mut self, handle: dxil::Value, need: Need) {
        if !self
            .out
            .written
            .as_mut()
            .is_some_and(|written| written.insert(handle))
        {
            return;
        }
        let past = self.int(u32::MAX);
        let zero = self.int(0);
        match need {
            Need::Raw { unordered: true } => {
                let undefined = self.out.module.undef(self.out.types.int);
                let byte = self.int(!3);
                self.store_raw(handle, [byte, undefined], &[zero]);
            }
            Need::Structured {
                unordered: true, ..
            } => self.store_raw(handle, [past, zero], &[zero]),
            Need::Typed { unordered: true } => {
                let float = self.out.types.float;
                let nought = self.out.module.f32(0);
                self.store_typed(handle, past, &[nought; 4], float);
            }
            Need::TypedWord { unordered: true } => {
                let int = self.out.types.int;
                self.store_typed(handle, past, &[zero; 4], int);
            }
            _ => {}
        }
    }

    /// A handle of its own for the size of the buffer whose descriptor a
    /// load at `load` reads from its dword `first`, taken as `need`: made
    /// in the current block, its index marked as differing between lanes
    /// and clamped by a minimum the clean-up keeps apart, so no handle of
    /// the buffer's loads takes the same index value. An AMD card's
    /// compiler fails on a size query through the handle the loads take.
    ///
    /// # Errors
    ///
    /// As [`Attempt::heap_slot`].
    pub(super) fn size_handle(
        &mut self,
        load: Site,
        first: u32,
        need: Need,
    ) -> Result<dxil::Value, &'static str> {
        let slot = self.heap_slot(load, first, Pick::Unreported)?;
        let index = if self.host.raw_twins != 0 && matches!(need, Need::Raw { .. }) {
            self.twin(slot.index)
        } else {
            slot.index
        };
        let access = HeapAccess {
            sampler: false,
            non_uniform: true,
            properties: Self::described(need),
            bounded: false,
        };
        Ok(self.out.heap_apart(self.current, index, access))
    }

    /// Notes, for a check that runs the program on made-up views, the view
    /// a descriptor loaded by `load` from its dword `first` names, taken as
    /// `need`: its table's root parameter, none for a heap, and its byte
    /// there where the program names the place outright, else that the
    /// program picks views there at places it computes.
    pub(super) fn note_read(&self, load: Site, first: u32, need: ViewNeed) {
        let placed = self
            .trace
            .accesses
            .get(&load)
            .and_then(|address| match address.base {
                Base::Parameter(place) => Some((self.native.layout.get(place)?, address)),
                _ => None,
            });
        let Some((parameter, address)) = placed else {
            return reads::unseen(UNPLACED);
        };
        let table = match parameter.kind {
            RootKind::Table => Some(u32::from(parameter.slot)),
            RootKind::ResourceHeap | RootKind::SamplerHeap => None,
            _ => return reads::unseen(UNPLACED),
        };
        let byte = address.offset.wrapping_add(4 * first);
        if let Some(computed) = address.computed {
            let index = self.picked_index(computed);
            return reads::picked(PickedRead {
                table,
                byte,
                need,
                index,
            });
        }
        reads::note(TableRead { table, byte, need });
    }

    /// Where the index the computed part `computed` of a picked
    /// descriptor's place comes from, for a check that plants a slot there:
    /// a root constant, or a dword of a constant buffer whose descriptor a
    /// table or the heap holds at a place named outright, read by an
    /// `s_buffer_load_dword*` at a constant byte; either shifted left by a
    /// constant first or not. None for anything else.
    fn picked_index(&self, computed: Value) -> Option<PickedIndex> {
        let (value, shift) = match self.written_by(computed) {
            Some((op, 0)) if op.machine.name() == "s_lshl_b32" => {
                let shift = constant_operand(op, 1)?;
                (scalar_operand(op, 0)?, shift & 31)
            }
            _ => (computed, 0),
        };
        if let Some(&(place, dword)) = self.trace.params.get(&value) {
            let parameter = self.native.layout.get(place)?;
            let source = IndexSource::Root {
                parameter: u32::from(parameter.slot),
                dword,
            };
            return (parameter.kind == RootKind::Constants)
                .then_some(PickedIndex { source, shift });
        }
        let (op, dword) = self.written_by(value)?;
        let memory = op.fields.memory?;
        let plain_offset = match memory.soffset {
            None => true,
            Some(Field::Scalar { code, .. }) => code == NULL,
            Some(_) => false,
        };
        if !op.machine.name().starts_with("s_buffer_load_dword") || !plain_offset {
            return None;
        }
        let Def::Op { site, .. } = self.defs.get(value.0 as usize).copied()? else {
            return None;
        };
        let source = self
            .trace
            .descriptors
            .iter()
            .find(|descriptor| descriptor.site == site && descriptor.role == Role::Resource)
            .map(|descriptor| &descriptor.source)?;
        let &Source::Loaded { load, first } = source else {
            return None;
        };
        let address = self.trace.accesses.get(&load)?;
        let Base::Parameter(place) = address.base else {
            return None;
        };
        let parameter = self.native.layout.get(place)?;
        let table = match parameter.kind {
            RootKind::Table => Some(u32::from(parameter.slot)),
            RootKind::ResourceHeap => None,
            _ => return None,
        };
        if address.computed.is_some() {
            return None;
        }
        let constants = memory.offset.cast_unsigned() / 4;
        let source = IndexSource::Constants {
            table,
            byte: address.offset.wrapping_add(4 * first),
            dword: constants.wrapping_add(dword),
        };
        Some(PickedIndex { source, shift })
    }

    /// The instruction writing `value`, with the dword of its destination,
    /// or of the data a scalar load reads into, `value` is.
    fn written_by(&self, value: Value) -> Option<(&'a Op, u32)> {
        let Def::Op { site, write } = self.defs.get(value.0 as usize).copied()? else {
            return None;
        };
        let op = self.ir.blocks.get(site.block)?.ops.get(site.op)?;
        let &(register, _) = op.writes.get(write)?;
        let destination = op
            .fields
            .destination
            .or_else(|| op.fields.memory.and_then(|memory| memory.data))?;
        let first = match destination {
            Field::Scalar { code, .. } => Register::scalar(u16::from(code)),
            Field::Vector { register, .. } => Register::vector(u16::from(register)),
            _ => return None,
        };
        Some((op, u32::from(register.0.checked_sub(first.0)?)))
    }

    /// Whether the descriptor a load at `load` reads from its dword `first`
    /// is one of the coherent entries: a table entry some `glc` dword load
    /// reads a view for writing through, whose accesses other groups'
    /// writes reach while the program runs.
    fn coherent_entry(&self, load: Site, first: u32) -> bool {
        self.entry_of(load, first)
            .is_some_and(|entry| self.coherent.contains(&entry))
    }

    /// The table entry a descriptor a load at `load` reads from its dword
    /// `first` names: what its address counts from and the byte the
    /// descriptor starts at; none for one at a computed address.
    pub(super) fn entry_of(&self, load: Site, first: u32) -> Option<(Base, u32)> {
        let address = self.trace.accesses.get(&load)?;
        if address.computed.is_some() {
            return None;
        }
        Some((
            address.base,
            address.offset.checked_add(first.checked_mul(4)?)?,
        ))
    }

    /// `described`, a heap handle's resource properties, globally coherent
    /// where they name a view for writing and the program takes every such
    /// view so, as an AMD card's compute program writing memory, meeting at
    /// a barrier and reading memory takes them.
    pub(super) const fn coherent_described(&self, mut described: [u32; 2]) -> [u32; 2] {
        if self.out.coherent_views && described[0] & properties::WRITABLE != 0 {
            described[0] |= properties::GLOBALLY_COHERENT;
        }
        described
    }

    /// The resource properties a heap handle declares for an access
    /// needing `need`.
    pub(super) const fn described(need: Need) -> [u32; 2] {
        match need {
            Need::Raw { unordered: false } => [properties::RAW_BUFFER, 0],
            Need::Raw { unordered: true } => [properties::RAW_BUFFER | properties::WRITABLE, 0],
            Need::Constant => [properties::CONSTANT_BUFFER, CONSTANT_BYTES],
            Need::Typed { unordered: false } => [properties::TYPED_BUFFER, properties::FOUR_FLOATS],
            Need::Typed { unordered: true } => [
                properties::TYPED_BUFFER | properties::WRITABLE,
                properties::FOUR_FLOATS,
            ],
            Need::TypedWord { unordered: false } => [properties::TYPED_BUFFER, properties::ONE_U32],
            Need::TypedWord { unordered: true } => [
                properties::TYPED_BUFFER | properties::WRITABLE,
                properties::ONE_U32,
            ],
            Need::Texture {
                kind,
                unordered,
                element,
                ordered,
            } => [
                kind | if unordered { properties::WRITABLE } else { 0 }
                    | if ordered {
                        properties::RASTERIZER_ORDERED
                    } else {
                        0
                    },
                element,
            ],
            Need::Structured { stride, unordered } => [
                if unordered {
                    properties::STRUCTURED_BUFFER | properties::WRITABLE
                } else {
                    properties::STRUCTURED_BUFFER
                },
                stride,
            ],
        }
    }

    /// The heap index of the descriptor the scalar load at `load` reads
    /// from its dword `first`, picked as `pick` says, as
    /// [`Attempt::heap_slot`] gives it.
    ///
    /// # Errors
    ///
    /// As [`Attempt::heap_slot`].
    pub(super) fn heap_index(
        &mut self,
        load: Site,
        first: u32,
        pick: Pick,
    ) -> Result<dxil::Value, &'static str> {
        Ok(self.heap_slot(load, first, pick)?.index)
    }

    /// The heap slot of the descriptor the scalar load at `load` reads
    /// from its dword `first`: made once and clamped as
    /// [`Attempt::slot_once`] makes it where handles are made once, else
    /// in the current block: read through the table's list where tables
    /// are read so ([`Attempt::listed_index`]), else from the byte its
    /// table starts at in the heap, 0 for a heap, with the load's address
    /// and the dwords before the descriptor, in console descriptors of 32
    /// bytes a view and 16 a sampler, as `pick` says. There a view index of
    /// a title slot past those the host shows, as [`Attempt::past_title`]
    /// finds, is the null slot's, a view picked for its handle reporting its
    /// reads there where the host takes reports, and the index is left for
    /// the handle to clamp.
    ///
    /// # Errors
    ///
    /// Refuses a load from anything but a table or a heap, and returns why
    /// the table's start or the address's computed part is missing.
    pub(super) fn heap_slot(
        &mut self,
        load: Site,
        first: u32,
        pick: Pick,
    ) -> Result<HeapSlot, &'static str> {
        if pick != Pick::Sampler {
            self.note_listed_view(load, first);
            self.note_viewed(load, first);
        }
        if self.switches.handles_once {
            return self.slot_once(load, first, pick);
        }
        let sampler = pick == Pick::Sampler;
        let address = *self.trace.accesses.get(&load).ok_or(OUTSIDE_HEAPS)?;
        let (place, kind) = self.heap_parameter(&address)?;
        if let Some(listed) = self.listed_index((kind, place), address, first, sampler) {
            return Ok(HeapSlot {
                index: listed,
                early: None,
                bounded: false,
            });
        }
        let start = self.table_start(place)?;
        let skip = self.int(address.offset.wrapping_add(4 * first));
        let mut byte = self.binary(Binary::Add, start, skip);
        if let Some(computed) = address.computed {
            let computed = self.number(computed)?;
            byte = self.binary(Binary::Add, byte, computed);
        }
        let shift = self.int(if sampler { SAMPLER_SHIFT } else { VIEW_SHIFT });
        let index = self.binary(Binary::LShr, byte, shift);
        let slot = |index| HeapSlot {
            index,
            early: None,
            bounded: false,
        };
        if sampler {
            return Ok(slot(index));
        }
        let Some(past) = self.past_title(kind, start, index) else {
            return Ok(slot(index));
        };
        let reported = if pick == Pick::Reported {
            self.reported_title(kind, start, index)
        } else {
            None
        };
        if let Some(reported) = reported {
            self.report_reads(reported, past);
        }
        let null = self.int(self.host.null_slot);
        Ok(slot(self.select(past, null, index)))
    }

    /// The heap index of the view a load at `address` reads from its dword
    /// `first` of the table at `place` in the layout, a parameter of `kind`,
    /// where tables are read through lists, as [`Attempt::listed_entry`]
    /// finds: the word [`Attempt::list_word`] reads, a word at or past the
    /// null slot the null slot's, so no read reaches past the host's heap.
    /// The host made every word, so no title slot is tested.
    fn listed_index(
        &mut self,
        (kind, place): (RootKind, usize),
        address: Address,
        first: u32,
        sampler: bool,
    ) -> Option<dxil::Value> {
        let entry = self.listed_entry((kind, place), address, first, sampler)?;
        let word = self.list_word(entry);
        let null_slot = self.host.null_slot;
        if null_slot == 0 {
            return Some(word);
        }
        let null = self.int(null_slot);
        let inside = self.compare(Predicate::ULt, word, null);
        Some(self.select(inside, word, null))
    }

    /// The table slot and byte of the view a load at `address` reads from
    /// its dword `first` of the table at `place` in the layout, a parameter
    /// of `kind`, where tables are read through lists: a view table read at
    /// a place the program names outright, no further than the last
    /// descriptor its bindings declare in the table, as the host's list of
    /// a table holds those; none for a sampler, a heap, a place the program
    /// computes or one past the declared descriptors, or with lists off.
    pub(super) fn listed_entry(
        &self,
        (kind, place): (RootKind, usize),
        address: Address,
        first: u32,
        sampler: bool,
    ) -> Option<(u8, u32)> {
        if !self.host.table_lists
            || sampler
            || kind != RootKind::Table
            || address.computed.is_some()
        {
            return None;
        }
        let slot = self.native.layout.get(place)?.slot;
        let byte = address.offset.wrapping_add(4 * first);
        let declared = self
            .native
            .bindings
            .iter()
            .filter(|binding| binding.root == RootKind::Table && binding.slot == slot)
            .map(|binding| binding.table_offset.saturating_mul(4) >> VIEW_SHIFT)
            .max()?;
        (byte >> VIEW_SHIFT <= declared).then_some((slot, byte))
    }

    /// The heap slot the tables' lists give the entry at byte `byte` of the
    /// table of root parameter slot `slot`, in the current block: the word
    /// of the lists the host binds at root SRV [`LISTS_SLOT`] at the
    /// table's place, as its [`HostWord::TableList`] word gives it in steps
    /// of 32, plus the descriptor's. The entry is noted among those whose
    /// list word the code reads, so the host makes that word.
    pub(super) fn list_word(&mut self, (slot, byte): (u8, u32)) -> dxil::Value {
        self.listed.words.insert((slot, byte >> VIEW_SHIFT));
        let start = self.host_word(HostWord::TableList, u32::from(slot), 0);
        let skip = self.int(byte);
        let byte = self.binary(Binary::Add, start, skip);
        let shift = self.int(VIEW_SHIFT);
        let place = self.binary(Binary::LShr, byte, shift);
        let four = self.int(4);
        let byte = self.binary(Binary::Mul, place, four);
        let lists = self.out.root_srv(LISTS_SLOT);
        let undefined = self.out.module.undef(self.out.types.int);
        self.load_raw(lists, [byte, undefined], 1)[0]
    }

    /// The table slot and number of the constant buffer the descriptor
    /// `source` names, where it is read as a root constant view the host
    /// binds at the constants' address ([`HostFacts::lists_by_address`]):
    /// a descriptor loaded from a table at a place the program names
    /// outright, read through the table's list, every binding at the entry
    /// a constant buffer, the entry not one an attempt before read as a
    /// view too, and one of the first [`MOST_TABLE_CBVS`] the program reads
    /// so. None for any other: buffers read raw or as structures keep their
    /// views, which the host finds by their records.
    fn listed_by_address(&self, source: &Source) -> Option<(u8, u32)> {
        if !self.host.lists_by_address || self.host.raw_twins != 0 {
            return None;
        }
        let Source::Loaded { load, first } = *source else {
            return None;
        };
        let (slot, byte) = self.listed_load(load, first)?;
        let entry = (slot, byte >> VIEW_SHIFT);
        let declared = self.declared_all((slot, byte), ResourceKind::Cbv);
        let excluded = self.listed.excluded.contains(&entry);
        let room = self.listed.given.contains(&entry)
            || self.listed.given.len() < usize::try_from(MOST_TABLE_CBVS).unwrap_or(0);
        (declared && !excluded && room).then_some(entry)
    }

    /// The table slot and byte of the entry the descriptor load at `load`
    /// reads from its dword `first` through its table's list, where it is
    /// read so ([`Attempt::listed_entry`]).
    fn listed_load(&self, load: Site, first: u32) -> Option<(u8, u32)> {
        let address = *self.trace.accesses.get(&load)?;
        let (place, kind) = self.heap_parameter(&address).ok()?;
        self.listed_entry((kind, place), address, first, false)
    }

    /// Notes the entry the descriptor load at `load` reads from its dword
    /// `first` through its table's list read as a view, so the attempt
    /// reads it as one everywhere where it was read as a root constant view
    /// too.
    fn note_listed_view(&mut self, load: Site, first: u32) {
        if !self.host.lists_by_address {
            return;
        }
        if let Some((slot, byte)) = self.listed_load(load, first) {
            self.listed.viewed.insert((slot, byte >> VIEW_SHIFT));
        }
    }

    /// The handle of the root constant view of the table entry the
    /// descriptor `source` names, where it is read as one
    /// ([`Attempt::listed_by_address`]): the `k`-th such entry the program
    /// reads, by first read, at register [`TABLE_CBVS`] plus `k`, the entry
    /// noted read so. None for any other descriptor.
    fn listed_view(&mut self, source: &Source) -> Option<dxil::Value> {
        let entry = self.listed_by_address(source)?;
        let given = &mut self.listed.given;
        let place = given
            .iter()
            .position(|&named| named == entry)
            .unwrap_or_else(|| {
                given.push(entry);
                given.len() - 1
            });
        let register = TABLE_CBVS + u32::try_from(place).ok()?;
        Some(self.out.root_cbv(register))
    }

    /// Whether every binding the program declares at the descriptor at byte
    /// `byte` of the table of root parameter slot `slot` is of `kind`, and
    /// there is one, as the host reads the same bindings.
    fn declared_all(&self, (slot, byte): (u8, u32), kind: ResourceKind) -> bool {
        let number = byte >> VIEW_SHIFT;
        let mut declared = self
            .native
            .bindings
            .iter()
            .filter(|binding| {
                binding.root == RootKind::Table
                    && binding.slot == slot
                    && binding.table_offset.saturating_mul(4) >> VIEW_SHIFT == number
            })
            .peekable();
        declared.peek().is_some() && declared.all(|binding| binding.kind == kind)
    }

    /// Whether the view heap index `index`, of a parameter of `kind` whose
    /// table starts at byte `start`, is a title slot past those the host
    /// shows, `title_slots`: any index of the heap itself at or past them,
    /// and one of a table starting below them, as a table among the
    /// title's slots is; never one of a table starting at or past them, as
    /// a table made afresh in the host's own slots reads its own there.
    /// None where the host shows every title slot or has no null slot.
    pub(super) fn past_title(
        &mut self,
        kind: RootKind,
        start: dxil::Value,
        index: dxil::Value,
    ) -> Option<dxil::Value> {
        let HostFacts {
            null_slot,
            title_slots,
            ..
        } = self.host;
        if null_slot == 0 || title_slots == 0 || title_slots >= null_slot {
            return None;
        }
        let limit = self.int(title_slots);
        let past = self.compare(Predicate::UGe, index, limit);
        match kind {
            RootKind::ResourceHeap => Some(past),
            RootKind::Table => {
                let shift = self.int(VIEW_SHIFT);
                let base = self.binary(Binary::LShr, start, shift);
                let among = self.compare(Predicate::ULt, base, limit);
                Some(self.binary(Binary::And, past, among))
            }
            _ => None,
        }
    }

    /// Whether the view heap index `index`, of a parameter of `kind` whose
    /// table starts at byte `start`, is a title slot at or past the first
    /// whose reads the host has reported, as [`Attempt::past_title`] finds
    /// one past those kept; none where the host takes no reports, where the
    /// program's stage cannot write a view without moving the depth test, or
    /// where the program is lowered for lane pairs, whose rewrite takes no
    /// wave operation a lane reaches alone.
    pub(super) fn reported_title(
        &mut self,
        kind: RootKind,
        start: dxil::Value,
        index: dxil::Value,
    ) -> Option<dxil::Value> {
        let HostFacts {
            null_slot,
            title_slots,
            report_from,
            ..
        } = self.host;
        if null_slot == 0
            || report_from == 0
            || report_from > title_slots
            || self.modes.lane_pairs
            || !self.out.reports_views()
        {
            return None;
        }
        let from = self.int(report_from);
        let reached = self.compare(Predicate::UGe, index, from);
        match kind {
            RootKind::ResourceHeap => Some(reached),
            RootKind::Table => {
                let shift = self.int(VIEW_SHIFT);
                let base = self.binary(Binary::LShr, start, shift);
                let limit = self.int(title_slots);
                let among = self.compare(Predicate::ULt, base, limit);
                Some(self.binary(Binary::And, reached, among))
            }
            _ => None,
        }
    }

    /// Reports the lanes of the wave that pick a view at or past the first
    /// title slot reported, `reported` saying which lanes do and `past`
    /// which of them are past the title slots kept, in the current block
    /// and without a branch, as a descriptor may be read where no block can
    /// be opened: the wave's sums of both, and where any lane picked one,
    /// its first lane adds them at the program's place in the raw view of
    /// the reports below the null slot and leaves the program's key beside
    /// them, every other lane writing past the view's end, which drops it.
    pub(super) fn report_reads(&mut self, reported: dxil::Value, past: dxil::Value) {
        let slot = report_slot(self.host.null_slot);
        let program = self.program;
        let place = u32::try_from(program % u64::from(REPORTS)).unwrap_or(0) * REPORT_BYTES;
        let key = [program & u64::from(u32::MAX), program >> 32]
            .map(|half| u32::try_from(half).unwrap_or(0));
        let lanes = self.wave_sum(reported);
        let beyond = self.wave_sum(past);
        let lane = self.lane_index();
        let first = self.first_lane_of(lane);
        let leading = self.compare(Predicate::Eq, lane, first);
        let none = self.int(0);
        let any = self.compare(Predicate::Ne, lanes, none);
        let writes = self.binary(Binary::And, leading, any);
        let [kept, dropped] = [place, REPORTS * REPORT_BYTES].map(|byte| self.int(byte));
        let base = self.select(writes, kept, dropped);
        let at = self.int(slot);
        let handle = self.out.heap(
            self.current,
            at,
            HeapAccess {
                sampler: false,
                non_uniform: false,
                properties: [properties::RAW_BUFFER | properties::WRITABLE, 0],
                bounded: true,
            },
        );
        let undefined = self.out.module.undef(self.out.types.int);
        for (offset, count) in [(0, lanes), (4, beyond)] {
            let skip = self.int(offset);
            let byte = self.binary(Binary::Add, base, skip);
            self.atomic_call(handle, [byte, undefined, undefined], (ADD, None), count);
        }
        let skip = self.int(8);
        let byte = self.binary(Binary::Add, base, skip);
        let words = key.map(|half| self.int(half));
        self.store_raw(handle, [byte, undefined], &words);
    }

    /// The lanes of the wave in which `bit` holds, counted as the wave's
    /// sum of it as a dword, in the current block.
    fn wave_sum(&mut self, bit: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let dword = self.widen(bit);
        let function = self.out.module.operation(
            Operation::WaveActiveOp,
            types.int,
            types.int,
            &[types.int, types.byte, types.byte],
        );
        let sum = self.out.module.i8(0);
        let unsigned = self.out.module.i8(1);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveActiveOp,
            &[dword, sum, unsigned],
        )
    }

    /// The dword `value` holds in the first lane of the wave running, read
    /// in the current block.
    fn first_lane_of(&mut self, value: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let function = self
            .out
            .module
            .operation(Operation::WaveReadLaneFirst, int, int, &[int]);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveReadLaneFirst,
            &[value],
        )
    }

    /// The stride the host's table gives the view a descriptor loaded by
    /// `load` from its dword `first` names, in the current block: 0 where
    /// no buffer view is there. Its word is read once a block.
    ///
    /// # Errors
    ///
    /// As [`Attempt::heap_index`].
    pub(super) fn heap_stride(
        &mut self,
        load: Site,
        first: u32,
    ) -> Result<dxil::Value, &'static str> {
        let word = self.view_word(load, first)?;
        Ok(self.masked(word, STRIDE_BITS))
    }

    /// The word the host's stride table gives the view a descriptor loaded
    /// by `load` from its dword `first` names, in the current block: its
    /// stride in the low 30 bits, an integer format in bit 31 and a signed
    /// one in bit 30, 0 where no buffer view is there. A view picked from
    /// the heap reads the heap's table, one a table holds the tables'. Read
    /// once a block.
    ///
    /// # Errors
    ///
    /// As [`Attempt::heap_index`].
    pub(super) fn view_word(
        &mut self,
        load: Site,
        first: u32,
    ) -> Result<dxil::Value, &'static str> {
        let register = if self.heap_loaded(load) {
            STRIDES
        } else {
            TABLE_STRIDES
        };
        let key = (self.current, load, first, [register, 0]);
        if let Some(&made) = self.heap_handles.get(&key) {
            return Ok(made);
        }
        let index = self.heap_index(load, first, Pick::Unreported)?;
        let null_slot = self.host.null_slot;
        let slot = if self.switches.handles_once && null_slot != 0 && null_slot <= LAST_STRIDE {
            index
        } else {
            let last = self.int(LAST_STRIDE);
            let inside = self.compare(Predicate::ULt, index, last);
            self.select(inside, index, last)
        };
        let four = self.int(4);
        let byte = self.binary(Binary::Mul, slot, four);
        let table = self.out.root_srv(register);
        let undefined = self.out.module.undef(self.out.types.int);
        let word = self.load_raw(table, [byte, undefined], 1)[0];
        self.heap_handles.insert(key, word);
        Ok(word)
    }

    /// The slot of the raw twin of heap slot `index`: a slot past the last
    /// title slot reads the last twin.
    pub(super) fn twin(&mut self, index: dxil::Value) -> dxil::Value {
        let base = self.host.raw_twins;
        let last = self.int(base - 1);
        let inside = self.compare(Predicate::ULt, index, last);
        let slot = self.select(inside, index, last);
        let base = self.int(base);
        self.binary(Binary::Or, slot, base)
    }

    /// `sum + term`, or `term` without a sum, in the current block.
    pub(super) fn plus(&mut self, sum: Option<dxil::Value>, term: dxil::Value) -> dxil::Value {
        match sum {
            Some(sum) => self.binary(Binary::Add, sum, term),
            None => term,
        }
    }
}

/// Whether every leaf of the join `source` is an immediate sampler,
/// `depth` joins in, at most eight, their words pushed to `found` in
/// order.
fn immediate_leaves(source: &Source, depth: usize, found: &mut Vec<[u32; 4]>) -> bool {
    match source {
        Source::Constant(words) => {
            let Some(words) = words
                .get(..4)
                .and_then(|words| <[u32; 4]>::try_from(words).ok())
            else {
                return false;
            };
            found.push(words);
            true
        }
        Source::Join { edges, .. } if depth < IMMEDIATE_DEPTH => edges
            .iter()
            .all(|edge| immediate_leaves(edge, depth + 1, found)),
        _ => false,
    }
}

/// The joins of immediate samplers followed into one another.
const IMMEDIATE_DEPTH: usize = 8;

/// The constant source `index` of `op` gives, where it is one.
fn constant_operand(op: &Op, index: usize) -> Option<u32> {
    match op.fields.sources.get(index).copied().flatten()? {
        Field::Inline(code) => inline(code),
        Field::Literal(literal) => Some(literal),
        _ => None,
    }
}

/// The value the scalar source `index` of `op` reads, where it reads one.
fn scalar_operand(op: &Op, index: usize) -> Option<Value> {
    match op.fields.sources.get(index).copied().flatten()? {
        Field::Scalar { code, .. } if code != NULL => op.read(Register::scalar(u16::from(code))),
        _ => None,
    }
}
