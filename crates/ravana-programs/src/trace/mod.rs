//! The resource trace: where a program's memory accesses and descriptors
//! come from. Every scalar load or store and every global access gets an
//! address that counts from a root parameter, the program's own code or
//! title memory. Every descriptor an image, buffer or scalar buffer
//! instruction reads gets the source of its words: constants, a load, a
//! buffer descriptor built around an address, or a choice among those by a
//! join, by an SCC value or, from the lane form, by each lane. Waterfall
//! loops that run an access once for each distinct descriptor are proven
//! to serve every lane in one pass.

mod address;
mod descriptor;
mod origin;
mod per_lane;
#[cfg(test)]
mod tests;
mod waterfall;

use std::collections::{BTreeMap, BTreeSet};

use crate::front::FrontError;
use crate::front::graph::reverse_postorder;
use crate::front::ir::{Def, Op, Program, Site, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, M0};
use crate::lanes::bdd::{MeetCache, Node};
use crate::lanes::form::LaneForm;
use crate::native::{RootKind, RootParameter, Stage};

/// What a register dword holds once copies are seen through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Origin {
    /// A constant.
    Constant(u32),
    /// A value.
    Value(Value),
}

/// What an address counts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Base {
    /// A root parameter, by its place in the layout.
    Parameter(usize),
    /// The program's code: a table the compiler put after it, the offset
    /// counting bytes from the code's start.
    Code,
    /// Title memory at the address the instruction holds when it runs.
    Memory,
}

/// An address: a base, a byte offset added modulo 2^32, and at most one
/// value computed at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Address {
    /// What it counts from.
    pub base: Base,
    /// The constant part.
    pub offset: u32,
    /// The part computed at run time.
    pub computed: Option<Value>,
}

/// How an instruction reads a descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// As the resource it accesses.
    Resource,
    /// As the sampler it samples with.
    Sampler,
}

/// Where a descriptor's words come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Constants in the code, such as an immediate sampler.
    Constant(Vec<u32>),
    /// Dwords an `s_load_*` loads.
    Loaded {
        /// The load.
        load: Site,
        /// The load's dword the descriptor starts at.
        first: u32,
    },
    /// A buffer descriptor the code builds around an address.
    Built {
        /// The address in dwords 0 and 1.
        address: Address,
        /// The constant bits the code sets in dword 1.
        bits: u32,
        /// Dwords 2 and 3.
        words: [u32; 2],
    },
    /// One source for each edge a join is entered by, in predecessor order.
    Join {
        /// The join's block.
        block: usize,
        /// The sources.
        edges: Vec<Self>,
    },
    /// One source or another by an SCC value.
    Select {
        /// The SCC value.
        condition: Value,
        /// The source when it is set.
        set: Box<Self>,
        /// The source when it is clear.
        clear: Box<Self>,
    },
    /// Dwords each lane fetches with `global_load_dword*`.
    Fetched {
        /// The load of the first word.
        load: Site,
        /// That load's dword the descriptor starts at.
        first: u32,
    },
    /// One source or another in each lane by its bit of a lane mask.
    Lanes {
        /// The mask's low dword.
        mask: Value,
        /// The source in lanes whose bit is set.
        set: Box<Self>,
        /// The source in the others.
        clear: Box<Self>,
    },
    /// One source for each edge a lane enters a join by; none for an edge
    /// no lane takes.
    LaneJoin {
        /// The join's block.
        block: usize,
        /// The sources.
        edges: Vec<Option<Self>>,
    },
}

/// A descriptor an instruction reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    /// The instruction.
    pub site: Site,
    /// How it reads it.
    pub role: Role,
    /// Where its words come from.
    pub source: Source,
}

/// Where an `image_bvh*` instruction finds the nodes it tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nodes {
    /// In title memory: the code makes the descriptor from numbers, these
    /// being its dwords 1 and 3.
    Memory {
        /// Dwords 1 and 3.
        words: [u32; 2],
    },
    /// In the buffer its resource descriptor names, node pointers counting
    /// from the buffer's start, boxes sorted and triangles returning
    /// barycentrics.
    Buffer,
}

