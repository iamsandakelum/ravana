//! The console's ray-tracing node test, `image_bvh_intersect_ray` and
//! `image_bvh64_intersect_ray`, lowered inline: the host has no
//! instruction that tests one ray against one node of the title's own
//! structures. The code does the float operations of the test's CPU
//! statement in the same order, and DXIL float operations carry no
//! fast-math flags, so the host neither fuses nor reorders them: a box
//! node's four children the ray enters, nearest first where sorting is on,
//! or a triangle's watertight hit, its distance, denominator and two
//! weights. Nodes come from the host buffer the descriptor names, or from
//! title memory through the memory directory, where a page with no copy
//! reads zeros and the boxes it holds miss. While the title's structure
//! builder does not run, its structures are never built and their memory
//! holds whatever was there: then every test misses at once and reads
//! nothing, so a walk ends at its first node, and the program of shadow
//! rays meets a stand-in occluder instead, so that what its shadow maps
//! leave in shade stays shaded. A listed program's walks then start at a
//! constant root rather than the one the structure's header holds
//! ([`unbuilt_root`]).

use super::attempt::Attempt;
use super::descriptor::Need;
use super::options::NodeTests;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory};
use crate::trace::{Nodes, Role};

/// Why a node test with 16-bit operands or a result of fewer dwords is
/// refused.
const PARTIAL: &str = "a node test in 16 bits or answering in part";

/// Why a node test whose operands are not its form's dwords is refused.
const OPERANDS: &str = "node test operands outside the form's dwords";

/// Why a node test writing anything but four VGPRs is refused.
const RESULT: &str = "a node test answer outside four dwords";

/// Why a node test of a structure the trace did not find is refused.
const UNTRACKED: &str = "a node test of a structure the trace does not follow";

/// Why a structure in title memory whose descriptor is not in SGPRs is
/// refused.
const NOT_SCALAR: &str = "a ray-tracing structure's descriptor not in SGPRs";

/// Why a structure whose triangles answer ids, not weights, is refused.
const IDS: &str = "a ray-tracing node test that returns triangle ids";

/// The operand dwords of the 32-bit form; the 64-bit form has one more.
const OPERAND_DWORDS: usize = 11;

/// A node pointer naming no child, and a box answer's miss.
const NONE: u32 = u32::MAX;

/// The bits of +infinity.
const INFINITY: u32 = 0x7F80_0000;

/// The bits of 1.0.
const ONE: u32 = 0x3F80_0000;

/// The bits of the largest finite float.
const LARGEST: u32 = 0x7F7F_FFFF;

/// The bits of the most negative finite float.
const MOST_NEGATIVE: u32 = 0xFF7F_FFFF;

/// The bit of a descriptor's dword 3 asking triangles for weights.
const WEIGHTS: u32 = 1 << 24;

/// The bit of a descriptor's dword 1 asking boxes for nearest first.
const SORTED: u32 = 1 << 31;

/// The child a box enters while a program of shadow rays meets the
/// stand-in occluder: triangle 0 of the node after the structure's first,
/// a place inside the structure's memory for any read the program makes
/// of it.
const STAND_IN: u32 = 8;

/// The bits of 0.99, how far along a ray's reach the stand-in triangle is
/// hit: past where the ray starts, and short of its end.
const STAND_IN_REACH: u32 = 0x3F7D_70A4;

/// The bits of a third, each weight of the stand-in triangle's hit: its
/// middle.
const THIRD: u32 = 0x3EAA_AAAB;

/// The key of the program of shadow rays that meets the stand-in
/// occluder: rays traced from the pixels the shadow maps leave in shade,
/// each pixel marked shaded only where its walk ends on a triangle, each
/// lane walking by itself, a box's children taken from its answer. The
/// program's other form, its top level walked by the whole wave, takes a
/// box's children from the box's memory, which a stand-in answer does not
/// change, so it keeps the miss.
const SHADOW_RAYS: u64 = 0x0873_f80d_d84a_3c5c;

