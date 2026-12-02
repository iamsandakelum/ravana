//! The node test's behaviour cases, numbered after the spec's.

use super::{Descriptor, Kind, MISS, NONE, Ray, answer, widen};
use crate::encode::Random;

/// A triangle in z = 5 running clockwise seen from the origin.
const TRIANGLE: [[f32; 3]; 3] = [[0.0, -2.0, 5.0], [-2.0, 2.0, 5.0], [2.0, 2.0, 5.0]];

/// The node vertices of the corners of triangles 0 to 3.
const MAPS: [[usize; 3]; 4] = [[0, 1, 2], [1, 3, 2], [2, 3, 4], [2, 4, 0]];

/// The six ways to put a triangle's vertices in its corners: the corner of
/// the unweighted one, then I's, then J's.
const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// A ray from `origin` along `direction` reaching `extent`, its inverse
/// worked out as a program does.
fn ray(origin: [f32; 3], direction: [f32; 3], extent: f32) -> Ray {
    Ray {
        extent,
        origin,
        direction,
        inverse: direction.map(|value| 1.0 / value),
    }
}

/// The ray the cases asking for unequal weights use: from beside the
/// origin along z, hitting `TRIANGLE` at weights 2.5 and 6.5 over 16.
fn aside() -> Ray {
    ray([0.5, 0.25, 0.0], [0.0, 0.0, 1.0], f32::INFINITY)
}

/// `values` as dwords.
fn bits(values: [f32; 4]) -> [u32; 4] {
    values.map(f32::to_bits)
}

/// A box node with 32-bit bounds holding `children` and their `boxes`,
/// each min x, y, z then max x, y, z.
fn box32(children: [u32; 4], boxes: [[f32; 6]; 4]) -> [u32; 32] {
    let mut node = [0; 32];
    node[..4].copy_from_slice(&children);
    for (at, value) in boxes.iter().flatten().enumerate() {
        node[4 + at] = value.to_bits();
    }
    node
}

/// A box node with 16-bit bounds holding `children` and their `boxes`:
/// half h in dword 4 + h / 2, the low half first.
fn box16(children: [u32; 4], boxes: [[u16; 6]; 4]) -> [u32; 32] {
    let mut node = [0; 32];
    node[..4].copy_from_slice(&children);
    for (half, &value) in boxes.iter().flatten().enumerate() {
        node[4 + half / 2] |= u32::from(value) << (16 * (half % 2));
    }
    node
}

/// The bounds of a cube reaching `size` from `center` along each axis.
fn cube(center: [f32; 3], size: f32) -> [f32; 6] {
    let [x, y, z] = center;
    [x - size, y - size, z - size, x + size, y + size, z + size]
}

/// A triangle node holding `vertices` and the id bytes `ids`.
fn triangles(vertices: [[f32; 3]; 5], ids: u32) -> [u32; 32] {
    let mut node = [0; 32];
    for (at, value) in vertices.iter().flatten().enumerate() {
        node[at] = value.to_bits();
    }
    node[15] = ids;
    node
}

/// A triangle node holding `TRIANGLE` as triangle `index`, its vertices in
/// the corners `order` names and its id byte naming them; every other
/// vertex is NaN and every other id byte `others`.
fn placed(index: usize, order: [usize; 3], others: u8) -> [u32; 32] {
    let mut vertices = [[f32::NAN; 3]; 5];
    for (corner, vertex) in order.into_iter().zip(TRIANGLE) {
        vertices[MAPS[index][corner]] = vertex;
    }
    let mut ids = [others; 4];
    ids[index] = u8::try_from(order[1] | (order[2] << 2)).unwrap();
    triangles(vertices, u32::from_le_bytes(ids))
}

/// A random half: one in sixteen a zero, a subnormal, an infinity or a
/// NaN, the rest of either sign between 1/16 and 64.
fn half(random: &mut Random) -> u16 {
    if random.below(16) == 0 {
        return random.pick(&[0x0000, 0x8000, 0x0001, 0x83FF, 0x7C00, 0xFC00, 0x7E00]);
    }
    let sign = random.pick(&[0, 0x8000]);
    sign | ((11 + random.below(10)) << 10) | random.below(0x400)
}

