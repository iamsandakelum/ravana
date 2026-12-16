//! The lift's query steps as DXIL inline ray queries. A walk without a
//! body is one query in the lanes its step's guard lets through: where the
//! ray is valid (no NaN among its least distance, extent, origin and
//! direction, and the least distance not past the extent) a query is made,
//! traced and stepped to its end, every candidate an opaque triangle, and
//! its committed status and distance read; elsewhere a miss. A walk with a
//! body is a loop the program's own control flow makes, each step doing
//! its part in its guard's lanes: the trace at E, the proceed flag at the
//! loop's head, the candidate's registers and fields on the edge into the
//! body, the commit at J where the decision register says so, and the
//! committed hit's outputs and fields on the edge out, an output keeping
//! its value at E where the query missed.
//!
//! A stepped walk's query takes every triangle as opaque and so never
//! has a candidate: its trace at E finds the nearest triangle, which the
//! head shows the body as the candidate; where the body does not commit
//! it, the head traces again from the next float past it to the extent,
//! the instance mask 0 where that start lies past the extent, so the next
//! nearest is shown; where it commits, the walk ends with the query
//! holding it, which the edge out reads as its committed hit, as it reads
//! a miss where the triangles ran out. Candidates so come nearest first,
//! and the first the body commits is the walk's committed hit.
//!
//! A stepped walk that keeps each triangle's own opacity, as the console's
//! does where it culls back faces and forces no opacity, is bounded: at E
//! its query finds the nearest triangle, and a query of its own culling
//! the triangles not opaque finds the nearest opaque one from the float
//! below that triangle's distance, which where the nearest triangle is
//! opaque ends at it; the walk's later traces end at the float past the
//! opaque triangle, so its steps show the body the triangles not opaque
//! nearer than it, nearest first, and a hit at that distance is the opaque
//! triangle, which commits without the body as an opaque candidate does.
//! Past the cap the head traces from the float below that distance, so the
//! walk ends with the opaque triangle, as the walk skipping the triangles
//! not opaque has it. A triangle not opaque at the very distance of the
//! nearest opaque one is taken for it, and on a card whose query from the
//! float past a triangle finds it again, so is one at the float below it,
//! once the walk has shown it up to the cap.
//!
//! A stepped walk without a body that splits its triangles by facing, as
//! the console's walks of the far structure do taking every triangle as
//! not opaque, steps the same way within its one step: each triangle
//! facing the ray lowers the least distance it keeps, and the first
//! facing away commits, ending the walk; at the cap it ends with none
//! committed.
//!
//! A walk that culls neither facing shows two triangles at one distance,
//! such as a wall built as two copies facing apart, the one facing the ray
//! first and then the one facing away, each found by one more opaque query
//! culling the other facing from the float below that distance to the one
//! above it, its hit counted only at the distance itself: where the
//! nearest triangle a trace finds faces away, a query of its own looks
//! there for one facing the ray, and the walk's query is traced there again
//! for it where there is one; after a triangle facing the ray the head
//! looks at its distance for one facing away before it traces onward. Two
//! at one distance facing alike, or on an instance that turns the culling
//! of faces off, cannot be told apart by opaque queries: the card shows one
//! of them and the walk passes the others.
//!
//! Past [`STEP_CAP`] candidates shown the head traces once more from the
//! least distance and the walk ends with that nearest triangle, as an
//! opaque query has it, the lane counted where the program reports its
//! events.
//!
//! The body of a stepped walk sees every lane's next triangle at once,
//! where the console's lanes meet their candidates at different node
//! visits, so a first-lane read there gives the lane's own value and a
//! descriptor loaded there is each lane's own, while the switch for it
//! holds.
//!
//! The head's traces of the walk's query, at the cap, onward, further on
//! and at one distance, are rounds of a loop around one trace whose
//! bounds, flags and mask each round's phase chooses, so a stepped walk
//! holds three traces: E's, the loop's and that of the query looking for a
//! triangle facing the ray, or for a bounded walk, which looks for none,
//! E's two and the loop's; and lanes in different phases trace together.
//!
//! A capped walk takes the candidates the card shows it, traced with its
//! walk's own flags, and counts them in its step word from 0 at E, as the
//! console's walk counts its passes: where the count reaches
//! [`CANDIDATE_CAP`] at the loop's head, the query's walk is ended with
//! what it committed before that candidate's body runs, and the walk
//! leaves to X with it, the lane counted where the program reports its
//! events. A whole query splitting its candidates by facing counts them
//! in its own loop and ends there alike. The loop of a capped walk with a
//! body has no round counter, the cap ending it, and its body, in the
//! 64-bit form, reads each lane's own value where the console reads the
//! first lane's, as every lane holds its own candidate.

use super::LowerInput;
use super::attempt::{Attempt, Form};
use super::options::AmdForms;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::emit::binding::{COPIES_POOL, FIRST_ARRAY, FIRST_STRUCTURE, STEPS_CAPPED};
use crate::front::ir::{Op, Site};
use crate::isa::effects::Register;
use crate::lift::query::{QueryOp, Step};
use crate::lift::{
    CANDIDATE_CAP, Commit, Mask, Meaning, Minimum, OPACITY, SKIP_PROCEDURAL_PRIMITIVES,
    SKIP_TRIANGLES, STEP_CAP, STEP_DONE, STRUCTURE_VIEWS, Walk, back_flags, both_facings,
    bound_flags, bounded, front_flags, group_view, made_flags, query_flags, step_flags, vector,
    view_slot,
};
use crate::native::RootKind;
use crate::trace::Base;

/// Why a query step of a walk the table does not hold is refused.
const UNLISTED: &str = "a query step of a walk not listed";

/// Why a step that reads a register its op does not read is refused.
const UNREAD: &str = "a query step's register not read";

/// Why a structure view not at a fixed place of a table is refused.
const VIEW_PLACE: &str = "a structure view not at a fixed place of a table";

/// Why a walk's step before its trace is refused.
const BEFORE_TRACE: &str = "a ray query used before its trace";

/// The committed status of a triangle hit.
const TRIANGLE_HIT: u32 = 1;

/// D3D12's hit kind of a front face.
const FRONT_FACE: u32 = 0xFE;

/// D3D12's hit kind of a back face.
const BACK_FACE: u32 = 0xFF;

/// An instance array's dword naming no copy of a bottom level's triangles.
const NO_COPY: u32 = u32::MAX;

/// The bytes of an instance's entry in an instance array: its copy's
/// place, then its transform's twelve floats.
const ENTRY_BYTES: u32 = 52;

/// The bytes before an instance array's first entry: its count.
const ARRAY_HEAD: u32 = 4;

/// The bytes of a triangle in a copy: three corners of three floats.
const TRIANGLE_BYTES: u32 = 36;

/// The bits of a float's magnitude.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// The bits of the least normal float, the least distance a stepped
/// walk's next query starts at past a candidate at 0, as a smaller one may
/// be taken as 0.
const LEAST_NORMAL: u32 = 0x0080_0000;

/// What a stepped walk adds to the bits of a candidate's distance where a
/// query from the next float past it finds it again, as WARP's do: about
/// a part in 256 of a normal distance.
const WIDER: u32 = 1 << 15;

/// What a round of a stepped walk's head does, as the number the loop of
/// [`Attempt::stepped_trace`] carries round: each but [`Phase::Look`]
/// traces the walk's query once; the loop ends at [`Phase::Shown`] or
/// [`Phase::Capped`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Phase {
    /// Looks at the distance of the triangle the query holds, where it
    /// faces away, for one facing the ray, with a query of its own.
    Look = 0,
    /// Traces from the least distance: the cap.
    Cap = 1,
    /// Traces at the distance of the candidate shown, which faces the ray,
    /// for a triangle facing away.
    Behind = 2,
    /// Traces from the next float past the candidate shown.
    Onward = 3,
    /// Traces from [`Attempt::wider_float`]'s start, the onward trace
    /// having found the candidate again.
    Further = 4,
    /// Traces at the distance [`Phase::Look`] found a triangle facing the
    /// ray at, for it.
    Front = 5,
    /// Ends, the query holding the next candidate or none.
    Shown = 6,
    /// Ends at the cap, the query holding the nearest triangle.
    Capped = 7,
}

/// The console offsets of the bodies of the walks of `input`'s program that
/// step through their triangles, where its switches take the first-lane
/// reads there as each lane's own
/// ([`crate::lower::options::LowerSwitches::steps_own_lanes`]), and of the
/// walks of the 64-bit form that walk their candidates capped, each from
/// its candidate step, on the edge into the body at its first instruction,
/// to its commit step at J, where the walk takes over again; none
/// otherwise. The 32-bit form's capped walks run their bodies for one
/// instance at a time, as the console's do, and keep its first lanes.
pub(super) fn stepped_bodies(input: &LowerInput<'_>) -> Vec<(u32, u32)> {
    let own = input.switches.steps_own_lanes;
    let steps: Vec<(QueryOp, u32)> = input
        .prepared
        .program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter_map(|op| {
            QueryOp::of(op)
                .filter(|query| {
                    (query.stepped && own)
                        || (query.capped && query.walk().is_some_and(|held| held.bottom.is_none()))
                })
                .map(|query| (query, op.machine.offset))
        })
        .collect();
    let mut bodies: Vec<(u32, u32)> = steps
        .iter()
        .filter(|(query, _)| query.step == Step::Candidate)
        .filter_map(|&(candidate, first)| {
            steps
                .iter()
                .find(|(query, _)| query.walk == candidate.walk && query.step == Step::Commit)
                .map(|&(_, end)| (first, end))
        })
        .collect();
    bodies.sort_unstable();
    bodies.dedup();
    bodies
}

