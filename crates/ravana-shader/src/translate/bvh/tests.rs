//! The node test on the card against a model of the instruction on the
//! CPU, dword for dword: boxes of both widths, triangles, the other kinds,
//! every operand form, with and without sorting.

use crate::isa::Encoding;
use crate::translate::run::{
    BASE, LITERAL, compute, global, inline, opcode, run, sop1, sopp, v, vop2,
};

/// The node pointer of no child.
const NONE: u32 = u32::MAX;

/// Where the lanes' operands start, in bytes from the test memory's start,
/// sixteen dwords a lane; the nodes start at zero.
const OPERANDS: u32 = 0x8000;

/// Where the lanes' answers go, four dwords a lane.
const ANSWERS: u32 = 0xC000;

/// The test memory's size in dwords.
const MEMORY_WORDS: usize = 0x4000;

/// The first register of the operands the program loads.
const OPERAND_REGISTER: u32 = 16;

/// The first register of the answer.
const ANSWER_REGISTER: u32 = 32;

/// The first scalar register of the descriptor.
const DESCRIPTOR_REGISTER: u32 = 8;

/// Descriptor dword 1's bit asking for boxes nearest first.
const SORT: u32 = 1 << 31;

/// Descriptor dword 3: a ray-tracing structure answering barycentrics.
const BARYCENTRICS: u32 = 8 << 28 | 1 << 24;

/// The node vertex numbers of triangles 0-3, four bits a vertex.
const TRIANGLE_VERTICES: u64 = 0x0042_0432_0231_0210;

/// A 32-bit float as the card takes it: denormals are zeros of their sign.
fn flushed(x: f32) -> f32 {
    if x.is_subnormal() {
        0.0_f32.copysign(x)
    } else {
        x
    }
}

/// The card's difference.
fn sub(a: f32, b: f32) -> f32 {
    flushed(flushed(a) - flushed(b))
}

/// The card's product.
fn mul(a: f32, b: f32) -> f32 {
    flushed(flushed(a) * flushed(b))
}

/// The card's sum.
fn add(a: f32, b: f32) -> f32 {
    flushed(flushed(a) + flushed(b))
}

/// The card's minimum, a NaN giving way to the other operand.
fn min(a: f32, b: f32) -> f32 {
    flushed(flushed(a).min(flushed(b)))
}

/// The card's maximum, a NaN giving way to the other operand.
fn max(a: f32, b: f32) -> f32 {
    flushed(flushed(a).max(flushed(b)))
}

/// The low or `high` 16 bits of `packed`.
fn half_bits(packed: u32, high: bool) -> u16 {
    u16::try_from(if high { packed >> 16 } else { packed & 0xFFFF }).unwrap()
}

/// A 16-bit float's value, exactly.
fn widened(bits: u16) -> f32 {
    let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
    let exponent = i32::from(bits >> 10 & 0x1F);
    let fraction = f32::from(bits & 0x3FF);
    match exponent {
        0 => sign * fraction * 2.0_f32.powi(-24),
        0x1F if bits.trailing_zeros() >= 10 => sign * f32::INFINITY,
        0x1F => f32::NAN,
        _ => sign * (1.0 + fraction / 1024.0) * 2.0_f32.powi(exponent - 15),
    }
}

/// The 16-bit float nearest `x`, ties to even.
fn half_of(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = half_bits(bits & 0x8000_0000, true);
    if x.is_nan() {
        return sign | 0x7E00;
    }
    let magnitude = bits & 0x7FFF_FFFF;
    let exponent = i32::try_from(magnitude >> 23).unwrap() - 127;
    let significand = if magnitude >> 23 == 0 {
        magnitude & 0x7F_FFFF
    } else {
        magnitude & 0x7F_FFFF | 0x80_0000
    };
    let dropped = 13 + (-14 - exponent).max(0);
    if dropped >= 32 {
        return sign;
    }
    let dropped = u32::try_from(dropped).unwrap();
    let units = significand >> dropped;
    let remainder = significand & ((1 << dropped) - 1);
    let halfway = 1 << (dropped - 1);
    let up = remainder > halfway || remainder == halfway && units & 1 == 1;
    let rounded = units + u32::from(up);
    let value = if exponent < -14 {
        rounded
    } else {
        (u32::try_from(exponent + 14).unwrap() << 10) + rounded
    };
    sign | u16::try_from(value.min(0x7C00)).unwrap()
}