/// Random 16-bit bounds, the smaller of each axis's two halves as its
/// min.
fn halves(random: &mut Random) -> [u16; 6] {
    let axes: [(u16, u16); 3] = std::array::from_fn(|_| {
        let (low, high) = (half(random), half(random));
        if widen(high) < widen(low) {
            (high, low)
        } else {
            (low, high)
        }
    });
    let [x, y, z] = axes;
    [x.0, y.0, z.0, x.1, y.1, z.1]
}

/// Case 73: pointers name 64-byte units past the descriptor's base, which
/// counts 256-byte units in dword 0 and the low byte of dword 1; bit 31 of
/// dword 1 asks for sorting.
#[test]
fn pointers_name_nodes() {
    let structure: u64 = 0x12_3456_7800;
    let pointer = ((structure >> 8) << 5) + ((0x40 >> 3) | 5);
    let unbased = Descriptor::of([0; 4]);
    let node = unbased.node(pointer);
    assert_eq!((node.address, node.kind), (structure + 0x40, Kind::Box32));
    assert!(!unbased.sort);
    let node = Descriptor::of([0x1234_5678, 0, 0, 0]).node(13);
    assert_eq!((node.address, node.kind), (structure + 0x40, Kind::Box32));
    let high = Descriptor::of([0xAB12_3456, 0x7F78, 0, 0]);
    assert_eq!(high.base, 0x78AB_1234_5600);
    assert!(!high.sort);
    let node = high.node(13);
    assert_eq!((node.address, node.kind), (0x78AB_1234_5640, Kind::Box32));
    let node = unbased.node((0x78AB_1234_5600 >> 3) | 4);
    assert_eq!((node.address, node.kind), (0x78AB_1234_5600, Kind::Box16));
    let sorted = Descriptor::of([0, 0x8000_0001, 0, 0]);
    assert!(sorted.sort);
    let node = sorted.node(8);
    assert_eq!(
        (node.address, node.kind),
        ((1 << 40) + 64, Kind::Triangle(0))
    );
}

/// Case 74: halves widen exactly, subnormals, infinities, NaN and -0
/// included, and every pattern agrees with its value worked out in double
/// precision.
#[test]
fn widens_halves_exactly() {
    let cases = [
        (0x3C00, 0x3F80_0000),
        (0xC000, 0xC000_0000),
        (0x7C00, 0x7F80_0000),
        (0xFC00, 0xFF80_0000),
        (0x0001, 0x3380_0000),
        (0x8001, 0xB380_0000),
        (0x03FF, 0x387F_C000),
        (0x7BFF, 0x477F_E000),
        (0x8000, 0x8000_0000),
    ];
    for (half, single) in cases {
        assert_eq!(widen(half).to_bits(), single, "{half:#06x}");
    }
    for half in 0..=u16::MAX {
        let exponent = i32::from((half >> 10) & 0x1F);
        let fraction = half & 0x3FF;
        if exponent == 31 && fraction != 0 {
            assert!(widen(half).is_nan(), "{half:#06x}");
            continue;
        }
        let magnitude = match exponent {
            0 => f64::from(fraction) * 2_f64.powi(-24),
            31 => f64::INFINITY,
            _ => f64::from(1024 + fraction) * 2_f64.powi(exponent - 25),
        };
        let value = if half & 0x8000 == 0 {
            magnitude
        } else {
            -magnitude
        };
        assert_eq!(
            f64::from(widen(half)).to_bits(),
            value.to_bits(),
            "{half:#06x}"
        );
    }
}