/// A table's descriptor indexed by a root constant: the runtime works out
/// its heap index when it binds the draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct View {
    /// The table's slot in the root signature.
    pub table: u8,
    /// The root constants' slot.
    pub constant: u8,
    /// The constant's dword.
    pub dword: u32,
    /// The byte offset in the table before the index is added.
    pub offset: u32,
    /// How far the constant is shifted left.
    pub shift: u32,
}

/// What the waterfall proofs found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waterfall {
    /// The compares that pick a pass's lanes.
    pub compares: Vec<Site>,
    /// The first-lane reads they compare.
    pub reads: Vec<Value>,
    /// The loads addressed by a first-lane offset.
    pub loads: Vec<Site>,
}

/// Where a program's accesses and descriptors come from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trace {
    /// Each `v_readlane_b32` whose lane was written in its own block, with
    /// the scalar it takes back.
    pub restored: BTreeMap<Site, Origin>,
    /// Each scalar load or store and global access, with its address.
    pub accesses: BTreeMap<Site, Address>,
    /// The descriptors read, in instruction order.
    pub descriptors: Vec<Descriptor>,
    /// The table descriptors indexed by a root constant.
    pub views: Vec<View>,
    /// The entry values holding root parameters, each with the parameter's
    /// place in the layout and the dword.
    pub params: BTreeMap<Value, (usize, u32)>,
    /// The loads whose descriptors VGPRs keep for each lane.
    pub lane_copied: Vec<Site>,
    /// The first-lane reads of descriptor words VGPRs keep for each lane,
    /// filled from the same dwords of loads from one address: every lane
    /// holds the first lane's value, in order.
    pub kept_reads: Vec<Value>,
    /// What the waterfall proofs found.
    pub waterfall: Waterfall,
    /// Where each `image_bvh*` instruction finds its nodes.
    pub nodes: BTreeMap<Site, Nodes>,
}

/// Why the trace refuses a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// Copy propagation still changes after its rounds.
    Unsettled,
    /// An address's base is not an SGPR pair.
    BaseNotInSgprs,
    /// A global access's address is not in VGPRs.
    AddressNotInVgprs,
    /// A scalar offset that is no register or constant.
    UnknownOffset,
    /// An offset that adds a root parameter.
    OffsetFromParameter,
    /// Two values computed at run time in one address.
    TwoComputed,
    /// An address's high dword the trace cannot follow.
    UntrackedHigh,
    /// A root descriptor whose second dword the program never reads.
    NoHighHalf,
    /// A root parameter of a kind that holds no address.
    NoAddress,
    /// An address made of constants only.
    ConstantAddress,
    /// An address in an SGPR no root parameter fills.
    NotParameterSgpr,
    /// An address counting from the program counter with no table.
    ProgramCounter,
    /// An address loaded from memory.
    FromMemory,
    /// An address a join chooses.
    FromPhi,
    /// Any other address.
    NotFromParameter,
    /// A descriptor operand not in SGPRs.
    NotInSgprs,
    /// Descriptor words joined at more than one block.
    SeveralJoins,
    /// Descriptor words a loop changes.
    InLoop,
    /// Descriptor words chosen through too many joins or selects.
    TooDeep,
    /// Descriptor words chosen by more than one SCC value.
    SeveralConditions,
    /// Descriptor words some of which are read from the first lane.
    PartlyFirstLane,
    /// Loaded descriptor words changed before use.
    ChangedAfterLoading,
    /// Descriptor words neither loaded nor built.
    NeitherLoadedNorBuilt,
    /// Words a lane holds, written where some lanes keep the old ones.
    OldKept,
    /// Fetched words that do not make one descriptor.
    NotLinedUp,
    /// Words chosen per lane by more than one mask.
    SeveralMasks,
    /// Words a lane holds, joined at a loop's head.
    LoopHeader,
    /// Words a lane holds, joined with no lane form to follow the lanes.
    NoLanePaths,
    /// Words some of which a join chooses and some written after it.
    PartlyJoined,
    /// Words a lane holds from an input VGPR.
    InputVgpr,
    /// Words a lane holds from a join.
    PhiVgpr,
    /// Words a lane holds from the local data share.
    LdsRead,
    /// Words a lane holds from a buffer load.
    BufferLoad,
    /// Words a lane holds from part of a load, or from several.
    PartialLoad,
    /// Words a lane computes.
    ComputedVgprs,
    /// First-lane reads in a block that is no waterfall loop.
    OutsideWaterfall,
    /// First-lane reads made outside the loop's block.
    NestedOrSplit,
    /// Compares that do not pick the lanes the access runs in.
    NotSelected,
    /// A retry that is not the lanes left waiting.
    RetryLost,
}