/// A ray as the model takes it.
#[derive(Debug, Clone, Copy)]
struct Ray {
    /// How far it reaches.
    extent: f32,
    /// Where it starts.
    origin: [f32; 3],
    /// Its direction.
    direction: [f32; 3],
    /// The program's inverse of the direction.
    inverse: [f32; 3],
}

/// The model's answer for the node of `kind` whose first dwords are
/// `words`.
fn answer(words: &[u32; 32], kind: u32, ray: &Ray, sort: bool) -> [u32; 4] {
    match kind {
        4 | 5 => boxes(words, kind == 5, ray, sort),
        0..=3 => triangle(words, kind, ray),
        _ => [NONE; 4],
    }
}

/// The children of a box node the ray enters.
fn boxes(words: &[u32; 32], wide: bool, ray: &Ray, sort: bool) -> [u32; 4] {
    let inverse = ray
        .inverse
        .map(|value| min(max(value, -f32::MAX), f32::MAX));
    let bound = |at: usize| {
        if wide {
            f32::from_bits(words[4 + at])
        } else {
            widened(half_bits(words[4 + at / 2], at % 2 == 1))
        }
    };
    let mut children = [NONE; 4];
    let mut distances = [f32::INFINITY; 4];
    for slot in 0..4 {
        let bounds: [f32; 6] = std::array::from_fn(|component| bound(6 * slot + component));
        let mut near = [0.0; 3];
        let mut far = [0.0; 3];
        for axis in 0..3 {
            let first = mul(sub(bounds[axis], ray.origin[axis]), inverse[axis]);
            let last = mul(sub(bounds[3 + axis], ray.origin[axis]), inverse[axis]);
            near[axis] = min(first, last);
            far[axis] = max(first, last);
        }
        let enter = max(max(near[0], near[1]), near[2]);
        let leave = min(min(far[0], far[1]), far[2]);
        let floor = max(enter, 0.0);
        let child = words[slot];
        if child != NONE
            && !bounds[0].is_nan()
            && flushed(leave) >= flushed(floor)
            && flushed(enter) < flushed(ray.extent)
        {
            children[slot] = child;
            distances[slot] = enter;
        }
    }
    if sort {
        for (first, second) in [(0, 1), (2, 3), (0, 2), (1, 3), (1, 2)] {
            if flushed(distances[second]) < flushed(distances[first]) {
                children.swap(first, second);
                distances.swap(first, second);
            }
        }
    }
    children
}

