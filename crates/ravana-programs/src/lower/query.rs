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

use super::attempt::Attempt;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::emit::binding::FIRST_STRUCTURE;
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::lift::query::{QueryOp, Step};
use crate::lift::{Commit, Meaning, Minimum, STRUCTURE_VIEWS, Walk, vector, view_slot};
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

/// The query of a walk with a body, from its trace at E to its committed
/// step: its handle, and whether the lane traced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenQuery {
    /// The query.
    query: dxil::Value,
    /// Whether the lane traced: in E's guard, its ray valid.
    traced: dxil::Value,
}

/// A walk's structure and ray as its step at E reads them.
#[derive(Debug, Clone, Copy)]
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
}

/// What a whole query found: whether it hit, false in lanes that did not
/// run it, and its committed distance where the walk gives it.
#[derive(Debug, Clone, Copy)]
struct Found {
    /// Whether it hit.
    hit: dxil::Value,
    /// The committed distance, 0 where it missed.
    distance: Option<dxil::Value>,
}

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
                for spare in query.spares() {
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
                Ok(())
            }
            Step::Trace => self.trace_step(op, query, walk),
            Step::Proceed => self.proceed_step(op, query),
            Step::Candidate => self.candidate_step(op, query, walk),
            Step::Commit => self.commit_step(op, query, walk),
            Step::Committed => self.committed_step(op, query, walk),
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
            Meaning::Hit => self.select(found.hit, one, zero),
            Meaning::Zero => zero,
            Meaning::Distance => {
                let entry = self.query_read(op, output)?;
                let distance = found
                    .distance
                    .ok_or("a committed distance without the query's")?;
                let bits = self.bits_of(distance);
                self.select(found.hit, bits, entry)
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

    /// A query with `flags`, made in the current block.
    fn allocate_query(&mut self, flags: u32) -> dxil::Value {
        let (void, int) = (self.out.types.void, self.out.types.int);
        let flags = self.int(flags);
        self.ray_operation(Operation::AllocateRayQuery, (void, int), &[int], &[flags])
    }

    /// Traces `ray` with `query`, `flags` and `mask`, in the current block.
    fn trace_ray(&mut self, query: dxil::Value, flags: u32, mask: u32, ray: &Ray) {
        let types = self.out.types;
        let (void, int, float) = (types.void, types.int, types.float);
        let (flags, mask) = (self.int(flags), self.int(mask));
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
                    .map(|op| crate::front::ir::Site { block, op })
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
            let bits = self.query_read(op, vgpr)?;
            values.push(self.float_of(bits));
        }
        let minimum = match walk.minimum {
            Minimum::Constant(value) => self.out.module.f32(value.to_bits()),
            Minimum::Register { register, .. } => {
                let bits = self.query_read(op, register)?;
                self.float_of(bits)
            }
        };
        Ok(Ray {
            structure,
            extent: values[0],
            origin: [values[1], values[2], values[3]],
            direction: [values[4], values[5], values[6]],
            minimum,
        })
    }

    /// The whole query of a walk without a body in the lanes `guard` lets
    /// through; lowering goes on in a block of its own after it.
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
        let walking = self.out.module.block();
        let done = self.out.module.block();
        let join = self.out.module.block();
        self.out.module.branch(start, valid, trace, join);
        self.current = trace;
        let made = self.allocate_query(walk.flags);
        self.trace_ray(made, walk.flags, walk.mask, &ray);
        self.out.module.jump(self.current, walking);
        self.current = walking;
        let more = self.proceed(made);
        self.out.module.branch(self.current, more, walking, done);
        self.current = done;
        let status = self.query_word(Operation::RayQueryCommittedStatus, made);
        let triangle = self.int(TRIANGLE_HIT);
        let hit = self.compare(Predicate::Eq, status, triangle);
        let distance =
            needs_distance.then(|| self.query_float(Operation::RayQueryCommittedRayT, made));
        self.out.module.jump(self.current, join);
        let hit_join = self.out.module.phi(join, types.bit);
        self.out.module.incoming(hit_join, hit, done);
        self.out.module.incoming(hit_join, no, start);
        let distance_join = distance.map(|distance| {
            let joined = self.out.module.phi(join, types.float);
            self.out.module.incoming(joined, distance, done);
            self.out.module.incoming(joined, no_distance, start);
            joined
        });
        self.current = join;
        let Some(after) = after else {
            return Ok(Found {
                hit: hit_join,
                distance: distance_join,
            });
        };
        self.out.module.jump(join, after);
        self.current = after;
        let hit_after = self.out.module.phi(after, types.bit);
        self.out.module.incoming(hit_after, hit_join, join);
        self.out.module.incoming(hit_after, no, outer);
        let distance_after = distance_join.map(|joined| {
            let after_phi = self.out.module.phi(after, types.float);
            self.out.module.incoming(after_phi, joined, join);
            self.out.module.incoming(after_phi, no_distance, outer);
            after_phi
        });
        Ok(Found {
            hit: hit_after,
            distance: distance_after,
        })
    }

    /// A walk with a body, at E: its query made, the ray traced in the
    /// lanes of the step's guard whose ray is valid.
    fn trace_step(&mut self, op: &Op, query: QueryOp, walk: &Walk) -> Result<(), &'static str> {
        let guard = self.guard()?;
        let ray = self.walk_ray(op, query, walk)?;
        let made = self.allocate_query(walk.flags);
        let valid = self.ray_valid(&ray);
        let traced = match guard {
            Some(guard) => self.binary(Binary::And, guard, valid),
            None => valid,
        };
        self.guarded(Some(traced), |attempt| {
            attempt.trace_ray(made, walk.flags, walk.mask, &ray);
        });
        self.queries.insert(
            query.walk,
            OpenQuery {
                query: made,
                traced,
            },
        );
        Ok(())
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
        let mut registers: Vec<Register> = Vec::new();
        let mut made: Vec<dxil::Value> = Vec::new();
        let zero = self.int(0);
        let values =
            self.guarded_values(guard, &vec![zero; body.candidates.len() + 5], |attempt| {
                let distance =
                    attempt.query_float(Operation::RayQueryCandidateTriangleRayT, open.query);
                let front =
                    attempt.query_bit(Operation::RayQueryCandidateTriangleFrontFace, open.query);
                let pair = weights.then(|| {
                    attempt
                        .query_weights(Operation::RayQueryCandidateTriangleBarycentrics, open.query)
                });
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
                        Meaning::Distance => {
                            return Err("a candidate register the query cannot give");
                        }
                    });
                }
                out.extend(attempt.query_fields(open.query, false));
                Ok(out)
            })?;
        registers.extend(body.candidates.iter().map(|&(held, _)| vector(held)));
        registers.extend(query.candidate_fields());
        made.extend(values);
        for (register, value) in registers.into_iter().zip(made) {
            self.write_vgpr(op, register, value, guard);
        }
        Ok(())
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
    /// commit value, in J's guard.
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
                Meaning::CandidateDistance => {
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
        for (register, value) in registers.into_iter().zip(values) {
            self.write_vgpr(op, register, value, guard);
        }
        Ok(())
    }
}