/// Case 75: children come nearest first and misses last, or in child
/// order when not sorted; a box is entered only before the extent, and
/// none behind the ray.
#[test]
fn sorts_children_nearest_first() {
    let node = box32(
        [8, 16, 24, 32],
        [
            cube([30.0, 0.0, 0.0], 1.0),
            cube([10.0, 0.0, 0.0], 1.0),
            cube([10.0, 5.0, 0.0], 1.0),
            cube([20.0, 0.0, 0.0], 1.0),
        ],
    );
    let ahead = |extent, sort| {
        answer(
            Kind::Box32,
            &node,
            &ray([0.0; 3], [1.0, 0.0, 0.0], extent),
            sort,
        )
    };
    assert_eq!(ahead(f32::INFINITY, true), [16, 32, 8, NONE]);
    assert_eq!(ahead(f32::INFINITY, false), [8, 16, NONE, 32]);
    assert_eq!(ahead(19.5, true), [16, 32, NONE, NONE]);
    assert_eq!(ahead(19.0, true), [16, NONE, NONE, NONE]);
    let back = ray([0.0; 3], [-1.0, 0.0, 0.0], f32::INFINITY);
    assert_eq!(answer(Kind::Box32, &node, &back, true), [NONE; 4]);
}

/// Case 76: a ray starting inside a box enters it first, even when the
/// extent ends before any other box.
#[test]
fn enters_the_box_around_the_origin() {
    let node = box32(
        [16, 24, 8, NONE],
        [
            cube([5.0, 0.0, 0.0], 1.0),
            cube([-5.0, 0.0, 0.0], 1.0),
            cube([0.0; 3], 1.0),
            cube([0.0; 3], 1.0),
        ],
    );
    let ahead = |extent| {
        answer(
            Kind::Box32,
            &node,
            &ray([0.0; 3], [1.0, 0.0, 0.0], extent),
            true,
        )
    };
    assert_eq!(ahead(f32::INFINITY), [8, 16, NONE, NONE]);
    assert_eq!(ahead(1e-6), [8, NONE, NONE, NONE]);
}

/// Case 77: a ray along an axis has infinite inverses, clamped so no face
/// it runs along makes a NaN: along the bottom face it hits, along the top
/// face and outside it misses, and a -0 direction still hits inside. A NaN
/// inverse counts as the negative bound, swapping the faces.
#[test]
fn runs_along_faces() {
    let node = box32([8, NONE, NONE, NONE], [cube([0.0; 3], 1.0); 4]);
    let from = |y: f32, direction: [f32; 3]| {
        let along = ray([-5.0, y, 0.0], direction, f32::INFINITY);
        answer(Kind::Box32, &node, &along, true)[0]
    };
    assert_eq!(from(-1.0, [1.0, 0.0, 0.0]), 8);
    assert_eq!(from(1.0, [1.0, 0.0, 0.0]), NONE);
    assert_eq!(from(3.0, [1.0, 0.0, 0.0]), NONE);
    assert_eq!(from(0.0, [1.0, -0.0, 0.0]), 8);
    let unknown = |y: f32| {
        let along = Ray {
            inverse: [1.0, f32::NAN, f32::INFINITY],
            ..ray([-5.0, y, 0.0], [1.0, 0.0, 0.0], f32::INFINITY)
        };
        answer(Kind::Box32, &node, &along, true)[0]
    };
    assert_eq!(unknown(-1.0), NONE);
    assert_eq!(unknown(1.0), 8);
}

/// Case 78: a box whose min x is NaN is off, a NaN elsewhere only drops
/// out of its min or max, and a missing child stays missing whatever its
/// box.
#[test]
fn skips_nan_boxes_and_missing_children() {
    let mut off = cube([5.0, 0.0, 0.0], 1.0);
    off[0] = f32::NAN;
    let mut thin = cube([7.0, 0.0, 0.0], 1.0);
    thin[3] = f32::NAN;
    let node = box32(
        [8, NONE, 24, 32],
        [
            off,
            cube([5.0, 0.0, 0.0], 1.0),
            thin,
            cube([3.0, 0.0, 0.0], 1.0),
        ],
    );
    let ahead = ray([0.0; 3], [1.0, 0.0, 0.0], f32::INFINITY);
    assert_eq!(
        answer(Kind::Box32, &node, &ahead, true),
        [32, 24, NONE, NONE]
    );
    assert_eq!(
        answer(Kind::Box32, &node, &ahead, false),
        [NONE, NONE, 24, 32]
    );
}