/// The model's answer for triangle `kind` of a triangle node.
fn triangle(words: &[u32; 32], kind: u32, ray: &Ray) -> [u32; 4] {
    let vertices = triangle_vertices(words, kind);
    let sizes = ray.direction.map(|value| flushed(value).abs());
    let long_axis = if sizes[0] >= sizes[1] {
        if sizes[0] >= sizes[2] { 0 } else { 2 }
    } else if sizes[1] >= sizes[2] {
        1
    } else {
        2
    };
    let next = (long_axis + 1) % 3;
    let previous = (long_axis + 2) % 3;
    let backward = flushed(ray.direction[long_axis]) < 0.0;
    let (across, up) = if backward {
        (previous, next)
    } else {
        (next, previous)
    };
    let scale_z = ray.inverse[long_axis];
    let scale_x = mul(ray.direction[across], scale_z);
    let scale_y = mul(ray.direction[up], scale_z);
    let [apex, by_i, by_j] = vertices.map(|vertex| {
        let deep = sub(vertex[long_axis], ray.origin[long_axis]);
        [
            sub(sub(vertex[across], ray.origin[across]), mul(scale_x, deep)),
            sub(sub(vertex[up], ray.origin[up]), mul(scale_y, deep)),
            mul(scale_z, deep),
        ]
    });
    let edge = |from: [f32; 3], to: [f32; 3]| sub(mul(from[0], to[1]), mul(from[1], to[0]));
    let weights = [edge(by_j, by_i), edge(apex, by_j), edge(by_i, apex)];
    let negative = weights.iter().any(|&weight| weight < 0.0);
    let positive = weights.iter().any(|&weight| weight > 0.0);
    let determinant = add(weights[0], add(weights[1], weights[2]));
    let distance = add(
        add(mul(weights[0], apex[2]), mul(weights[1], by_i[2])),
        mul(weights[2], by_j[2]),
    );
    let towards = determinant > 0.0 && distance >= 0.0 || determinant < 0.0 && distance <= 0.0;
    if !(negative && positive) && towards {
        [distance, determinant, weights[1], weights[2]].map(f32::to_bits)
    } else {
        [f32::INFINITY.to_bits(), 1.0_f32.to_bits(), 0, 0]
    }
}

/// The vertices of triangle `kind` of a triangle node: the one neither
/// barycentric weighs, then I's, then J's.
fn triangle_vertices(words: &[u32; 32], kind: u32) -> [[f32; 3]; 3] {
    let byte = words[15] >> (8 * kind);
    let (weighed_i, weighed_j) = (byte & 3, byte >> 2 & 3);
    let unweighed = 3_u32.wrapping_sub(weighed_i).wrapping_sub(weighed_j) & 3;
    let row = u32::try_from(TRIANGLE_VERTICES >> (16 * kind) & 0xFFFF_FFFF).unwrap();
    [unweighed, weighed_i, weighed_j].map(|number| {
        let vertex = usize::try_from(row >> (4 * number) & 15).unwrap();
        std::array::from_fn(|axis| f32::from_bits(words[3 * vertex + axis]))
    })
}

/// A point of the node `words` a ray can aim at: inside triangle `kind`,
/// or at the center of one of a box node's boxes.
fn aim(words: &[u32; 32], kind: u32, numbers: &mut Numbers) -> Option<[f32; 3]> {
    match kind {
        0..=3 => {
            let [first, second, third] = triangle_vertices(words, kind);
            let (along_i, along_j) = (numbers.float(0.0, 1.0), numbers.float(0.0, 1.0));
            let (along_i, along_j) = if along_i + along_j > 1.0 {
                (1.0 - along_i, 1.0 - along_j)
            } else {
                (along_i, along_j)
            };
            Some(std::array::from_fn(|axis| {
                first[axis]
                    + along_i * (second[axis] - first[axis])
                    + along_j * (third[axis] - first[axis])
            }))
        }
        5 => {
            let slot = usize::try_from(numbers.next() % 4).unwrap();
            Some(std::array::from_fn(|axis| {
                let low = f32::from_bits(words[4 + 6 * slot + axis]);
                let high = f32::from_bits(words[4 + 6 * slot + 3 + axis]);
                f32::midpoint(low, high)
            }))
        }
        _ => None,
    }
}

/// The dwords of node test `name` with contiguous addresses from `address`,
/// data registers from `data` and the 128-bit descriptor from scalar
/// register `resource`; `a16` takes 16-bit directions.
fn node_test(name: &str, data: u32, address: u32, resource: u32, a16: bool) -> [u32; 2] {
    let op = opcode(Encoding::Mimg, name);
    [
        0x3C << 26 | (op & 0x7F) << 18 | 1 << 15 | 0xF << 8 | op >> 7,
        u32::from(a16) << 30 | (resource / 4) << 16 | data << 8 | address,
    ]
}

