//! The console's ray-tracing node test, `image_bvh_intersect_ray` and
//! `image_bvh64_intersect_ray`: one ray against one node of a bounding
//! volume hierarchy in game memory, four dwords back.
//!
//! A node pointer's low three bits are the node's kind, the rest its place
//! in 64-byte units past the base of the 128-bit descriptor (dword 0 and the
//! low byte of dword 1, in 256-byte units). The 32-bit form zero-extends
//! its pointer; the 64-bit form takes the whole one.
//!
//! | kind | node | answer |
//! |---|---|---|
//! | 0-3 | triangle 0-3 of a triangle node | hit distance numerator, denominator, I and J numerators |
//! | 4 | four boxes of 16-bit floats | the children entered |
//! | 5 | four boxes of 32-bit floats | the children entered |
//! | 6, 7 | instance, procedural | all ones |
//!
//! A box node holds four child pointers (all ones: none) and then four
//! boxes, minimum and maximum x, y and z each. The ray enters a box where
//! its slab distances, taken with the program's inverse direction clamped
//! to the finite floats, overlap at or past zero and before the extent; a
//! box whose minimum x is a NaN is off. The children entered come back
//! nearest entry first when bit 31 of descriptor dword 1 asks, equal
//! entries in child order, and all ones for the rest.
//!
//! A triangle node holds five vertices of three floats and, at byte 60, a
//! byte per triangle naming the triangle's vertices barycentric I and J
//! weigh (bits 1:0 and 3:2; the third is the one left). The test is the
//! watertight one of Woop, Benthin and Wald (JCGT 2013): the vertices are
//! sheared so the ray runs along its longest axis and the signs of the edge
//! functions decide, so a ray through an edge two triangles share hits at
//! least one of them. It answers the hit distance over a denominator,
//! positive for a triangle seen clockwise, and the numerators of I and J
//! over it; a miss answers +infinity over 1 and zeros. The extent is not
//! tested. A descriptor asking for triangle ids instead (bit 24 of dword 3
//! clear) gets the same answer, as no program of the game asks for them.
//!
//! The 16-bit operand form holds the direction and its inverse as 16-bit
//! floats, taken exactly as 32-bit ones. Every float operation here is one
//! the PC rounds as the order written says: none is fused or reordered.
//!
//! While the console's structure builder does not run, the structures are
//! never built ([`crate::rays_meet_structures`]): every node test misses,
//! a box node entering no child and any other answering the triangle miss,
//! and nothing is read, so a walk ends at its first node.

use super::image::Fields;
use super::{EXEC_LO, Refusal, Translator};
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Cast, Predicate, Value};

/// A child pointer for no child, and a box answer for no box entered.
const NONE: u32 = u32::MAX;

/// The node vertex numbers of triangles 0-3, four bits a vertex and sixteen
/// a triangle.
const TRIANGLE_VERTICES: u64 = 0x0042_0432_0231_0210;

/// The compare-and-swap steps that sort four entries.
const SORTING: [(usize, usize); 5] = [(0, 1), (2, 3), (0, 2), (1, 3), (1, 2)];

/// The largest finite 32-bit float's bits.
const LARGEST: u32 = 0x7F7F_FFFF;

/// The bits of +infinity.
const INFINITY: u32 = 0x7F80_0000;

/// The bits of 1.0.
const ONE: u32 = 0x3F80_0000;