/// Case 79: children entered at the same distance keep their order.
#[test]
fn keeps_ties_in_child_order() {
    let near = cube([3.0, 0.0, 0.0], 1.0);
    let far = cube([5.0, 0.0, 0.0], 1.0);
    let ahead = ray([0.0; 3], [1.0, 0.0, 0.0], f32::INFINITY);
    let same = box32([8, 16, 24, 32], [near; 4]);
    assert_eq!(answer(Kind::Box32, &same, &ahead, true), [8, 16, 24, 32]);
    let pairs = box32([8, 16, 24, 32], [far, near, far, near]);
    assert_eq!(answer(Kind::Box32, &pairs, &ahead, true), [16, 32, 8, 24]);
}

/// Case 80: box 1's halves are read from dwords 7 to 9, its min x low in
/// dword 7 and its max z high in dword 9.
#[test]
fn reads_halves_in_place() {
    let mut node = [0; 32];
    node[..4].copy_from_slice(&[NONE, 13, NONE, NONE]);
    node[7] = 0xBC00_3C00;
    node[8] = 0x4000_BC00;
    node[9] = 0x3C00_3C00;
    let enters = |origin: [f32; 3], direction: [f32; 3]| {
        let along = ray(origin, direction, f32::INFINITY);
        answer(Kind::Box16, &node, &along, false) == [NONE, 13, NONE, NONE]
    };
    let across = [-1.5, 0.0, 1.5];
    for (row, x) in [0.5, 1.5, 2.5].into_iter().enumerate() {
        for (column, y) in across.into_iter().enumerate() {
            let inside = row == 1 && column == 1;
            assert_eq!(enters([x, y, -5.0], [0.0, 0.0, 1.0]), inside, "{x} {y}");
        }
    }
    for (row, z) in across.into_iter().enumerate() {
        assert_eq!(enters([-5.0, 0.0, z], [1.0, 0.0, 0.0]), row == 1, "{z}");
    }
}

/// Case 80: over random boxes of halves, some of them zeros, subnormals,
/// infinities or NaNs, and rays aimed near them, a 16-bit node answers as
/// the 32-bit node of its widened bounds, sorted or not.
#[test]
fn tests_halves_as_their_widened_values() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut entered = 0;
    for _ in 0..4_096 {
        let bounds: [[u16; 6]; 4] = std::array::from_fn(|_| halves(&mut random));
        let widened = bounds.map(|bounds| bounds.map(widen));
        let children = [8, 16, 24, 32].map(|child| if random.below(8) == 0 { NONE } else { child });
        let target = widened[random.below(4)];
        let origin = [(); 3].map(|()| random.between(-80.0, 80.0));
        let direction: [f32; 3] = std::array::from_fn(|axis| {
            f32::midpoint(target[axis], target[3 + axis]) + random.between(-1.0, 1.0) - origin[axis]
        });
        let extent = if random.below(2) == 0 {
            f32::INFINITY
        } else {
            random.between(0.0, 200.0)
        };
        let along = ray(origin, direction, extent);
        for sort in [false, true] {
            let narrow = answer(Kind::Box16, &box16(children, bounds), &along, sort);
            let wide = answer(Kind::Box32, &box32(children, widened), &along, sort);
            assert_eq!(narrow, wide, "{bounds:x?} {along:?}");
            entered += usize::from(sort && narrow != [NONE; 4]);
        }
    }
    assert!(entered > 1_000, "{entered} entered");
}