/// A program in which each lane of a wave of 64 loads twelve operand
/// dwords, tests a node by `name` through a descriptor of `descriptor`'s
/// dwords and stores the answer.
fn program(name: &str, descriptor: [u32; 4], a16: bool) -> Vec<u32> {
    let mut words = vec![
        vop2("v_lshlrev_b32", 1, inline(6), v(0)),
        vop2("v_add_nc_u32", 1, LITERAL, 1),
        OPERANDS,
    ];
    for (register, offset) in [(0, 0), (4, 16), (8, 32)] {
        words.extend(global(
            "global_load_dwordx4",
            1,
            0,
            0,
            OPERAND_REGISTER + register,
            offset,
            false,
        ));
    }
    for (index, word) in (DESCRIPTOR_REGISTER..).zip(descriptor) {
        words.extend([sop1("s_mov_b32", index, LITERAL), word]);
    }
    words.push(sopp("s_waitcnt", 0));
    words.extend(node_test(
        name,
        ANSWER_REGISTER,
        OPERAND_REGISTER,
        DESCRIPTOR_REGISTER,
        a16,
    ));
    words.push(sopp("s_waitcnt", 0));
    words.extend([
        vop2("v_lshlrev_b32", 2, inline(4), v(0)),
        vop2("v_add_nc_u32", 2, LITERAL, 2),
        ANSWERS,
    ]);
    words.extend(global(
        "global_store_dwordx4",
        2,
        ANSWER_REGISTER,
        0,
        0,
        0,
        false,
    ));
    words.push(sopp("s_endpgm", 0));
    words
}

/// A deterministic stream of numbers.
struct Numbers(u64);

impl Numbers {
    /// The next 32 bits.
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 >> 32).unwrap()
    }

    /// A float in `low..high`.
    fn float(&mut self, low: f32, high: f32) -> f32 {
        let unit = f32::from(u16::try_from(self.next() >> 16).unwrap()) / 65536.0;
        low + (high - low) * unit
    }

    /// One of `choices`.
    fn pick<T: Copy>(&mut self, choices: &[T]) -> T {
        choices[usize::try_from(self.next()).unwrap() % choices.len()]
    }

    /// One of three axes.
    fn axis(&mut self) -> usize {
        usize::try_from(self.next() % 3).unwrap()
    }
}

/// A 32-bit box node's dwords: four children, then four boxes.
fn box32(children: [u32; 4], bounds: [[f32; 6]; 4]) -> Vec<u32> {
    let mut words = children.to_vec();
    words.extend(bounds.iter().flatten().map(|value| value.to_bits()));
    words.resize(32, 0);
    words
}

/// A 16-bit box node's dwords from 16-bit float bounds.
fn box16(children: [u32; 4], bounds: [[u16; 6]; 4]) -> Vec<u32> {
    let mut words = children.to_vec();
    let halves: Vec<u16> = bounds.iter().flatten().copied().collect();
    words.extend(
        halves
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(pair[1]) << 16),
    );
    words.resize(16, 0);
    words
}

/// A triangle node's dwords: five vertices and the dword of vertex bytes.
fn triangles(vertices: [[f32; 3]; 5], weighed: u32) -> Vec<u32> {
    let mut words: Vec<u32> = vertices
        .iter()
        .flatten()
        .map(|value| value.to_bits())
        .collect();
    words.push(weighed);
    words
}

/// A cube around `center` reaching `size` each way.
fn cube(center: [f32; 3], size: f32) -> [f32; 6] {
    [
        center[0] - size,
        center[1] - size,
        center[2] - size,
        center[0] + size,
        center[1] + size,
        center[2] + size,
    ]
}