/// The root the walks of the program of shadow rays start at while the
/// structures are not built: a 128-byte box at the structure's start,
/// whose answer enters the stand-in triangle.
const STAND_IN_ROOT: u8 = 5;

/// Whether the program of key `key` traces shadow rays, which meet the
/// stand-in occluder while the structures are not built.
pub(crate) fn shadow_rays(key: u64) -> bool {
    key == SHADOW_RAYS
}

/// The constant every load of a listed walk's root becomes where node
/// tests are `node_tests`: none while they read their nodes; while the
/// structures are not built, 0, so that each walk is skipped as over an
/// empty structure and nothing of the structure is read, or for the
/// program of shadow rays a box's pointer, so that each walk starts and
/// meets the stand-in occluder whatever the structure's header holds.
pub(crate) fn unbuilt_root(node_tests: NodeTests) -> Option<u8> {
    match node_tests {
        NodeTests::Read => None,
        NodeTests::Missed => Some(0),
        NodeTests::Occluded => Some(STAND_IN_ROOT),
    }
}

/// The node vertex numbers of triangles 0 to 3, a nibble each, the
/// triangle's first vertex lowest.
const VERTEX_MAPS: [u32; 4] = [0x210, 0x231, 0x432, 0x042];

/// The compare-swaps that put a box answer nearest first.
const SORT: [(usize, usize); 5] = [(0, 1), (2, 3), (0, 2), (1, 3), (1, 2)];

/// The bytes of a node's half: a triangle node, or half a box node of
/// 32-bit bounds.
const HALF_BYTES: u32 = 64;

/// The byte of a triangle node's id dword.
const ID_BYTE: u32 = 60;

/// The byte of a box node's first bound.
const BOUNDS_BYTE: u32 = 16;

/// The bounds of a box node's four boxes: min x, y, z, then max x, y, z.
const BOUNDS: usize = 24;

/// Where the nodes a test reads lie.
#[derive(Debug, Clone, Copy)]
enum Place {
    /// The host buffer `handle`, a node at byte `(pointer & !7) << 3`.
    Buffer(dxil::Value),
    /// Title memory, the structure's base the descriptor's dwords 0 and 1
    /// give, in 256-byte units.
    Memory([dxil::Value; 2]),
}

/// Half a node: the view and byte it starts at, and whether its page has
/// a copy.
#[derive(Debug, Clone, Copy)]
struct Half {
    /// The raw view.
    handle: dxil::Value,
    /// The byte it starts at there.
    byte: dxil::Value,
    /// Whether its page has a copy; a host buffer always has.
    present: dxil::Value,
}

/// The ray a node test takes, its operands as floats.
#[derive(Debug, Clone, Copy)]
struct Ray {
    /// How far it reaches.
    extent: dxil::Value,
    /// Where it starts.
    origin: [dxil::Value; 3],
    /// Where it goes.
    direction: [dxil::Value; 3],
    /// The inverse of the direction, as the program works it out.
    inverse: [dxil::Value; 3],
}

/// What a node test reads besides the ray: where its nodes lie, the node
/// pointer, its high dword in the 64-bit form, and whether boxes come
/// nearest first.
#[derive(Debug, Clone, Copy)]
struct Test {
    /// Where the nodes lie.
    place: Place,
    /// The node pointer's low dword.
    pointer: dxil::Value,
    /// Its high dword in the 64-bit form.
    high: Option<dxil::Value>,
    /// Whether box answers come nearest first.
    sort: bool,
}

/// Whether `memory`'s address operands are the `count` dwords of the
/// form: one range of them, or one VGPR each.
fn operands_fit(memory: &Memory, count: usize) -> bool {
    match memory.address[0] {
        Some(Field::Vector { dwords, .. }) if memory.address[1].is_none() => {
            usize::from(dwords) == count
        }
        Some(_) => memory
            .address
            .iter()
            .enumerate()
            .all(|(place, field)| field.is_some() == (place < count)),
        None => false,
    }
}