impl Reason {
    /// The refusal's text.
    const fn what(self) -> &'static str {
        match self {
            Self::Unsettled => "copies that do not settle",
            Self::BaseNotInSgprs => "base not in SGPRs",
            Self::AddressNotInVgprs => "a global address not in VGPRs",
            Self::UnknownOffset => "an unknown offset operand",
            Self::OffsetFromParameter => "an offset from a root parameter",
            Self::TwoComputed => "two computed terms",
            Self::UntrackedHigh => "untracked high half",
            Self::NoHighHalf => "a root descriptor without its high half",
            Self::NoAddress => "a root parameter that is no address",
            Self::ConstantAddress => "a constant address",
            Self::NotParameterSgpr => "an SGPR that is no root parameter",
            Self::ProgramCounter => "relative to the program counter",
            Self::FromMemory => "loaded from memory",
            Self::FromPhi => "from a phi",
            Self::NotFromParameter => "not from a root parameter",
            Self::NotInSgprs => "not in SGPRs",
            Self::SeveralJoins => "joined in several blocks",
            Self::InLoop => "changes in a loop",
            Self::TooDeep => "joined too often",
            Self::SeveralConditions => "chosen by several conditions",
            Self::PartlyFirstLane => "partly read from the first lane",
            Self::ChangedAfterLoading => "changed after loading",
            Self::NeitherLoadedNorBuilt => "neither loaded nor built",
            Self::OldKept => "written where some lanes may keep the old one",
            Self::NotLinedUp => "loads that do not line up",
            Self::SeveralMasks => "chosen per lane by several masks",
            Self::LoopHeader => "a phi at a loop header",
            Self::NoLanePaths => "without the lanes' paths",
            Self::PartlyJoined => "partly joined by control flow",
            Self::InputVgpr => "per-lane words from an input VGPR",
            Self::PhiVgpr => "per-lane words from a phi",
            Self::LdsRead => "per-lane words from an LDS read",
            Self::BufferLoad => "per-lane words from a buffer load",
            Self::PartialLoad => "per-lane words from a partial or mixed load",
            Self::ComputedVgprs => "per-lane words from computed VGPRs",
            Self::OutsideWaterfall => "outside a waterfall loop",
            Self::NestedOrSplit => "nested in another or split over blocks",
            Self::NotSelected => "compares do not select the access's lanes",
            Self::RetryLost => "retry does not keep the lanes still waiting",
        }
    }

    /// Whether a compute program's scalar or global access refused for this
    /// takes its address from the instruction when it runs instead.
    const fn in_memory(self) -> bool {
        matches!(
            self,
            Self::NotFromParameter
                | Self::NoAddress
                | Self::NotParameterSgpr
                | Self::FromMemory
                | Self::FromPhi
        )
    }
}

/// The refusal at byte `offset` for `reason`.
const fn refusal(offset: u32, reason: Reason) -> FrontError {
    FrontError::Refusal {
        offset,
        what: reason.what(),
    }
}

/// Lane conditions, each a function and whether it holds.
type Facts = Vec<(Node, bool)>;

/// The trace of `program`, which runs as `stage` with its root parameters
/// where `layout` puts them, seen from one lane when `lanes` is given:
/// without it, words a lane chooses by control flow are refused and no
/// waterfall is proven.
///
/// # Errors
///
/// Returns [`FrontError::Refusal`] at the instruction whose access or
/// descriptor the trace cannot follow, or at a waterfall block's first
/// access whose proof fails, or at offset 0 when copies do not settle.
pub fn trace(
    program: &Program,
    layout: &[RootParameter],
    stage: Stage,
    lanes: Option<&LaneForm>,
) -> Result<Trace, FrontError> {
    Tracer::new(program, layout, stage, lanes)
        .map_err(|reason| refusal(0, reason))?
        .run()
}