/// The hand-made nodes and the kinds their pointers name: boxes ahead,
/// behind, inside and touching, an empty slot, a box switched off, a
/// missing child, 16-bit boxes of NaN and infinities, the split square and
/// triangles with a NaN and edge-on.
fn fixed_nodes() -> Vec<(Vec<u32>, Vec<u32>)> {
    let up = f32::INFINITY;
    let down = f32::NEG_INFINITY;
    let empty = [up, up, up, down, down, down];
    let off = [f32::NAN, 0.0, 0.0, 1.0, 1.0, 1.0];
    let flat = [
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [2.0, 0.0, 1.0],
        [0.0, 1.0, f32::NAN],
        [3.0, 3.0, 1.0],
    ];
    vec![
        (
            box32(
                [0x105, 0x20C, 0x304, 0x400],
                [
                    cube([3.0, 0.0, 0.0], 1.0),
                    cube([1.5, 0.0, 0.0], 0.5),
                    cube([0.0, 4.0, 0.0], 1.0),
                    cube([2.0, 0.0, 0.0], 0.25),
                ],
            ),
            vec![5],
        ),
        (
            box32(
                [0x500, NONE, 0x704, 0x808],
                [
                    cube([0.0; 3], 1.0),
                    empty,
                    off,
                    [0.0, -1.0, -1.0, 0.0, 1.0, 1.0],
                ],
            ),
            vec![5],
        ),
        (
            box32(
                [0x900, 0xA00, 0xB00, 0xC00],
                [
                    cube([-2.0, 0.0, 0.0], 1.0),
                    cube([1.0, 1.0, 1.0], 0.0),
                    cube([0.0, 0.0, 5.0], 2.0),
                    cube([0.5, -0.5, 0.25], 3.0),
                ],
            ),
            vec![5],
        ),
        (
            box16(
                [0x111, 0x222, NONE, 0x444],
                [
                    [0x7E00, 0, 0, 0x3C00, 0x3C00, 0x3C00],
                    [0xBC00, 0xBC00, 0xBC00, 0x3C00, 0x3C00, 0x3C00],
                    [0, 0, 0, 0x3C00, 0x3C00, 0x3C00],
                    [0xFC00, 0xFC00, 0xFC00, 0x7C00, 0x7C00, 0x7C00],
                ],
            ),
            vec![4],
        ),
        (triangles(SQUARE, 0x0900_0009), vec![0, 1, 2, 3]),
        (triangles(flat, 0x0004_0908), vec![0, 1, 2, 3]),
    ]
}

/// The nodes of the test memory from its start, and each node's place and
/// the kinds its pointers name: the hand-made ones and seeded ones.
fn nodes(numbers: &mut Numbers) -> (Vec<u32>, Vec<(u32, Vec<u32>)>) {
    let mut made = fixed_nodes();
    for _ in 0..6 {
        let bounds: [[f32; 6]; 4] = std::array::from_fn(|_| {
            let center = [
                numbers.float(-4.0, 4.0),
                numbers.float(-4.0, 4.0),
                numbers.float(-4.0, 4.0),
            ];
            cube(center, numbers.float(0.0, 2.0))
        });
        let children = std::array::from_fn(|slot| {
            let own = 0x1000 + 8 * u32::try_from(slot).unwrap();
            numbers.pick(&[NONE, own, 0x2004, 0x3005])
        });
        made.push((box32(children, bounds), vec![5]));
        made.push((
            box16(children, bounds.map(|bound| bound.map(half_of))),
            vec![4],
        ));
        let vertices = std::array::from_fn(|_| {
            [
                numbers.float(-3.0, 3.0),
                numbers.float(-3.0, 3.0),
                numbers.float(-3.0, 3.0),
            ]
        });
        made.push((triangles(vertices, numbers.next()), vec![0, 1, 2, 3, 6, 7]));
    }
    let mut memory = Vec::new();
    let mut placed = Vec::new();
    for (words, kinds) in made {
        placed.push((u32::try_from(memory.len() * 4).unwrap(), kinds));
        memory.extend(&words);
        memory.resize(memory.len().next_multiple_of(16), 0);
    }
    (memory, placed)
}

