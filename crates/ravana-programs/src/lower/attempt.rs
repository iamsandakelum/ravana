//! One attempt at lowering a program: the state it keeps, made afresh for
//! each attempt, the walk over the blocks in reverse postorder and the
//! instructions taken in turn.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use super::alike::Alike;
use super::ballot::{host_wave_read, reads_mask_number, uniform_test};
use super::cross::{crosses_halves, reads_console_lanes, reads_lanes};
use super::early_stores::EarlyStores;
use super::exchange::{reserve_exchanges, reserve_mesh_pairs};
use super::gone::{Marked, Marks, reserve_answers};
use super::halves::{
    HALF, Halves, Numbers, Pairs, WIDE, WaveBases, Weighed, decide, reserve_bases, takes_turns,
};
use super::image_records::Images;
use super::joined::IndexJoin;
use super::kills::kills_of;
use super::lds::lds_reach;
use super::meshes::{CountsSet, MeshMade, SWITCHED_OFF};
use super::operand::Unchosen;
use super::options::{AmdForms, HostFacts, LayerForms, LeftOut, LowerModes, LowerSwitches};
use super::order::{LdsOrder, lds_order, orders, wave_ordered};
use super::packed::{HalfRows, half_rows};
use super::records::Records;
use super::request::Request;
use super::slots::Early;
use super::smem::CodeTable;
use super::split::Booleans;
use super::weights::per_vertex_rows;
use super::{LowerInput, LowerOutput, Refusal};
use crate::dxil::MeshOutputs;
use crate::dxil::container::Kind;
use crate::dxil::op::Operation;
use crate::dxil::signature::{Element, Interpolation as Mode};
use crate::dxil::{self, Binary, Block, Predicate};
use crate::emit::binding::{FIRST_STRUCTURE, StructureView, UserWord, WordKind};
use crate::emit::console_signature::ConsoleElement;
use crate::emit::early_depth::EarlyDepth;
use crate::emit::program::{Program as Builder, Shape};
use crate::front::graph::reverse_postorder;
use crate::front::ir::{Def, Op, Program, Site, Value};
use crate::front::user_table;
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::EXEC;
use crate::lanes::form::LaneForm;
use crate::lanes::regions::Regions;
use crate::lift::query::QueryOp;
use crate::native::{self, ResourceKind, Stage, StageIo};
use crate::prepare::Prepared;
use crate::stage_io::Io;
use crate::trace::{Base, Role, Source, Trace};

/// Why an EXEC join is missing: the lane form keeps the lanes, not EXEC.
const LANE_MASK: &str = "a lane mask";

/// The lanes of a console wave whose lanes a program reads, which the
/// host's waves must have too.
const CONSOLE_WAVE: u32 = 32;

/// Why a program of a stage the lowering does not take is refused.
const STAGE: &str = "a stage the lowering does not take";

/// Why a non-global flat access is refused.
const FLAT: &str = "flat memory";

/// Why a value nothing defines is missing.
pub(super) const UNDEFINED: &str = "a value nothing defines";

/// What an IR value is in the program being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    /// A 32-bit integer.
    Number(dxil::Value),
    /// A bit: an SCC.
    Bit(dxil::Value),
    /// None the program can have, for this reason.
    Missing(&'static str),
}

/// How an attempt ends without a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    /// The program cannot be lowered.
    Refused(Refusal),
    /// The program must be lowered again with `join` missing.
    Retry {
        /// The join's value.
        join: Value,
        /// Why it is missing.
        reason: &'static str,
    },
    /// The program must be lowered again with the host lanes the
    /// console's, as a lane needs its own bit of a mask held as a number.
    ConsoleLanes,
    /// The program must be lowered again with what the marks of its
    /// stripped form were found to need.
    Marks(Marked),
    /// The program must be lowered again with these entries of its tables,
    /// by root slot and number, read through views: each was read by
    /// address somewhere and as a view elsewhere.
    Listed(BTreeSet<(u8, u32)>),
    /// The mesh program must be lowered again without the counts its
    /// request asks for where `counts`, else without its outputs stored
    /// where their values are made: an attempt with them was refused.
    MeshForms {
        /// Whether the counts are left out, rather than the stores.
        counts: bool,
    },
}

/// The failure that refuses the program at byte `offset` for `reason`.
pub(super) const fn refused(offset: u32, reason: &'static str) -> Failure {
    Failure::Refused(Refusal { offset, reason })
}

/// A join of register values, filled once every block is lowered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DataJoin {
    /// The join's block.
    pub(super) block: usize,
    /// Its place among the block's phis.
    pub(super) index: usize,
    /// The phi made for it.
    pub(super) phi: dxil::Value,
    /// Whether it joins SCC bits rather than dwords.
    pub(super) bit: bool,
    /// For a join the console wave takes as a whole
    /// ([`Attempt::wave_join`]), the phi of the place in reverse postorder
    /// of the block each edge comes from.
    pub(super) places: Option<dxil::Value>,
}

/// The entries of a program's tables, by root slot and number, read
/// through their lists: those read as root constant views, in the order
/// first read, which gives each its register; those read through their
/// list's word as a view; those the attempt reads only as views, as an
/// attempt before found both; and those whose list word its code reads.
#[derive(Debug, Default)]
pub(super) struct ListedReads {
    /// Those read as root constant views, by first read.
    pub(super) given: Vec<(u8, u32)>,
    /// Those read through their list's word as a view.
    pub(super) viewed: BTreeSet<(u8, u32)>,
    /// Those read only as views.
    pub(super) excluded: BTreeSet<(u8, u32)>,
    /// Those whose list word its code reads, as [`Attempt::list_word`]
    /// reads them.
    pub(super) words: BTreeSet<(u8, u32)>,
}

