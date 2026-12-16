//! The ray-tracing node test lowered, on WARP and the card: every lane
//! tests its own ray against its own node of the buffer the descriptor
//! names, box nodes of 32-bit and of 16-bit bounds and triangles 0 to 3,
//! in the 32-bit and the 64-bit form, and its four answer dwords must be
//! the CPU statement's, dword for dword, boxes nearest first. Nodes in
//! title memory, found through the memory directory from a descriptor of
//! constants, answer the same, and boxes on a page with no copy miss.
//! While the structures are not built, nodes of random words miss at
//! once, or meet the stand-in occluder in a program of shadow rays.

use ravana_d3d::BufferView;

use super::card::{
    Around, DESCRIPTOR, HeapView, Held, LANES, LOADED, Reached, STORED, UAV_VIEW, descriptor, gpus,
    lane_program, lanes_ran_reaching, ran, validated_with, viewing,
};
use super::options::{HostFacts, LowerSwitches, NodeTests};
use crate::emit::binding::{HostWord, WordKind};
use crate::encode::{LITERAL, Random, int, mimg, mubuf, sop1, sopp, vgpr, vop1, vop2};
use crate::lift::{SeeThrough, Steps};
use crate::node_test::{Kind, MISS, NONE, Ray, answer};

/// The bytes of each lane's node slot: a box node of 32-bit bounds.
const NODE_BYTES: u32 = 128;

/// The byte the lanes' operands start at, past every node.
const OPERANDS_BYTE: u32 = LANES * NODE_BYTES;

/// The bytes of a lane's operands, room for the 64-bit form's.
const OPERAND_BYTES: u32 = 48;

/// The byte the lanes' answers start at, past every lane's operands.
const ANSWERS_BYTE: u32 = OPERANDS_BYTE + LANES * OPERAND_BYTES;

/// The VGPR a lane's operands' byte is made in.
const OPERANDS_AT: u32 = 20;

/// The VGPR a lane's answer's byte is made in.
const ANSWER_AT: u32 = 21;

/// The first VGPR of a lane's operands.
const OPERANDS: u32 = 30;

/// The first VGPR of a lane's answer.
const ANSWER: u32 = 42;

/// The bit of an image instruction's first dword saying its resource is a
/// 128-bit descriptor, as a node test's is.
const R128: u32 = 1 << 15;

/// The switches of a run whose structure builder runs, so that node
/// tests read their nodes.
fn reading() -> LowerSwitches {
    LowerSwitches {
        node_tests: NodeTests::Read,
        ..LowerSwitches::default()
    }
}

/// The node kinds the lanes take in turn.
const KINDS: [Kind; 6] = [
    Kind::Triangle(0),
    Kind::Triangle(1),
    Kind::Triangle(2),
    Kind::Triangle(3),
    Kind::Box16,
    Kind::Box32,
];

/// The words of a program in which each lane loads its operands, tests its
/// ray against its node by the 64-bit form where `wide`, else the 32-bit
/// one, and stores the answer.
fn words(wide: bool) -> Vec<u32> {
    let name = if wide {
        "image_bvh64_intersect_ray"
    } else {
        "image_bvh_intersect_ray"
    };
    let mut words = descriptor(Around::Plain);
    words.extend([
        vop2("v_mul_u32_u24", OPERANDS_AT, int(OPERAND_BYTES), 0),
        vop2("v_add_nc_u32", OPERANDS_AT, LITERAL, OPERANDS_AT),
        OPERANDS_BYTE,
    ]);
    for group in 0..3 {
        words.extend(mubuf(
            "buffer_load_dwordx4",
            OPERANDS + 4 * group,
            OPERANDS_AT,
            DESCRIPTOR,
            int(0),
            16 * group,
        ));
    }
    words.push(sopp("s_waitcnt", 0));
    let [head, tail] = mimg(name, ANSWER, OPERANDS, DESCRIPTOR, 0);
    words.extend([head | R128, tail]);
    words.extend([
        vop2("v_lshlrev_b32", ANSWER_AT, int(4), 0),
        vop2("v_add_nc_u32", ANSWER_AT, LITERAL, ANSWER_AT),
        ANSWERS_BYTE,
    ]);
    words.extend(mubuf(
        "buffer_store_dwordx4",
        ANSWER,
        ANSWER_AT,
        DESCRIPTOR,
        int(0),
        0,
    ));
    words.push(sopp("s_endpgm", 0));
    words
}