/// A square in the plane z = 2 split along its diagonal from (-1, -1) to
/// (1, 1) into triangles 0 and 3.
const SQUARE: [[f32; 3]; 5] = [
    [-1.0, -1.0, 2.0],
    [1.0, -1.0, 2.0],
    [1.0, 1.0, 2.0],
    [0.0, 3.0, 2.0],
    [-1.0, 1.0, 2.0],
];

/// A ray for a test lane: from near the origin, aimed at `toward` three
/// times in four when there is one, else often along an axis or with a
/// zero, a negative zero or a NaN in its direction.
fn ray(numbers: &mut Numbers, toward: Option<[f32; 3]>) -> Ray {
    let origin: [f32; 3] = std::array::from_fn(|_| {
        let anywhere = numbers.float(-5.0, 5.0);
        numbers.pick(&[0.0, anywhere, 1.0, -1.0])
    });
    let mut direction: [f32; 3] = std::array::from_fn(|_| numbers.float(-1.0, 1.0));
    match (toward, numbers.next() % 8) {
        (Some(point), 0..=5) => direction = std::array::from_fn(|axis| point[axis] - origin[axis]),
        (_, 0) => direction = [1.0, 0.0, 0.0],
        (_, 1) => direction[numbers.axis()] = 0.0,
        (_, 2) => direction[numbers.axis()] = -0.0,
        (_, 3) => direction = [0.0, 0.0, numbers.pick(&[1.0, -1.0])],
        (_, 4) => direction[numbers.axis()] = f32::NAN,
        _ => {}
    }
    let inverse = direction.map(|value| 1.0 / value);
    let short = numbers.float(0.0, 6.0);
    let extent = numbers.pick(&[f32::INFINITY, 100.0, short, 0.0]);
    Ray {
        extent,
        origin,
        direction,
        inverse,
    }
}

/// The sixteen operand dwords of `pointer` and `ray` for `name`, the
/// direction and inverse as 16-bit floats with `a16`.
fn operands(name: &str, pointer: u64, ray: &Ray, a16: bool) -> [u32; 16] {
    let mut words = vec![u32::try_from(pointer & 0xFFFF_FFFF).unwrap()];
    if name == "image_bvh64_intersect_ray" {
        words.push(u32::try_from(pointer >> 32).unwrap());
    }
    words.push(ray.extent.to_bits());
    words.extend(ray.origin.map(f32::to_bits));
    if a16 {
        let halves: Vec<u16> = ray
            .direction
            .iter()
            .chain(&ray.inverse)
            .map(|&value| half_of(value))
            .collect();
        words.extend(
            halves
                .chunks(2)
                .map(|pair| u32::from(pair[0]) | u32::from(pair[1]) << 16),
        );
    } else {
        words.extend(ray.direction.map(f32::to_bits));
        words.extend(ray.inverse.map(f32::to_bits));
    }
    words.resize(16, 0);
    words.try_into().unwrap()
}

/// The ray `operands` hold, as the instruction reads them.
fn read_back(name: &str, operands: &[u32; 16], a16: bool) -> Ray {
    let at = usize::from(name == "image_bvh64_intersect_ray");
    let float = |index: usize| f32::from_bits(operands[at + index]);
    let half = |index: usize| widened(half_bits(operands[at + 5 + index / 2], index % 2 == 1));
    let (direction, inverse) = if a16 {
        ([half(0), half(1), half(2)], [half(3), half(4), half(5)])
    } else {
        (
            [float(5), float(6), float(7)],
            [float(8), float(9), float(10)],
        )
    };
    Ray {
        extent: float(1),
        origin: [float(2), float(3), float(4)],
        direction,
        inverse,
    }
}