/// What a block's accesses leave to prove once every instruction is traced.
#[derive(Debug, Default)]
struct Pending {
    /// The accesses whose descriptor words are first-lane reads.
    accesses: Vec<Site>,
    /// Those reads.
    reads: Vec<Value>,
    /// The accesses whose descriptors are loaded at a first-lane offset.
    offset_accesses: Vec<Site>,
    /// Those offsets, each with its load.
    offsets: Vec<(Value, Site)>,
    /// The relative moves whose M0 is a first-lane read.
    relative_accesses: Vec<Site>,
    /// Those reads.
    relative_reads: Vec<Value>,
    /// The accesses whose descriptor words are first-lane reads of VGPRs
    /// every lane fills from loads of one address.
    kept_accesses: Vec<Site>,
    /// Those reads.
    kept_reads: Vec<Value>,
}

/// The trace in the making.
struct Tracer<'a> {
    /// The program.
    program: &'a Program,
    /// Where the root parameters arrive.
    layout: &'a [RootParameter],
    /// The stage it runs as.
    stage: Stage,
    /// The program seen from one lane, if it has that.
    lanes: Option<&'a LaneForm>,
    /// What defines each value.
    defs: Vec<Def>,
    /// What each value holds once copies are seen through.
    origins: Vec<Origin>,
    /// The root parameter dword each entry value holds.
    params: Vec<Option<(usize, u32)>>,
    /// Each block's place in reverse postorder; `usize::MAX` unreached.
    place: Vec<usize>,
    /// The condition sets shown to have no lane.
    cache: MeetCache,
    /// Whether sums keep first-lane reads of values with no base as the
    /// computed value.
    first_lane: bool,
    /// The instruction being traced.
    site: Option<Site>,
    /// The loads whose descriptors VGPRs keep for each lane.
    lane_copied: Vec<Site>,
}

impl<'a> Tracer<'a> {
    /// A tracer of `program` with its definitions, origins and parameters.
    fn new(
        program: &'a Program,
        layout: &'a [RootParameter],
        stage: Stage,
        lanes: Option<&'a LaneForm>,
    ) -> Result<Self, Reason> {
        let (order, place) = reverse_postorder(program);
        let mut tracer = Self {
            program,
            layout,
            stage,
            lanes,
            defs: program.defs(),
            origins: Vec::new(),
            params: Vec::new(),
            place,
            cache: MeetCache::default(),
            first_lane: false,
            site: None,
            lane_copied: Vec::new(),
        };
        tracer.propagate(&order)?;
        tracer.params = tracer.parameters();
        Ok(tracer)
    }

    /// Traces every instruction in block order, then proves the waterfalls
    /// and finds the views.
    fn run(mut self) -> Result<Trace, FrontError> {
        let mut trace = Trace {
            params: self
                .params
                .iter()
                .enumerate()
                .filter_map(|(index, held)| held.map(|held| (value(index), held)))
                .collect(),
            ..Trace::default()
        };
        let mut pending: BTreeMap<usize, Pending> = BTreeMap::new();
        for (block, body) in self.program.blocks.iter().enumerate() {
            for op in 0..body.ops.len() {
                let site = Site { block, op };
                self.site = Some(site);
                let traced = self.instruction(site, &mut trace, &mut pending);
                self.site = None;
                traced.map_err(|reason| refusal(self.offset(site), reason))?;
            }
        }
        if self.lanes.is_some() {
            self.prove(&mut trace, &pending)?;
            self.lane_copied.sort_unstable();
            self.lane_copied.dedup();
            trace.lane_copied = std::mem::take(&mut self.lane_copied);
            trace.views = self.views(&trace);
        }
        trace.kept_reads.sort_unstable();
        trace.kept_reads.dedup();
        Ok(trace)
    }