/// One attempt's state.
#[derive(Debug)]
pub(super) struct Attempt<'a> {
    /// The native program.
    pub(super) native: &'a native::Program,
    /// Its program form.
    pub(super) ir: &'a Program,
    /// The program seen from one lane.
    pub(super) lanes: &'a LaneForm,
    /// Where its resources come from.
    pub(super) trace: &'a Trace,
    /// What its input registers mean.
    pub(super) io: &'a Io,
    /// The switches in force.
    pub(super) switches: LowerSwitches,
    /// What the host is.
    pub(super) host: HostFacts,
    /// The program's key, which its reports carry.
    pub(super) program: u64,
    /// The joins declared missing, with why.
    pub(super) missing: &'a BTreeMap<Value, &'static str>,
    /// The program being built.
    pub(super) out: Builder,
    /// Its kind.
    pub(super) kind: Kind,
    /// Whether it keeps its root parameters in a user table.
    pub(super) spilled: bool,
    /// Whether it reads or writes other lanes, so its thread ids are
    /// relabelled to make the host lane the console lane.
    pub(super) console_lanes: bool,
    /// What defines each IR value.
    pub(super) defs: Vec<Def>,
    /// Each IR value's form once made.
    pub(super) values: Vec<Option<Form>>,
    /// The block made for each reachable IR block.
    pub(super) blocks: Vec<Option<Block>>,
    /// The block each lowered IR block ended in.
    pub(super) tails: Vec<Option<Block>>,
    /// Each IR block's place in reverse postorder; `usize::MAX` for one
    /// not reached.
    pub(super) place: Vec<usize>,
    /// The block instructions are emitted into.
    pub(super) current: Block,
    /// The instruction being lowered.
    pub(super) site: Site,
    /// The place of each descriptor the trace gives, by the instruction
    /// reading it and how.
    pub(super) descriptors: FastMap<(Site, Role), usize>,
    /// The lane booleans made, whole and split.
    pub(super) booleans: Booleans,
    /// The lane's bit of each vector compare or carry result made, by the
    /// result's low dword.
    pub(super) lane_bits: FastMap<Value, dxil::Value>,
    /// In a pixel program that leaves at its kills, the compare results
    /// whose lane bit set to the value given leaves the pixel out at every
    /// last export, by their low dwords: the lanes discarded where each is
    /// made. Empty in any other program.
    pub(super) kills: FastMap<Value, bool>,
    /// Why a vector compare could not make its lane's bit, by the result's
    /// low dword.
    pub(super) lane_failures: FastMap<Value, &'static str>,
    /// What each guarded VGPR write that only its own lane read made before
    /// its select, by the value written.
    pub(super) unchosen: FastMap<Value, Unchosen>,
    /// The headers of the loops each block lies in, by block, once a reader
    /// of an unchosen value asks; empty before.
    pub(super) nests: Vec<BTreeSet<usize>>,
    /// The phi made for each lane-mask join, by the join's value, in the
    /// order made.
    pub(super) mask_joins: Vec<(Value, dxil::Value)>,
    /// The joins of register values, in the order made.
    pub(super) data_joins: Vec<DataJoin>,
    /// The joins some instruction or branch read.
    pub(super) read_joins: FastSet<Value>,
    /// The words of user data read, by index.
    pub(super) user_data: BTreeMap<u32, UserWord>,
    /// Each loop header's round counter.
    pub(super) counters: BTreeMap<usize, dxil::Value>,
    /// The block made on each critical edge, by its ends.
    pub(super) edges: FastMap<(usize, usize), Block>,
    /// The block a lane cut off at a loop's limit leaves by, once made.
    pub(super) abort: Option<Block>,
    /// The latches whose one branch in counted their round and holds the
    /// limit itself, with the count each takes back to its header.
    pub(super) latch_next: FastMap<usize, dxil::Value>,
    /// The constant table after the code, or why there is none, once
    /// asked for.
    pub(super) code_table: Option<Result<CodeTable, &'static str>>,
    /// The heap handles and stride words made, by the block made in, the
    /// descriptor load and dword, and the resource properties or, for a
    /// stride word, the stride table's slot.
    pub(super) heap_handles: FastMap<(Block, Site, u32, [u32; 2]), dxil::Value>,
    /// The heap slots, handles and table limits made once in the entry
    /// block.
    pub(super) early: Early,
    /// The entries of its tables read by address, those read as views and
    /// those read only as views.
    pub(super) listed: ListedReads,
    /// The records read and the fed heap's handle, made once, and the
    /// entries read through records.
    pub(super) records: Records,
    /// The kind words of textures' records and the handles made of them
    /// once, and the entries whose textures are read through records.
    pub(super) images: Images,
    /// The numbers of lane masks read as numbers, and the bits of SCCs
    /// that say whether some lane of a mask is set, by value.
    pub(super) ballots: FastMap<Value, dxil::Value>,
    /// Why each SCC saying some lane of a mask is set that a read SCC join
    /// takes could not be made before the register joins were filled, by
    /// value.
    pub(super) some_lane_refusals: FastMap<Value, &'static str>,
    /// The host wave's ballot's first two words for each lane mask a
    /// vertex or pixel program reads as a number, by its low dword.
    pub(super) host_ballots: FastMap<Value, [dxil::Value; 2]>,
    /// The values instructions read as masks the host wave's ballot gives,
    /// with the arguments of the joins among them.
    pub(super) host_mask_reads: FastSet<Value>,
    /// The masks and SCCs whose number or bit is being made.
    pub(super) balloting: FastSet<Value>,
    /// The words of each immediate sampler and whether it compares, by
    /// slot.
    pub(super) sampler_slots: Vec<([u32; 4], bool)>,
    /// A value past the program's own, which the copy of a shuffled
    /// instruction reads its source 0 from.
    pub(super) spare: Value,
    /// The phis of heap indices made, each filled once every block is
    /// lowered.
    pub(super) index_joins: Vec<IndexJoin<'a>>,
    /// The lanes a shuffle lets write, for the instruction being lowered;
    /// none for every lane.
    pub(super) enable: Option<dxil::Value>,
    /// Whether the console holds each input element in 16 bits.
    pub(super) input_halves: Vec<bool>,
    /// A mesh program's maxima and group.
    pub(super) mesh: Option<MeshOutputs>,
    /// Where the switch is on, the counts a mesh program's allocation
    /// request asks for and where they are set, or why it keeps its maxima;
    /// none before the walk and for any other program.
    pub(super) request: Option<Result<Request, &'static str>>,
    /// The vertices and primitives a mesh program sets as its request asks,
    /// once set.
    pub(super) asked: Option<(dxil::Value, dxil::Value)>,
    /// The channels of a mesh program's exports stored where their values
    /// are made, where the switch is on.
    pub(super) early_stores: EarlyStores,
    /// The descriptor dwords loaded that the host has no value for, which
    /// no program reads as numbers where they meet numbers at a join.
    pub(super) stale: FastSet<Value>,
    /// The first shared dword of each lane read a mesh or compute program in
    /// waves of 64 lanes exchanges, one a console wave, by site.
    pub(super) exchanges: FastMap<Site, u32>,
    /// Where the halves of each console wave of a mesh program in waves of
    /// 64 lanes meet on their own to exchange its sections' values; none
    /// where they do not.
    pub(super) mesh_pairs: Option<Pairs>,
    /// A mesh thread's place in its console wave, once its halves' meeting
    /// counters are zeroed.
    pub(super) mesh_numbers: Option<Numbers>,
    /// The mode each input element is interpolated in, once one is.
    pub(super) input_modes: Vec<Option<Mode>>,
    /// Whether the console holds each output element in 16 bits.
    pub(super) output_halves: Vec<bool>,
    /// Whether the console holds each per-primitive output element in 16
    /// bits.
    pub(super) primitive_halves: Vec<bool>,
    /// The rows of a mesh program's per-vertex and per-primitive outputs
    /// an element of which its pipeline leaves out, a bit each, whose
    /// exports store only what the elements kept cover.
    pub(super) left_rows: [u64; 2],
    /// The stage's 16-bit rows: a pixel program's inputs, or the others'
    /// per-vertex outputs.
    pub(super) half_rows: HalfRows,
    /// Whether a lane boolean needed a mask held as a number or a constant
    /// set of lanes, which give each lane its own bit only where the host
    /// lanes are the console's.
    pub(super) held: bool,
    /// The input rows a pixel program reads per vertex.
    pub(super) per_vertex: BTreeSet<u8>,
    /// The modes the driver lowers the program in.
    pub(super) modes: LowerModes,
    /// The lanes of the console wave the program's lanes are lowered for:
    /// 32, or 64 where a console wave of 64 runs as one host wave.
    pub(super) wave: u32,
    /// How a console wave of 64 lanes runs as two host waves of 32; none
    /// where it does not.
    pub(super) halves: Option<Halves>,
    /// Where the host waves of a program in waves of 32 lanes reading
    /// other lanes claim the bases of their console thread numbers; none
    /// where they take them from their flat ids.
    pub(super) bases: Option<WaveBases>,
    /// The VGPR values every lane of a proven own-bit loop holds alike,
    /// whose first-lane reads give the lane's own value.
    pub(super) own_alike: FastSet<Value>,
    /// The console offsets of the bodies of the walks that step through
    /// their triangles, and of the capped walks of the 64-bit form, each
    /// from its first instruction to where its walk takes over again, whose
    /// first-lane reads give the lane's own value and whose descriptor
    /// loads each lane's own descriptor; none of stepped walks where
    /// [`LowerSwitches::steps_own_lanes`] is off.
    pub(super) stepped_bodies: Vec<(u32, u32)>,
    /// The blocks where code needed every lane of a console wave and did
    /// not have them.
    pub(super) needs: BTreeSet<usize>,
    /// What the order of the program's LDS accesses allows.
    pub(super) order: LdsOrder,
    /// The regions of the branches each lane takes its own way, made once
    /// asked for; none where a block leaves by an address in registers.
    pub(super) regions: OnceCell<Option<Regions>>,
    /// The lane masks and the SCCs saying some lane of one is set that each
    /// block writes and instructions of other blocks read as numbers, by
    /// block, made once asked for.
    pub(super) read_later: OnceCell<Vec<Vec<Value>>>,
    /// The values of the joins something reads, made once asked for.
    pub(super) joins_read: OnceCell<FastSet<Value>>,
    /// The values some use can show the sign of zero of, made once asked
    /// for.
    pub(super) zero_signs: OnceCell<FastSet<Value>>,
    /// The sites of the reciprocals a rounding to a whole number reads
    /// soon after, made once asked for.
    pub(super) quantized: OnceCell<FastSet<Site>>,
    /// Whether every thread of the group runs each block alike, made once
    /// asked for; none where a block leaves by an address in registers.
    pub(super) group_alike: OnceCell<Option<Vec<bool>>>,
    /// What a lane read after a whole-wave section takes of a lane that
    /// holds a reduction over the wave, by the read's site.
    pub(super) section_reads: FastMap<Site, Form>,
    /// Whether each whole-wave section, by its start, is a minimum
    /// waterfall's minimum, once asked.
    pub(super) minima: FastMap<Site, bool>,
    /// The table entries a `glc` dword load reads a view for writing
    /// through, whose raw accesses for writing are globally coherent.
    pub(super) coherent: Vec<(Base, u32)>,
    /// The distinct words of each choice among immediate samplers control
    /// flow joins, by choice.
    pub(super) choices: Vec<Vec<[u32; 4]>>,
    /// The instructions inside a pixel program's primitive-ordered
    /// sections; none in another program or one without a section.
    pub(super) ordered: BTreeSet<Site>,
    /// The console's group id worked out of a folded dispatch, once a read
    /// of the group's id asks.
    pub(super) folded: Option<super::fold::Folded>,
    /// The open query of each walk with a body, by the walk's ordinal,
    /// once its trace is made.
    pub(super) queries: FastMap<u32, super::query::OpenQuery>,
    /// Where the title's view of each structure the queries trace lies, by
    /// its structure register's place from the first: its table's root
    /// parameter and the dword its descriptor starts at.
    pub(super) structures: BTreeMap<u32, (u32, u32)>,
    /// The marks of the branches a stripped form left out, and what the
    /// lowering made of them.
    pub(super) marks: Marks,
}