/// Runs waves of node test `name` over every node of a seeded scene, eight
/// lanes a node, and compares each lane's answer with the model's. With
/// `in_pointers` the structure's address is in the pointers and the
/// descriptor's base is zero, as the 64-bit form allows.
fn check(name: &str, a16: bool, sort: bool, in_pointers: bool) {
    let seed = 0x9E37_79B9_7F4A_7C15 ^ u64::from(a16) << 3 ^ u64::from(sort) << 5;
    let mut numbers = Numbers(seed);
    let (node_words, placed) = nodes(&mut numbers);
    let structure = u64::from(BASE);
    let base = if in_pointers { 0 } else { structure };
    let descriptor = [
        u32::try_from(base >> 8 & 0xFFFF_FFFF).unwrap(),
        u32::try_from(base >> 40).unwrap() | if sort { SORT } else { 0 },
        0,
        BARYCENTRICS,
    ];
    let words = program(name, descriptor, a16);
    let program = compute(&words, true, 64, 0);
    let targets: Vec<(u32, u32)> = placed
        .iter()
        .flat_map(|(at, kinds)| kinds.iter().map(move |&kind| (*at, kind)))
        .collect();
    let mut entered = [0_usize; 3];
    let operand_start = usize::try_from(OPERANDS / 4).unwrap();
    let answer_start = usize::try_from(ANSWERS / 4).unwrap();
    for round in 0..targets.len().div_ceil(8) {
        let mut memory = vec![0_u32; MEMORY_WORDS];
        memory[..node_words.len()].copy_from_slice(&node_words);
        let mut expected = Vec::new();
        for lane in 0..64 {
            let (at, kind) = targets[(round * 8 + lane / 8) % targets.len()];
            let place = if in_pointers {
                structure + u64::from(at)
            } else {
                u64::from(at)
            };
            let pointer = place >> 6 << 3 | u64::from(kind);
            let first = usize::try_from(at / 4).unwrap();
            let node: [u32; 32] =
                std::array::from_fn(|index| node_words.get(first + index).copied().unwrap_or(0));
            let toward = aim(&node, kind, &mut numbers);
            let lane_operands = operands(name, pointer, &ray(&mut numbers, toward), a16);
            let start = operand_start + 16 * lane;
            memory[start..start + 16].copy_from_slice(&lane_operands);
            let read = read_back(name, &lane_operands, a16);
            let want = answer(&node, kind, &read, sort);
            if kind < 4 {
                entered[0] += usize::from(want[0] != f32::INFINITY.to_bits());
            } else if kind < 6 {
                let count = want.iter().filter(|&&child| child != NONE).count();
                entered[1] += usize::from(count >= 1);
                entered[2] += usize::from(count >= 2);
            }
            expected.push((want, at, kind, read));
        }
        let Some(found) = run(&program, 1, &[BASE, 0], &memory) else {
            return;
        };
        for (lane, (want, at, kind, read)) in expected.iter().enumerate() {
            let start = answer_start + 4 * lane;
            assert_eq!(
                found[start..start + 4],
                want[..],
                "{name} a16={a16} sort={sort} lane {lane}: node at {at:#x} kind {kind}, {read:?}"
            );
        }
    }
    assert!(
        entered[0] >= 16 && entered[1] >= 16 && entered[2] >= 4,
        "too few hits to compare: triangles {}, boxes {}, several boxes {}",
        entered[0],
        entered[1],
        entered[2]
    );
}

/// The 32-bit form answers as the model does, sorted and not.
#[test]
fn tests_nodes_by_32_bit_pointers() {
    for sort in [true, false] {
        check("image_bvh_intersect_ray", false, sort, false);
    }
}

/// The 64-bit form answers as the model does, with the structure's address
/// in the descriptor or in the pointers.
#[test]
fn tests_nodes_by_64_bit_pointers() {
    for in_pointers in [false, true] {
        check("image_bvh64_intersect_ray", false, true, in_pointers);
    }
}