#[cfg(test)]
thread_local! {
    /// Whether a test of this thread translates node tests as misses.
    pub(crate) static MISSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether node tests walk the structures: unless a test asks for misses,
/// in tests; as [`crate::rays_meet_structures`] says otherwise.
fn walking() -> bool {
    #[cfg(test)]
    let walking = !MISSING.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let walking = crate::rays_meet_structures();
    walking
}

/// A ray as the instruction takes it, as floats.
struct Ray {
    /// How far it reaches, in units of its direction.
    extent: Value,
    /// Where it starts.
    origin: [Value; 3],
    /// Its direction.
    direction: [Value; 3],
    /// The program's inverse of its direction.
    inverse: [Value; 3],
}

impl Translator<'_> {
    /// Lowers a node test: in each half's active lanes, the four answer
    /// dwords from the first data register on.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for an encoding the instruction forbids.
    pub(super) fn lower_node_test(&mut self, fields: &Fields, name: &str) -> Result<(), Refusal> {
        if fields.d16() || fields.dmask != 0xF || !fields.r128() {
            return Err(Refusal::Feature(
                "ray-tracing node tests other than of four dwords by a 128-bit descriptor",
            ));
        }
        let wide = name == "image_bvh64_intersect_ray";
        let count = match (wide, fields.a16()) {
            (false, false) => 11,
            (false, true) => 8,
            (true, false) => 12,
            (true, true) => 9,
        };
        let registers = fields
            .addresses
            .get(..count)
            .ok_or(Refusal::Feature("ray-tracing node tests' operands"))?
            .to_vec();
        for half in 0..self.halves {
            let exec = self.mask_word(EXEC_LO, half);
            if self.module.int_value(exec) == Some(0) {
                continue;
            }
            let operands: Vec<Value> = registers
                .iter()
                .map(|&register| self.vgpr(register, half))
                .collect();
            let answer = self.node_test(fields, &operands, wide, half);
            for (register, value) in (fields.data..).zip(answer) {
                self.set_vgpr(register, half, value);
            }
        }
        Ok(())
    }

    /// The four answer dwords of the node test `operands` ask for in
    /// `half`'s active lanes, through the descriptor `fields` name.
    fn node_test(
        &mut self,
        fields: &Fields,
        operands: &[Value],
        wide: bool,
        half: u8,
    ) -> Vec<Value> {
        let types = self.types;
        let low = operands.first().copied().unwrap_or_else(|| self.int(0));
        if !walking() {
            return self.missed(low);
        }
        let (pointer, rest) = if wide {
            let high = operands.get(1).copied().unwrap_or_else(|| self.int(0));
            (self.join(low, high), operands.get(2..).unwrap_or_default())
        } else {
            (
                self.cast(Cast::ZExt, low, types.long),
                operands.get(1..).unwrap_or_default(),
            )
        };
        let ray = self.ray(rest, fields.a16());
        let first = self.scalar(fields.resource);
        let second = self.scalar(fields.resource.wrapping_add(1));
        let byte_mask = self.int(0xFF);
        let top = self.binary(Binary::And, second, byte_mask);
        let units = self.join(first, top);
        let eight = self.long(8);
        let base = self.binary(Binary::Shl, units, eight);
        let three = self.long(3);
        let six = self.long(6);
        let index = self.binary(Binary::LShr, pointer, three);
        let place = self.binary(Binary::Shl, index, six);
        let address = self.binary(Binary::Add, base, place);
        let thirty_one = self.int(31);
        let sort_bit = self.binary(Binary::LShr, second, thirty_one);
        let zero = self.int(0);
        let sort = self.compare(Predicate::Ne, sort_bit, zero);
        let seven = self.int(7);
        let kind = self.binary(Binary::And, low, seven);
        let active = self.active(half);
        let ints = [types.int; 4];
        self.guarded_values(active, &ints, |translator| {
            translator.node_answer(address, kind, &ray, sort)
        })
    }

    /// The answer of a node test that misses the node of pointer `low`: no
    /// child entered for a box node, the triangle miss for any other.
    fn missed(&mut self, low: Value) -> Vec<Value> {
        let [seven, one, two] = [7, 1, 2].map(|value| self.int(value));
        let kind = self.binary(Binary::And, low, seven);
        let pair = self.binary(Binary::LShr, kind, one);
        let boxed = self.compare(Predicate::Eq, pair, two);
        let none = self.int(NONE);
        [INFINITY, ONE, 0, 0]
            .map(|missed| {
                let missed = self.int(missed);
                self.select(boxed, none, missed)
            })
            .to_vec()
    }

    /// The ray of the operands after the node pointer: the extent, the
    /// origin, and the direction and its inverse, as 32-bit floats or, with
    /// `a16`, 16-bit ones two to a register.
    fn ray(&mut self, operands: &[Value], a16: bool) -> Ray {
        let mut floats: Vec<Value> = operands
            .iter()
            .take(4)
            .map(|&bits| self.float_of(bits))
            .collect();
        if a16 {
            for &packed in operands.iter().skip(4).take(3) {
                for high in [false, true] {
                    let word = self.word(packed, high);
                    floats.push(self.widened(word));
                }
            }
        } else {
            for &bits in operands.iter().skip(4).take(6) {
                floats.push(self.float_of(bits));
            }
        }
        let zero = self.module.f32(0);
        let at = |index: usize| floats.get(index).copied().unwrap_or(zero);
        Ray {
            extent: at(0),
            origin: [at(1), at(2), at(3)],
            direction: [at(4), at(5), at(6)],
            inverse: [at(7), at(8), at(9)],
        }
    }

    /// The answer for the node of `kind` at `address`: a box node's
    /// children, a triangle's hit, or all ones.
    fn node_answer(&mut self, address: Value, kind: Value, ray: &Ray, sort: Value) -> Vec<Value> {
        let ints = [self.types.int; 4];
        let six = self.int(6);
        let four = self.int(4);
        let pair = self.binary(Binary::And, kind, six);
        let is_box = self.compare(Predicate::Eq, pair, four);
        let is_triangle = self.compare(Predicate::ULt, kind, four);
        let boxes = self.guarded_values(is_box, &ints, |translator| {
            translator.box_answer(address, kind, ray, sort)
        });
        let hit = self.guarded_values(is_triangle, &ints, |translator| {
            translator.triangle_answer(address, kind, ray)
        });
        let none = self.int(NONE);
        boxes
            .into_iter()
            .zip(hit)
            .map(|(child, word)| {
                let other = self.select(is_triangle, word, none);
                self.select(is_box, child, other)
            })
            .collect()
    }

    /// The dwords of game memory from `address` on, `count` of them, at
    /// most sixteen, which lie in one page.
    fn node_dwords(&mut self, address: Value, count: u32) -> Vec<Value> {
        let (handle, offset) = self.locate(address, true);
        let mut words = Vec::new();
        for start in (0..count).step_by(4) {
            let bytes = self.int(start * 4);
            let at = self.binary(Binary::Add, offset, bytes);
            words.extend(self.load_dwords(handle, at, (count - start).min(4)));
        }
        words
    }

    /// The children a box node of `kind` at `address` gives the ray: those
    /// it enters, in child order or, with `sort`, nearest entry first.
    fn box_answer(&mut self, address: Value, kind: Value, ray: &Ray, sort: Value) -> Vec<Value> {
        let ints = [self.types.int; 12];
        let mut words = self.node_dwords(address, 16);
        let five = self.int(5);
        let wide = self.compare(Predicate::Eq, kind, five);
        let sixty_four = self.long(64);
        let second = self.binary(Binary::Add, address, sixty_four);
        let more =
            self.guarded_values(wide, &ints, |translator| translator.node_dwords(second, 12));
        words.extend(more);
        let low = self.module.f32(LARGEST | 0x8000_0000);
        let high = self.module.f32(LARGEST);
        let inverse = ray.inverse.map(|value| {
            let raised = self.float_pair(Operation::FMax, value, low);
            self.float_pair(Operation::FMin, raised, high)
        });
        let none = self.int(NONE);
        let infinity = self.module.f32(INFINITY);
        let zero = self.module.f32(0);
        let mut children = Vec::with_capacity(4);
        let mut distances = Vec::with_capacity(4);
        for slot in 0..4 {
            let bounds: Vec<Value> = (0..6)
                .map(|component| self.bound(&words, wide, 6 * slot + component))
                .collect();
            let mut near = Vec::with_capacity(3);
            let mut far = Vec::with_capacity(3);
            for axis in 0..3 {
                let below = self.binary(Binary::FSub, bounds[axis], ray.origin[axis]);
                let first = self.binary(Binary::FMul, below, inverse[axis]);
                let above = self.binary(Binary::FSub, bounds[3 + axis], ray.origin[axis]);
                let last = self.binary(Binary::FMul, above, inverse[axis]);
                near.push(self.float_pair(Operation::FMin, first, last));
                far.push(self.float_pair(Operation::FMax, first, last));
            }
            let enter = self.float_pair(Operation::FMax, near[0], near[1]);
            let enter = self.float_pair(Operation::FMax, enter, near[2]);
            let leave = self.float_pair(Operation::FMin, far[0], far[1]);
            let leave = self.float_pair(Operation::FMin, leave, far[2]);
            let floor = self.float_pair(Operation::FMax, enter, zero);
            let child = words.get(slot).copied().unwrap_or(none);
            let present = self.compare(Predicate::Ne, child, none);
            let on = self.compare(Predicate::Oeq, bounds[0], bounds[0]);
            let reaches = self.compare(Predicate::Oge, leave, floor);
            let before = self.compare(Predicate::Olt, enter, ray.extent);
            let hit = self.binary(Binary::And, present, on);
            let hit = self.binary(Binary::And, hit, reaches);
            let hit = self.binary(Binary::And, hit, before);
            children.push(self.select(hit, child, none));
            distances.push(self.select(hit, enter, infinity));
        }
        let mut sorted = children.clone();
        for (first, second) in SORTING {
            let swap = self.compare(Predicate::Olt, distances[second], distances[first]);
            let (a, b) = (sorted[first], sorted[second]);
            sorted[first] = self.select(swap, b, a);
            sorted[second] = self.select(swap, a, b);
            let (a, b) = (distances[first], distances[second]);
            distances[first] = self.select(swap, b, a);
            distances[second] = self.select(swap, a, b);
        }
        children
            .into_iter()
            .zip(sorted)
            .map(|(plain, ordered)| self.select(sort, ordered, plain))
            .collect()
    }

    /// Box component `at` (minimum x y z, maximum x y z of each box in turn)
    /// of a box node's dwords `words`: a 32-bit float when `wide`, else a
    /// 16-bit one.
    fn bound(&mut self, words: &[Value], wide: Value, at: usize) -> Value {
        let zero = self.int(0);
        let full = words.get(4 + at).copied().unwrap_or(zero);
        let full = self.float_of(full);
        let packed = words.get(4 + at / 2).copied().unwrap_or(zero);
        let word = self.word(packed, at % 2 == 1);
        let short = self.widened(word);
        self.select(wide, full, short)
    }

    /// `operation`, a float minimum or maximum, of `a` and `b`.
    fn float_pair(&mut self, operation: Operation, a: Value, b: Value) -> Value {
        let float = self.types.float;
        self.call(operation, float, float, &[float, float], &[a, b])
    }

    /// Component `index` (0 to 2) of `values`.
    fn component(&mut self, index: Value, values: [Value; 3]) -> Value {
        let zero = self.int(0);
        let one = self.int(1);
        let first = self.compare(Predicate::Eq, index, zero);
        let second = self.compare(Predicate::Eq, index, one);
        let later = self.select(second, values[1], values[2]);
        self.select(first, values[0], later)
    }

    /// The answer of triangle `kind` of the triangle node at `address`: the
    /// hit distance numerator, the denominator and the numerators of I and
    /// J, or a miss.
    fn triangle_answer(&mut self, address: Value, kind: Value, ray: &Ray) -> Vec<Value> {
        let types = self.types;
        let (handle, offset) = self.locate(address, true);
        let sixty = self.int(60);
        let id_at = self.binary(Binary::Add, offset, sixty);
        let zero = self.int(0);
        let id = self
            .load_dwords(handle, id_at, 1)
            .first()
            .copied()
            .unwrap_or(zero);
        let eight = self.int(8);
        let shift = self.binary(Binary::Mul, kind, eight);
        let shifted = self.binary(Binary::LShr, id, shift);
        let three = self.int(3);
        let weighed_i = self.binary(Binary::And, shifted, three);
        let two = self.int(2);
        let moved = self.binary(Binary::LShr, shifted, two);
        let weighed_j = self.binary(Binary::And, moved, three);
        let less_i = self.binary(Binary::Sub, three, weighed_i);
        let rest = self.binary(Binary::Sub, less_i, weighed_j);
        let unweighed = self.binary(Binary::And, rest, three);
        let table = self.long(TRIANGLE_VERTICES);
        let sixteen = self.int(16);
        let table_shift = self.binary(Binary::Mul, kind, sixteen);
        let table_shift = self.cast(Cast::ZExt, table_shift, types.long);
        let row = self.binary(Binary::LShr, table, table_shift);
        let row = self.cast(Cast::Trunc, row, types.int);
        let four = self.int(4);
        let fifteen = self.int(15);
        let twelve = self.int(12);
        let vertices: Vec<[Value; 3]> = [unweighed, weighed_i, weighed_j]
            .into_iter()
            .map(|number| {
                let nibble = self.binary(Binary::Mul, number, four);
                let vertex = self.binary(Binary::LShr, row, nibble);
                let vertex = self.binary(Binary::And, vertex, fifteen);
                let bytes = self.binary(Binary::Mul, vertex, twelve);
                let at = self.binary(Binary::Add, offset, bytes);
                let words = self.load_dwords(handle, at, 3);
                let mut float = |index: usize| {
                    let word = words.get(index).copied().unwrap_or(zero);
                    self.float_of(word)
                };
                [float(0), float(1), float(2)]
            })
            .collect();
        self.watertight(&vertices, ray)
    }

    /// The watertight test of the triangle of `vertices` (unweighed, I's,
    /// J's) against `ray`: the hit's four answer dwords, or a miss.
    fn watertight(&mut self, vertices: &[[Value; 3]], ray: &Ray) -> Vec<Value> {
        let float = self.types.float;
        let sizes = ray
            .direction
            .map(|value| self.call(Operation::FAbs, float, float, &[float], &[value]));
        let zero_index = self.int(0);
        let one_index = self.int(1);
        let two_index = self.int(2);
        let x_over_y = self.compare(Predicate::Oge, sizes[0], sizes[1]);
        let x_over_z = self.compare(Predicate::Oge, sizes[0], sizes[2]);
        let y_over_z = self.compare(Predicate::Oge, sizes[1], sizes[2]);
        let from_x = self.select(x_over_z, zero_index, two_index);
        let from_y = self.select(y_over_z, one_index, two_index);
        let long_axis = self.select(x_over_y, from_x, from_y);
        let at_two = self.compare(Predicate::Eq, long_axis, two_index);
        let at_zero = self.compare(Predicate::Eq, long_axis, zero_index);
        let next = self.binary(Binary::Add, long_axis, one_index);
        let next = self.select(at_two, zero_index, next);
        let previous = self.binary(Binary::Sub, long_axis, one_index);
        let previous = self.select(at_zero, two_index, previous);
        let along = self.component(long_axis, ray.direction);
        let zero = self.module.f32(0);
        let backward = self.compare(Predicate::Olt, along, zero);
        let across = self.select(backward, previous, next);
        let up = self.select(backward, next, previous);
        let scale_z = self.component(long_axis, ray.inverse);
        let direction_x = self.component(across, ray.direction);
        let direction_y = self.component(up, ray.direction);
        let scale_x = self.binary(Binary::FMul, direction_x, scale_z);
        let scale_y = self.binary(Binary::FMul, direction_y, scale_z);
        let origin = [
            self.component(across, ray.origin),
            self.component(up, ray.origin),
            self.component(long_axis, ray.origin),
        ];
        let sheared: Vec<[Value; 3]> = vertices
            .iter()
            .map(|&vertex| {
                let picked = [
                    self.component(across, vertex),
                    self.component(up, vertex),
                    self.component(long_axis, vertex),
                ];
                let wide = self.binary(Binary::FSub, picked[0], origin[0]);
                let high = self.binary(Binary::FSub, picked[1], origin[1]);
                let deep = self.binary(Binary::FSub, picked[2], origin[2]);
                let lean_across = self.binary(Binary::FMul, scale_x, deep);
                let lean_up = self.binary(Binary::FMul, scale_y, deep);
                [
                    self.binary(Binary::FSub, wide, lean_across),
                    self.binary(Binary::FSub, high, lean_up),
                    self.binary(Binary::FMul, scale_z, deep),
                ]
            })
            .collect();
        let [apex, by_i, by_j] =
            [0, 1, 2].map(|index| sheared.get(index).copied().unwrap_or([zero; 3]));
        let edge = |translator: &mut Self, from: [Value; 3], to: [Value; 3]| {
            let first = translator.binary(Binary::FMul, from[0], to[1]);
            let second = translator.binary(Binary::FMul, from[1], to[0]);
            translator.binary(Binary::FSub, first, second)
        };
        let facing_apex = edge(self, by_j, by_i);
        let facing_i = edge(self, apex, by_j);
        let facing_j = edge(self, by_i, apex);
        let signs = |translator: &mut Self, predicate: Predicate| {
            let first = translator.compare(predicate, facing_apex, zero);
            let second = translator.compare(predicate, facing_i, zero);
            let third = translator.compare(predicate, facing_j, zero);
            let both = translator.binary(Binary::Or, first, second);
            translator.binary(Binary::Or, both, third)
        };
        let negative = signs(self, Predicate::Olt);
        let positive = signs(self, Predicate::Ogt);
        let mixed = self.binary(Binary::And, negative, positive);
        let later = self.binary(Binary::FAdd, facing_i, facing_j);
        let determinant = self.binary(Binary::FAdd, facing_apex, later);
        let first = self.binary(Binary::FMul, facing_apex, apex[2]);
        let second = self.binary(Binary::FMul, facing_i, by_i[2]);
        let third = self.binary(Binary::FMul, facing_j, by_j[2]);
        let partial = self.binary(Binary::FAdd, first, second);
        let distance = self.binary(Binary::FAdd, partial, third);
        let facing = self.compare(Predicate::Ogt, determinant, zero);
        let ahead = self.compare(Predicate::Oge, distance, zero);
        let front = self.binary(Binary::And, facing, ahead);
        let turned = self.compare(Predicate::Olt, determinant, zero);
        let behind = self.compare(Predicate::Ole, distance, zero);
        let back = self.binary(Binary::And, turned, behind);
        let towards = self.binary(Binary::Or, front, back);
        let yes = self.module.bool(true);
        let inside = self.binary(Binary::Xor, mixed, yes);
        let hit = self.binary(Binary::And, inside, towards);
        let miss = [INFINITY, ONE, 0, 0].map(|bits| self.int(bits));
        [distance, determinant, facing_i, facing_j]
            .into_iter()
            .zip(miss)
            .map(|(value, missed)| {
                let bits = self.float_bits(value);
                self.select(hit, bits, missed)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