/// The values a program of `stage` reads as lane masks its host wave's
/// ballot gives: those a vertex or pixel program's counts, first lanes,
/// counts below and equalities read, or a mesh program's test of whether a
/// value is alike in the wave; and the arguments of every join among them.
fn host_mask_reads(stage: Stage, ir: &Program, lanes: &LaneForm, defs: &[Def]) -> FastSet<Value> {
    let mut read = FastSet::default();
    for op in ir.blocks.iter().flat_map(|block| &block.ops) {
        let host = host_wave_read(stage, op.machine.name()) && reads_mask_number(op, lanes);
        if host || (stage == Stage::Ms && uniform_test(ir, defs, op)) {
            read.extend(op.reads.iter().map(|&(_, value)| value));
        }
    }
    let mut grown = true;
    while grown {
        grown = false;
        for phi in ir.blocks.iter().flat_map(|block| &block.phis) {
            if read.contains(&phi.value) {
                for &argument in &phi.arguments {
                    grown |= read.insert(argument);
                }
            }
        }
    }
    read
}

/// The instructions inside the primitive-ordered sections of `ir` where
/// `native` is a pixel program; none for any other stage.
fn ordered_of(native: &native::Program, ir: &Program) -> BTreeSet<Site> {
    if native.stage == Stage::Ps {
        super::ordered::ordered_section(ir)
    } else {
        BTreeSet::new()
    }
}