/// The 16-bit operand forms answer as the model does with the direction
/// and inverse widened.
#[test]
fn tests_nodes_with_16_bit_directions() {
    check("image_bvh_intersect_ray", true, true, false);
    check("image_bvh64_intersect_ray", true, false, true);
}

/// A ray through the edge two triangles share hits at least one of them,
/// and the instance and procedural kinds answer all ones.
#[test]
fn shared_edges_are_watertight() {
    let mut words = [0_u32; 32];
    words[..16].copy_from_slice(&triangles(SQUARE, 0x0900_0009));
    for step in 0..=40_u8 {
        let along = -1.0 + 0.05 * f32::from(step);
        let direction = [along, along, 2.0];
        let ray = Ray {
            extent: f32::INFINITY,
            origin: [0.0; 3],
            direction,
            inverse: direction.map(|value| 1.0 / value),
        };
        let hit = |kind: u32| answer(&words, kind, &ray, true)[0] != f32::INFINITY.to_bits();
        assert!(
            hit(0) || hit(3),
            "a ray through ({along}, {along}) missed both halves"
        );
    }
    let ray = Ray {
        extent: 1.0,
        origin: [0.0; 3],
        direction: [0.0, 0.0, 1.0],
        inverse: [f32::INFINITY, f32::INFINITY, 1.0],
    };
    assert_eq!(answer(&words, 6, &ray, true), [NONE; 4]);
    assert_eq!(answer(&words, 7, &ray, false), [NONE; 4]);
}

/// The test's 16-bit conversion rounds to nearest, ties to even, and
/// overflows to infinity.
#[test]
fn halves_round_to_nearest_even() {
    assert_eq!(half_of(1.0), 0x3C00);
    assert_eq!(half_of(-2.0), 0xC000);
    assert_eq!(half_of(65504.0), 0x7BFF);
    assert_eq!(half_of(65520.0), 0x7C00);
    assert_eq!(half_of(2.0_f32.powi(-24)), 0x0001);
    assert_eq!(half_of(2.0_f32.powi(-25)), 0x0000);
    assert_eq!(half_of(1.0 + 2.0_f32.powi(-11)), 0x3C00);
    assert_eq!(half_of(1.0 + 3.0 * 2.0_f32.powi(-11)), 0x3C02);
    for bits in [0x0001_u16, 0x03FF, 0x0400, 0x3555, 0x7BFF, 0xFBFF] {
        assert_eq!(half_of(widened(bits)), bits);
    }
}

/// With the structures never built, every node test misses and reads
/// nothing: a box node enters no child, and a node of any other kind
/// answers the triangle miss.
#[test]
fn misses_every_node_without_structures() {
    super::MISSING.with(|missing| missing.set(true));
    let words = program("image_bvh_intersect_ray", [0, 0, 0, BARYCENTRICS], false);
    let program = compute(&words, true, 64, 0);
    let mut memory = vec![0_u32; MEMORY_WORDS];
    let operand_start = usize::try_from(OPERANDS / 4).unwrap();
    for lane in 0..64_u32 {
        let start = operand_start + 16 * usize::try_from(lane).unwrap();
        memory[start] = 0x40 | (lane % 8);
        memory[start + 1] = 1.0_f32.to_bits();
    }
    let found = run(&program, 1, &[BASE, 0], &memory);
    super::MISSING.with(|missing| missing.set(false));
    let Some(found) = found else {
        return;
    };
    let answer_start = usize::try_from(ANSWERS / 4).unwrap();
    for lane in 0..64_u32 {
        let want = if matches!(lane % 8, 4 | 5) {
            [NONE; 4]
        } else {
            [f32::INFINITY.to_bits(), 1.0_f32.to_bits(), 0, 0]
        };
        let start = answer_start + 4 * usize::try_from(lane).unwrap();
        assert_eq!(found[start..start + 4], want[..], "lane {lane}");
    }
}