/// The value of the normal 16-bit float `bits`.
fn half_value(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1F) - 15;
    let fraction = 1.0 + f32::from(bits & 0x3FF) / 1024.0;
    sign * fraction * 2.0_f32.powi(exponent)
}

/// A random normal 16-bit float between about -8 and 8.
fn random_half(random: &mut Random) -> u16 {
    let sign = u16::try_from(random.below(2_u32)).unwrap() << 15;
    let exponent = 11 + u16::try_from(random.below(7_u32)).unwrap();
    let fraction = u16::try_from(random.below(1024_u32)).unwrap();
    sign | (exponent << 10) | fraction
}

/// A random child pointer, now and then none.
fn random_child(random: &mut Random) -> u32 {
    if random.below(4_u32) == 0 {
        u32::MAX
    } else {
        100 + random.below(1000_u32)
    }
}

/// A random node of `kind`, its first 32 dwords, the rest of its slot 0.
fn random_node(random: &mut Random, kind: Kind) -> [u32; 32] {
    let mut node = [0; 32];
    match kind {
        Kind::Triangle(_) => {
            for vertex in 0..5 {
                node[3 * vertex] = random.between(-3.0, 3.0).to_bits();
                node[3 * vertex + 1] = random.between(-3.0, 3.0).to_bits();
                node[3 * vertex + 2] = random.between(3.0, 7.0).to_bits();
            }
            node[15] = (0..4).fold(0, |id, triangle| {
                let i = random.below(3_u32);
                let j = (i + 1 + random.below(2_u32)) % 3;
                id | ((i | (j << 2)) << (8 * triangle))
            });
        }
        Kind::Box32 => {
            for (slot, child) in node.iter_mut().take(4).enumerate() {
                *child = if slot == 0 { 100 } else { random_child(random) };
            }
            for slot in 0..4 {
                for axis in 0..3 {
                    let low = random.between(-4.0, 4.0);
                    let high = low + random.between(0.1, 4.0);
                    node[4 + 6 * slot + axis] = low.to_bits();
                    node[4 + 6 * slot + 3 + axis] = high.to_bits();
                }
            }
        }
        Kind::Box16 => {
            for child in node.iter_mut().take(4) {
                *child = random_child(random);
            }
            let mut halves = [0_u16; 24];
            for slot in 0..4 {
                for axis in 0..3 {
                    let (a, b) = (random_half(random), random_half(random));
                    let (low, high) = if half_value(a) <= half_value(b) {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    halves[6 * slot + axis] = low;
                    halves[6 * slot + 3 + axis] = high;
                }
            }
            for (at, pair) in halves.chunks(2).enumerate() {
                node[4 + at] = u32::from(pair[0]) | (u32::from(pair[1]) << 16);
            }
        }
        Kind::Instance | Kind::Procedural => {}
    }
    node
}

/// A random ray: from near the origin toward the nodes' space, or along
/// an axis, reaching a random extent or for ever.
fn random_ray(random: &mut Random) -> Ray {
    let origin = [
        random.between(-1.0, 1.0),
        random.between(-1.0, 1.0),
        random.between(-2.0, 0.0),
    ];
    let toward = [
        random.between(-3.0, 3.0),
        random.between(-3.0, 3.0),
        random.between(2.0, 8.0),
    ];
    let mut direction: [f32; 3] = std::array::from_fn(|axis| toward[axis] - origin[axis]);
    if random.below(5_u32) == 0 {
        direction = [0.0, 0.0, 1.0];
    }
    let extent = if random.below(3_u32) == 0 {
        f32::INFINITY
    } else {
        random.between(1.0, 20.0)
    };
    Ray {
        extent,
        origin,
        direction,
        inverse: direction.map(|value| 1.0 / value),
    }
}

/// Every lane's ray tested against its node of a random kind, by the
/// 32-bit form and by the 64-bit one, rounds of random nodes and rays:
/// each answer dword is the CPU statement's.
#[test]
fn node_tests_answer_as_the_statement() {
    let mut random = Random(0x5EED_0B7A_1C3D_4E5F);
    let mut hits = 0;
    for wide in [false, true] {
        let native = viewing(&words(wide), UAV_VIEW, LANES);
        let output = validated_with(&native, HostFacts::default(), reading());
        for mut gpu in gpus() {
            for round in 0..8 {
                let mut start = vec![0_u32; (ANSWERS_BYTE / 4 + 4 * LANES) as usize];
                let mut expected = Vec::with_capacity(LANES as usize);
                for lane in 0..LANES {
                    let kind = KINDS[((lane + round) % 6) as usize];
                    let node = random_node(&mut random, kind);
                    let ray = random_ray(&mut random);
                    let first = (lane * NODE_BYTES / 4) as usize;
                    start[first..first + 32].copy_from_slice(&node);
                    let code = match kind {
                        Kind::Triangle(index) => u32::from(index),
                        Kind::Box16 => 4,
                        Kind::Box32 => 5,
                        Kind::Instance => 6,
                        Kind::Procedural => 7,
                    };
                    let pointer = ((lane * NODE_BYTES / 64) << 3) | code;
                    let mut operands = vec![pointer];
                    if wide {
                        operands.push(0);
                    }
                    operands.push(ray.extent.to_bits());
                    for values in [ray.origin, ray.direction, ray.inverse] {
                        operands.extend(values.map(f32::to_bits));
                    }
                    let at = ((OPERANDS_BYTE + lane * OPERAND_BYTES) / 4) as usize;
                    start[at..at + operands.len()].copy_from_slice(&operands);
                    expected.push(answer(kind, &node, &ray, true));
                }
                let after = ran(&mut gpu, &output, &[0; 8], &start);
                hits += expected
                    .iter()
                    .filter(|wanted| **wanted != MISS && wanted.iter().any(|&id| id != NONE))
                    .count();
                for (lane, wanted) in expected.iter().enumerate() {
                    let at = (ANSWERS_BYTE / 4) as usize + 4 * lane;
                    assert_eq!(
                        after[at..at + 4],
                        *wanted,
                        "lane {lane}, round {round}, wide {wide}"
                    );
                }
            }
        }
    }
    assert!(hits > 100, "the rays hit nodes: {hits}");
}

/// The heap slot of the copies' base, the null page's view.
const BASE: u32 = 8;

/// The fault list's dwords.
const FAULTS: usize = 4096;

/// The byte of page 1's copy the page starts at.
const PAGE_START: u32 = 0x100;

/// The structure's base, page 1's start, in 256-byte units.
const STRUCTURE: u32 = 0x1_0000 >> 8;

/// The SGPRs a descriptor of constants is made in.
const MADE: u32 = 16;

/// The lane whose node lies on page 3, which has no copy.
const UNMAPPED: u32 = 7;

/// The node pointer of lane `lane`'s node of `kind`: page 1 past the base,
/// in node slots, or page 3 for [`UNMAPPED`].
fn memory_pointer(lane: u32, kind: Kind) -> u32 {
    let code = match kind {
        Kind::Triangle(index) => u32::from(index),
        Kind::Box16 => 4,
        Kind::Box32 => 5,
        Kind::Instance => 6,
        Kind::Procedural => 7,
    };
    let byte = if lane == UNMAPPED {
        2 * 0x1_0000
    } else {
        lane * NODE_BYTES
    };
    ((byte / 64) << 3) | code
}

/// The user-data index `output` gives the host word `word`.
fn host_index(output: &super::LowerOutput, word: HostWord) -> usize {
    let index = output
        .user_data
        .iter()
        .find(|read| read.kind == WordKind::Host(word))
        .unwrap()
        .index;
    usize::try_from(index).unwrap()
}

/// Node tests of title memory by a descriptor of constants, the base in
/// user data, boxes sorted: each lane's node on page 1, found through the
/// memory directory, answers as the CPU statement does; the boxes of a
/// node on page 3, which has no copy, all miss.
#[test]
fn node_tests_in_title_memory() {
    let mut random = Random(0x0DD5_EED5_2468_ACE0);
    let mut copy = vec![0_u32; 4096];
    let mut kinds = Vec::with_capacity(LANES as usize);
    let mut nodes = Vec::with_capacity(LANES as usize);
    for lane in 0..LANES {
        let kind = if lane == UNMAPPED {
            Kind::Box32
        } else {
            KINDS[(lane % 6) as usize]
        };
        let node = random_node(&mut random, kind);
        let first = ((PAGE_START + lane * NODE_BYTES) / 4) as usize;
        copy[first..first + 32].copy_from_slice(&node);
        kinds.push(kind);
        nodes.push(node);
    }
    let null = vec![0_u32; 4096];
    let views = [(BASE, &null), (BASE + 1, &copy)].map(|(slot, dwords)| HeapView {
        slot,
        writable: true,
        held: Held::Buffer(BufferView::Raw, dwords),
    });
    let mut directory = vec![0; 16];
    directory[2..4].copy_from_slice(&[1, PAGE_START]);
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    let lanes: Vec<[u32; 4]> = (0..LANES)
        .map(|lane| [memory_pointer(lane, kinds[lane as usize]), 0, 0, 0])
        .collect();
    for _ in 0..4 {
        let ray = random_ray(&mut random);
        let mut body = vec![
            sop1("s_mov_b32", MADE, 0),
            sop1("s_mov_b32", MADE + 1, LITERAL),
            1 << 31,
            sop1("s_mov_b32", MADE + 2, int(0)),
            sop1("s_mov_b32", MADE + 3, LITERAL),
            (8 << 28) | (1 << 24),
            vop1("v_mov_b32", OPERANDS, vgpr(LOADED)),
        ];
        let floats = [ray.extent]
            .into_iter()
            .chain(ray.origin)
            .chain(ray.direction)
            .chain(ray.inverse);
        for (register, value) in (OPERANDS + 1..).zip(floats) {
            body.extend([vop1("v_mov_b32", register, LITERAL), value.to_bits()]);
        }
        let [head, tail] = mimg("image_bvh_intersect_ray", ANSWER, OPERANDS, MADE, 0);
        body.extend([head | R128, tail]);
        body.extend((0..4).map(|dword| vop1("v_mov_b32", STORED + dword, vgpr(ANSWER + dword))));
        let words = lane_program(&body, &[STORED], None);
        let native = viewing(&words, UAV_VIEW, LANES);
        let output = validated_with(&native, HostFacts::default(), reading());
        let mut user_data = vec![0; 16];
        user_data[0] = STRUCTURE;
        user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
        for mut gpu in gpus() {
            let (ran, _) = lanes_ran_reaching(
                &mut gpu,
                &output,
                &user_data,
                (&lanes, 1),
                (&views, reached),
            );
            for (lane, got) in (0..LANES).zip(&ran) {
                let expected = if lane == UNMAPPED {
                    [NONE; 4]
                } else {
                    let at = lane as usize;
                    answer(kinds[at], &nodes[at], &ray, true)
                };
                assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
            }
        }
    }
}

/// Every kind a node pointer names, instances and procedural nodes too.
const EVERY_KIND: [Kind; 8] = [
    Kind::Triangle(0),
    Kind::Triangle(1),
    Kind::Triangle(2),
    Kind::Triangle(3),
    Kind::Box16,
    Kind::Box32,
    Kind::Instance,
    Kind::Procedural,
];

/// The bits of a third, each weight of the stand-in triangle's hit.
const THIRD: u32 = 0x3EAA_AAAB;

/// The answer of a test of a node of `kind` while the structures are not
/// built, for a ray reaching `extent`: a box enters no child and anything
/// else is the triangle's miss; where `occluded`, a box enters the
/// stand-in triangle, pointer 8, alone, and a triangle is hit in its middle
/// at 0.99 of the ray's reach over 1, the largest finite float for a ray
/// reaching for ever.
fn unbuilt_answer(kind: Kind, extent: f32, occluded: bool) -> [u32; 4] {
    match (kind, occluded) {
        (Kind::Box16 | Kind::Box32, false) => [NONE; 4],
        (Kind::Box16 | Kind::Box32, true) => [8, NONE, NONE, NONE],
        (Kind::Triangle(_), true) => {
            let near = extent * f32::from_bits(0x3F7D_70A4);
            let distance = if near < f32::MAX { near } else { f32::MAX };
            [distance.to_bits(), 1.0_f32.to_bits(), THIRD, THIRD]
        }
        _ => MISS,
    }
}

/// While the structures are not built, the memory a walk reads holds
/// whatever was there: every lane's node slot holds random words, none of
/// them 0, and its pointer names each kind in turn, by the 32-bit form and
/// the 64-bit one. Missed, every test answers at once, a box entering no
/// child and anything else the triangle's miss, so a walk ends at its first
/// node; for a program of shadow rays, a box enters the stand-in triangle
/// alone and every triangle is hit near the ray's end, so the ray is
/// occluded, while instances and procedural nodes miss.
#[test]
fn node_tests_over_unbuilt_structures_miss_or_meet_the_stand_in() {
    let mut random = Random(0x0DD5_EED5_2026_1207);
    for occluded in [false, true] {
        let node_tests = if occluded {
            NodeTests::Occluded
        } else {
            NodeTests::Missed
        };
        let switches = LowerSwitches {
            node_tests,
            ..LowerSwitches::default()
        };
        for wide in [false, true] {
            let native = viewing(&words(wide), UAV_VIEW, LANES);
            let output = validated_with(&native, HostFacts::default(), switches);
            for mut gpu in gpus() {
                let mut start = vec![0_u32; (ANSWERS_BYTE / 4 + 4 * LANES) as usize];
                let mut expected = Vec::with_capacity(LANES as usize);
                for lane in 0..LANES {
                    let kind = EVERY_KIND[(lane % 8) as usize];
                    let first = (lane * NODE_BYTES / 4) as usize;
                    for word in &mut start[first..first + (NODE_BYTES / 4) as usize] {
                        *word = u32::try_from(random.next() >> 32).unwrap() | 1;
                    }
                    let ray = random_ray(&mut random);
                    let code = lane % 8;
                    let pointer = ((lane * NODE_BYTES / 64) << 3) | code;
                    let mut operands = vec![pointer];
                    if wide {
                        operands.push(0);
                    }
                    operands.push(ray.extent.to_bits());
                    for values in [ray.origin, ray.direction, ray.inverse] {
                        operands.extend(values.map(f32::to_bits));
                    }
                    let at = ((OPERANDS_BYTE + lane * OPERAND_BYTES) / 4) as usize;
                    start[at..at + operands.len()].copy_from_slice(&operands);
                    expected.push(unbuilt_answer(kind, ray.extent, occluded));
                }
                let after = ran(&mut gpu, &output, &[0; 8], &start);
                for (lane, wanted) in expected.iter().enumerate() {
                    let at = (ANSWERS_BYTE / 4) as usize + 4 * lane;
                    assert_eq!(
                        after[at..at + 4],
                        *wanted,
                        "lane {lane}, occluded {occluded}, wide {wide}"
                    );
                }
            }
        }
    }
}

/// The program of shadow rays whose lanes walk by themselves meets the
/// stand-in occluder; its form walked by the whole wave, the irradiance
/// probes' shadow rays and the others do not.
#[test]
fn shadow_ray_programs_are_known_by_key() {
    assert!(super::shadow_rays(0x0873_f80d_d84a_3c5c));
    assert!(!super::shadow_rays(0x51ad_a146_938b_49a2));
    assert!(!super::shadow_rays(0xf607_780a_a8e5_02d0));
    assert!(!super::shadow_rays(0x32ed_072b_9f84_5048));
}

/// A listed walk's roots stay loads while node tests read their nodes;
/// while the structures are not built they are 0, which skips the walk,
/// or for the program of shadow rays a 128-byte box, which the stand-in
/// answer leaves for the stand-in triangle.
#[test]
fn unbuilt_roots_skip_walks_or_start_them_at_a_box() {
    assert_eq!(super::unbuilt_root(NodeTests::Read), None);
    assert_eq!(super::unbuilt_root(NodeTests::Missed), Some(0));
    let root = super::unbuilt_root(NodeTests::Occluded).map(u32::from);
    assert_eq!(root.map(|pointer| pointer & 7), Some(5));
    assert!(root.is_some_and(|pointer| pointer > 0 && pointer <= 64));
}

/// Ray tracing off lowers a program of node tests the same, byte for
/// byte, whatever the switches of candidate, opaque, see-through and
/// stepped queries say, in both forms and whether the node tests miss or
/// read their nodes: only queries of lifted walks read them.
#[test]
fn opaque_queries_leave_kept_walks_alone() {
    for wide in [false, true] {
        let native = viewing(&words(wide), UAV_VIEW, LANES);
        for node_tests in [NodeTests::Missed, NodeTests::Read] {
            let made = |candidates: bool, opaque_rays: bool, see_through, steps| {
                let switches = LowerSwitches {
                    candidates,
                    opaque_rays,
                    see_through,
                    steps,
                    node_tests,
                    ..LowerSwitches::default()
                };
                validated_with(&native, HostFacts::default(), switches)
                    .finished
                    .container
            };
            let plain = made(true, true, SeeThrough::default(), Steps::default());
            for (candidates, opaque_rays, see_through, steps) in [
                (false, true, SeeThrough::default(), Steps::default()),
                (false, false, SeeThrough::default(), Steps::default()),
                (false, true, SeeThrough::NONE, Steps::default()),
                (false, false, SeeThrough::NONE, Steps::default()),
                (false, true, SeeThrough::default(), Steps::NONE),
                (false, false, SeeThrough::NONE, Steps::NONE),
                (true, false, SeeThrough::NONE, Steps::NONE),
            ] {
                assert_eq!(
                    made(candidates, opaque_rays, see_through, steps),
                    plain,
                    "wide {wide}, {node_tests:?}, {candidates}, {opaque_rays}, {see_through:?}, {steps:?}"
                );
            }
        }
    }
}