impl<'a> Attempt<'a> {
    /// A fresh attempt at the program `input` names, with the joins in
    /// `missing` missing from the start, its host lanes the console's where
    /// `held` says a lane needs its own bit of a mask held as a number.
    ///
    /// # Errors
    ///
    /// Refuses a program of a stage the lowering does not take, and one
    /// whose halves' shared dwords pass what the host gives a group, with
    /// the blocks the form decision found needing every lane.
    #[expect(
        clippy::too_many_lines,
        reason = "the attempt's state, a field a line, is all set here"
    )]
    pub(super) fn new(
        input: &LowerInput<'a>,
        missing: &'a BTreeMap<Value, &'static str>,
        held: bool,
    ) -> Result<Self, (Refusal, BTreeSet<usize>)> {
        let native = input.native;
        let refused = |reason| (Refusal { offset: 0, reason }, BTreeSet::new());
        let shape = shape(native, input).map_err(refused)?;
        let mesh = shape.mesh();
        let mut out = builder(shape, input)
            .per_lane_heaps(heaps_per_lane(input))
            .plain_branches(input.host.takes(&input.switches, AmdForms::PLAIN_BRANCHES));
        let ir = &input.prepared.program;
        let defs = ir.defs();
        let host_mask_reads = host_mask_reads(native.stage, ir, &input.prepared.lanes, &defs);
        let kills = kills_of(input, &defs);
        let group = match &native.io {
            StageIo::Compute(dispatch) => Some(dispatch.threads),
            _ => mesh.map(|outputs| outputs.threads),
        };
        let laid = Laid::out(&mut out, input, (held, group), &defs)?;
        let signatures = input.signatures;
        let [left_inputs, left_outputs, left_primitives] = left_masks(native.stage, input);
        let (inputs, input_halves) = declared(&signatures.inputs, left_inputs);
        let (outputs, output_halves) = declared(&signatures.outputs, left_outputs);
        let (primitives, primitive_halves) = declared(&signatures.primitives, left_primitives);
        (out.inputs, out.outputs, out.primitives) = (inputs, outputs, primitives);
        let left_rows = [
            rows_left(&signatures.outputs, left_outputs),
            rows_left(&signatures.primitives, left_primitives),
        ];
        Ok(Self {
            native,
            ir,
            lanes: &input.prepared.lanes,
            trace: &input.prepared.trace,
            io: &input.prepared.io,
            switches: input.switches,
            host: input.host,
            program: input.program,
            missing,
            kind: out.kind(),
            current: out.entry,
            site: Site { block: 0, op: 0 },
            descriptors: descriptor_places(&input.prepared.trace),
            out,
            spilled: user_table::has_table(native),
            console_lanes: laid.console_lanes,
            defs,
            values: vec![None; ir.values as usize + 1],
            spare: Value(ir.values),
            index_joins: Vec::new(),
            enable: None,
            input_modes: vec![None; input_halves.len()],
            mesh,
            request: None,
            asked: None,
            early_stores: EarlyStores::default(),
            stale: FastSet::default(),
            exchanges: laid.exchanges,
            mesh_pairs: laid.mesh_pairs,
            mesh_numbers: None,
            input_halves,
            output_halves,
            primitive_halves,
            left_rows,
            half_rows: half_rows(&native.io, input.signatures),
            per_vertex: per_vertex_rows(&input.prepared.io),
            coherent: Vec::new(),
            choices: Vec::new(),
            folded: None,
            queries: FastMap::default(),
            structures: BTreeMap::new(),
            ordered: ordered_of(native, ir),
            held: false,
            modes: input.modes,
            wave: laid.wave,
            halves: laid.halves,
            bases: laid.bases,
            own_alike: FastSet::default(),
            stepped_bodies: super::query::stepped_bodies(input),
            needs: laid.needs,
            order: laid.order,
            regions: OnceCell::new(),
            read_later: OnceCell::new(),
            joins_read: OnceCell::new(),
            zero_signs: OnceCell::new(),
            quantized: OnceCell::new(),
            group_alike: OnceCell::new(),
            section_reads: FastMap::default(),
            minima: FastMap::default(),
            blocks: vec![None; ir.blocks.len()],
            tails: vec![None; ir.blocks.len()],
            place: vec![usize::MAX; ir.blocks.len()],
            booleans: Booleans::default(),
            lane_bits: FastMap::default(),
            kills,
            lane_failures: FastMap::default(),
            unchosen: FastMap::default(),
            nests: Vec::new(),
            mask_joins: Vec::new(),
            data_joins: Vec::new(),
            read_joins: FastSet::default(),
            user_data: BTreeMap::new(),
            counters: BTreeMap::new(),
            edges: FastMap::default(),
            abort: None,
            latch_next: FastMap::default(),
            code_table: None,
            heap_handles: FastMap::default(),
            early: Early::default(),
            listed: ListedReads::default(),
            records: Records::default(),
            images: Images::default(),
            ballots: FastMap::default(),
            some_lane_refusals: FastMap::default(),
            host_ballots: FastMap::default(),
            host_mask_reads,
            balloting: FastSet::default(),
            sampler_slots: Vec::new(),
            marks: Marks::new(laid.answers),
        })
    }

    /// Lowers the program and finishes it, with the blocks where code
    /// needed every lane of a console wave and did not have them. Where the
    /// host reads tables through lists, a table's user word whose read no
    /// value uses, as a pointer moved before loads read through lists, is
    /// left out, so the host makes no table the program never reads the
    /// plain way.
    ///
    /// # Errors
    ///
    /// As [`Attempt::walk`].
    pub(super) fn run(mut self) -> (Result<LowerOutput, Failure>, BTreeSet<usize>) {
        self.coherent = self.coherent_entries();
        if let Err(failure) = self.walk() {
            let retry = matches!(failure, Failure::Refused(_))
                && self.held
                && !self.console_lanes
                && self.native.stage == Stage::Cs;
            let failure = if retry {
                Failure::ConsoleLanes
            } else {
                failure
            };
            return (Err(self.plainer(failure)), self.needs);
        }
        if let Err(failure) = self.settle_marks() {
            return (Err(self.plainer(failure)), self.needs);
        }
        if self.native.stage == Stage::Ps
            && let Some(reason) = super::pixel::mixed_rows(&self.out.inputs)
        {
            return (Err(refused(0, reason)), self.needs);
        }
        if self.modes.lane_pairs
            && let Err(reason) = self.out.pair_lanes(self.meeting_mode())
        {
            return (Err(self.plainer(refused(0, reason))), self.needs);
        }
        let structures = self
            .structures
            .iter()
            .map(|(&view, &(slot, dword))| StructureView {
                register: FIRST_STRUCTURE + view,
                slot,
                dword,
            })
            .collect();
        if self.host.table_lists {
            let live = self.out.live_user_words();
            self.user_data
                .retain(|index, word| word.kind != WordKind::Table || live.contains(index));
        }
        let both: BTreeSet<(u8, u32)> = self
            .listed
            .given
            .iter()
            .filter(|entry| self.listed.viewed.contains(entry))
            .copied()
            .collect();
        if !both.is_empty() {
            return (Err(Failure::Listed(both)), self.needs);
        }
        let mesh = self.mesh_made();
        let output = LowerOutput {
            user_data: self.user_data.into_values().collect(),
            samplers: self.sampler_slots.iter().map(|&(words, _)| words).collect(),
            structures,
            listed: self.listed.given,
            list_reads: self.listed.words.into_iter().collect(),
            record_reads: self
                .records
                .read
                .difference(&self.records.viewed)
                .copied()
                .collect(),
            image_reads: self
                .images
                .read
                .difference(&self.records.viewed)
                .copied()
                .collect(),
            finished: self.out.finish(self.switches.optimisation.passes()),
            mesh,
        };
        (Ok(output), self.needs)
    }

    /// `failure`, or where it refuses a mesh program lowered with the counts
    /// its request asks for or with outputs stored where made, the failure
    /// asking for it to be lowered again without the counts, or where it
    /// sets none so without the stores.
    fn plainer(&self, failure: Failure) -> Failure {
        let counts = matches!(self.request, Some(Ok(_)));
        if (counts || self.early_stores.any()) && matches!(failure, Failure::Refused(_)) {
            Failure::MeshForms { counts }
        } else {
            failure
        }
    }

    /// What the lowering made of a mesh program's counts and outputs: how it
    /// sets its counts and the channels it stores where made; nothing for a
    /// program of another stage.
    fn mesh_made(&self) -> MeshMade {
        if self.mesh.is_none() {
            return MeshMade::default();
        }
        let counts = match &self.request {
            None => CountsSet::Maxima(SWITCHED_OFF),
            Some(Err(why)) => CountsSet::Maxima(why),
            Some(Ok(request)) if request.block.is_some() => CountsSet::Asked,
            Some(Ok(_)) => CountsSet::Fixed,
        };
        MeshMade {
            counts: Some(counts),
            stored_early: self.early_stores.counted,
        }
    }

    /// Lowers every block: a block for each reachable block, the counters
    /// of the loops, the input registers in the entry block, a quad-mask
    /// form's discard of the pixels its quad mask leaves out, where their
    /// switches are on a mesh program's request's counts found and the
    /// outputs it stores where made, its prologue, every block in reverse
    /// postorder, then the joins; at a dispatch counted in threads the
    /// entry block leaves the program for a thread past the count, and at a
    /// folded dispatch for a group past the groups asked for.
    ///
    /// # Errors
    ///
    /// Returns the refusal of an effect or branch that needs what the
    /// program cannot have, or a join found missing late.
    pub(super) fn walk(&mut self) -> Result<(), Failure> {
        let (order, place) = reverse_postorder(self.ir);
        self.place = place;
        self.find_marks();
        for &block in &order {
            self.blocks[block] = Some(self.out.module.block());
        }
        self.loop_headers(&order);
        self.inputs();
        if self.native.stage == Stage::Ps && self.switches.quad_mask.is_some() {
            self.keep_quad_mask().map_err(|reason| refused(0, reason))?;
        }
        if self.mesh.is_some() {
            if self.switches.mesh_counts {
                self.request = Some(self.request());
            }
            if self.switches.early_stores {
                self.early_stores = self.early_stores();
            }
        }
        let prologue = self.mesh.map(|outputs| {
            let start = self.out.module.block();
            self.current = start;
            self.mesh_prologue(outputs);
            (start, self.current)
        });
        for &block in &order {
            self.block(block)?;
        }
        self.fill_index_joins()?;
        self.fill_joins()?;
        let entry = self.out.entry;
        let body = order.first().and_then(|&first| self.blocks[first]);
        let (start, end) = match prologue {
            Some((start, end)) => (Some(start), Some(end)),
            None => (None, None),
        };
        let first = start.or(body);
        let runs = match (self.counted_runs(), self.fold_runs()) {
            (Some(counted), Some(folded)) => {
                Some(self.out.module.binary(entry, Binary::And, counted, folded))
            }
            (counted, folded) => counted.or(folded),
        };
        match (runs, first) {
            (Some(runs), Some(first)) => {
                let leave = self.out.module.block();
                self.out.module.ret(leave);
                self.out.module.branch(entry, runs, first, leave);
            }
            _ => self.out.module.jump(entry, first.unwrap_or(entry)),
        }
        match (end, body) {
            (Some(end), Some(first)) => self.out.module.jump(end, first),
            (Some(end), None) => self.out.module.ret(end),
            (None, None) => self.out.module.ret(entry),
            (None, Some(_)) => {}
        }
        Ok(())
    }

    /// The block made for the reachable IR block `block`.
    pub(super) fn made(&self, block: usize) -> Block {
        self.blocks[block].unwrap_or(self.out.entry)
    }

    /// Whether `block` is reached from the entry.
    pub(super) fn reached(&self, block: usize) -> bool {
        self.place
            .get(block)
            .is_some_and(|&place| place != usize::MAX)
    }

    /// Lowers the reachable `block`: its joins, in the first block the
    /// stores of the outputs the program enters with, its instructions each
    /// followed by the stores of the outputs it makes, where they are set
    /// there the counts the request asks for, then its exit; a whole-wave
    /// section's instructions between its start and its end by what the
    /// values leaving it turned out to be.
    fn block(&mut self, block: usize) -> Result<(), Failure> {
        self.current = self.made(block);
        self.phis(block);
        if self.planned_meeting(block, true) {
            self.meet();
        }
        if block == 0 {
            self.stores_on_entry()
                .map_err(|_| Failure::MeshForms { counts: false })?;
        }
        let ir = self.ir;
        let ops = &ir.blocks[block].ops;
        let mut place = 0;
        while let Some(op) = ops.get(place) {
            self.site = Site { block, op: place };
            self.instruction(op)?;
            self.leave_at_kills(op);
            self.stores_after(self.site)
                .map_err(|_| Failure::MeshForms { counts: false })?;
            match self.section_end(block, place) {
                Some(end) => {
                    let taken = self
                        .section(block, place, end)
                        .map_err(|reason| refused(op.machine.offset, reason))?;
                    place = if taken { end } else { place + 1 };
                }
                None => place += 1,
            }
        }
        self.close_span();
        self.counts_at_end(block)
            .map_err(|_| Failure::MeshForms { counts: true })?;
        self.numbers_at_end(block);
        if self.planned_meeting(block, false) {
            self.meet();
        }
        self.exit(block)?;
        self.tails[block] = Some(self.current);
        Ok(())
    }

    /// Makes `block`'s joins: an EXEC join is missing, one declared
    /// missing too, an SCC join a bit phi and any other a dword phi, each
    /// filled at the end; a dword join the console wave takes as a whole
    /// ([`Attempt::wave_join`]) the value of the lane that came the
    /// wave's way, read after the phis.
    fn phis(&mut self, block: usize) {
        let ir = self.ir;
        let mut whole = Vec::new();
        for (index, phi) in ir.blocks[block].phis.iter().enumerate() {
            let exec = [EXEC, EXEC + 1].map(|code| Register::scalar(u16::from(code)));
            let form = if exec.contains(&phi.register) {
                Form::Missing(LANE_MASK)
            } else if let Some(&reason) = self.missing.get(&phi.value) {
                Form::Missing(reason)
            } else {
                let bit = phi.register == Register::SCC;
                let ty = if bit {
                    self.out.types.bit
                } else {
                    self.out.types.int
                };
                let made = self.out.module.phi(self.current, ty);
                if !bit && self.wave_join(block, index) {
                    whole.push((phi.value, made, self.data_joins.len()));
                }
                self.data_joins.push(DataJoin {
                    block,
                    index,
                    phi: made,
                    bit,
                    places: None,
                });
                if bit {
                    Form::Bit(made)
                } else {
                    Form::Number(made)
                }
            };
            self.set(phi.value, form);
        }
        for (value, made, at) in whole {
            let (places, joined) = self.wave_way(made);
            self.data_joins[at].places = Some(places);
            self.set(value, Form::Number(joined));
        }
    }

    /// Lowers the instruction `op`, the halves meeting first where the
    /// order of an LDS access needs it, and where each console wave's
    /// halves meet on their own the numbers of the masks it reads made
    /// first; a load behind a mark in the run of loads a wave with no lane
    /// left skips, and any other instruction ending that run. When it fails, an effect or a node test refuses the program
    /// at its offset; otherwise every value it writes is missing for the
    /// reason, which is also why a lane's bit of it is.
    fn instruction(&mut self, op: &'a Op) -> Result<(), Failure> {
        let live = self
            .skipped_load(op)
            .map_err(|reason| refused(op.machine.offset, reason))?;
        let quiet = live.is_some()
            && op.machine.encoding != Encoding::Ds
            && !reads_mask_number(op, self.lanes);
        if !quiet {
            self.close_span();
        }
        self.split_meeting(op);
        self.wave_fence();
        self.numbers_first(op);
        let dispatched = match live {
            Some(live) => self.spanned(op, live, |attempt| attempt.dispatch(op)),
            None => self.dispatch(op),
        };
        let Err(reason) = dispatched else {
            return Ok(());
        };
        if has_effect(op) || op.machine.name().starts_with("image_bvh") {
            return Err(refused(op.machine.offset, reason));
        }
        for &(_, value) in &op.writes {
            self.set(value, Form::Missing(reason));
            self.lane_failures.insert(value, reason);
        }
        Ok(())
    }

    /// Lowers `op` by its encoding: the scalar ALU; program control, which
    /// emits nothing as branches are the blocks' exits; the vector ALU;
    /// buffer memory; flat memory other than global, refused; anything
    /// else refused by its name.
    fn dispatch(&mut self, op: &'a Op) -> Result<(), &'static str> {
        if let Some(query) = QueryOp::of(op) {
            return self.query_step(op, query);
        }
        match op.machine.encoding {
            Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk => self.scalar(op),
            Encoding::Sopp if op.machine.name() == "s_barrier" => {
                self.barrier(op.machine.offset);
                Ok(())
            }
            Encoding::Sopp => Ok(()),
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 | Encoding::Vop3p | Encoding::Vopc => {
                self.vector(op)
            }
            Encoding::Mubuf | Encoding::Mtbuf => self.buffer(op),
            Encoding::Smem => self.smem(op),
            Encoding::Mimg => self.image(op),
            Encoding::Ds => self.lds(op),
            Encoding::Exp => self.export(),
            Encoding::Vintrp => self.interpolate(op),
            Encoding::Flat | Encoding::Scratch => Err(FLAT),
            Encoding::Global => self.global(op),
        }
    }

    /// Records `form` for `value`.
    pub(super) fn set(&mut self, value: Value, form: Form) {
        if let Some(slot) = self.values.get_mut(value.0 as usize) {
            *slot = Some(form);
        }
    }

    /// The form of `value`, made now if it is an input made on first
    /// read; a join read is recorded as read.
    pub(super) fn form(&mut self, value: Value) -> Option<Form> {
        if matches!(self.defs.get(value.0 as usize), Some(Def::Phi { .. })) {
            self.read_joins.insert(value);
        }
        self.lookup(value)
    }

    /// The form of `value`, made now if it is an input made on first
    /// read.
    pub(super) fn lookup(&mut self, value: Value) -> Option<Form> {
        if let Some(form) = self.values.get(value.0 as usize).copied().flatten() {
            return Some(form);
        }
        let made = match self.parameter(value) {
            Some(made) => made,
            None => self.barycentric_of(value)?,
        };
        self.set(value, made);
        Some(made)
    }

    /// The dword `value` holds, a bit widened.
    ///
    /// # Errors
    ///
    /// Returns why the value is missing.
    pub(super) fn number(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        match self.form(value) {
            Some(Form::Number(number)) => Ok(number),
            Some(Form::Bit(bit)) => Ok(self.widen(bit)),
            Some(Form::Missing(reason)) => Err(reason),
            None => Err(UNDEFINED),
        }
    }

    /// The bit `bit` as a dword, 0 or 1.
    pub(super) fn widen(&mut self, bit: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        self.out
            .module
            .cast(self.current, dxil::Cast::ZExt, bit, int)
    }

    /// The dword constant `value`.
    pub(super) fn int(&mut self, value: u32) -> dxil::Value {
        self.out.module.i32(value)
    }

    /// `a op b` in the current block.
    pub(super) fn binary(&mut self, op: Binary, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        self.out.module.binary(self.current, op, a, b)
    }

    /// Whether `a` and `b` meet `predicate`, in the current block.
    pub(super) fn compare(
        &mut self,
        predicate: Predicate,
        a: dxil::Value,
        b: dxil::Value,
    ) -> dxil::Value {
        self.out.module.compare(self.current, predicate, a, b)
    }

    /// `if_true` where `condition` holds, else `if_false`, in the current
    /// block.
    pub(super) fn select(
        &mut self,
        condition: dxil::Value,
        if_true: dxil::Value,
        if_false: dxil::Value,
    ) -> dxil::Value {
        self.out
            .module
            .select(self.current, condition, if_true, if_false)
    }

    /// The integer operation `operation` of the dword `a`, in the current
    /// block.
    pub(super) fn unary(&mut self, operation: Operation, a: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let function = self.out.module.operation(operation, int, int, &[int]);
        self.out
            .module
            .call_operation(self.current, function, operation, &[a])
    }

    /// The integer operation `operation` of the dwords `a` and `b`, in the
    /// current block.
    pub(super) fn integer_binary(
        &mut self,
        operation: Operation,
        a: dxil::Value,
        b: dxil::Value,
    ) -> dxil::Value {
        let int = self.out.types.int;
        let function = self.out.module.operation(operation, int, int, &[int, int]);
        self.out
            .module
            .call_operation(self.current, function, operation, &[a, b])
    }
}