/// Case 81: a triangle clockwise in front hits at t / det = 5 with both
/// weights a quarter and a positive denominator; from behind it hits with
/// a negative one; a longer direction gives a shorter distance; it misses
/// beside, behind, edge on, collinear, with a NaN vertex and with no
/// direction; the extent is not tested.
#[test]
fn hits_triangles_in_front() {
    let [a, b, c] = TRIANGLE;
    let node = triangles([a, b, c, [0.0; 3], [0.0; 3]], 0x09);
    let test = |node: &[u32; 32], origin, direction, extent| {
        answer(
            Kind::Triangle(0),
            node,
            &ray(origin, direction, extent),
            false,
        )
    };
    let far = f32::INFINITY;
    let front = bits([80.0, 16.0, 4.0, 4.0]);
    assert_eq!(test(&node, [0.0; 3], [0.0, 0.0, 1.0], far), front);
    assert_eq!(
        test(&node, [0.0, 0.0, 10.0], [0.0, 0.0, -1.0], far),
        bits([-80.0, -16.0, -4.0, -4.0])
    );
    assert_eq!(
        test(&node, [0.0; 3], [0.0, 0.0, 4.0], far),
        bits([20.0, 16.0, 4.0, 4.0])
    );
    assert_eq!(test(&node, [0.0; 3], [0.0, 0.0, 1.0], 1.0), front);
    assert_eq!(test(&node, [10.0, 0.0, 0.0], [0.0, 0.0, 1.0], far), MISS);
    assert_eq!(test(&node, [0.0, 0.0, 10.0], [0.0, 0.0, 1.0], far), MISS);
    assert_eq!(test(&node, [-10.0, 0.0, 5.0], [1.0, 0.0, 0.0], far), MISS);
    assert_eq!(test(&node, [0.0; 3], [0.0; 3], far), MISS);
    let line = [[0.0, -2.0, 5.0], [0.0, 0.0, 5.0], [0.0, 2.0, 5.0]];
    let collinear = triangles([line[0], line[1], line[2], [0.0; 3], [0.0; 3]], 0x09);
    assert_eq!(test(&collinear, [0.0; 3], [0.0, 0.0, 1.0], far), MISS);
    let broken = triangles([[f32::NAN, -2.0, 5.0], b, c, [0.0; 3], [0.0; 3]], 0x09);
    assert_eq!(test(&broken, [0.0; 3], [0.0, 0.0, 1.0], far), MISS);
}

/// Case 82: of 81 × 3 × 3 rays through the diagonal a square's two
/// triangles share, from three origins at three lengths, none misses both,
/// and every hit faces front at t / det = 4 / dz.
#[test]
fn leaves_no_gap_along_shared_edges() {
    let corners = [
        [-1.0, -1.0, 4.0],
        [1.0, -1.0, 4.0],
        [1.0, 1.0, 4.0],
        [f32::NAN; 3],
        [-1.0, 1.0, 4.0],
    ];
    let node = triangles(corners, 0x0600_0006);
    let mut hits = 0;
    for origin in [[0.0, 0.0, 0.0], [-20.0, 3.0, 0.0], [2.0, -30.0, 0.0]] {
        for length in [0.25, 1.0, 7.0] {
            for step in -40_i16..=40 {
                let along = f32::from(step) / 41.0;
                let point = [along, along, 4.0];
                let direction: [f32; 3] =
                    std::array::from_fn(|axis| (point[axis] - origin[axis]) * length);
                let towards = ray(origin, direction, f32::INFINITY);
                let found =
                    [0, 3].map(|index| answer(Kind::Triangle(index), &node, &towards, false));
                assert!(found != [MISS; 2], "{towards:?}");
                for [t, det, _, _] in found.into_iter().filter(|&hit| hit != MISS) {
                    let (t, det) = (f32::from_bits(t), f32::from_bits(det));
                    let expected = 4.0 / direction[2];
                    assert!(det > 0.0, "{towards:?}");
                    assert!((t / det - expected).abs() <= expected * 1e-4, "{towards:?}");
                    hits += 1;
                }
            }
        }
    }
    assert!(hits >= 81 * 9, "{hits} hits");
}

/// Case 83: the id byte says which stored vertex each weight is for: all
/// six orders give the same answer, and bit 7 changes nothing.
#[test]
fn id_byte_names_the_weighted_vertices() {
    let expected = bits([80.0, 16.0, 2.5, 6.5]);
    for order in ORDERS {
        let mut node = placed(0, order, 0x81);
        assert_eq!(
            answer(Kind::Triangle(0), &node, &aside(), false),
            expected,
            "{order:?}"
        );
        node[15] |= 0x80;
        assert_eq!(
            answer(Kind::Triangle(0), &node, &aside(), false),
            expected,
            "{order:?}"
        );
    }
}