/// The query of a walk with a body, from its trace at E to its committed
/// step: its handle, whether the lane traced, and for a stepped walk what
/// its later steps trace again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenQuery {
    /// The query.
    query: dxil::Value,
    /// Whether the lane traced: in E's guard, its ray valid.
    traced: dxil::Value,
    /// For a stepped walk, its ray and the flags its queries take: for a
    /// bounded one, the ray ending at the float past its nearest opaque
    /// triangle and starting at the float below it.
    stepping: Option<(Ray, u32)>,
    /// For a bounded stepped walk, the distance of its nearest opaque
    /// triangle, infinite where there is none.
    bound: Option<dxil::Value>,
}

/// A walk's structure and ray as its step at E reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ray {
    /// The host top level's handle.
    structure: dxil::Value,
    /// The extent.
    extent: dxil::Value,
    /// The origin.
    origin: [dxil::Value; 3],
    /// The direction.
    direction: [dxil::Value; 3],
    /// The least distance.
    minimum: dxil::Value,
    /// The instance mask.
    mask: dxil::Value,
    /// Each lane's own ray flags, where the walk takes them from a
    /// register.
    lane_flags: Option<dxil::Value>,
}

/// What a whole query found: whether it hit, false in lanes that did not
/// run it, and its committed distance where the walk gives it.
#[derive(Debug, Clone, Copy)]
struct Found {
    /// Whether it hit.
    hit: dxil::Value,
    /// The committed distance, 0 where it missed.
    distance: Option<dxil::Value>,
    /// For a walk splitting its candidates, the least distance of one
    /// facing the ray, the value at E where none came nearer or the query
    /// did not run.
    front: Option<dxil::Value>,
    /// For a walk that reads its committed hit, what it read, 0 where it
    /// missed or did not run: [`HELD_FRONT`], the weights from
    /// [`HELD_WEIGHTS`] and the field registers' values from
    /// [`HELD_FIELDS`].
    held: Option<[dxil::Value; HELD]>,
}

/// The words a whole query reads of its committed hit: the front face, two
/// weights and five field registers' values.
const HELD: usize = 8;

/// Among them, 1 where the committed triangle faces the ray.
const HELD_FRONT: usize = 0;

/// Among them, the first of the weights of vertices 1 and 2, as bits.
const HELD_WEIGHTS: usize = 1;

/// Among them, the first of the field registers' values, in field-slot
/// order.
const HELD_FIELDS: usize = 3;