impl Attempt<'_> {
    /// The coherent entries: every table entry a `glc` dword buffer load
    /// reads a view for writing through, its descriptor loaded at a
    /// constant address. Other groups write what such a program waits
    /// for, and a host load in a loop that only waits would otherwise be
    /// made once.
    fn coherent_entries(&self) -> Vec<(Base, u32)> {
        let mut entries = Vec::new();
        for descriptor in &self.trace.descriptors {
            let op = self.ir.op(descriptor.site);
            let glc = op.fields.memory.is_some_and(|memory| memory.flags.glc);
            if descriptor.role != Role::Resource
                || !glc
                || !op.machine.name().starts_with("buffer_load_dword")
            {
                continue;
            }
            let Source::Loaded { load, first } = descriptor.source else {
                continue;
            };
            let writable = self
                .used(&descriptor.source)
                .is_some_and(|binding| binding.kind == ResourceKind::Uav);
            if let Some(entry) = self.entry_of(load, first).filter(|_| writable)
                && !entries.contains(&entry)
            {
                entries.push(entry);
            }
        }
        entries
    }
}

/// The memory writes of the console's code, by the start of their names.
const MEMORY_WRITES: [&str; 7] = [
    "buffer_store",
    "buffer_atomic",
    "tbuffer_store",
    "image_store",
    "image_atomic",
    "global_store",
    "global_atomic",
];