    /// Traces the instruction at `site`: its restored lane, descriptors,
    /// structure nodes and address.
    fn instruction(
        &mut self,
        site: Site,
        trace: &mut Trace,
        pending: &mut BTreeMap<usize, Pending>,
    ) -> Result<(), Reason> {
        if let Some(scalar) = self.restored(site, true) {
            trace.restored.insert(site, scalar);
        }
        let op = self.op(site);
        if matches!(
            op.machine.name(),
            "v_movrels_b32" | "v_movreld_b32" | "v_movrelsd_b32"
        ) && let Some(index) = op.read(Register::scalar(u16::from(M0)))
            && let Some(read) = self.first_lane_read(self.origin(index))
        {
            let work = pending.entry(site.block).or_default();
            work.relative_reads.push(read);
            work.relative_accesses.push(site);
        }
        let Some(memory) = op.fields.memory else {
            return Ok(());
        };
        let name = op.machine.name();
        match op.machine.encoding {
            Encoding::Mimg if name.starts_with("image_bvh") => {
                if let Some(words) = self.structure_words(op, memory.rsrc) {
                    trace.nodes.insert(site, Nodes::Memory { words });
                } else {
                    self.descriptor(site, memory.rsrc, Role::Resource, trace, pending)?;
                    trace.nodes.insert(site, Nodes::Buffer);
                }
            }
            Encoding::Mimg => {
                self.descriptor(site, memory.rsrc, Role::Resource, trace, pending)?;
                if memory.sampler.is_some() {
                    self.descriptor(site, memory.sampler, Role::Sampler, trace, pending)?;
                }
            }
            Encoding::Mubuf | Encoding::Mtbuf if !name.ends_with("_inv") => {
                self.descriptor(site, memory.rsrc, Role::Resource, trace, pending)?;
            }
            Encoding::Smem if name.starts_with("s_buffer_") => {
                self.descriptor(site, memory.rsrc, Role::Resource, trace, pending)?;
            }
            Encoding::Smem if name.contains("_load_") || name.contains("_store_") => {
                let address = self.access(site, true)?;
                trace.accesses.insert(site, address);
            }
            Encoding::Global => {
                let address = self.access(site, false)?;
                trace.accesses.insert(site, address);
            }
            _ => {}
        }
        Ok(())
    }

    /// Classifies and records the descriptor in `field` the instruction at
    /// `site` reads in `role`, noting its first-lane reads and first-lane
    /// offset for the waterfall proofs.
    fn descriptor(
        &mut self,
        site: Site,
        field: Option<Field>,
        role: Role,
        trace: &mut Trace,
        pending: &mut BTreeMap<usize, Pending>,
    ) -> Result<(), Reason> {
        let op = self.op(site);
        let mut words = self.words(op, field)?;
        if !op.machine.name().contains("format")
            && let Some(raw) = self.made_raw(&words)
        {
            words = raw;
        }
        let facts = self.facts(site);
        let source = self.classify(&words, &facts, &mut Vec::new(), 0)?;
        let work = pending.entry(site.block).or_default();
        let reads: Option<Vec<Value>> = words
            .iter()
            .map(|&word| self.first_lane_read(word))
            .collect();
        if let Some(reads) = reads {
            if self.kept_per_lane(&words).is_some() {
                trace.kept_reads.extend(reads.iter().copied());
                work.kept_reads.extend(reads);
                work.kept_accesses.push(site);
            } else {
                work.reads.extend(reads);
                work.accesses.push(site);
            }
        }
        if let Source::Loaded { load, .. } = source
            && trace.accesses.contains_key(&load)
            && let Ok(address) = self.scalar_address(load, true)
            && let Some(offset) = address.computed
            && self.first_lane_read(Origin::Value(offset)).is_some()
        {
            work.offsets.push((offset, load));
            work.offset_accesses.push(site);
        }
        trace.descriptors.push(Descriptor { site, role, source });
        Ok(())
    }

    /// The address of the scalar or global access at `site`; a compute
    /// program's address the trace cannot follow, for a reason that allows
    /// it, is taken from the instruction when it runs.
    fn access(&mut self, site: Site, scalar: bool) -> Result<Address, Reason> {
        let found = if scalar {
            self.scalar_address(site, false)
        } else {
            self.global_address(site)
        };
        match found {
            Err(reason) if self.stage == Stage::Cs && reason.in_memory() => Ok(Address {
                base: Base::Memory,
                offset: 0,
                computed: None,
            }),
            other => other,
        }
    }

    /// Dwords 1 and 3 of an `image_bvh*` descriptor in `field` when they are
    /// constants making a ray-tracing structure descriptor (type 8).
    fn structure_words(&self, op: &Op, field: Option<Field>) -> Option<[u32; 2]> {
        let Some(Field::Scalar { code, dwords }) = field else {
            return None;
        };
        if dwords < 4 {
            return None;
        }
        let word = |dword: u16| op.read(Register::scalar(u16::from(code) + dword));
        let first = self.origin(word(1)?);
        let third = self.origin(word(3)?);
        match (first, third) {
            (Origin::Constant(first), Origin::Constant(third)) if third >> 28 == 8 => {
                Some([first, third])
            }
            _ => None,
        }
    }