impl Attempt<'_> {
    /// Lowers the node test `op`, whose memory fields are `memory`: the
    /// four answer dwords written to its VGPRs under the guard; while the
    /// structures are not built, the miss or the stand-in occluder's
    /// answer, nothing read.
    ///
    /// # Errors
    ///
    /// Refuses 16-bit operands or results, a partial data mask, operands
    /// or a result of other dwords than the form's, an untracked
    /// structure, one in title memory whose descriptor is not in SGPRs or
    /// whose triangles answer ids; returns why an operand is missing.
    pub(super) fn ray_test(&mut self, op: &Op, memory: &Memory) -> Result<(), &'static str> {
        let wide = op.machine.name() == "image_bvh64_intersect_ray";
        if memory.flags.a16 || memory.flags.d16 || memory.dmask != 0xF {
            return Err(PARTIAL);
        }
        let Some(Field::Vector {
            register,
            dwords: 4,
        }) = memory.data
        else {
            return Err(RESULT);
        };
        let count = OPERAND_DWORDS + usize::from(wide);
        if !operands_fit(memory, count) {
            return Err(OPERANDS);
        }
        let nodes = *self.trace.nodes.get(&self.site).ok_or(UNTRACKED)?;
        let pointer = self.address_dword(op, memory, 0)?;
        let high = if wide {
            Some(self.address_dword(op, memory, 1)?)
        } else {
            None
        };
        let first = 1 + u8::from(wide);
        let mut floats = Vec::with_capacity(10);
        for index in 0..10 {
            let dword = self.address_dword(op, memory, first + index)?;
            floats.push(self.float_of(dword));
        }
        let ray = Ray {
            extent: floats[0],
            origin: [floats[1], floats[2], floats[3]],
            direction: [floats[4], floats[5], floats[6]],
            inverse: [floats[7], floats[8], floats[9]],
        };
        let node_tests = self.switches.node_tests;
        if node_tests != NodeTests::Read {
            if let Nodes::Memory { words: [_, fourth] } = nodes
                && fourth & WEIGHTS == 0
            {
                return Err(IDS);
            }
            let guard = self.guard()?;
            let answer = self.unbuilt(pointer, ray.extent, node_tests == NodeTests::Occluded);
            for (offset, word) in (0..).zip(answer) {
                let register = Register::vector(u16::from(register) + offset);
                self.write_vgpr(op, register, word, guard);
            }
            return Ok(());
        }
        let (place, sort) = match nodes {
            Nodes::Buffer => {
                let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
                let need = Need::Raw { unordered: false };
                (Place::Buffer(self.resource(source, need)?.handle), true)
            }
            Nodes::Memory {
                words: [second, fourth],
            } => {
                if fourth & WEIGHTS == 0 {
                    return Err(IDS);
                }
                let Some(rsrc @ Field::Scalar { .. }) = memory.rsrc else {
                    return Err(NOT_SCALAR);
                };
                let base = [self.dword(op, rsrc, 0)?, self.dword(op, rsrc, 1)?];
                (Place::Memory(base), second & SORTED != 0)
            }
        };
        let test = Test {
            place,
            pointer,
            high,
            sort,
        };
        let guard = self.guard()?;
        let undefined = self.out.module.undef(self.out.types.int);
        let answer = self.joined(guard, [undefined; 4], |attempt| attempt.answer(test, &ray))?;
        for (offset, word) in (0..).zip(answer) {
            let register = Register::vector(u16::from(register) + offset);
            self.write_vgpr(op, register, word, guard);
        }
        Ok(())
    }

    /// The answer of a test of the node `pointer` names while the
    /// structures are not built, for a ray reaching `extent`: a box enters
    /// no child and anything else is the triangle's miss; where `occluded`,
    /// a box enters the stand-in triangle alone and a triangle is hit in
    /// its middle near the ray's end, its distance over 1, the largest
    /// finite float where the reach is not finite, while instances and
    /// procedural nodes still miss.
    fn unbuilt(
        &mut self,
        pointer: dxil::Value,
        extent: dxil::Value,
        occluded: bool,
    ) -> [dxil::Value; 4] {
        let pair = self.masked(pointer, 6);
        let four = self.int(4);
        let boxed = self.compare(Predicate::Eq, pair, four);
        let none = self.int(NONE);
        let miss = [INFINITY, ONE, 0, 0].map(|bits| self.int(bits));
        if !occluded {
            return miss.map(|word| self.select(boxed, none, word));
        }
        let kind = self.masked(pointer, 7);
        let triangle = self.compare(Predicate::ULt, kind, four);
        let reach = self.float_constant(STAND_IN_REACH);
        let near = self.binary(Binary::FMul, extent, reach);
        let largest = self.float_constant(LARGEST);
        let finite = self.compare(Predicate::Olt, near, largest);
        let distance = self.select(finite, near, largest);
        let hit = [
            self.bits_of(distance),
            self.int(ONE),
            self.int(THIRD),
            self.int(THIRD),
        ];
        let child = self.int(STAND_IN);
        let children = [child, none, none, none];
        let mut answer = miss;
        for (slot, ((hit, child), miss)) in answer
            .iter_mut()
            .zip(hit.into_iter().zip(children).zip(miss))
        {
            let leaf = self.select(triangle, hit, miss);
            *slot = self.select(boxed, child, leaf);
        }
        answer
    }

    /// The node test's answer for `test` and `ray`: a box node's children,
    /// a triangle's hit or miss, and the triangle miss for the other kinds.
    ///
    /// # Errors
    ///
    /// Returns why a node's place cannot be had.
    fn answer(&mut self, test: Test, ray: &Ray) -> Result<[dxil::Value; 4], &'static str> {
        let kind = self.masked(test.pointer, 7);
        let four = self.int(4);
        let triangle = self.compare(Predicate::ULt, kind, four);
        let pair = self.masked(test.pointer, 6);
        let boxed = self.compare(Predicate::Eq, pair, four);
        let miss = [INFINITY, ONE, 0, 0].map(|bits| self.int(bits));
        let first = self.half(test, 0);
        let answered = self.joined(Some(triangle), miss, |attempt| {
            Ok(attempt.triangle(first, kind, ray))
        })?;
        self.joined(Some(boxed), answered, |attempt| {
            attempt.boxes(test, first, kind, ray)
        })
    }

    /// Half a node `test`'s pointer names, the one `offset` bytes in: in a
    /// host buffer at the pointer's byte, in title memory at the base plus
    /// the pointer's 64-byte units, looked up in the memory directory.
    fn half(&mut self, test: Test, offset: u32) -> Half {
        match test.place {
            Place::Buffer(handle) => {
                let unit = self.masked(test.pointer, !7);
                let three = self.int(3);
                let start = self.binary(Binary::Shl, unit, three);
                let offset = self.int(offset);
                Half {
                    handle,
                    byte: self.binary(Binary::Add, start, offset),
                    present: self.out.module.bool(true),
                }
            }
            Place::Memory([low, high]) => {
                let masked = self.masked(high, 0xFF);
                let base = self.join(low, masked);
                let eight = self.out.module.i64(8);
                let base = self.binary(Binary::Shl, base, eight);
                let zero = self.int(0);
                let pointer = self.join(test.pointer, test.high.unwrap_or(zero));
                let three = self.out.module.i64(3);
                let units = self.binary(Binary::LShr, pointer, three);
                let six = self.out.module.i64(6);
                let bytes = self.binary(Binary::Shl, units, six);
                let address = self.binary(Binary::Add, base, bytes);
                let offset = self.out.module.i64(u64::from(offset));
                let address = self.binary(Binary::Add, address, offset);
                let address = self.split(address);
                let (handle, byte, present) = self.memory_lookup(address, None, false);
                Half {
                    handle,
                    byte,
                    present,
                }
            }
        }
    }

    /// The `count` dwords, one to four, of `half` from byte `offset` on.
    fn half_dwords(&mut self, half: Half, offset: dxil::Value, count: u8) -> Vec<dxil::Value> {
        let byte = self.binary(Binary::Add, half.byte, offset);
        let undefined = self.out.module.undef(self.out.types.int);
        self.load_raw(half.handle, [byte, undefined], count)
    }

    /// The answer for triangle `kind` of the triangle node whose half is
    /// `first`, by the watertight test: its distance, denominator and the
    /// numerators of the I and J weights, or the miss.
    fn triangle(&mut self, first: Half, kind: dxil::Value, ray: &Ray) -> [dxil::Value; 4] {
        let id_byte = self.int(ID_BYTE);
        let id_dword = self.half_dwords(first, id_byte, 1)[0];
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, kind, three);
        let id = self.binary(Binary::LShr, id_dword, shift);
        let i_corner = self.masked(id, 3);
        let two = self.int(2);
        let above = self.binary(Binary::LShr, id, two);
        let j_corner = self.masked(above, 3);
        let rest = self.binary(Binary::Sub, three, i_corner);
        let rest = self.binary(Binary::Sub, rest, j_corner);
        let other = self.masked(rest, 3);
        let maps = VERTEX_MAPS.map(|map| self.int(map));
        let map = self.by_index(kind, maps);
        let direction = ray.direction;
        let size = direction.map(|axis| self.float_unary(Operation::FAbs, axis));
        let kz = self.major_axis(size);
        let zero = self.float_constant(0);
        let toward = self.on_axis(kz, direction);
        let negative = self.compare(Predicate::Olt, toward, zero);
        let next = self.next_axis(kz, 1);
        let after = self.next_axis(kz, 2);
        let kx = self.select(negative, after, next);
        let ky = self.select(negative, next, after);
        let sz = self.on_axis(kz, ray.inverse);
        let along_x = self.on_axis(kx, direction);
        let sx = self.binary(Binary::FMul, along_x, sz);
        let along_y = self.on_axis(ky, direction);
        let sy = self.binary(Binary::FMul, along_y, sz);
        let mut sheared = Vec::with_capacity(3);
        for corner in [other, i_corner, j_corner] {
            let four = self.int(4);
            let nibble = self.binary(Binary::Mul, corner, four);
            let vertex = self.binary(Binary::LShr, map, nibble);
            let vertex = self.masked(vertex, 15);
            let twelve = self.int(12);
            let byte = self.binary(Binary::Mul, vertex, twelve);
            let words = self.half_dwords(first, byte, 3);
            let mut relative = [zero; 3];
            for (axis, (slot, word)) in relative.iter_mut().zip(words).enumerate() {
                let value = self.float_of(word);
                *slot = self.binary(Binary::FSub, value, ray.origin[axis]);
            }
            let rx = self.on_axis(kx, relative);
            let ry = self.on_axis(ky, relative);
            let rz = self.on_axis(kz, relative);
            let tilt_x = self.binary(Binary::FMul, sx, rz);
            let tilt_y = self.binary(Binary::FMul, sy, rz);
            sheared.push([
                self.binary(Binary::FSub, rx, tilt_x),
                self.binary(Binary::FSub, ry, tilt_y),
                self.binary(Binary::FMul, sz, rz),
            ]);
        }
        let [unweighted, toward_i, toward_j] = [sheared[0], sheared[1], sheared[2]];
        let edges = [
            self.edge_function(toward_j, toward_i),
            self.edge_function(unweighted, toward_j),
            self.edge_function(toward_i, unweighted),
        ];
        let mut below = self.out.module.bool(false);
        let mut over = self.out.module.bool(false);
        for edge in edges {
            let less = self.compare(Predicate::Olt, edge, zero);
            below = self.binary(Binary::Or, below, less);
            let more = self.compare(Predicate::Ogt, edge, zero);
            over = self.binary(Binary::Or, over, more);
        }
        let mixed = self.binary(Binary::And, below, over);
        let inner = self.binary(Binary::FAdd, edges[1], edges[2]);
        let det = self.binary(Binary::FAdd, edges[0], inner);
        let first_term = self.binary(Binary::FMul, edges[0], unweighted[2]);
        let second_term = self.binary(Binary::FMul, edges[1], toward_i[2]);
        let third_term = self.binary(Binary::FMul, edges[2], toward_j[2]);
        let sum = self.binary(Binary::FAdd, first_term, second_term);
        let distance = self.binary(Binary::FAdd, sum, third_term);
        let det_positive = self.compare(Predicate::Ogt, det, zero);
        let ahead_positive = self.compare(Predicate::Oge, distance, zero);
        let forward = self.binary(Binary::And, det_positive, ahead_positive);
        let det_negative = self.compare(Predicate::Olt, det, zero);
        let ahead_negative = self.compare(Predicate::Ole, distance, zero);
        let backward = self.binary(Binary::And, det_negative, ahead_negative);
        let ahead = self.binary(Binary::Or, forward, backward);
        let whole = self.out.module.bool(true);
        let one_side = self.binary(Binary::Xor, mixed, whole);
        let hit = self.binary(Binary::And, one_side, ahead);
        let found = [distance, det, edges[1], edges[2]].map(|value| self.bits_of(value));
        let miss = [INFINITY, ONE, 0, 0].map(|bits| self.int(bits));
        let mut answer = miss;
        for (slot, (found, miss)) in answer.iter_mut().zip(found.into_iter().zip(miss)) {
            *slot = self.select(hit, found, miss);
        }
        answer
    }

    /// The edge function of the sheared vertices `from` and `to`: from x ×
    /// to y − from y × to x, each product made before the difference.
    fn edge_function(&mut self, from: [dxil::Value; 3], to: [dxil::Value; 3]) -> dxil::Value {
        let first = self.binary(Binary::FMul, from[0], to[1]);
        let second = self.binary(Binary::FMul, from[1], to[0]);
        self.binary(Binary::FSub, first, second)
    }

    /// The axis along which `size` is greatest, x before y before z where
    /// they are equal, as a dword 0 to 2.
    fn major_axis(&mut self, [x, y, z]: [dxil::Value; 3]) -> dxil::Value {
        let x_over_y = self.compare(Predicate::Oge, x, y);
        let x_over_z = self.compare(Predicate::Oge, x, z);
        let y_over_z = self.compare(Predicate::Oge, y, z);
        let [zero, one, two] = [0, 1, 2].map(|axis| self.int(axis));
        let from_x = self.select(x_over_z, zero, two);
        let from_y = self.select(y_over_z, one, two);
        self.select(x_over_y, from_x, from_y)
    }

    /// The axis `step` after `axis`, of three.
    fn next_axis(&mut self, axis: dxil::Value, step: u32) -> dxil::Value {
        let step = self.int(step);
        let moved = self.binary(Binary::Add, axis, step);
        let three = self.int(3);
        self.binary(Binary::URem, moved, three)
    }

    /// The component of `values` the axis `axis`, 0 to 2, names.
    fn on_axis(&mut self, axis: dxil::Value, [x, y, z]: [dxil::Value; 3]) -> dxil::Value {
        let [zero, one] = [0, 1].map(|index| self.int(index));
        let is_x = self.compare(Predicate::Eq, axis, zero);
        let is_y = self.compare(Predicate::Eq, axis, one);
        let rest = self.select(is_y, y, z);
        self.select(is_x, x, rest)
    }

    /// The one of `values` the index `index`, 0 to 3, names.
    fn by_index(&mut self, index: dxil::Value, values: [dxil::Value; 4]) -> dxil::Value {
        let mut picked = values[3];
        for (at, value) in [(2, values[2]), (1, values[1]), (0, values[0])] {
            let place = self.int(at);
            let here = self.compare(Predicate::Eq, index, place);
            picked = self.select(here, value, picked);
        }
        picked
    }

    /// The children of the box node of `test` the ray enters, nearest
    /// first where `test` sorts, misses as no child: bounds of 32-bit
    /// floats for kind 5, the second half of them looked up on its own, or
    /// 16-bit ones widened for kind 4; a box whose pages have no copy
    /// misses.
    ///
    /// # Errors
    ///
    /// Returns why the second half's place cannot be had.
    fn boxes(
        &mut self,
        test: Test,
        first: Half,
        kind: dxil::Value,
        ray: &Ray,
    ) -> Result<[dxil::Value; 4], &'static str> {
        let zero_byte = self.int(0);
        let children = self.half_dwords(first, zero_byte, 4);
        let (bounds, far_present) = self.box_bounds(test, first, kind)?;
        let most_negative = self.float_constant(MOST_NEGATIVE);
        let largest = self.float_constant(LARGEST);
        let mut held = [most_negative; 3];
        for (slot, &value) in held.iter_mut().zip(&ray.inverse) {
            let raised = self.float_binary(Operation::FMax, value, most_negative);
            *slot = self.float_binary(Operation::FMin, raised, largest);
        }
        let float_zero = self.float_constant(0);
        let infinity = self.float_constant(INFINITY);
        let none = self.int(NONE);
        let mut entered = Vec::with_capacity(4);
        for slot in 0..4 {
            let mut near = Vec::with_capacity(3);
            let mut far = Vec::with_capacity(3);
            for axis in 0..3 {
                let start = self.binary(Binary::FSub, bounds[6 * slot + axis], ray.origin[axis]);
                let low = self.binary(Binary::FMul, start, held[axis]);
                let end = self.binary(Binary::FSub, bounds[6 * slot + 3 + axis], ray.origin[axis]);
                let high = self.binary(Binary::FMul, end, held[axis]);
                near.push(self.float_binary(Operation::FMin, low, high));
                far.push(self.float_binary(Operation::FMax, low, high));
            }
            let enter = self.float_binary(Operation::FMax, near[0], near[1]);
            let enter = self.float_binary(Operation::FMax, enter, near[2]);
            let leave = self.float_binary(Operation::FMin, far[0], far[1]);
            let leave = self.float_binary(Operation::FMin, leave, far[2]);
            let child = children[slot];
            let named = self.compare(Predicate::Ne, child, none);
            let bounded = self.compare(Predicate::Ord, bounds[6 * slot], bounds[6 * slot]);
            let present = if slot < 2 { first.present } else { far_present };
            let ahead = self.float_binary(Operation::FMax, enter, float_zero);
            let inside = self.compare(Predicate::Oge, leave, ahead);
            let near_enough = self.compare(Predicate::Olt, enter, ray.extent);
            let mut hit = self.binary(Binary::And, named, bounded);
            for fact in [present, inside, near_enough] {
                hit = self.binary(Binary::And, hit, fact);
            }
            entered.push((
                self.select(hit, child, none),
                self.select(hit, enter, infinity),
            ));
        }
        if test.sort {
            self.nearest_first(&mut entered);
        }
        Ok([entered[0].0, entered[1].0, entered[2].0, entered[3].0])
    }

    /// The 24 bounds of the box node of `test` whose first half is `first`,
    /// as floats: 32-bit ones for kind 5, the second half of them looked up
    /// on its own, or 16-bit ones widened; and whether the pages of its
    /// last two boxes have copies.
    ///
    /// # Errors
    ///
    /// Returns why the second half's place cannot be had.
    fn box_bounds(
        &mut self,
        test: Test,
        first: Half,
        kind: dxil::Value,
    ) -> Result<(Vec<dxil::Value>, dxil::Value), &'static str> {
        let mut low = Vec::with_capacity(12);
        for group in 0..3 {
            let byte = self.int(BOUNDS_BYTE + 16 * group);
            low.extend(self.half_dwords(first, byte, 4));
        }
        let five = self.int(5);
        let wide = self.compare(Predicate::Eq, kind, five);
        let undefined = self.out.module.undef(self.out.types.int);
        let mut fetched = [undefined; 13];
        fetched[12] = self.int(0);
        let second = self.joined_n(Some(wide), fetched, |attempt| {
            let half = attempt.half(test, HALF_BYTES);
            let mut words = [undefined; 13];
            for group in 0..3 {
                let byte = attempt.int(16 * group);
                for (slot, word) in words[4 * group as usize..]
                    .iter_mut()
                    .zip(attempt.half_dwords(half, byte, 4))
                {
                    *slot = word;
                }
            }
            words[12] = attempt.widen(half.present);
            Ok(words)
        })?;
        let mut bounds = Vec::with_capacity(BOUNDS);
        for at in 0..BOUNDS {
            let full = if at < 12 { low[at] } else { second[at - 12] };
            let full = self.float_of(full);
            let packed = low[at / 2];
            let half = if at % 2 == 1 {
                let sixteen = self.int(16);
                self.binary(Binary::LShr, packed, sixteen)
            } else {
                packed
            };
            let half = self.masked(half, 0xFFFF);
            let narrow = self.widened(half);
            bounds.push(self.select(wide, full, narrow));
        }
        let zero = self.int(0);
        let second_present = self.compare(Predicate::Ne, second[12], zero);
        let both = self.binary(Binary::And, first.present, second_present);
        Ok((bounds, self.select(wide, both, first.present)))
    }

    /// Sorts the children `entered` and their distances nearest first, by
    /// the compare-swaps a box answer takes, a pair swapping only where the
    /// second is strictly nearer.
    fn nearest_first(&mut self, entered: &mut [(dxil::Value, dxil::Value)]) {
        for (earlier, later) in SORT {
            let closer = self.compare(Predicate::Olt, entered[later].1, entered[earlier].1);
            let (first_pair, second_pair) = (entered[earlier], entered[later]);
            entered[earlier] = (
                self.select(closer, second_pair.0, first_pair.0),
                self.select(closer, second_pair.1, first_pair.1),
            );
            entered[later] = (
                self.select(closer, first_pair.0, second_pair.0),
                self.select(closer, first_pair.1, second_pair.1),
            );
        }
    }

    /// The four dwords `emit` gives where `condition` holds, made in a
    /// block only those lanes enter, and `otherwise` in the others, joined
    /// after it; made in the current block without a condition.
    ///
    /// # Errors
    ///
    /// Returns what `emit` returns.
    fn joined(
        &mut self,
        condition: Option<dxil::Value>,
        otherwise: [dxil::Value; 4],
        emit: impl FnOnce(&mut Self) -> Result<[dxil::Value; 4], &'static str>,
    ) -> Result<[dxil::Value; 4], &'static str> {
        self.joined_n(condition, otherwise, emit)
    }

    /// The `N` dwords `emit` gives where `condition` holds, made in a block
    /// only those lanes enter, and `otherwise` in the others, joined after
    /// it; made in the current block without a condition.
    ///
    /// # Errors
    ///
    /// Returns what `emit` returns.
    fn joined_n<const N: usize>(
        &mut self,
        condition: Option<dxil::Value>,
        otherwise: [dxil::Value; N],
        emit: impl FnOnce(&mut Self) -> Result<[dxil::Value; N], &'static str>,
    ) -> Result<[dxil::Value; N], &'static str> {
        let Some(condition) = condition else {
            return emit(self);
        };
        let before = self.current;
        let inside = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.branch(before, condition, inside, after);
        self.current = inside;
        let made = emit(self)?;
        let end = self.current;
        self.out.module.jump(end, after);
        self.current = after;
        let int = self.out.types.int;
        let mut joined = otherwise;
        for (slot, (made, otherwise)) in joined.iter_mut().zip(made.into_iter().zip(otherwise)) {
            let phi = self.out.module.phi(after, int);
            self.out.module.incoming(phi, made, end);
            self.out.module.incoming(phi, otherwise, before);
            *slot = phi;
        }
        Ok(joined)
    }
}