/// The memory reads of the console's code, by the start of their names.
const MEMORY_READS: [&str; 4] = ["buffer_load", "tbuffer_load", "image_load", "global_load"];

/// How the program `input` gives is written for an AMD card: whether a
/// pixel program's heap index is the wave's first lane's, not in lane
/// pairs, whether a compute program writing memory, meeting at a barrier
/// and reading memory takes every view for writing globally coherent,
/// whether blocks that only jump on are left out, and whether such a
/// coherent program under the compatibility layer stores through every
/// view for writing once; none on any other card.
fn amd_heaps(input: &LowerInput<'_>) -> (bool, bool, bool, bool) {
    let stage = input.native.stage;
    let first_lane = stage == Stage::Ps
        && !input.modes.lane_pairs
        && input.host.takes(&input.switches, AmdForms::HEAP_FIRST_LANE);
    let coherent = stage == Stage::Cs
        && input.host.takes(&input.switches, AmdForms::COHERENT_VIEWS)
        && meets_over_memory(&input.prepared.program);
    let edges = input.host.takes(&input.switches, AmdForms::JOIN_EDGES);
    let written = coherent
        && input.host.layered
        && input.host.takes(&input.switches, AmdForms::WRITTEN_VIEWS);
    (first_lane, coherent, edges, written)
}

/// The builder of the program `input` names, of `shape`: its view heap's
/// null slot, the AMD card's heap forms and the compatibility layer's forms
/// it takes.
fn builder(shape: Shape, input: &LowerInput<'_>) -> Builder {
    Builder::new(shape, input.host.null_slot)
        .with_heaps(amd_heaps(input))
        .with_layer(layer_forms(input))
}

/// The compatibility layer's forms the program `input` names is given:
/// under the layer, those its switches keep; none on Windows.
fn layer_forms(input: &LowerInput<'_>) -> LayerForms {
    if input.host.takes_layer(&input.switches, LayerForms::NONE) {
        input.switches.layer
    } else {
        LayerForms::NONE
    }
}

/// Whether every heap index but a constant is marked as differing between
/// lanes: in the programs `RAVANA_AMD_PER_LANE_HEAPS` names, on an AMD card
/// of RDNA 2, whose driver needs it there.
fn heaps_per_lane(input: &LowerInput<'_>) -> bool {
    input.host.amd && input.host.rdna == 2 && input.switches.per_lane_heaps.holds(input.program)
}

/// Whether `ir` writes memory, meets its group at a barrier and reads
/// memory: a group whose waves run on two compute units may read after
/// the barrier what another wave wrote before it.
fn meets_over_memory(ir: &Program) -> bool {
    let names = || {
        ir.blocks
            .iter()
            .flat_map(|block| &block.ops)
            .map(|op| op.machine.name())
    };
    let any =
        |starts: &[&str]| names().any(|name| starts.iter().any(|start| name.starts_with(start)));
    any(&MEMORY_WRITES) && names().any(|name| name == "s_barrier") && any(&MEMORY_READS)
}

/// The place of each descriptor `trace` gives, by the instruction reading
/// it and how.
fn descriptor_places(trace: &Trace) -> FastMap<(Site, Role), usize> {
    trace
        .descriptors
        .iter()
        .enumerate()
        .map(|(place, descriptor)| ((descriptor.site, descriptor.role), place))
        .collect()
}

/// How an attempt lays out a program's lanes and the memory its group
/// shares.
struct Laid {
    /// Whether the program reads other lanes as the console lays them out,
    /// so its host lanes are the console's.
    console_lanes: bool,
    /// The first shared dword of each lane read exchanged by flat ids, by
    /// site.
    exchanges: FastMap<Site, u32>,
    /// Where a mesh program's halves meet on their own to exchange its
    /// sections' values.
    mesh_pairs: Option<Pairs>,
    /// What the order of its LDS accesses allows.
    order: LdsOrder,
    /// The lanes of the console wave its lanes are lowered for.
    wave: u32,
    /// How its console waves of 64 run as two host waves of 32, if they do.
    halves: Option<Halves>,
    /// Where its host waves claim the bases of their console thread
    /// numbers outside halves, if they do.
    bases: Option<WaveBases>,
    /// The blocks the form decision found needing every lane.
    needs: BTreeSet<usize>,
    /// The first of the shared dwords the group answers through at the
    /// marks of a stripped form, one a host wave.
    answers: Option<u32>,
}