    /// The table descriptors a root constant indexes, from every loaded
    /// resource descriptor.
    fn views(&self, trace: &Trace) -> Vec<View> {
        let mut views = BTreeSet::new();
        for descriptor in &trace.descriptors {
            let Source::Loaded { load, first } = descriptor.source else {
                continue;
            };
            if descriptor.role != Role::Resource {
                continue;
            }
            let Some(address) = trace.accesses.get(&load) else {
                continue;
            };
            let Base::Parameter(table) = address.base else {
                continue;
            };
            let Some(table) = self
                .layout
                .get(table)
                .filter(|entry| entry.kind == RootKind::Table)
            else {
                continue;
            };
            let Some((constant, dword, shift)) =
                address.computed.and_then(|index| self.indexed(index))
            else {
                continue;
            };
            views.insert(View {
                table: table.slot,
                constant: constant.slot,
                dword,
                offset: address.offset.wrapping_add(first.wrapping_mul(4)),
                shift,
            });
        }
        views.into_iter().collect()
    }

    /// The root constant `index` is, or is shifted left from by a constant:
    /// its parameter, dword and shift.
    fn indexed(&self, index: Value) -> Option<(&'a RootParameter, u32, u32)> {
        if let Some((entry, dword)) = self.root_constant(index) {
            return Some((entry, dword, 0));
        }
        let op = self.made_by(Origin::Value(index), "s_lshl_b32")?;
        let Origin::Value(shifted) = self.operand(op, 0, 0)? else {
            return None;
        };
        let Origin::Constant(shift) = self.operand(op, 1, 0)? else {
            return None;
        };
        let (entry, dword) = self.root_constant(shifted)?;
        Some((entry, dword, shift & 31))
    }

    /// The root constants parameter and dword entry value `value` holds.
    fn root_constant(&self, value: Value) -> Option<(&'a RootParameter, u32)> {
        let (index, dword) = self.params.get(value.0 as usize).copied().flatten()?;
        let entry = self.layout.get(index)?;
        (entry.kind == RootKind::Constants).then_some((entry, dword))
    }

    /// The facts every lane running the instruction at `site` meets: its
    /// block's reach and its guard.
    fn facts(&self, site: Site) -> Facts {
        let Some(lanes) = self.lanes else {
            return Vec::new();
        };
        let mut facts = Vec::with_capacity(2);
        if let Some(&reach) = lanes.reach.get(site.block) {
            facts.push((reach, true));
        }
        if let Some(Some(guard)) = lanes
            .guards
            .get(site.block)
            .and_then(|ops| ops.get(site.op))
        {
            facts.push((*guard, true));
        }
        facts
    }

    /// Whether some lane may meet every condition: without a lane form,
    /// always.
    fn possible(&mut self, conditions: &[(Node, bool)]) -> bool {
        let Some(lanes) = self.lanes else {
            return true;
        };
        lanes.store.meet(conditions, &mut self.cache).possible()
    }

    /// Whether the instruction at `site` runs in every lane that meets
    /// `facts`, so that none keeps the old value of what it writes: true
    /// with no guard or no lane form.
    fn everywhere(&mut self, site: Site, facts: &[(Node, bool)]) -> bool {
        let Some(lanes) = self.lanes else {
            return true;
        };
        let Some(Some(guard)) = lanes
            .guards
            .get(site.block)
            .and_then(|ops| ops.get(site.op))
        else {
            return true;
        };
        let mut conditions = facts.to_vec();
        if let Some(&reach) = lanes.reach.get(site.block) {
            conditions.push((reach, true));
        }
        conditions.push((*guard, false));
        !self.possible(&conditions)
    }

    /// The instruction at `site`.
    fn op(&self, site: Site) -> &'a Op {
        &self.program.blocks[site.block].ops[site.op]
    }

    /// The byte offset of the instruction at `site`.
    fn offset(&self, site: Site) -> u32 {
        self.op(site).machine.offset
    }
}

/// Value number `index`.
fn value(index: usize) -> Value {
    Value(u32::try_from(index).unwrap_or(u32::MAX))
}