/// Case 84: triangles 1 to 3 take their vertices by their own maps and
/// their own id bytes.
#[test]
fn triangles_take_their_own_vertices() {
    let expected = bits([80.0, 16.0, 2.5, 6.5]);
    for index in 1_u8..4 {
        for order in ORDERS {
            let node = placed(usize::from(index), order, 0x81);
            let found = answer(Kind::Triangle(index), &node, &aside(), false);
            assert_eq!(found, expected, "{index} {order:?}");
        }
    }
}

/// Case 85: instance and procedural nodes answer the triangle miss, a
/// missing child's pointer among them.
#[test]
fn instance_and_procedural_nodes_miss() {
    let [a, b, c] = TRIANGLE;
    let node = triangles([a, b, c, a, b], 0x09);
    let ahead = ray([0.0; 3], [0.0, 0.0, 1.0], f32::INFINITY);
    assert_eq!(
        answer(Kind::of(0), &node, &ahead, true),
        bits([80.0, 16.0, 4.0, 4.0])
    );
    assert_eq!(Kind::of(6), Kind::Instance);
    assert_eq!(Kind::of(u64::from(NONE)), Kind::Procedural);
    for kind in [Kind::Instance, Kind::Procedural] {
        assert_eq!(answer(kind, &node, &ahead, true), MISS);
    }
}

/// Case 86: turning the axes round and flipping two of them changes
/// neither the distance, the weights nor the facing, from either side.
#[test]
fn turns_keep_the_answer() {
    let flips = [
        [1.0, 1.0, 1.0],
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, -1.0],
        [1.0, -1.0, -1.0],
    ];
    for shift in 0..3 {
        for flip in flips {
            let turn = |point: [f32; 3]| -> [f32; 3] {
                std::array::from_fn(|axis| flip[axis] * point[(axis + shift) % 3])
            };
            let [a, b, c] = TRIANGLE.map(turn);
            let node = triangles([a, b, c, [f32::NAN; 3], [f32::NAN; 3]], 0x09);
            let front = ray(turn([0.5, 0.25, 0.0]), turn([0.0, 0.0, 1.0]), f32::INFINITY);
            let back = ray(
                turn([0.5, 0.25, 10.0]),
                turn([0.0, 0.0, -1.0]),
                f32::INFINITY,
            );
            assert_eq!(
                answer(Kind::Triangle(0), &node, &front, false),
                bits([80.0, 16.0, 2.5, 6.5]),
                "{shift} {flip:?}"
            );
            assert_eq!(
                answer(Kind::Triangle(0), &node, &back, false),
                bits([-80.0, -16.0, -2.5, -6.5]),
                "{shift} {flip:?}"
            );
        }
    }
}

/// Case 87: an empty slot, no child over inverted infinite bounds, comes
/// after every child the ray enters, in either width.
#[test]
fn empty_slots_come_last() {
    let infinity = f32::INFINITY;
    let empty = [
        infinity, infinity, infinity, -infinity, -infinity, -infinity,
    ];
    let ahead = ray([0.0; 3], [1.0, 0.0, 0.0], infinity);
    let children = [NONE, 16, NONE, 32];
    let wide = box32(
        children,
        [
            empty,
            cube([10.0, 0.0, 0.0], 1.0),
            empty,
            cube([5.0, 0.0, 0.0], 1.0),
        ],
    );
    assert_eq!(
        answer(Kind::Box32, &wide, &ahead, true),
        [32, 16, NONE, NONE]
    );
    assert_eq!(
        answer(Kind::Box32, &wide, &ahead, false),
        [NONE, 16, NONE, 32]
    );
    let hollow = [0x7C00, 0x7C00, 0x7C00, 0xFC00, 0xFC00, 0xFC00];
    let narrow = box16(
        children,
        [
            hollow,
            [0x4880, 0xBC00, 0xBC00, 0x4980, 0x3C00, 0x3C00],
            hollow,
            [0x4400, 0xBC00, 0xBC00, 0x4600, 0x3C00, 0x3C00],
        ],
    );
    assert_eq!(
        answer(Kind::Box16, &narrow, &ahead, true),
        [32, 16, NONE, NONE]
    );
}