impl Laid {
    /// How the attempt `input` describes lays out its program's lanes and
    /// shared memory in `out`: the title's LDS first, then the dwords of
    /// lane reads exchanged by flat ids, then those a mesh program's halves
    /// meet in, then those of the halves, then those of the marks' answers,
    /// then the counter a program in waves of 32 lanes with its console's
    /// lanes claims console thread numbers from; `held` says a lane
    /// needs its own bit of a mask held as a number, `group` is the
    /// program's thread group, `defs` what defines each value. A compute
    /// program whose only reads of other lanes are first-lane reads keeps
    /// its host lanes where its console waves cannot run as two host waves;
    /// with alike first-lane reads, a first-lane read of a value alike in
    /// every lane does not count as reading other lanes.
    ///
    /// # Errors
    ///
    /// Refuses a program whose halves' shared dwords pass what the host
    /// gives a group, with the blocks the form decision found needing
    /// every lane.
    fn out(
        out: &mut Builder,
        input: &LowerInput<'_>,
        (held, group): (bool, Option<[u32; 3]>),
        defs: &[Def],
    ) -> Result<Self, (Refusal, BTreeSet<usize>)> {
        let native = input.native;
        let prepared = input.prepared;
        let (ir, lanes) = (&prepared.program, &prepared.lanes);
        let alike = alike_reads(prepared, input.switches.firstlane_alike);
        let console_lanes = native.stage == Stage::Cs && (held || reads_console(prepared, &alike));
        let lone = console_lanes && !held && ir.wave64 && !reads_wide_lanes(prepared);
        let title_lds = lds_reach(native, input.switches);
        if title_lds >= 4 {
            let own = input
                .modes
                .own_barriers
                .filter(|_| input.modes.local)
                .unwrap_or(u32::MAX);
            out.reserve_shared((title_lds / 4).min(own));
        }
        let unlabelled = group.filter(|_| !console_lanes || lone);
        let mut exchanges = reserve_exchanges(out, (ir, lanes, defs), unlabelled);
        let meshed = group.filter(|_| native.stage == Stage::Ms);
        let mesh_pairs = reserve_mesh_pairs(out, ir, meshed);
        let threads = group.map_or(1, |threads| {
            threads.iter().map(|&count| count.max(1)).product::<u32>()
        });
        let order = lds_order_kept(ir, lanes, input.modes, input.switches);
        let mut needs = BTreeSet::new();
        let mut laid = waves(
            out,
            input,
            (console_lanes, held),
            (threads, &order, &alike),
            &mut needs,
        );
        let answers = reserve_answers(out, ir, threads);
        let fallen = lone && matches!(laid, Ok((_, None)));
        if fallen {
            needs.clear();
            out.wave_size = None;
            laid = waves(
                out,
                input,
                (false, held),
                (threads, &order, &alike),
                &mut needs,
            );
        } else if console_lanes {
            exchanges.clear();
        }
        let console_lanes = console_lanes && !fallen;
        let bases = match (&laid, &answers) {
            (Ok((CONSOLE_WAVE, None)), Ok(_)) if console_lanes && input.switches.wave_bases => {
                reserve_bases(out, threads)
            }
            _ => None,
        };
        match (laid, answers) {
            (Ok((wave, halves)), Ok(answers)) => Ok(Self {
                console_lanes,
                exchanges,
                mesh_pairs,
                order: wave_fenced(order, input, halves.as_ref()),
                wave,
                halves,
                bases,
                needs,
                answers,
            }),
            (Err(reason), _) | (_, Err(reason)) => Err((Refusal { offset: 0, reason }, needs)),
        }
    }
}

/// Whether the program `prepared` readies, of compute, reads other lanes
/// as the console lays them out, so its host lanes must be the console's:
/// in waves of 64 lanes, by a lane count, read or write, a swizzle, a
/// permute, a permlane, a DPP read, a mask read as a number, a branch
/// taken by whole waves, or a first-lane read no waterfall loop serves; in
/// waves of 32, by any of those, a first-lane read included. A first-lane
/// read at a site of `alike` reads a value alike in every lane, which
/// needs no lane of another.
fn reads_console(prepared: &Prepared, alike: &FastSet<Site>) -> bool {
    let (ir, lanes) = (&prepared.program, &prepared.lanes);
    if ir.wave64 {
        return reads_wide_lanes(prepared) || reads_first_lanes(prepared, alike);
    }
    !lanes.wide.is_empty()
        || !lanes.host.is_empty()
        || sites(ir).any(|(site, op)| {
            (reads_lanes(op) && !served(prepared, op, site, alike)) || reads_mask_number(op, lanes)
        })
}

/// Each instruction of `ir` with its site, in block and instruction order.
fn sites(ir: &Program) -> impl Iterator<Item = (Site, &Op)> {
    ir.blocks.iter().enumerate().flat_map(|(block, body)| {
        body.ops
            .iter()
            .enumerate()
            .map(move |(op, instruction)| (Site { block, op }, instruction))
    })
}

/// The sites of the first-lane reads of the program `prepared` readies
/// whose source is alike in every lane of the console wave present, where
/// `taken`; none otherwise.
fn alike_reads(prepared: &Prepared, taken: bool) -> FastSet<Site> {
    let ir = &prepared.program;
    let reads: Vec<Site> = sites(ir)
        .filter(|(_, op)| op.machine.name() == "v_readfirstlane_b32")
        .map(|(site, _)| site)
        .collect();
    if !taken || reads.is_empty() {
        return FastSet::default();
    }
    let defs = ir.defs();
    let (_, place) = reverse_postorder(ir);
    let alike = Alike {
        ir,
        lanes: &prepared.lanes,
        io: &prepared.io,
        defs: &defs,
        place: &place,
    };
    reads
        .into_iter()
        .filter(|&site| alike.source(ir.op(site), site.block))
        .collect()
}

/// Whether the program `prepared` readies, in waves of 64 lanes, reads
/// other lanes as the console lays them out other than by first-lane
/// reads: by a lane count, read or write, a swizzle, a permute, a
/// permlane, a DPP read, a mask read as a number or a branch taken by
/// whole waves.
fn reads_wide_lanes(prepared: &Prepared) -> bool {
    let (ir, lanes) = (&prepared.program, &prepared.lanes);
    !lanes.wide.is_empty()
        || !lanes.host.is_empty()
        || ir
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .any(|op| reads_console_lanes(op) || reads_mask_number(op, lanes))
}

/// Whether `op`, at `site`, writes a value a waterfall loop's first-lane
/// read makes, or is a first-lane read of descriptor words every lane keeps
/// alike, or one at a site of `alike`, of a value alike in every lane.
fn served(prepared: &Prepared, op: &Op, site: Site, alike: &FastSet<Site>) -> bool {
    alike.contains(&site)
        || op.writes.iter().any(|(_, written)| {
            prepared.trace.waterfall.reads.contains(written)
                || prepared.trace.kept_reads.binary_search(written).is_ok()
        })
}

/// Whether the program `prepared` readies reads a value's first lane where
/// no waterfall loop serves the read, other than at a site of `alike`,
/// whose value is alike in every lane.
fn reads_first_lanes(prepared: &Prepared, alike: &FastSet<Site>) -> bool {
    sites(&prepared.program).any(|(site, op)| {
        op.machine.name() == "v_readfirstlane_b32" && !served(prepared, op, site, alike)
    })
}