impl Attempt<'_> {
    /// Lowers the query step `query`, at `op`.
    ///
    /// # Errors
    ///
    /// Returns why the step cannot be made.
    pub(super) fn query_step(&mut self, op: &Op, query: QueryOp) -> Result<(), &'static str> {
        let walk = query.walk().ok_or(UNLISTED)?;
        match query.step {
            Step::Init => {
                let zero = self.int(0);
                for spare in query.zeroed() {
                    self.write_vgpr(op, spare, zero, None);
                }
                Ok(())
            }
            Step::Query => {
                let guard = self.guard()?;
                let found = self.whole_query(op, query, walk, guard)?;
                for &(output, meaning) in walk.outputs {
                    let made = self.query_output(op, output, meaning, found)?;
                    self.write_vgpr(op, vector(output), made, guard);
                }
                if !walk.loads.is_empty() {
                    let held = found.held.ok_or("field loads without the query's fields")?;
                    let zero = self.int(0);
                    for (register, &field) in query
                        .committed_fields()
                        .into_iter()
                        .zip(&held[HELD_FIELDS..])
                    {
                        let value = self.select(found.hit, field, zero);
                        self.write_vgpr(op, register, value, guard);
                    }
                    let view = self.int(view_slot(query.walk).ok_or(UNLISTED)?);
                    self.write_vgpr(op, query.committed_view(), view, guard);
                }
                Ok(())
            }
            Step::Trace => self.trace_step(op, query, walk),
            Step::Proceed if query.stepped => self.stepped_proceed(op, query),
            Step::Proceed if query.capped => self.capped_proceed(op, query),
            Step::Proceed => self.proceed_step(op, query),
            Step::Candidate => self.candidate_step(op, query, walk),
            Step::Commit => self.commit_step(op, query, walk),
            Step::Committed => self.committed_step(op, query, walk),
            Step::Field => self.field_step(op, query),
        }
    }

    /// The dword `op` reads from VGPR `vgpr`.
    fn query_read(&mut self, op: &Op, vgpr: u8) -> Result<dxil::Value, &'static str> {
        let value = op.read(vector(vgpr)).ok_or(UNREAD)?;
        self.number(value)
    }

    /// The value of output `output` holding `meaning` after a whole query
    /// that found `found`; the register's value at E read from `op`.
    fn query_output(
        &mut self,
        op: &Op,
        output: u8,
        meaning: Meaning,
        found: Found,
    ) -> Result<dxil::Value, &'static str> {
        let (one, zero) = (self.int(1), self.int(0));
        Ok(match meaning {
            Meaning::Hit | Meaning::Instance => self.select(found.hit, one, zero),
            Meaning::Zero => zero,
            Meaning::Distance => {
                let entry = self.query_read(op, output)?;
                let distance = found
                    .distance
                    .ok_or("a committed distance without the query's")?;
                let bits = self.bits_of(distance);
                self.select(found.hit, bits, entry)
            }
            Meaning::FrontDistance => {
                let front = found.front.ok_or("a front distance without the query's")?;
                self.bits_of(front)
            }
            Meaning::HitKind => {
                let entry = self.query_read(op, output)?;
                let held = found
                    .held
                    .ok_or("a committed hit kind without the query's")?;
                let front = self.compare(Predicate::Eq, held[HELD_FRONT], one);
                let kind = self.hit_kind(front);
                self.select(found.hit, kind, entry)
            }
            Meaning::WeightI | Meaning::WeightJ => {
                let entry = self.query_read(op, output)?;
                let held = found.held.ok_or("committed weights without the query's")?;
                let second = usize::from(meaning == Meaning::WeightJ);
                self.select(found.hit, held[HELD_WEIGHTS + second], entry)
            }
            _ => return Err("an output a query without a body cannot give"),
        })
    }

    /// Calls the ray-query operation `operation` returning `returns`, of
    /// overload `overload`, taking `parameters`, with `arguments`, in the
    /// current block.
    fn ray_operation(
        &mut self,
        operation: Operation,
        (overload, returns): (dxil::Type, dxil::Type),
        parameters: &[dxil::Type],
        arguments: &[dxil::Value],
    ) -> dxil::Value {
        let function = self
            .out
            .module
            .operation(operation, overload, returns, parameters);
        self.out
            .module
            .call_operation(self.current, function, operation, arguments)
    }

    /// A query with `flags`, made in the current block: on an AMD card
    /// keeping queries to triangles, with procedural primitives skipped
    /// unless `flags` skip triangles, as the host's structures hold none.
    fn allocate_query(&mut self, flags: u32) -> dxil::Value {
        let (void, int) = (self.out.types.void, self.out.types.int);
        let flags = if flags & SKIP_TRIANGLES == 0
            && self.host.takes(&self.switches, AmdForms::TRIANGLE_QUERIES)
        {
            flags | SKIP_PROCEDURAL_PRIMITIVES
        } else {
            flags
        };
        let flags = self.int(flags);
        self.ray_operation(Operation::AllocateRayQuery, (void, int), &[int], &[flags])
    }

    /// Traces `ray` with `query` and `flags`, and each lane's own flags
    /// where the ray has them, in the current block.
    fn trace_ray(&mut self, query: dxil::Value, flags: u32, ray: &Ray) {
        let flags = match ray.lane_flags {
            Some(lane) => self.lane_flags(flags, lane),
            None => self.int(flags),
        };
        self.traced_with(query, flags, ray);
    }

    /// Traces `ray` with `query` and the flags the value `flags` holds, in
    /// the current block; the ray's own flags of each lane are not read.
    fn traced_with(&mut self, query: dxil::Value, flags: dxil::Value, ray: &Ray) {
        let types = self.out.types;
        let (void, int, float) = (types.void, types.int, types.float);
        let mask = ray.mask;
        let parameters = [
            int,
            types.handle,
            int,
            int,
            float,
            float,
            float,
            float,
            float,
            float,
            float,
            float,
        ];
        let arguments = [
            query,
            ray.structure,
            flags,
            mask,
            ray.origin[0],
            ray.origin[1],
            ray.origin[2],
            ray.minimum,
            ray.direction[0],
            ray.direction[1],
            ray.direction[2],
            ray.extent,
        ];
        self.ray_operation(
            Operation::RayQueryTraceRayInline,
            (void, void),
            &parameters,
            &arguments,
        );
    }

    /// The flags a lane traces with: `flags` and its own `lane`, the
    /// opacity flag of `flags` only where `lane` names none.
    fn lane_flags(&mut self, flags: u32, lane: dxil::Value) -> dxil::Value {
        let opacity = self.int(OPACITY);
        let named = self.binary(Binary::And, lane, opacity);
        let zero = self.int(0);
        let unnamed = self.compare(Predicate::Eq, named, zero);
        let own = self.int(flags & OPACITY);
        let kept = self.select(unnamed, own, zero);
        let rest = self.int(flags & !OPACITY);
        let both = self.binary(Binary::Or, lane, rest);
        self.binary(Binary::Or, both, kept)
    }

    /// Whether `query` has a candidate, its next step taken, in the
    /// current block.
    fn proceed(&mut self, query: dxil::Value) -> dxil::Value {
        let (bit, int) = (self.out.types.bit, self.out.types.int);
        self.ray_operation(Operation::RayQueryProceed, (bit, bit), &[int], &[query])
    }

    /// The dword the scalar getter `operation` gives of `query`.
    fn query_word(&mut self, operation: Operation, query: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        self.ray_operation(operation, (int, int), &[int], &[query])
    }

    /// The float the getter `operation` gives of `query`.
    fn query_float(&mut self, operation: Operation, query: dxil::Value) -> dxil::Value {
        let (int, float) = (self.out.types.int, self.out.types.float);
        self.ray_operation(operation, (float, float), &[int], &[query])
    }

    /// The bit the getter `operation` gives of `query`.
    fn query_bit(&mut self, operation: Operation, query: dxil::Value) -> dxil::Value {
        let (int, bit) = (self.out.types.int, self.out.types.bit);
        self.ray_operation(operation, (bit, bit), &[int], &[query])
    }

    /// The two weights the getter `operation` gives of `query`.
    fn query_weights(&mut self, operation: Operation, query: dxil::Value) -> [dxil::Value; 2] {
        let types = self.out.types;
        let (int, float, byte) = (types.int, types.float, types.byte);
        [0, 1].map(|component| {
            let component = self.out.module.i8(component);
            self.ray_operation(operation, (float, float), &[int, byte], &[query, component])
        })
    }

    /// `minimum`, a ray's least distance, as +0 where it lies below the
    /// least normal float: negative, -0 or a positive subnormal, its bits
    /// as a signed number below the least normal's; a NaN left as it is,
    /// in the current block.
    pub(super) fn started(&mut self, minimum: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let bits = self
            .out
            .module
            .cast(self.current, Cast::Bitcast, minimum, int);
        let least_normal = self.int(0x0080_0000);
        let signed = self.compare(Predicate::SLt, bits, least_normal);
        let ordered = self.compare(Predicate::Ord, minimum, minimum);
        let negative = self.binary(Binary::And, signed, ordered);
        let start = self.out.module.f32(0);
        self.select(negative, start, minimum)
    }

    /// Whether a ray is valid: every input ordered and the least distance
    /// not past the extent, in the current block.
    fn ray_valid(&mut self, ray: &Ray) -> dxil::Value {
        let mut valid = self.compare(Predicate::Ole, ray.minimum, ray.extent);
        for value in ray.origin.into_iter().chain(ray.direction) {
            let ordered = self.compare(Predicate::Ord, value, value);
            valid = self.binary(Binary::And, valid, ordered);
        }
        valid
    }

    /// The root parameter slot and table dword of the structure view the
    /// scalar load at `offset` reads.
    fn structure_place(&self, offset: u32) -> Result<(u32, u32), &'static str> {
        let site = self
            .ir
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, held)| {
                held.ops
                    .iter()
                    .position(|op| op.machine.offset == offset)
                    .map(|op| Site { block, op })
            })
            .ok_or("a walk's structure view load is gone")?;
        let address = self
            .trace
            .accesses
            .get(&site)
            .ok_or("an untraced structure view load")?;
        let Base::Parameter(index) = address.base else {
            return Err(VIEW_PLACE);
        };
        let parameter = self.native.layout.get(index).ok_or(VIEW_PLACE)?;
        if parameter.kind != RootKind::Table
            || address.computed.is_some()
            || !address.offset.is_multiple_of(32)
        {
            return Err(VIEW_PLACE);
        }
        Ok((u32::from(parameter.slot), address.offset / 4))
    }

    /// The structure and ray the walk of `query` traces, as `op`, its step
    /// at E, reads them.
    fn walk_ray(&mut self, op: &Op, query: QueryOp, walk: &Walk) -> Result<Ray, &'static str> {
        let view = view_slot(query.walk).ok_or(UNLISTED)?;
        if view >= STRUCTURE_VIEWS {
            return Err("more structure views in a program than structure registers");
        }
        let place = self.structure_place(walk.view)?;
        match self.structures.get(&view) {
            Some(&known) if known != place => {
                return Err("one structure register for two structure views");
            }
            _ => {
                self.structures.insert(view, place);
            }
        }
        let structure = self.out.structure(FIRST_STRUCTURE + view);
        let mut values = Vec::with_capacity(8);
        for &vgpr in &walk.ray {
            let value = op.read(walk.ray_register(vgpr)).ok_or(UNREAD)?;
            let bits = self.number(value)?;
            values.push(self.float_of(bits));
        }
        let minimum = match walk.minimum {
            Minimum::Constant(value) => self.out.module.f32(value.to_bits()),
            Minimum::Register { register, .. } => {
                let bits = self.query_read(op, register)?;
                self.float_of(bits)
            }
        };
        let minimum = if self.switches.ray_start {
            self.started(minimum)
        } else {
            minimum
        };
        let mask = match walk.mask {
            Mask::Bits(bits) => self.int(bits),
            Mask::Register(sgpr) => {
                let value = op.read(Register::scalar(u16::from(sgpr))).ok_or(UNREAD)?;
                let word = self.number(value)?;
                let low = self.int(0xFF);
                self.binary(Binary::And, word, low)
            }
        };
        let lane_flags = match walk.lane_flags {
            Some(vgpr) => Some(self.query_read(op, vgpr)?),
            None => None,
        };
        Ok(Ray {
            structure,
            extent: values[0],
            origin: [values[1], values[2], values[3]],
            direction: [values[4], values[5], values[6]],
            minimum,
            mask,
            lane_flags,
        })
    }

    /// The whole query of a walk without a body in the lanes `guard` lets
    /// through, a stepped one stepping through its triangles
    /// ([`Attempt::split_steps`]); lowering goes on in a block of its own
    /// after it.
    fn whole_query(
        &mut self,
        op: &Op,
        query: QueryOp,
        walk: &Walk,
        guard: Option<dxil::Value>,
    ) -> Result<Found, &'static str> {
        let ray = self.walk_ray(op, query, walk)?;
        let types = self.out.types;
        let no = self.out.module.bool(false);
        let no_distance = self.out.module.f32(0);
        let needs_distance = walk.needs_distance();
        let front_entry = match walk.front_distance() {
            Some(register) => {
                let bits = self.query_read(op, register)?;
                Some(self.float_of(bits))
            }
            None => None,
        };
        let outer = self.current;
        let (inside, after) = match guard {
            Some(guard) => {
                let inside = self.out.module.block();
                let after = self.out.module.block();
                self.out.module.branch(outer, guard, inside, after);
                (inside, Some(after))
            }
            None => (outer, None),
        };
        self.current = inside;
        let valid = self.ray_valid(&ray);
        let start = self.current;
        let trace = self.out.module.block();
        let join = self.out.module.block();
        self.out.module.branch(start, valid, trace, join);
        self.current = trace;
        let (made, hit, front) = if query.stepped {
            let flags = step_flags(walk.flags);
            let made = self.allocate_query(flags);
            self.trace_ray(made, flags, &ray);
            self.stepped_to_end(made);
            let (hit, front) = self.split_steps(made, (ray, flags), front_entry);
            (made, hit, front)
        } else {
            let walking = self.out.module.block();
            let done = self.out.module.block();
            let (opaque, see_through) = (self.switches.opaque_queries(), self.switches.see_through);
            let flags = query_flags(query.walk, walk.flags, opaque, see_through);
            let made = self.allocate_query(made_flags(query.walk, walk.flags, opaque, see_through));
            self.trace_ray(made, flags, &ray);
            let entered = self.current;
            self.out.module.jump(entered, walking);
            let front =
                self.walking_loop(made, [entered, walking, done], front_entry, query.capped);
            self.current = done;
            let status = self.query_word(Operation::RayQueryCommittedStatus, made);
            let triangle = self.int(TRIANGLE_HIT);
            (made, self.compare(Predicate::Eq, status, triangle), front)
        };
        let distance =
            needs_distance.then(|| self.query_float(Operation::RayQueryCommittedRayT, made));
        let held = walk
            .reads_committed()
            .then(|| self.committed_reads(made, walk));
        let ended = self.current;
        self.out.module.jump(ended, join);
        let hit_join = self.join_of(join, types.bit, [(hit, ended), (no, start)]);
        let distance_join = distance.map(|distance| {
            self.join_of(join, types.float, [(distance, ended), (no_distance, start)])
        });
        let front_join = front.zip(front_entry).map(|(front, entry)| {
            self.join_of(join, types.float, [(front, ended), (entry, start)])
        });
        let zero = self.int(0);
        let held_join = held.map(|words| {
            words.map(|word| self.join_of(join, types.int, [(word, ended), (zero, start)]))
        });
        self.current = join;
        let Some(after) = after else {
            return Ok(Found {
                hit: hit_join,
                distance: distance_join,
                front: front_join,
                held: held_join,
            });
        };
        self.out.module.jump(join, after);
        self.current = after;
        let hit_after = self.join_of(after, types.bit, [(hit_join, join), (no, outer)]);
        let distance_after = distance_join
            .map(|joined| self.join_of(after, types.float, [(joined, join), (no_distance, outer)]));
        let front_after = front_join.zip(front_entry).map(|(joined, entry)| {
            self.join_of(after, types.float, [(joined, join), (entry, outer)])
        });
        let held_after = held_join.map(|words| {
            words.map(|word| self.join_of(after, types.int, [(word, join), (zero, outer)]))
        });
        Ok(Found {
            hit: hit_after,
            distance: distance_after,
            front: front_after,
            held: held_after,
        })
    }

    /// A stepped walk without a body that splits its triangles by facing,
    /// from what `query`, traced along `ray` with `flags` at E and stepped
    /// to its end, holds: rounds of [`Attempt::stepped_trace`] show the
    /// triangles nearest first, each facing the ray lowering the least
    /// distance from `front`, the register's value at E, and the first
    /// facing away ending the walk committed, the query holding it. A miss,
    /// or [`STEP_CAP`] triangles facing the ray, ends it with none
    /// committed, the lane counted at the cap where the program reports its
    /// events. Whether it committed and the least distance; lowering goes
    /// on in a block of its own after it.
    fn split_steps(
        &mut self,
        query: dxil::Value,
        (ray, flags): (Ray, u32),
        front: Option<dxil::Value>,
    ) -> (dxil::Value, Option<dxil::Value>) {
        let types = self.out.types;
        let entered = self.current;
        let head = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.jump(entered, head);
        self.current = head;
        let step = self.out.module.phi(head, types.int);
        let least = front.map(|_| self.out.module.phi(head, types.float));
        self.stepped_trace(query, (ray, flags), (step, None));
        let status = self.query_word(Operation::RayQueryCommittedStatus, query);
        let triangle = self.int(TRIANGLE_HIT);
        let hit = self.compare(Predicate::Eq, status, triangle);
        let facing = self.query_bit(Operation::RayQueryCommittedTriangleFrontFace, query);
        let distance = self.query_float(Operation::RayQueryCommittedRayT, query);
        let toward = self.binary(Binary::And, hit, facing);
        let lowered = least.map(|least| {
            let nearer = self.float_binary(Operation::FMin, least, distance);
            self.select(toward, nearer, least)
        });
        let one = self.int(1);
        let next = self.binary(Binary::Add, step, one);
        let cap = self.int(STEP_CAP);
        let room = self.compare(Predicate::ULt, next, cap);
        let more = self.binary(Binary::And, toward, room);
        let latch = self.current;
        self.out.module.branch(latch, more, head, after);
        let zero = self.int(0);
        self.out.module.incoming(step, zero, entered);
        self.out.module.incoming(step, next, latch);
        if let (Some(least), Some(entry), Some(lowered)) = (least, front, lowered) {
            self.out.module.incoming(least, entry, entered);
            self.out.module.incoming(least, lowered, latch);
        }
        self.current = after;
        let away = self.not(facing);
        let committed = self.binary(Binary::And, hit, away);
        if self.reports_events() {
            let full = self.not(room);
            let capped = self.binary(Binary::And, toward, full);
            self.guarded(Some(capped), |attempt| {
                attempt.report_event(attempt.current, STEPS_CAPPED, None);
            });
        }
        (committed, lowered)
    }

    /// What a whole query `query` of `walk` reads of its committed hit in
    /// the current block, as [`Found::held`] orders it: the front face as 1
    /// or 0, the weights' bits where the walk gives a weight, else 0, and the
    /// five field registers' values.
    fn committed_reads(&mut self, query: dxil::Value, walk: &Walk) -> [dxil::Value; HELD] {
        let front = self.query_bit(Operation::RayQueryCommittedTriangleFrontFace, query);
        let front = self.widen(front);
        let weights = walk
            .outputs
            .iter()
            .any(|(_, meaning)| matches!(meaning, Meaning::WeightI | Meaning::WeightJ));
        let [first, second] = if weights {
            let pair = self.query_weights(Operation::RayQueryCommittedTriangleBarycentrics, query);
            pair.map(|weight| self.bits_of(weight))
        } else {
            [self.int(0), self.int(0)]
        };
        let [instance_id, contribution, index, geometry, primitive] =
            self.query_fields(query, true);
        [
            front,
            first,
            second,
            instance_id,
            contribution,
            index,
            geometry,
            primitive,
        ]
    }

    /// A join at `block` of type `ty` of each value coming from its block.
    fn join_of(
        &mut self,
        block: dxil::Block,
        ty: dxil::Type,
        incoming: [(dxil::Value, dxil::Block); 2],
    ) -> dxil::Value {
        let phi = self.out.module.phi(block, ty);
        for (value, from) in incoming {
            self.out.module.incoming(phi, value, from);
        }
        phi
    }

    /// The loop of `query`'s steps at `walking`, entered from `entered`
    /// and left to `done`. For a walk splitting its candidates, from
    /// `front`, the least distance of one facing the ray so far: each
    /// non-opaque candidate facing away is committed and each facing the
    /// ray lowers that distance, which the loop leaves; where `capped`,
    /// the candidates counted and the query's walk ended at
    /// [`CANDIDATE_CAP`] of them, [`Attempt::capped_walk`]; else the steps
    /// alone.
    fn walking_loop(
        &mut self,
        query: dxil::Value,
        [entered, walking, done]: [dxil::Block; 3],
        front: Option<dxil::Value>,
        capped: bool,
    ) -> Option<dxil::Value> {
        self.current = walking;
        let Some(entry) = front else {
            let more = self.proceed(query);
            self.out.module.branch(walking, more, walking, done);
            return None;
        };
        let types = self.out.types;
        let least = self.out.module.phi(walking, types.float);
        let count = capped.then(|| self.out.module.phi(walking, types.int));
        let more = self.proceed(query);
        let candidate = self.out.module.block();
        self.out.module.branch(walking, more, candidate, done);
        self.current = candidate;
        let next = count.map(|count| {
            let one = self.int(1);
            let next = self.binary(Binary::Add, count, one);
            let cap = self.int(CANDIDATE_CAP);
            let full = self.compare(Predicate::UGe, next, cap);
            let (ended, going) = (self.out.module.block(), self.out.module.block());
            self.out.module.branch(candidate, full, ended, going);
            self.current = ended;
            self.capped_walk(query);
            let left = self.current;
            self.out.module.jump(left, done);
            self.current = going;
            next
        });
        let deciding = self.current;
        let facing = self.query_bit(Operation::RayQueryCandidateTriangleFrontFace, query);
        let distance = self.query_float(Operation::RayQueryCandidateTriangleRayT, query);
        let (keep, commit) = (self.out.module.block(), self.out.module.block());
        self.out.module.branch(deciding, facing, keep, commit);
        self.current = keep;
        let lowered = self.float_binary(Operation::FMin, least, distance);
        self.out.module.jump(keep, walking);
        self.current = commit;
        let (void, int) = (types.void, types.int);
        self.ray_operation(
            Operation::RayQueryCommitNonOpaqueTriangleHit,
            (void, void),
            &[int],
            &[query],
        );
        self.out.module.jump(commit, walking);
        self.out.module.incoming(least, entry, entered);
        self.out.module.incoming(least, lowered, keep);
        self.out.module.incoming(least, least, commit);
        if let (Some(count), Some(next)) = (count, next) {
            let zero = self.int(0);
            self.out.module.incoming(count, zero, entered);
            self.out.module.incoming(count, next, keep);
            self.out.module.incoming(count, next, commit);
        }
        Some(least)
    }

    /// Ends the walk of `query`, a capped walk's at [`CANDIDATE_CAP`]
    /// candidates, in the current block: its next step finds no candidate,
    /// and what it committed stays its hit. The lane is counted where the
    /// program reports its events.
    fn capped_walk(&mut self, query: dxil::Value) {
        let (void, int) = (self.out.types.void, self.out.types.int);
        self.ray_operation(Operation::RayQueryAbort, (void, void), &[int], &[query]);
        if self.reports_events() {
            self.report_event(self.current, STEPS_CAPPED, None);
        }
    }

    /// A walk with a body, at E: its query made, the ray traced in the
    /// lanes of the step's guard whose ray is valid; for a stepped walk,
    /// stepped to its end, so it holds the nearest triangle, and the step
    /// word 0 in the guard's lanes; for a bounded one,
    /// [`Attempt::bounded_trace`]; for a capped one, the step word 0 in the
    /// guard's lanes, the count of the candidates the card shows it.
    fn trace_step(&mut self, op: &Op, query: QueryOp, walk: &Walk) -> Result<(), &'static str> {
        let guard = self.guard()?;
        let ray = self.walk_ray(op, query, walk)?;
        let (flags, made_with) = if query.stepped {
            let flags = step_flags(walk.flags);
            (flags, flags)
        } else {
            let (opaque, see_through) = (self.switches.opaque_queries(), self.switches.see_through);
            (
                query_flags(query.walk, walk.flags, opaque, see_through),
                made_flags(query.walk, walk.flags, opaque, see_through),
            )
        };
        let made = self.allocate_query(made_with);
        let valid = self.ray_valid(&ray);
        let traced = match guard {
            Some(guard) => self.binary(Binary::And, guard, valid),
            None => valid,
        };
        let stepped = query.stepped;
        let (steps, bound) = if stepped && bounded(walk.flags) {
            let (steps, bound) = self.bounded_trace(made, (ray, walk.flags), traced)?;
            (steps, Some(bound))
        } else {
            self.guarded(Some(traced), |attempt| {
                attempt.trace_ray(made, flags, &ray);
                if stepped {
                    attempt.stepped_to_end(made);
                }
            });
            (ray, None)
        };
        if stepped || query.capped {
            let zero = self.int(0);
            self.write_vgpr(op, query.step_word(), zero, guard);
        }
        self.queries.insert(
            query.walk,
            OpenQuery {
                query: made,
                traced,
                stepping: stepped.then_some((steps, flags)),
                bound,
            },
        );
        Ok(())
    }

    /// A bounded stepped walk's trace at E of `ray`, whose walk's flags are
    /// `flags`, in the lanes `traced` holds: `query` is traced taking every
    /// triangle as opaque and stepped to its end, so it holds the nearest
    /// triangle; then, where it holds one, a query of its own culling the
    /// triangles not opaque ([`bound_flags`]) finds the nearest opaque
    /// triangle from the float below that triangle's distance, as none lies
    /// nearer, so where the nearest triangle is opaque it finds it at once.
    /// The ray its later steps trace, ending at the float past the opaque
    /// triangle's distance and starting from the float below it, or both at
    /// the extent where there is none, so a trace from its least distance
    /// at the cap finds that triangle alone; and that distance, infinite
    /// where there is none or the lane did not trace. Lowering goes on in a
    /// block of its own after it.
    fn bounded_trace(
        &mut self,
        query: dxil::Value,
        (ray, flags): (Ray, u32),
        traced: dxil::Value,
    ) -> Result<(Ray, dxil::Value), &'static str> {
        let unbounded = f32::INFINITY.to_bits();
        let none = self.int(unbounded);
        let extent = self.bits_of(ray.extent);
        let made = self.guarded_values(Some(traced), &[none, extent, extent], |attempt| {
            attempt.trace_ray(query, step_flags(flags), &ray);
            attempt.stepped_to_end(query);
            let status = attempt.query_word(Operation::RayQueryCommittedStatus, query);
            let triangle = attempt.int(TRIANGLE_HIT);
            let met = attempt.compare(Predicate::Eq, status, triangle);
            let nearest = attempt.query_float(Operation::RayQueryCommittedRayT, query);
            let below = attempt.float_below(nearest);
            let start = attempt.float_binary(Operation::FMax, below, ray.minimum);
            let zero = attempt.int(0);
            let onward = Ray {
                minimum: attempt.select(met, start, ray.extent),
                mask: attempt.select(met, ray.mask, zero),
                ..ray
            };
            let probe = attempt.allocate_query(bound_flags(flags));
            attempt.trace_ray(probe, bound_flags(flags), &onward);
            attempt.stepped_to_end(probe);
            let status = attempt.query_word(Operation::RayQueryCommittedStatus, probe);
            let hit = attempt.compare(Predicate::Eq, status, triangle);
            let distance = attempt.query_float(Operation::RayQueryCommittedRayT, probe);
            let past = attempt.next_float(distance);
            let below = attempt.float_below(distance);
            let past_all = attempt.float_constant(unbounded);
            let bound = attempt.select(hit, distance, past_all);
            let end = attempt.select(hit, past, ray.extent);
            let from = attempt.select(hit, below, ray.extent);
            Ok([bound, end, from]
                .map(|value| attempt.bits_of(value))
                .to_vec())
        })?;
        let [bound, end, from] = <[dxil::Value; 3]>::try_from(made)
            .map_err(|_| "a bounded walk's trace without its three distances")?
            .map(|bits| self.float_of(bits));
        Ok((
            Ray {
                extent: end,
                minimum: from,
                ..ray
            },
            bound,
        ))
    }

    /// A stepped walk at the loop's head, in every lane: where the lane
    /// traced and its walk has not ended, the next candidate,
    /// [`Attempt::stepped_trace`]. Its trace at E holds the first; after a
    /// candidate its body did not commit, the query traced again for the
    /// next, nearest first; at [`STEP_CAP`] candidates, traced once more
    /// from the least distance, the walk ending with the nearest triangle,
    /// the lane counted where the program reports its events. The proceed
    /// flag 1 where the query's hit is a candidate, its step word counting
    /// it; else 0, the step word [`STEP_DONE`]. A bounded walk's hit at its
    /// nearest opaque triangle's distance is that triangle, which commits
    /// without the body: no candidate, the walk ended with the query
    /// holding it.
    fn stepped_proceed(&mut self, op: &Op, query: QueryOp) -> Result<(), &'static str> {
        let open = self.open_query(query)?;
        let (ray, flags) = open
            .stepping
            .ok_or("a stepped walk's head without its stepped trace")?;
        let held = op.read(query.step_word()).ok_or(UNREAD)?;
        let step = self.number(held)?;
        let done = self.int(STEP_DONE);
        let going = self.compare(Predicate::Ne, step, done);
        let active = self.binary(Binary::And, open.traced, going);
        let zero = self.int(0);
        let found = self.guarded_values(Some(active), &[zero, step], |attempt| {
            let capped = attempt.stepped_trace(open.query, (ray, flags), (step, open.bound));
            let status = attempt.query_word(Operation::RayQueryCommittedStatus, open.query);
            let triangle = attempt.int(TRIANGLE_HIT);
            let hit = attempt.compare(Predicate::Eq, status, triangle);
            let no = attempt.out.module.bool(false);
            let shown = attempt.select(capped, no, hit);
            let shown = match open.bound {
                Some(bound) => {
                    let distance =
                        attempt.query_float(Operation::RayQueryCommittedRayT, open.query);
                    let short = attempt.compare(Predicate::Olt, distance, bound);
                    attempt.binary(Binary::And, shown, short)
                }
                None => shown,
            };
            let flag = attempt.widen(shown);
            let one = attempt.int(1);
            let counted = attempt.binary(Binary::Add, step, one);
            let ended = attempt.int(STEP_DONE);
            Ok(vec![flag, attempt.select(shown, counted, ended)])
        })?;
        self.write_vgpr(op, query.proceed(), found[0], None);
        self.write_vgpr(op, query.step_word(), found[1], None);
        Ok(())
    }

    /// The traces a stepped walk's head makes in the current block for the
    /// query `query` of `ray` and `flags`, its step word `step`: rounds of a
    /// loop around one trace of `query`, each round's [`Phase`] choosing its
    /// bounds, flags and mask, [`Attempt::phase_trace`], so lanes in
    /// different phases trace together. None for the first candidate,
    /// which the trace at E found; at the cap, from the least distance, the
    /// lane counted where the program reports its events; else from the
    /// next float past the candidate shown, and where that finds it again,
    /// from [`Attempt::wider_float`]'s start, for a bounded walk, whose
    /// nearest opaque triangle lies at `bound`, no further than the float
    /// below that distance, so the trace still ends at that triangle where
    /// the wider start would pass it. Where the walk meets both facings,
    /// after a candidate facing the ray the first round looks at its
    /// distance alone for a triangle facing away and shows it where there
    /// is one; and where `query` then holds a triangle facing away,
    /// [`Attempt::look`] looks at its distance for one facing the ray, which
    /// a last round traces `query` for, so it is shown first and the one
    /// facing away after it. Lowering goes on in a block of its own after
    /// it; whether the lane was capped.
    fn stepped_trace(
        &mut self,
        query: dxil::Value,
        (ray, flags): (Ray, u32),
        (step, bound): (dxil::Value, Option<dxil::Value>),
    ) -> dxil::Value {
        let ties = both_facings(flags);
        let types = self.out.types;
        let shown = self.query_float(Operation::RayQueryCommittedRayT, query);
        let past = self.next_float(shown);
        let wide = self.wider_float(shown, past);
        let wide = match bound {
            Some(bound) => {
                let below = self.float_below(bound);
                self.float_binary(Operation::FMin, wide, below)
            }
            None => wide,
        };
        let onward = self.onward_from(&ray, past);
        let further = self.onward_from(&ray, wide);
        let entry = self.entry_phase(query, step, ties);
        let entered = self.current;
        let round = self.out.module.block();
        let traced = self.out.module.block();
        let looked = self.out.module.block();
        let latch = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.jump(entered, round);
        self.current = round;
        let phase = self.out.module.phi(round, types.int);
        let at = self.out.module.phi(round, types.float);
        let look = self.int(Phase::Look as u32);
        let tracing = self.compare(Predicate::Ne, phase, look);
        self.out.module.branch(round, tracing, traced, looked);
        self.current = traced;
        let traced_next =
            self.phase_trace(query, (ray, flags), (phase, at, past), [onward, further]);
        let traced_end = self.current;
        self.out.module.jump(traced_end, latch);
        self.current = looked;
        let (looked_next, looked_at) = if ties {
            self.look(query, (ray, flags))
        } else {
            (self.int(Phase::Shown as u32), at)
        };
        let looked_end = self.current;
        self.out.module.jump(looked_end, latch);
        self.current = latch;
        let next = self.join_of(
            latch,
            types.int,
            [(traced_next, traced_end), (looked_next, looked_end)],
        );
        let next_at = self.join_of(
            latch,
            types.float,
            [(at, traced_end), (looked_at, looked_end)],
        );
        let ended = self.int(Phase::Shown as u32);
        let more = self.compare(Predicate::ULt, next, ended);
        self.out.module.branch(latch, more, round, after);
        self.out.module.incoming(phase, entry, entered);
        self.out.module.incoming(phase, next, latch);
        self.out.module.incoming(at, shown, entered);
        self.out.module.incoming(at, next_at, latch);
        self.current = after;
        let capped_phase = self.int(Phase::Capped as u32);
        let capped = self.compare(Predicate::Eq, next, capped_phase);
        if self.reports_events() {
            self.guarded(Some(capped), |attempt| {
                attempt.report_event(attempt.current, STEPS_CAPPED, None);
            });
        }
        capped
    }

    /// The [`Phase`] a stepped walk's head starts in, its query `query`
    /// holding the candidate shown and its step word `step`:
    /// [`Phase::Look`] for the first candidate, [`Phase::Cap`] at the cap,
    /// [`Phase::Behind`] after a candidate facing the ray where the walk
    /// meets both facings, as `ties` says, else [`Phase::Onward`].
    fn entry_phase(&mut self, query: dxil::Value, step: dxil::Value, ties: bool) -> dxil::Value {
        let onward = self.int(Phase::Onward as u32);
        let later = if ties {
            let facing = self.query_bit(Operation::RayQueryCommittedTriangleFrontFace, query);
            let behind = self.int(Phase::Behind as u32);
            self.select(facing, behind, onward)
        } else {
            onward
        };
        let limit = self.int(STEP_CAP);
        let capped = self.compare(Predicate::UGe, step, limit);
        let cap = self.int(Phase::Cap as u32);
        let later = self.select(capped, cap, later);
        let zero = self.int(0);
        let first = self.compare(Predicate::Eq, step, zero);
        let look = self.int(Phase::Look as u32);
        self.select(first, look, later)
    }

    /// A round's trace of `query` along `ray` in the phase `phase`, its
    /// bounds, flags and mask chosen by it, `at` the distance the round
    /// looks at and `past` the next float past the candidate shown: at the
    /// cap from the least distance to the extent with `flags`; behind a
    /// candidate facing the ray, or for the triangle facing the ray found
    /// at `at`, from the float below `at` to the one above, culling front
    /// faces or back faces; onward from `onward`'s start and, the
    /// candidate found again, from `further`'s, each a start and a mask,
    /// to the extent with `flags`. A walk culling a facing has no round at
    /// one distance, so its rounds trace with `flags` alone. Steps the query
    /// to its end; the phase that follows from what it found. Lowering goes
    /// on in a block of its own after it.
    fn phase_trace(
        &mut self,
        query: dxil::Value,
        (ray, flags): (Ray, u32),
        (phase, at, past): (dxil::Value, dxil::Value, dxil::Value),
        [onward, further]: [(dxil::Value, dxil::Value); 2],
    ) -> dxil::Value {
        let [cap, behind, going, beyond, front] = [
            Phase::Cap,
            Phase::Behind,
            Phase::Onward,
            Phase::Further,
            Phase::Front,
        ]
        .map(|wanted| {
            let value = self.int(wanted as u32);
            self.compare(Predicate::Eq, phase, value)
        });
        let point = self.binary(Binary::Or, behind, front);
        let below = self.float_below(at);
        let above = self.next_float(at);
        let minimum = self.select(going, onward.0, ray.minimum);
        let minimum = self.select(beyond, further.0, minimum);
        let minimum = self.select(point, below, minimum);
        let extent = self.select(point, above, ray.extent);
        let mask = self.select(going, onward.1, ray.mask);
        let mask = self.select(beyond, further.1, mask);
        let taken = if both_facings(flags) {
            let [walked, backs, fronts] =
                [flags, back_flags(flags), front_flags(flags)].map(|value| self.int(value));
            let taken = self.select(behind, backs, walked);
            self.select(front, fronts, taken)
        } else {
            self.int(flags)
        };
        let round = Ray {
            extent,
            minimum,
            mask,
            ..ray
        };
        self.traced_with(query, taken, &round);
        self.stepped_to_end(query);
        let status = self.query_word(Operation::RayQueryCommittedStatus, query);
        let triangle = self.int(TRIANGLE_HIT);
        let hit = self.compare(Predicate::Eq, status, triangle);
        let found_at = self.query_float(Operation::RayQueryCommittedRayT, query);
        let facing = self.query_bit(Operation::RayQueryCommittedTriangleFrontFace, query);
        let away = self.not(facing);
        let there = self.compare(Predicate::Oeq, found_at, at);
        let there = self.binary(Binary::And, hit, there);
        let behind_found = self.binary(Binary::And, there, away);
        let before = self.compare(Predicate::Olt, found_at, past);
        let again = self.binary(Binary::And, hit, before);
        let [shown, onward_phase, further_phase, look, capped] = [
            Phase::Shown,
            Phase::Onward,
            Phase::Further,
            Phase::Look,
            Phase::Capped,
        ]
        .map(|named| self.int(named as u32));
        let after_behind = self.select(behind_found, shown, onward_phase);
        let after_onward = self.select(again, further_phase, look);
        let next = self.select(going, after_onward, look);
        let next = self.select(behind, after_behind, next);
        let next = self.select(front, shown, next);
        self.select(cap, capped, next)
    }

    /// The [`Phase::Look`] round of the query `query` of `ray` and `flags`:
    /// where it holds a triangle facing away, a query of its own, made in
    /// the lanes that hold one, traced from the float below its distance to
    /// the one above culling back faces, [`Attempt::faces_at`]; then
    /// [`Phase::Front`] where that finds a triangle facing the ray at the
    /// distance itself, else [`Phase::Shown`], and the distance. Lowering
    /// goes on in a block of its own after it.
    fn look(&mut self, query: dxil::Value, (ray, flags): (Ray, u32)) -> (dxil::Value, dxil::Value) {
        let status = self.query_word(Operation::RayQueryCommittedStatus, query);
        let triangle = self.int(TRIANGLE_HIT);
        let hit = self.compare(Predicate::Eq, status, triangle);
        let facing = self.query_bit(Operation::RayQueryCommittedTriangleFrontFace, query);
        let away = self.not(facing);
        let wanted = self.binary(Binary::And, hit, away);
        let distance = self.query_float(Operation::RayQueryCommittedRayT, query);
        let fronts = front_flags(flags);
        let no = self.out.module.bool(false);
        let found = self.guarded_of(self.out.types.bit, Some(wanted), no, |attempt| {
            let check = attempt.allocate_query(fronts);
            attempt.faces_at(check, (ray, fronts), distance, true)
        });
        let [front, shown] = [Phase::Front, Phase::Shown].map(|named| self.int(named as u32));
        (self.select(found, front, shown), distance)
    }

    /// Traces `query` along `ray` with `flags` from the float below the
    /// distance `distance` to the float above it and steps it to its end;
    /// lowering goes on in a block of its own after it. The card takes a
    /// triangle lying at either end of a ray as outside it, even at the
    /// distance of both, so a query from `distance` to itself finds none.
    fn trace_at(&mut self, query: dxil::Value, (ray, flags): (Ray, u32), distance: dxil::Value) {
        let at = Ray {
            minimum: self.float_below(distance),
            extent: self.next_float(distance),
            ..ray
        };
        self.trace_ray(query, flags, &at);
        self.stepped_to_end(query);
    }

    /// [`Attempt::trace_at`], and whether `query` then holds a triangle at
    /// `distance` itself facing the ray where `front`, else facing away. One
    /// at a float beside it, as a card taking the ends as inside the ray may
    /// find, or one facing the other way, as an instance that turns the
    /// culling of faces off gives, counts for none. Lowering goes on in a
    /// block of its own after it.
    fn faces_at(
        &mut self,
        query: dxil::Value,
        (ray, flags): (Ray, u32),
        distance: dxil::Value,
        front: bool,
    ) -> dxil::Value {
        self.trace_at(query, (ray, flags), distance);
        let status = self.query_word(Operation::RayQueryCommittedStatus, query);
        let triangle = self.int(TRIANGLE_HIT);
        let hit = self.compare(Predicate::Eq, status, triangle);
        let found_at = self.query_float(Operation::RayQueryCommittedRayT, query);
        let there = self.compare(Predicate::Oeq, found_at, distance);
        let hit = self.binary(Binary::And, hit, there);
        let facing = self.query_bit(Operation::RayQueryCommittedTriangleFrontFace, query);
        let facing = if front { facing } else { self.not(facing) };
        self.binary(Binary::And, hit, facing)
    }

    /// The steps of `query`, traced in the current block taking every
    /// triangle as opaque, taken in a loop of their own until it has no
    /// candidate, which is at once; lowering goes on in a block of its own
    /// after it.
    fn stepped_to_end(&mut self, query: dxil::Value) {
        let entered = self.current;
        let walking = self.out.module.block();
        let done = self.out.module.block();
        self.out.module.jump(entered, walking);
        self.walking_loop(query, [entered, walking, done], None, false);
        self.current = done;
    }

    /// The start and the instance mask of a trace along `ray` from `from` to
    /// the extent: `from` and the ray's mask, or where `from` lies past the
    /// extent, the extent and the mask 0, so the trace misses.
    fn onward_from(&mut self, ray: &Ray, from: dxil::Value) -> (dxil::Value, dxil::Value) {
        let zero = self.int(0);
        let beyond = self.compare(Predicate::Ogt, from, ray.extent);
        let start = self.select(beyond, ray.extent, from);
        let mask = self.select(beyond, zero, ray.mask);
        (start, mask)
    }

    /// The float `distance`'s bits, those of its magnitude, and whether it
    /// lies below 0.
    fn distance_bits(&mut self, distance: dxil::Value) -> [dxil::Value; 3] {
        let bits = self.bits_of(distance);
        let magnitude = self.int(MAGNITUDE);
        let size = self.binary(Binary::And, bits, magnitude);
        let zero = self.int(0);
        let signed = self.compare(Predicate::Ne, bits, size);
        let nonzero = self.compare(Predicate::Ne, size, zero);
        [bits, size, self.binary(Binary::And, signed, nonzero)]
    }

    /// A start well past the candidate distance `distance` whose next
    /// float `past` a query found it again from: [`WIDER`] added to its
    /// bits, at least `past`; `past` for a distance below 0.
    fn wider_float(&mut self, distance: dxil::Value, past: dxil::Value) -> dxil::Value {
        let [_, size, below] = self.distance_bits(distance);
        let step = self.int(WIDER);
        let up = self.binary(Binary::Add, size, step);
        let least = self.bits_of(past);
        let short = self.compare(Predicate::ULt, up, least);
        let up = self.select(short, least, up);
        let wide = self.select(below, least, up);
        self.float_of(wide)
    }

    /// The least float past `distance`, a hit's distance at or past a
    /// least distance: the next float up, at least the least normal float
    /// for a distance of 0 or past it, or toward 0 for one below 0.
    fn next_float(&mut self, distance: dxil::Value) -> dxil::Value {
        let [bits, size, below] = self.distance_bits(distance);
        let one = self.int(1);
        let toward = self.binary(Binary::Sub, bits, one);
        let up = self.binary(Binary::Add, size, one);
        let least = self.int(LEAST_NORMAL);
        let small = self.compare(Predicate::ULt, up, least);
        let up = self.select(small, least, up);
        let next = self.select(below, toward, up);
        self.float_of(next)
    }

    /// The greatest float below `distance`, a hit's distance at or past 0:
    /// the next float down, or 0 for a distance of 0 or below it.
    fn float_below(&mut self, distance: dxil::Value) -> dxil::Value {
        let [bits, size, below] = self.distance_bits(distance);
        let (zero, one) = (self.int(0), self.int(1));
        let down = self.binary(Binary::Sub, bits, one);
        let none = self.compare(Predicate::Eq, size, zero);
        let floor = self.binary(Binary::Or, none, below);
        let lower = self.select(floor, zero, down);
        self.float_of(lower)
    }

    /// Whether the console instruction at `offset` lies in the body of a
    /// walk stepping through its triangles while
    /// [`crate::lower::options::LowerSwitches::steps_own_lanes`] holds, or
    /// of a capped walk of the 64-bit form, so that a first-lane read there
    /// gives the lane's own value and a descriptor loaded there is each
    /// lane's own.
    pub(super) fn in_stepped_body(&self, offset: u32) -> bool {
        self.stepped_bodies
            .iter()
            .any(|&(first, end)| (first..end).contains(&offset))
    }

    /// Whether the instruction at `site` lies in the body of a walk
    /// stepping through its triangles, or of a capped walk of the 64-bit
    /// form, as [`Attempt::in_stepped_body`] says.
    pub(super) fn site_in_stepped_body(&self, site: Site) -> bool {
        self.ir
            .blocks
            .get(site.block)
            .and_then(|block| block.ops.get(site.op))
            .is_some_and(|op| self.in_stepped_body(op.machine.offset))
    }

    /// The query of a walk with a body, its trace made first.
    fn open_query(&self, query: QueryOp) -> Result<OpenQuery, &'static str> {
        self.queries.get(&query.walk).copied().ok_or(BEFORE_TRACE)
    }

    /// At the loop's head: the proceed flag, 1 where the query has a
    /// candidate in the lanes that traced, else 0, in every lane.
    fn proceed_step(&mut self, op: &Op, query: QueryOp) -> Result<(), &'static str> {
        let open = self.open_query(query)?;
        let bit = self.out.types.bit;
        let no = self.out.module.bool(false);
        let more = self.guarded_of(bit, Some(open.traced), no, |attempt| {
            attempt.proceed(open.query)
        });
        let int = self.out.types.int;
        let flag = self.out.module.cast(self.current, Cast::ZExt, more, int);
        self.write_vgpr(op, query.proceed(), flag, None);
        Ok(())
    }

    /// At the loop's head of a capped walk, in every lane: where the lane
    /// traced, the query's next step, and where it has a candidate, its step
    /// word counting it; where that count reaches [`CANDIDATE_CAP`], the
    /// query's walk ended with what it committed, [`Attempt::capped_walk`],
    /// before the candidate's body. The proceed flag 1 where the query has a
    /// candidate short of the cap, else 0.
    fn capped_proceed(&mut self, op: &Op, query: QueryOp) -> Result<(), &'static str> {
        let open = self.open_query(query)?;
        let held = op.read(query.step_word()).ok_or(UNREAD)?;
        let count = self.number(held)?;
        let zero = self.int(0);
        let found = self.guarded_values(Some(open.traced), &[zero, count], |attempt| {
            let more = attempt.proceed(open.query);
            let one = attempt.int(1);
            let next = attempt.binary(Binary::Add, count, one);
            let cap = attempt.int(CANDIDATE_CAP);
            let full = attempt.compare(Predicate::UGe, next, cap);
            let ended = attempt.binary(Binary::And, more, full);
            attempt.guarded(Some(ended), |inner| inner.capped_walk(open.query));
            let room = attempt.not(full);
            let shown = attempt.binary(Binary::And, more, room);
            let flag = attempt.widen(shown);
            let counted = attempt.select(more, next, count);
            Ok(vec![flag, counted])
        })?;
        self.write_vgpr(op, query.proceed(), found[0], None);
        self.write_vgpr(op, query.step_word(), found[1], None);
        Ok(())
    }

    /// A query's five field registers' values from its getters, the
    /// committed hit's or the candidate's, in field-slot order.
    fn query_fields(&mut self, query: dxil::Value, committed: bool) -> [dxil::Value; 5] {
        let getters = [
            (
                Operation::RayQueryCandidateInstanceId,
                Operation::RayQueryCommittedInstanceId,
            ),
            (
                Operation::RayQueryCandidateInstanceContribution,
                Operation::RayQueryCommittedInstanceContribution,
            ),
            (
                Operation::RayQueryCandidateInstanceIndex,
                Operation::RayQueryCommittedInstanceIndex,
            ),
            (
                Operation::RayQueryCandidateGeometryIndex,
                Operation::RayQueryCommittedGeometryIndex,
            ),
            (
                Operation::RayQueryCandidatePrimitiveIndex,
                Operation::RayQueryCommittedPrimitiveIndex,
            ),
        ];
        let mut values = getters.map(|(candidate, made)| {
            self.query_word(if committed { made } else { candidate }, query)
        });
        let eight = self.int(8);
        values[3] = self.binary(Binary::Shl, values[3], eight);
        values
    }

    /// A field step, in its guard: the transform's row or the corner it
    /// names, read from the host's copies by the instance's index, the
    /// geometry and the primitive its field registers hold, of its walk's
    /// structure view or, where it reads the lane's view, of the other
    /// view its group's walks trace in the lanes a walk of it committed in,
    /// written to its VGPRs.
    fn field_step(&mut self, op: &Op, query: QueryOp) -> Result<(), &'static str> {
        let guard = self.guard()?;
        let view = view_slot(query.walk).ok_or(UNLISTED)?;
        let mut sources = Vec::with_capacity(3);
        for register in query.field_sources() {
            let value = op.read(register).ok_or(UNREAD)?;
            sources.push(self.number(value)?);
        }
        let [index, geometry, primitive] =
            <[dxil::Value; 3]>::try_from(sources).map_err(|_| UNREAD)?;
        let eight = self.int(8);
        let geometry = self.binary(Binary::LShr, geometry, eight);
        let sources = [index, geometry, primitive];
        let mut values = self.copied_field(view, sources, query.code());
        if let Some(register) = query.view_source() {
            let other = group_view(query.walk).ok_or(UNLISTED)?;
            let value = op.read(register).ok_or(UNREAD)?;
            let lane = self.number(value)?;
            let theirs = self.int(other);
            let taken = self.compare(Predicate::Eq, lane, theirs);
            let others = self.copied_field(other, sources, query.code());
            values = values
                .into_iter()
                .zip(others)
                .map(|(own, other)| self.select(taken, other, own))
                .collect();
        }
        for (register, value) in query.targets().into_iter().zip(values) {
            self.write_vgpr(op, register, value, guard);
        }
        Ok(())
    }

    /// The field of `code`, a transform's row or a corner, of the instance,
    /// geometry and primitive `sources` from the copies of structure view
    /// `view`.
    fn copied_field(
        &mut self,
        view: u32,
        [index, geometry, primitive]: [dxil::Value; 3],
        code: u8,
    ) -> Vec<dxil::Value> {
        if code < 3 {
            self.copied_row(view, index, code)
        } else {
            self.copied_corner(view, [index, geometry, primitive], code - 3)
        }
    }

    /// The byte offset in the instance array `array` of the entry of the
    /// instance of index `index`, read against the count the array starts
    /// with, and whether the array holds it; the first entry's place where
    /// it does not, which every array has room for.
    fn array_entry(
        &mut self,
        array: dxil::Value,
        index: dxil::Value,
    ) -> (dxil::Value, dxil::Value) {
        let undefined = self.out.module.undef(self.out.types.int);
        let zero = self.int(0);
        let count = self.load_raw(array, [zero, undefined], 1)[0];
        let listed = self.compare(Predicate::ULt, index, count);
        let held = self.select(listed, index, zero);
        let stride = self.int(ENTRY_BYTES);
        let entry = self.binary(Binary::Mul, held, stride);
        let prefix = self.int(ARRAY_HEAD);
        (self.binary(Binary::Add, entry, prefix), listed)
    }

    /// The bits of row `row` of the object-to-world transform of the
    /// instance of index `index` of the top level of structure view `view`,
    /// four floats from its instance array; zeros past the array.
    fn copied_row(&mut self, view: u32, index: dxil::Value, row: u8) -> Vec<dxil::Value> {
        let array = self.out.copies(FIRST_ARRAY + view);
        let (entry, listed) = self.array_entry(array, index);
        let offset = self.int(4 + 16 * u32::from(row));
        let at = self.binary(Binary::Add, entry, offset);
        let undefined = self.out.module.undef(self.out.types.int);
        let zero = self.int(0);
        let loaded = self.load_raw(array, [at, undefined], 4);
        loaded
            .into_iter()
            .map(|word| self.select(listed, word, zero))
            .collect()
    }

    /// The bits of corner `corner` of the triangle of the primitive, of
    /// the geometry, of the bottom level of the instance of index `index` of
    /// the top level of structure view `view`, three floats from the host's
    /// copy of the bottom level's triangles, the copy's place read from the
    /// instance array; zeros where the array holds no such instance, the
    /// instance's bottom level has no copy or the copy no such triangle.
    /// Every read stays inside what the host wrote.
    fn copied_corner(
        &mut self,
        view: u32,
        [index, geometry, primitive]: [dxil::Value; 3],
        corner: u8,
    ) -> Vec<dxil::Value> {
        let array = self.out.copies(FIRST_ARRAY + view);
        let pool = self.out.copies(COPIES_POOL);
        let undefined = self.out.module.undef(self.out.types.int);
        let (zero, four) = (self.int(0), self.int(4));
        let (entry, listed) = self.array_entry(array, index);
        let copy = self.load_raw(array, [entry, undefined], 1)[0];
        let none = self.int(NO_COPY);
        let named = self.compare(Predicate::Ne, copy, none);
        let named = self.binary(Binary::And, named, listed);
        let place = self.select(named, copy, zero);
        let geometries = self.load_raw(pool, [place, undefined], 1)[0];
        let held = self.compare(Predicate::ULt, geometry, geometries);
        let first_at = self.binary(Binary::Mul, geometry, four);
        let first_at = self.binary(Binary::Add, first_at, four);
        let first_at = self.binary(Binary::Add, first_at, place);
        let first_at = self.select(held, first_at, place);
        let firsts = self.load_raw(pool, [first_at, undefined], 2);
        let triangles = self.binary(Binary::Sub, firsts[1], firsts[0]);
        let inside = self.compare(Predicate::ULt, primitive, triangles);
        let found = self.binary(Binary::And, named, held);
        let found = self.binary(Binary::And, found, inside);
        let two = self.int(2);
        let header = self.binary(Binary::Add, geometries, two);
        let header = self.binary(Binary::Mul, header, four);
        let triangle = self.binary(Binary::Add, firsts[0], primitive);
        let bytes = self.int(TRIANGLE_BYTES);
        let triangle = self.binary(Binary::Mul, triangle, bytes);
        let start = self.binary(Binary::Add, place, header);
        let start = self.binary(Binary::Add, start, triangle);
        let offset = self.int(12 * u32::from(corner));
        let start = self.binary(Binary::Add, start, offset);
        let start = self.select(found, start, zero);
        let loaded = self.load_raw(pool, [start, undefined], 3);
        loaded
            .into_iter()
            .map(|word| self.select(found, word, zero))
            .collect()
    }

    /// D3D12's hit kind of a triangle hit facing as `front` says.
    fn hit_kind(&mut self, front: dxil::Value) -> dxil::Value {
        let (front_face, back_face) = (self.int(FRONT_FACE), self.int(BACK_FACE));
        self.select(front, front_face, back_face)
    }

    /// On the edge into the body, in the step's guard: the candidate
    /// registers and the candidate's field registers.
    fn candidate_step(&mut self, op: &Op, query: QueryOp, walk: &Walk) -> Result<(), &'static str> {
        let body = walk
            .body
            .as_ref()
            .ok_or("a candidate step of a walk without a body")?;
        let open = self.open_query(query)?;
        let guard = self.guard()?;
        let weights = body
            .candidates
            .iter()
            .any(|(_, meaning)| matches!(meaning, Meaning::WeightI | Meaning::WeightJ));
        let committed = open.stepping.is_some();
        let [distance_of, front_of, weights_of] = if committed {
            [
                Operation::RayQueryCommittedRayT,
                Operation::RayQueryCommittedTriangleFrontFace,
                Operation::RayQueryCommittedTriangleBarycentrics,
            ]
        } else {
            [
                Operation::RayQueryCandidateTriangleRayT,
                Operation::RayQueryCandidateTriangleFrontFace,
                Operation::RayQueryCandidateTriangleBarycentrics,
            ]
        };
        let mut registers: Vec<Register> = Vec::new();
        let mut made: Vec<dxil::Value> = Vec::new();
        let zero = self.int(0);
        let values =
            self.guarded_values(guard, &vec![zero; body.candidates.len() + 5], |attempt| {
                let distance = attempt.query_float(distance_of, open.query);
                let front = attempt.query_bit(front_of, open.query);
                let pair = weights.then(|| attempt.query_weights(weights_of, open.query));
                let mut out = Vec::new();
                for &(_, meaning) in body.candidates {
                    out.push(match meaning {
                        Meaning::CandidateDistance => attempt.bits_of(distance),
                        Meaning::HitKind => attempt.hit_kind(front),
                        Meaning::Hit | Meaning::Instance => attempt.int(1),
                        Meaning::WeightI | Meaning::WeightJ => {
                            let [first, second] = pair.ok_or("weights not read")?;
                            let weight = if meaning == Meaning::WeightI {
                                first
                            } else {
                                second
                            };
                            attempt.bits_of(weight)
                        }
                        Meaning::Zero => attempt.int(0),
                        Meaning::Facing => {
                            let towards = attempt.int(1.0_f32.to_bits());
                            let away = attempt.int((-1.0_f32).to_bits());
                            attempt.select(front, towards, away)
                        }
                        Meaning::Distance | Meaning::FrontDistance | Meaning::Offset => {
                            return Err("a candidate register the query cannot give");
                        }
                    });
                }
                out.extend(attempt.query_fields(open.query, committed));
                Ok(out)
            })?;
        registers.extend(body.candidates.iter().map(|&(held, _)| vector(held)));
        registers.extend(query.candidate_fields());
        made.extend(values);
        for (register, value) in registers.into_iter().zip(made) {
            self.write_vgpr(op, register, value, guard);
        }
        for &(sgpr, meaning) in body.scalars {
            let made = match meaning {
                Meaning::Instance => self.int(1),
                Meaning::Offset | Meaning::Zero => self.int(0),
                _ => return Err("a candidate scalar register the query cannot give"),
            };
            self.write_scalar(op, Register::scalar(u16::from(sgpr)), made);
        }
        Ok(())
    }

    /// Records `made` as what `op` writes to the scalar register
    /// `register`, alike in every lane.
    fn write_scalar(&mut self, op: &Op, register: Register, made: dxil::Value) {
        for &(written, value) in &op.writes {
            if written == register {
                self.set(value, Form::Number(made));
            }
        }
    }

    /// The dwords `emit` gives where `guard` holds, made in a block only
    /// those lanes enter, and `otherwise` in the others, joined after it;
    /// in the current block without a guard.
    fn guarded_values(
        &mut self,
        guard: Option<dxil::Value>,
        otherwise: &[dxil::Value],
        emit: impl FnOnce(&mut Self) -> Result<Vec<dxil::Value>, &'static str>,
    ) -> Result<Vec<dxil::Value>, &'static str> {
        let Some(guard) = guard else {
            return emit(self);
        };
        let int = self.out.types.int;
        let before = self.current;
        let inside = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.branch(before, guard, inside, after);
        self.current = inside;
        let made = emit(self)?;
        let end = self.current;
        self.out.module.jump(end, after);
        self.current = after;
        Ok(made
            .into_iter()
            .zip(otherwise)
            .map(|(value, &other)| {
                let joined = self.out.module.phi(after, int);
                self.out.module.incoming(joined, value, end);
                self.out.module.incoming(joined, other, before);
                joined
            })
            .collect())
    }

    /// At J: the candidate committed where the decision register holds a
    /// commit value, in J's guard; for a stepped walk, whose query holds the
    /// candidate as its hit, the walk ended there instead, its step word
    /// [`STEP_DONE`].
    fn commit_step(&mut self, op: &Op, query: QueryOp, walk: &Walk) -> Result<(), &'static str> {
        let body = walk
            .body
            .as_ref()
            .ok_or("a commit step of a walk without a body")?;
        let open = self.open_query(query)?;
        let guard = self.guard()?;
        let decision = self.query_read(op, body.decision)?;
        let (predicate, value) = match body.commit {
            Commit::When(value) => (Predicate::Eq, value),
            Commit::Unless(value) => (Predicate::Ne, value),
        };
        let wanted = self.int(value);
        let commits = self.compare(predicate, decision, wanted);
        let commits = match guard {
            Some(guard) => self.binary(Binary::And, guard, commits),
            None => commits,
        };
        if open.stepping.is_some() {
            let done = self.int(STEP_DONE);
            self.write_vgpr(op, query.step_word(), done, Some(commits));
            return Ok(());
        }
        let (void, int) = (self.out.types.void, self.out.types.int);
        self.guarded(Some(commits), |attempt| {
            attempt.ray_operation(
                Operation::RayQueryCommitNonOpaqueTriangleHit,
                (void, void),
                &[int],
                &[open.query],
            );
        });
        Ok(())
    }

    /// On the edge out to X, in the step's guard: the outputs and the
    /// committed field registers from the committed hit in lanes that
    /// traced, a miss elsewhere.
    fn committed_step(&mut self, op: &Op, query: QueryOp, walk: &Walk) -> Result<(), &'static str> {
        let open = self.open_query(query)?;
        let guard = self.guard()?;
        let runs = match guard {
            Some(guard) => self.binary(Binary::And, guard, open.traced),
            None => open.traced,
        };
        let weights = walk
            .outputs
            .iter()
            .any(|(_, meaning)| matches!(meaning, Meaning::WeightI | Meaning::WeightJ));
        let zero = self.int(0);
        let found = self.guarded_values(Some(runs), &[zero; 11], |attempt| {
            let status = attempt.query_word(Operation::RayQueryCommittedStatus, open.query);
            let triangle = attempt.int(TRIANGLE_HIT);
            let hit = attempt.compare(Predicate::Eq, status, triangle);
            let hit = attempt.widen(hit);
            let distance = attempt.query_float(Operation::RayQueryCommittedRayT, open.query);
            let distance = attempt.bits_of(distance);
            let front =
                attempt.query_bit(Operation::RayQueryCommittedTriangleFrontFace, open.query);
            let front = attempt.widen(front);
            let [first, second] = if weights {
                let pair = attempt
                    .query_weights(Operation::RayQueryCommittedTriangleBarycentrics, open.query);
                pair.map(|weight| attempt.bits_of(weight))
            } else {
                [attempt.int(0), attempt.int(0)]
            };
            let mut out = vec![hit, distance, front, first, second];
            out.extend(attempt.query_fields(open.query, true));
            out.push(attempt.int(0));
            Ok(out)
        })?;
        let one = self.int(1);
        let hit = self.compare(Predicate::Eq, found[0], one);
        let front = self.compare(Predicate::Eq, found[2], one);
        let kind = self.hit_kind(front);
        let mut registers: Vec<Register> = Vec::new();
        let mut values: Vec<dxil::Value> = Vec::new();
        for &(output, meaning) in walk.outputs {
            let value = match meaning {
                Meaning::Hit | Meaning::Instance => self.select(hit, one, zero),
                Meaning::Zero => zero,
                Meaning::Distance => {
                    let entry = self.query_read(op, output)?;
                    self.select(hit, found[1], entry)
                }
                Meaning::HitKind => {
                    let entry = self.query_read(op, output)?;
                    self.select(hit, kind, entry)
                }
                Meaning::WeightI | Meaning::WeightJ => {
                    let entry = self.query_read(op, output)?;
                    let weight = if meaning == Meaning::WeightI {
                        found[3]
                    } else {
                        found[4]
                    };
                    self.select(hit, weight, entry)
                }
                Meaning::CandidateDistance
                | Meaning::FrontDistance
                | Meaning::Offset
                | Meaning::Facing => {
                    return Err("an output the committed hit cannot give");
                }
            };
            registers.push(vector(output));
            values.push(value);
        }
        for (register, &field) in query.committed_fields().into_iter().zip(&found[5..10]) {
            registers.push(register);
            values.push(self.select(hit, field, zero));
        }
        registers.push(query.committed_view());
        values.push(self.int(view_slot(query.walk).ok_or(UNLISTED)?));
        for (register, value) in registers.into_iter().zip(values) {
            self.write_vgpr(op, register, value, guard);
        }
        Ok(())
    }
}