/// The console wave a program's lanes are lowered for, and how its
/// console waves of 64 lanes run as two host waves, their shared dwords
/// reserved in `out` and the wave size it needs asked of `out`: a compute
/// program in waves of 64 lanes on a host whose waves have 32, reading
/// other lanes or a group of one console wave sharing LDS, takes the form
/// decision, the blocks it found needing every lane going to `needs`; the
/// wave a program lowered with its console's lanes, or such a group, runs
/// in is asked for. The first pair says whether the program reads other
/// lanes and whether a lane needs its own bit of a mask held as a number;
/// the second gives the threads of its group, the order of its LDS
/// accesses and the first-lane reads of values alike in every lane.
///
/// # Errors
///
/// Refuses a program whose halves' shared dwords pass what the host gives
/// a group.
fn waves(
    out: &mut Builder,
    input: &LowerInput<'_>,
    (console_lanes, held): (bool, bool),
    (threads, order, alike): (u32, &LdsOrder, &FastSet<Site>),
    needs: &mut BTreeSet<usize>,
) -> Result<(u32, Option<Halves>), &'static str> {
    let native = input.native;
    let (ir, lanes) = (&input.prepared.program, &input.prepared.lanes);
    let mut ops = ir.blocks.iter().flat_map(|block| &block.ops);
    let compute = native.stage == Stage::Cs;
    let shares = lds_reach(native, input.switches) >= 4 && ops.clone().any(orders);
    let one_wave = compute && ir.wave64 && threads <= WIDE && shares;
    let mut wave = if ir.wave64 { WIDE } else { CONSOLE_WAVE };
    let mut halves = None;
    if compute && ir.wave64 && input.host.widest_wave == HALF && (console_lanes || one_wave) {
        let weighed = Weighed {
            ir,
            lanes,
            group: threads,
            crosses: held
                || !lanes.wide.is_empty()
                || !lanes.host.is_empty()
                || ops.any(|op| crosses_halves(op) || reads_mask_number(op, lanes)),
            first_lanes: reads_first_lanes(input.prepared, alike),
            shares,
            unordered: &order.unordered,
            pairs: input.modes.pairs,
            lane_loops: input.switches.lane_loops,
            own_barriers: input.modes.local && input.modes.own_barriers.is_some(),
            last_resort: input.modes.last_resort,
            bounded: input.modes.bounded,
            counters: takes_turns(ir, &input.switches),
        };
        halves = decide(out, &weighed, needs)?;
        if halves.is_some() {
            wave = HALF;
        }
    }
    if console_lanes || one_wave {
        out.wave_size = Some(wave);
    }
    Ok((wave, halves))
}

/// `order` with the LDS accesses a fence of the memory the group shares
/// goes before, as [`wave_ordered`] finds them, where the switch is on and
/// the compute program `input` names shares LDS and runs each console wave
/// as one host wave: in waves of 32 lanes, two lanes a thread, or a group
/// of 32 threads or fewer; none where its halves meet before its LDS
/// accesses instead.
fn wave_fenced(mut order: LdsOrder, input: &LowerInput<'_>, halves: Option<&Halves>) -> LdsOrder {
    let native = input.native;
    let held = halves.is_none_or(|halves| !halves.split);
    if input.switches.lds_wave_fence
        && native.stage == Stage::Cs
        && held
        && lds_reach(native, input.switches) >= 4
    {
        let prepared = input.prepared;
        order.fenced = wave_ordered(&prepared.program, &prepared.lanes.exits);
    }
    order
}

/// The order of the LDS accesses of `ir`, whose lane form is `lanes`, an
/// attempt in `modes` with `switches` keeps: what needs no meeting only
/// where each console wave's halves meet on their own, the atomics of
/// loops only where they take fences; nothing where neither.
fn lds_order_kept(
    ir: &Program,
    lanes: &LaneForm,
    modes: LowerModes,
    switches: LowerSwitches,
) -> LdsOrder {
    if !modes.pairs && !switches.loop_atomics {
        return LdsOrder::default();
    }
    let mut order = lds_order(ir, &lanes.exits);
    if !modes.pairs {
        order.unordered.clear();
        order.unstable.clear();
    }
    if !switches.loop_atomics {
        order.looped.clear();
    }
    order
}

/// The places of the inputs, the per-vertex outputs and the per-primitive
/// outputs of the program of `stage` that the pipeline `input` lowers it
/// for leaves out: a pixel program's inputs, a mesh program's outputs of
/// both kinds, nothing of any other.
fn left_masks(stage: Stage, input: &LowerInput<'_>) -> [u64; 3] {
    let left = input.switches.left_out;
    match stage {
        Stage::Ps => [left.elements, 0, 0],
        Stage::Ms => [0, left.elements, left.primitives],
        _ => [0; 3],
    }
}

/// The PC elements of the console signature `list` but those `left_out`
/// names by place, with whether the console holds each in 16 bits.
fn declared(list: &[ConsoleElement], left_out: u64) -> (Vec<Element>, Vec<bool>) {
    (0..)
        .zip(list)
        .filter(|&(place, _)| !LeftOut::leaves(left_out, place))
        .map(|(_, console)| (console.element.clone(), console.half))
        .unzip()
}

/// The rows of the elements of the console signature `list` that
/// `left_out` names by place, a bit each; rows past the 64th have none.
fn rows_left(list: &[ConsoleElement], left_out: u64) -> u64 {
    (0..)
        .zip(list)
        .filter(|&(place, _)| LeftOut::leaves(left_out, place))
        .filter_map(|(_, console)| {
            let (first, _) = console.element.start?;
            Some(first..first.saturating_add(console.element.rows))
        })
        .flatten()
        .fold(0, |rows, row| rows | 1_u64.checked_shl(row).unwrap_or(0))
}

/// The shape of the program `native` is: its kind and what that kind
/// needs.
///
/// # Errors
///
/// Refuses a stage the lowering does not take and a mesh program whose
/// maxima the host cannot hold.
fn shape(native: &native::Program, input: &LowerInput<'_>) -> Result<Shape, &'static str> {
    match (native.stage, &native.io) {
        (Stage::Cs, StageIo::Compute(dispatch)) => Ok(Shape::Compute {
            threads: dispatch.threads,
        }),
        (Stage::Vs, StageIo::Vertex(_)) => Ok(Shape::Vertex),
        (Stage::Ps, StageIo::Pixel { shader_control, .. }) => Ok(Shape::Pixel {
            early_depth: EarlyDepth::of(
                *shader_control,
                &input.signatures.outputs,
                input.switches.early_depth && input.switches.quad_mask.is_none(),
            )
            .given(),
        }),
        (Stage::Ms, StageIo::Mesh(mesh)) => super::mesh::mesh_outputs(
            mesh,
            input.signatures,
            input.switches.left_out,
            input.switches.mesh_output_strict,
        )
        .map(Shape::Mesh),
        _ => Err(STAGE),
    }
}

/// Whether `op` has an effect, so that the program fails when it does:
/// an export, a global or flat access other than a global load, a store
/// or atomic of any kind, a barrier, a local data share access other than
/// a read, a swizzle or a permute, or a step of a lifted walk's query.
pub(super) fn has_effect(op: &Op) -> bool {
    let name = op.machine.name();
    if QueryOp::of(op).is_some() {
        return true;
    }
    match op.machine.encoding {
        Encoding::Exp => true,
        Encoding::Global | Encoding::Flat | Encoding::Scratch => !name.starts_with("global_load_"),
        Encoding::Ds => {
            !(name.starts_with("ds_read")
                || name.starts_with("ds_swizzle")
                || name.contains("permute"))
        }
        _ => name.contains("store") || name.contains("atomic") || name == "s_barrier",
    }
}
