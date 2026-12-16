//! Stepped walks of the see-through programs on the card. The grid
//! gather's walk that culls back faces and keeps each triangle's own
//! opacity is put around a body of the tests' own, which reads each
//! candidate's class from a table by its geometry and primitive, passes
//! over one class keeping the nearest it passes over, and commits the
//! rest; the reflections' far walk, which takes every triangle as not
//! opaque and splits them by facing, runs as its one query. Each is
//! lowered stepping through the triangles, as the card walks candidates
//! not opaque, as one query taking every triangle as opaque, and for the
//! bounded walk skipping the triangles not opaque as with the see-through
//! programs skipping, and run over structures built on the card of an
//! opaque geometry and one not opaque. Stepped, neither calls a candidate's
//! getter or commits a candidate, and every query either takes every
//! triangle as opaque or culls those not opaque. An opaque triangle
//! commits without the body, the body sees the triangles not opaque in
//! front of it, a triangle not opaque the body commits stops the ray,
//! past the cap the walk takes the nearest opaque triangle, and on WARP,
//! whose query from the float past a triangle finds it again, a trace
//! taken further on still ends at the opaque triangle just behind it; the
//! far walk commits the back face behind the nearest front face, keeps the
//! front face's distance and misses where every face faces the ray; and
//! over random scenes the stepped walks and the walks of candidates agree
//! lane for lane wherever the order the card shows candidates in cannot
//! change what the walk leaves, on every card walking ray queries.

use ravana_d3d::{BufferView, Gpu};

use super::card::{DESCRIPTOR, HeapView, Held, LANES, MINUS_ONE, traced_ran, traced_timed};
use super::options::HostFacts;
use super::stepped_tests::{
    CANDIDATE_OPERATIONS, CLASSES, FAR, GEOMETRY_CLASSES, KEY, NULL, PASSED_CLASS, Ray, SHEETS,
    SPARE, Scene, Shape, Way, cards, depth_of, events_view, kept_alike, lowered, near, operations,
    results_of, sheet, squares, start_of, top_level, walked, walked_on, walking_cards, walks_rays,
};
use crate::dxil::op::Operation;
use crate::emit::binding::{EVENT_BYTES, EVENTS, STEPS_CAPPED, events_slot};
use crate::encode::{LITERAL, Random, int, mubuf, sop1, sopp, vgpr, vop1, vop2, vop3, vop3_three};
use crate::lift::{
    COMMITTED_FIELDS, Commit, Meaning, OPACITY, STEP_CAP, back_flags, bound_flags, front_flags,
    step_flags, walk,
};

/// The grid gather, whose walk culling back faces the bounded tests take
/// the registers of.
const GRID: u64 = 0x36f0_4a4e_d0ad_1d9b;

/// The place among the grid gather's walks of the one culling back faces.
const GRID_BOUNDED: usize = 3;

/// The reflections' traced V-buffer, whose far walk the split tests take
/// the registers of.
const REFLECTIONS: u64 = 0x41d9_4341_5588_0e8a;

/// The place among its walks of the far one.
const REFLECTIONS_FAR: usize = 2;

/// The ray flag that culls back faces: what culling front faces adds to
/// the flags of a step taking every triangle as opaque.
const CULL_BACK: u32 = front_flags(0) ^ step_flags(0);

/// The VGPR the bounded walk's body keeps the nearest distance it passes
/// over in.
const PASSED_KEPT: u32 = 52;

/// The candidate's field register of its geometry shifted left 8, among
/// those a walk with a body writes from [`SPARE`].
const fn candidate_geometry() -> u32 {
    SPARE as u32 + 1 + 3
}

/// The candidate's field register of its primitive.
const fn candidate_primitive() -> u32 {
    SPARE as u32 + 1 + 4
}

/// The committed hit's field register of its geometry shifted left 8.
const fn committed_geometry() -> u32 {
    SPARE as u32 + COMMITTED_FIELDS as u32 + 3
}

/// The committed hit's field register of its primitive.
const fn committed_primitive() -> u32 {
    SPARE as u32 + COMMITTED_FIELDS as u32 + 4
}

/// The grid gather's walk culling back faces around a body that reads each
/// candidate's class at 32 classes a geometry, passes over the classes of
/// [`PASSED_CLASS`] keeping the nearest it passes over in [`PASSED_KEPT`],
/// and commits the rest; each lane stores whether it hit, the distance,
/// the committed geometry and primitive, and the kept distance.
pub(super) fn bounded() -> Shape {
    let shape = Shape {
        program: GRID,
        place: GRID_BOUNDED,
        entries: vec![(PASSED_KEPT, FAR.to_bits())],
        body: None,
        results: [
            23,
            4,
            committed_geometry(),
            committed_primitive(),
            PASSED_KEPT,
            23,
            23,
            23,
        ],
    };
    let walked = walk(shape.ordinal()).unwrap();
    let body = walked.body.as_ref().unwrap();
    assert_eq!(walked.flags, CULL_BACK);
    assert_eq!((body.decision, body.commit), (48, Commit::When(u32::MAX)));
    assert_eq!(body.candidates[0], (37, Meaning::CandidateDistance));
    assert_eq!(
        walked.outputs,
        [(23, Meaning::Hit), (4, Meaning::Distance)].as_slice()
    );
    let words = [
        vec![
            vop2("v_lshrrev_b32", 54, int(3), candidate_geometry()),
            vop2("v_add_nc_u32", 54, vgpr(candidate_primitive()), 54),
            vop2("v_lshlrev_b32", 54, int(2), 54),
            vop2("v_add_nc_u32", 54, LITERAL, 54),
            CLASSES,
        ],
        mubuf("buffer_load_dword", 55, 54, DESCRIPTOR, int(0), 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_and_b32", 56, LITERAL, 55),
            PASSED_CLASS,
        ],
        vop3("v_cmp_eq_u32", 40, int(0), vgpr(56)).to_vec(),
        vop3_three("v_cndmask_b32", 48, int(0), MINUS_ONE, 40).to_vec(),
        vec![
            sop1("s_not_b32", 41, 40),
            vop2("v_min_f32", 57, vgpr(PASSED_KEPT), 37),
        ],
        vop3_three(
            "v_cndmask_b32",
            PASSED_KEPT,
            vgpr(PASSED_KEPT),
            vgpr(57),
            41,
        )
        .to_vec(),
    ]
    .concat();
    Shape {
        body: Some(words),
        ..shape
    }
}

/// The reflections' far walk as its one query: each lane stores whether it
/// committed, the distance and the nearest front face's distance.
pub(super) fn split() -> Shape {
    let shape = Shape {
        program: REFLECTIONS,
        place: REFLECTIONS_FAR,
        entries: vec![(13, FAR.to_bits()), (23, 0), (51, 7)],
        body: None,
        results: [23, 12, 13, 51, 23, 23, 23, 23],
    };
    let walked = walk(shape.ordinal()).unwrap();
    assert!(walked.body.is_none());
    assert_ne!(walked.flags & OPACITY, 0);
    assert_eq!(step_flags(walked.flags), step_flags(0));
    assert_eq!(
        walked.outputs,
        [
            (23, Meaning::Hit),
            (51, Meaning::Zero),
            (13, Meaning::FrontDistance),
            (12, Meaning::Distance),
        ]
        .as_slice()
    );
    shape
}

/// A scene of [`squares`]' layers, each also opaque or not as `opaque`
/// says.
pub(super) fn layered(layers: &[(f32, bool, u32, bool)]) -> Scene {
    let plain: Vec<(f32, bool, u32)> = layers
        .iter()
        .map(|&(z, front, class, _)| (z, front, class))
        .collect();
    let mut scene = squares(&plain);
    scene.see_through = layers
        .iter()
        .flat_map(|&(_, _, _, opaque)| [!opaque; 2])
        .collect();
    scene
}

/// The geometry of the opaque triangles of a scene with triangles not
/// opaque, shifted left 8 as the committed field gives it, and of the
/// others.
pub(super) const OPAQUE_GEOMETRY: u32 = 0;

/// The geometry of the triangles not opaque, shifted left 8.
pub(super) const SEE_THROUGH_GEOMETRY: u32 = 1 << 8;

/// Stepped, the bounded walk and the far walk call no candidate's getter
/// and commit no candidate. The bounded walk makes its walk's query,
/// taking every triangle as opaque and culling back faces, and the one
/// finding the nearest opaque triangle, culling those not opaque; it
/// traces its walk's query at E, then that query, and its walk's query in
/// its head's loop, all with one flag each. The far walk makes its query
/// taking every triangle as opaque and the one looking for a face facing
/// the ray, and traces as a stepped walk culling neither facing does.
/// Every flag either takes every triangle as opaque or culls those not
/// opaque.
#[test]
fn see_through_walks_show_the_card_no_candidate() {
    let shown = CANDIDATE_OPERATIONS.map(|operation| operation as u32);
    let bounded_walk = bounded();
    let flags = CULL_BACK;
    let made_flags = |shape: &Shape| {
        let called = operations(shape, Way::Stepped);
        assert!(called.iter().all(|(code, _)| !shown.contains(code)));
        let argument = |operation: Operation, place: usize| -> Vec<Vec<i64>> {
            called
                .iter()
                .filter(|(code, _)| *code == operation as u32)
                .map(|(_, arguments)| arguments[place].clone())
                .collect()
        };
        (
            argument(Operation::AllocateRayQuery, 0),
            argument(Operation::RayQueryTraceRayInline, 2),
        )
    };
    let (made, traced) = made_flags(&bounded_walk);
    let [walked, bound] = [step_flags(flags), bound_flags(flags)].map(i64::from);
    assert_eq!(made, [vec![walked], vec![bound]]);
    assert_eq!(traced, [vec![walked], vec![bound], vec![walked]]);
    let far_flags = step_flags(walk(split().ordinal()).unwrap().flags);
    let (made, traced) = made_flags(&split());
    let [far, backs, fronts] =
        [far_flags, back_flags(far_flags), front_flags(far_flags)].map(i64::from);
    assert_eq!(made, [vec![far], vec![fronts]]);
    assert_eq!(traced, [vec![far], vec![fronts, backs, far], vec![fronts]]);
    for shape in [bounded(), split()] {
        let (made, traced) = made_flags(&shape);
        for taken in made.iter().chain(&traced).flatten() {
            let taken = u32::try_from(*taken).unwrap() & OPACITY;
            assert!(
                taken == step_flags(0) || taken == bound_flags(0),
                "{taken:#x}"
            );
        }
        let candidates = operations(&shape, Way::Candidates);
        assert!(candidates.iter().any(|(code, _)| *code
            == Operation::RayQueryCandidateTriangleFrontFace as u32
            || *code == Operation::RayQueryCandidateTriangleRayT as u32));
    }
}

/// Before an opaque wall, a square not opaque of the class the body passes
/// over: stepped and as the card walks candidates, the wall commits and
/// the square's distance is kept; skipping the triangles not opaque, the
/// wall commits and nothing is kept; one opaque query commits the square.
#[test]
fn the_body_passes_over_a_see_through_square() {
    let scene = layered(&[(1.0, true, PASSED_CLASS, false), (2.0, true, 0, true)]);
    let ways = [Way::Stepped, Way::Candidates, Way::Opaque, Way::Skipping];
    for run in walked(&bounded(), &ways, &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            for got in [&run[0], &run[1], &run[3]] {
                let got = got[lane];
                assert_eq!([got[0], got[2]], [1, OPAQUE_GEOMETRY], "lane {lane}");
                assert!(near(got[1], depth_of(ray, 2.0)), "lane {lane}");
            }
            for got in &run[..2] {
                assert!(near(got[lane][4], depth_of(ray, 1.0)), "lane {lane}");
            }
            assert_eq!(run[3][lane][4], FAR.to_bits(), "lane {lane}: no body ran");
            let opaque = run[2][lane];
            assert_eq!([opaque[0], opaque[2]], [1, SEE_THROUGH_GEOMETRY]);
            assert!(near(opaque[1], depth_of(ray, 1.0)), "lane {lane}");
        }
    }
}

/// Before an opaque wall, a square not opaque the body commits: stepped
/// and as the card walks candidates, the square stops every ray; skipping
/// the triangles not opaque, the wall does.
#[test]
fn a_see_through_square_the_body_commits_stops_the_ray() {
    let scene = layered(&[(1.0, true, 0, false), (2.0, true, 0, true)]);
    let ways = [Way::Stepped, Way::Candidates, Way::Skipping];
    for run in walked(&bounded(), &ways, &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            let skip = &run[2];
            for got in &run[..2] {
                let got = got[lane];
                assert_eq!([got[0], got[2]], [1, SEE_THROUGH_GEOMETRY], "lane {lane}");
                assert!(near(got[1], depth_of(ray, 1.0)), "lane {lane}");
                assert!(got[3] < 2, "lane {lane}: the square's primitive");
                assert_eq!(got[4], FAR.to_bits(), "lane {lane}");
            }
            assert_eq!(skip[lane][2], OPAQUE_GEOMETRY, "lane {lane}: the wall");
            assert!(near(skip[lane][1], depth_of(ray, 2.0)), "lane {lane}");
        }
    }
}

/// An opaque square of the class the body passes over, before a square
/// not opaque the body would commit: stepped and as the card walks
/// candidates, the opaque square commits without the body, which sees
/// neither.
#[test]
fn an_opaque_square_commits_without_the_body() {
    let scene = layered(&[(1.0, true, PASSED_CLASS, true), (2.0, true, 0, false)]);
    for run in walked(&bounded(), &[Way::Stepped, Way::Candidates], &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            for got in &run {
                let got = got[lane];
                assert_eq!([got[0], got[2]], [1, OPAQUE_GEOMETRY], "lane {lane}");
                assert!(near(got[1], depth_of(ray, 1.0)), "lane {lane}");
                assert_eq!(got[4], FAR.to_bits(), "lane {lane}: no body ran");
            }
        }
    }
}

/// `scene`, a scene of [`layered`]'s, with only the triangle of each layer
/// not opaque that every ray of [`squares`] crosses up to a depth of 11,
/// where `x + y` is above 0, so that more such layers than a geometry has
/// classes for fit in one.
pub(super) fn crossed_halves(scene: Scene) -> Scene {
    let kept: Vec<usize> = (0..scene.triangles.len())
        .filter(|&at| !scene.see_through[at] || at % 2 == 1)
        .collect();
    Scene {
        triangles: kept.iter().map(|&at| scene.triangles[at]).collect(),
        classes: kept.iter().map(|&at| scene.classes[at]).collect(),
        see_through: kept.iter().map(|&at| scene.see_through[at]).collect(),
        rays: scene.rays,
    }
}

/// Twenty layers not opaque of the class the body passes over before an
/// opaque wall, more than the cap: stepped, the walk shows its body the
/// cap's candidates and then takes the wall, passing over the four layers
/// left, the first layer's distance kept, every lane counted where the
/// program reports its events; the walk of candidates passes over all
/// twenty and takes the wall too.
#[test]
fn the_cap_takes_the_nearest_opaque_triangle() {
    let mut layers: Vec<(f32, bool, u32, bool)> = (1..=20_u8)
        .map(|layer| (f32::from(layer) * 0.5, true, PASSED_CLASS, false))
        .collect();
    layers.push((11.0, true, 0, true));
    let scene = crossed_halves(layered(&layers));
    assert!(scene.see_through.iter().filter(|&&through| through).count() <= GEOMETRY_CLASSES);
    let host = HostFacts {
        null_slot: NULL,
        events: true,
        ..HostFacts::default()
    };
    let stepped = lowered(&bounded(), Way::Stepped, host);
    let candidates = lowered(&bounded(), Way::Candidates, HostFacts::default());
    let start = start_of(&scene);
    let strides = vec![0; 64];
    let view = events_view();
    for mut gpu in cards() {
        let Some(top) = top_level(&mut gpu, &scene) else {
            continue;
        };
        let views = [HeapView {
            slot: events_slot(NULL),
            writable: true,
            held: Held::Buffer(BufferView::Raw, &view),
        }];
        let (after, held) =
            traced_ran(&mut gpu, &stepped, (&start, &top), (&views, Some(&strides)));
        let walked_all =
            results_of(&traced_ran(&mut gpu, &candidates, (&start, &top), (&[], None)).0);
        for (lane, (got, all)) in results_of(&after).iter().zip(&walked_all).enumerate() {
            let ray = &scene.rays[lane];
            for result in [got, all] {
                assert_eq!([result[0], result[2]], [1, OPAQUE_GEOMETRY], "lane {lane}");
                assert!(near(result[1], depth_of(ray, 11.0)), "lane {lane}");
                assert!(near(result[4], depth_of(ray, 0.5)), "lane {lane}");
            }
        }
        let place = usize::try_from(KEY % u64::from(EVENTS) * u64::from(EVENT_BYTES / 4)).unwrap();
        let capped = held[0][place + usize::try_from(STEPS_CAPPED / 4).unwrap()];
        assert_eq!(capped, LANES, "every lane capped once");
    }
}

const _: () = assert!(STEP_CAP < 20);

/// The far walk: with a front face at 1 and a back face at 2 it commits
/// the back face, the front face's distance kept, stepped as the card
/// walks candidates, where one opaque query commits the front face; with
/// front faces alone it misses, the nearest front face's distance kept;
/// at a sheet of two copies facing apart it commits the back copy at the
/// front copy's distance, never reading as inside.
#[test]
fn the_far_walk_commits_the_back_face_behind() {
    let ways = [Way::Stepped, Way::Candidates, Way::Opaque];
    let behind = squares(&[(1.0, true, 0), (2.0, false, 0)]);
    for run in walked(&split(), &ways, &behind) {
        for (lane, ray) in behind.rays.iter().enumerate() {
            for got in &run[..2] {
                let got = got[lane];
                assert_eq!([got[0], got[3]], [1, 0], "lane {lane}: {got:x?}");
                assert!(near(got[1], depth_of(ray, 2.0)), "lane {lane}");
                assert!(near(got[2], depth_of(ray, 1.0)), "lane {lane}");
            }
            let opaque = run[2][lane];
            assert_eq!(opaque[0], 1, "lane {lane}");
            assert!(near(opaque[1], depth_of(ray, 1.0)), "lane {lane}");
            assert_eq!(opaque[2], FAR.to_bits(), "lane {lane}");
        }
    }
    let fronts = squares(&[(3.0, true, 0), (1.0, true, 0)]);
    for run in walked(&split(), &ways[..2], &fronts) {
        for (lane, ray) in fronts.rays.iter().enumerate() {
            for got in &run {
                let got = got[lane];
                assert_eq!([got[0], got[1]], [0, 100.0_f32.to_bits()], "lane {lane}");
                assert!(near(got[2], depth_of(ray, 1.0)), "lane {lane}");
            }
        }
    }
    for front_first in [true, false] {
        for placed in SHEETS {
            let scene = sheet((0, 0), front_first, placed);
            for run in walked(&split(), &[Way::Stepped], &scene) {
                for (lane, ray) in scene.rays.iter().enumerate() {
                    let got = run[0][lane];
                    assert_eq!(got[0], 1, "lane {lane}: {got:x?}");
                    assert!(near(got[1], depth_of(ray, placed.0)), "lane {lane}");
                    assert_eq!(got[2], got[1], "lane {lane}: the front's distance kept");
                }
            }
        }
    }
}

/// `scene` with every corner raised by `slope`'s parts of its x and y, so
/// that its squares slope across the rays.
fn sloped(mut scene: Scene, (across, up): (f32, f32)) -> Scene {
    for triangle in &mut scene.triangles {
        for corner in triangle.as_chunks_mut::<3>().0 {
            corner[2] += across * corner[0] + up * corner[1];
        }
    }
    scene
}

/// The slopes of the squares a further trace is tried over: at each, WARP
/// finds the square again from the float past it for one to three rays of
/// the 32.
const SLOPES: [(f32, f32); 4] = [(0.9, 0.7), (1.5, 1.1), (2.0, 1.5), (3.0, 2.2)];

/// On WARP, whose query from the float past a triangle finds that triangle
/// again for some rays, a sloping square not opaque of the class the body
/// passes over 0.008 in front of a parallel opaque wall, nearer than the
/// wider start a stepped walk takes where that happens, about a 256th of
/// the distance: at each of [`SLOPES`] the bounded walk stepped ends at the
/// wall in every lane, the square's distance kept, as the walk of
/// candidates does, where that start alone passed the wall and those rays
/// missed.
#[test]
fn a_further_trace_ends_at_the_nearest_opaque_triangle() {
    let layers = layered(&[(4.0, true, PASSED_CLASS, false), (4.008, true, 0, true)]);
    for slope in SLOPES {
        let scene = sloped(layers.clone(), slope);
        let warp = Gpu::warp().into_iter().filter(walks_rays);
        for run in walked_on(warp, &bounded(), &[Way::Stepped, Way::Candidates], &scene) {
            for (lane, (ours, theirs)) in run[0].iter().zip(&run[1]).enumerate() {
                assert_eq!(
                    [ours[0], ours[2]],
                    [1, OPAQUE_GEOMETRY],
                    "lane {lane}: {ours:x?}"
                );
                assert_eq!(ours[..5], theirs[..5], "{slope:?}, lane {lane}");
            }
        }
    }
}

/// The SGPR the body reading its class's address from the wave's first
/// lane reads it into.
const FIRST_LANE: u32 = 30;

/// [`bounded`]'s walk with its body taking each candidate's class's
/// address from the wave's first lane, as the reflections' bodies take the
/// descriptor and offsets of the buffer of each triangle's texture
/// coordinates.
pub(super) fn bounded_first_lane() -> Shape {
    let shape = bounded();
    let mut words = shape.body.clone().unwrap();
    words.splice(
        5..5,
        [
            vop1("v_readfirstlane_b32", FIRST_LANE, vgpr(54)),
            vop1("v_mov_b32", 54, FIRST_LANE),
        ],
    );
    Shape {
        body: Some(words),
        ..shape
    }
}

/// A rectangle from `left` to `right` across x and from -2 to 2 across y
/// at depth `z`, facing a ray along +z, as two triangles.
pub(super) fn rectangle(z: f32, (left, right): (f32, f32)) -> [[f32; 9]; 2] {
    let triangle = |corners: [[f32; 2]; 3]| {
        let mut out = [0.0; 9];
        for (place, [x, y]) in out.as_chunks_mut::<3>().0.iter_mut().zip(corners) {
            *place = [x, y, z];
        }
        out
    };
    [
        triangle([[left, -2.0], [left, 2.0], [right, -2.0]]),
        triangle([[right, 2.0], [right, -2.0], [left, 2.0]]),
    ]
}

/// The lanes of [`squares`]' rays that cross depth 2 left of x = 0.5.
pub(super) const LEFT_LANES: usize = 15;

/// Before an opaque wall at 4, two rectangles not opaque side by side at
/// 2, the left one of the class the body passes over and the right one of
/// a class it commits, the first [`LEFT_LANES`] rays crossing the left
/// one: every lane holds its first candidate in the same step, the lanes
/// of both rectangles together, as the reflections' rays meeting two
/// objects do. A body taking its class's address from the wave's first
/// lane decides for each lane by its own class while stepped walks' first
/// lanes are their own: the left lanes pass over theirs to the wall, the
/// rectangle's distance kept, and the right lanes commit theirs; with the
/// first lane's value every lane takes the left one's class, so the right
/// lanes pass over theirs too.
#[test]
fn a_stepped_body_reads_its_own_lane() {
    let mut scene = squares(&[(4.0, true, 0)]);
    for (side, class) in [((-2.0, 0.5), PASSED_CLASS), ((0.5, 2.0), 0)] {
        scene.triangles.extend(rectangle(2.0, side));
        scene.classes.extend([class; 2]);
    }
    scene.see_through = vec![false, false, true, true, true, true];
    let ways = [Way::Stepped, Way::SteppedFirstLane];
    for run in walked(&bounded_first_lane(), &ways, &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            let [own, first] = [run[0][lane], run[1][lane]];
            assert_eq!([first[0], first[2]], [1, OPAQUE_GEOMETRY], "lane {lane}");
            assert!(near(first[1], depth_of(ray, 4.0)), "lane {lane}");
            if lane < LEFT_LANES {
                assert_eq!(own, first, "lane {lane}");
                assert!(near(own[4], depth_of(ray, 2.0)), "lane {lane}");
            } else {
                assert_eq!([own[0], own[2]], [1, SEE_THROUGH_GEOMETRY], "lane {lane}");
                assert!(near(own[1], depth_of(ray, 2.0)), "lane {lane}");
                assert_eq!(own[4], FAR.to_bits(), "lane {lane}");
            }
        }
    }
}

/// The random scenes the see-through walks are compared over.
const SCENES: u32 = 16;

/// Twenty-four random triangles, each opaque or not and of a random class,
/// before random rays: the bounded walk stepped and the walk of candidates
/// agree lane for lane in whether they hit, the distance and the committed
/// geometry and primitive, and in the distance the body keeps wherever the
/// order of candidates cannot change it; the far walk stepped and as the
/// card walks candidates agree in whether they commit and the distance,
/// and in the front face's distance likewise.
#[test]
fn see_through_walks_match_the_walk_of_candidates() {
    let mut random = Random(0x5EE7_4400_2026_1211);
    let classes = [0, 0, PASSED_CLASS];
    let mut compared = 0;
    for _ in 0..SCENES {
        let triangles: Vec<[f32; 9]> = (0..24)
            .map(|_| {
                let middle = [
                    random.between(-1.5, 1.5),
                    random.between(-1.5, 1.5),
                    random.between(1.0, 12.0),
                ];
                std::array::from_fn(|at| middle[at % 3] + random.between(-1.5, 1.5))
            })
            .collect();
        let scene = Scene {
            classes: (0..24)
                .map(|_| classes[usize::try_from(random.below(3_u32)).unwrap()])
                .collect(),
            see_through: (0..24).map(|_| random.below(2_u32) == 1).collect(),
            rays: (0..LANES)
                .map(|_| Ray {
                    extent: random.between(5.0, 14.0),
                    origin: [random.between(-1.0, 1.0), random.between(-1.0, 1.0), 0.0],
                    direction: [random.between(-0.3, 0.3), random.between(-0.3, 0.3), 1.0],
                })
                .collect(),
            triangles,
        };
        let ways = [Way::Stepped, Way::Candidates];
        for run in walked(&bounded(), &ways, &scene) {
            for (lane, (ours, theirs)) in run[0].iter().zip(&run[1]).enumerate() {
                let committed = (ours[0] == 1).then(|| f32::from_bits(ours[1]));
                assert!(
                    ours[..4] == theirs[..4] && kept_alike(ours[4], theirs[4], committed),
                    "lane {lane}: {ours:x?} {theirs:x?}"
                );
                compared += 1;
            }
        }
        for run in walked(&split(), &ways, &scene) {
            for (lane, (ours, theirs)) in run[0].iter().zip(&run[1]).enumerate() {
                let committed = (ours[0] == 1).then(|| f32::from_bits(ours[1]));
                assert!(
                    ours[..2] == theirs[..2] && kept_alike(ours[2], theirs[2], committed),
                    "lane {lane}: {ours:x?} {theirs:x?}"
                );
            }
        }
    }
    assert_eq!(compared, walking_cards() * SCENES * LANES);
}

/// The small triangles of [`clutter`].
const CLUTTER: usize = 4096;

/// An opaque wall at 9 behind [`CLUTTER`] small opaque triangles, each
/// about a twentieth across, strewn from 0.5 to 8.5 deep across the wall,
/// of no class, so a ray passes among many before it meets one or the
/// wall.
fn clutter() -> Scene {
    let mut random = Random(0xC1_0773_2026_1211);
    let mut scene = squares(&[(9.0, true, 0)]);
    scene.triangles.extend((0..CLUTTER).map(|_| {
        let middle = [
            random.between(-2.0, 2.0),
            random.between(-2.0, 2.0),
            random.between(0.5, 8.5),
        ];
        std::array::from_fn(|at| middle[at % 3] + random.between(-0.03, 0.03))
    }));
    scene.classes.clear();
    scene
}

/// The card's time of the bounded walk stepping beside the walk skipping
/// the triangles not opaque, a ray each, over 4,096 groups of a wave: in a
/// room of opaque walls, where the nearest opaque triangle ends the walk
/// at its first step; before a wall behind [`CLUTTER`] small opaque
/// triangles the rays pass among, where finding the nearest takes the
/// card a walk of many boxes; and behind eight squares not opaque of the
/// class the body passes over before an opaque wall, where the walk steps
/// nine times; and of the far walk stepping beside its one opaque query,
/// at a box's front and back. Run by hand with `--ignored`.
#[test]
#[ignore = "a measurement, printed: run with --ignored --nocapture"]
#[expect(
    clippy::print_stdout,
    reason = "the card time of each way is the test's record"
)]
fn see_through_walks_timed() {
    let room = layered(&[(4.0, true, 0, true), (6.0, true, 0, true)]);
    let mut layers: Vec<(f32, bool, u32, bool)> = (1..=8_u8)
        .map(|layer| (f32::from(layer), true, PASSED_CLASS, false))
        .collect();
    layers.push((9.0, true, 0, true));
    let leaves = layered(&layers);
    let closed = squares(&[(4.0, true, 0), (6.0, false, 0)]);
    let cluttered = clutter();
    let Some(mut gpu) = cards().into_iter().next() else {
        return;
    };
    let runs = [
        ("room", &room, bounded(), [Way::Stepped, Way::Skipping]),
        (
            "clutter",
            &cluttered,
            bounded(),
            [Way::Stepped, Way::Skipping],
        ),
        (
            "eight squares",
            &leaves,
            bounded(),
            [Way::Stepped, Way::Skipping],
        ),
        ("far box", &closed, split(), [Way::Stepped, Way::Opaque]),
    ];
    for (name, scene, shape, ways) in &runs {
        let Some(top) = top_level(&mut gpu, scene) else {
            return;
        };
        let start = start_of(scene);
        for way in ways {
            let output = lowered(shape, *way, HostFacts::default());
            let times = traced_timed(&mut gpu, &output, (&start, &top), (4096, 9));
            println!(
                "{name}, {way:?}: median {:.3} ms, least {:.3} ms",
                times[times.len() / 2].as_secs_f64() * 1000.0,
                times[0].as_secs_f64() * 1000.0
            );
        }
    }
}

/// The screen probes' rays, whose walks of their near and far structures
/// culling back faces and keeping each triangle's own opacity the
/// screen-probe tests take the registers of.
const SCREEN_PROBES: u64 = 0xf22a_76fc_b967_ee59;

/// The screen probes' rays where no far structure is traced, whose first
/// walk culls back faces and keeps each triangle's own opacity.
const SCREEN_PROBES_NEAR: u64 = 0x9ac4_b1d1_24bf_5473;

/// The place among the screen probes' walks of their first.
const SCREEN_PROBES_FIRST: usize = 0;

/// The VGPR a screen-probe walk's body keeps the nearest distance it passes
/// over in where the walk takes [`PASSED_KEPT`] for a candidate's distance.
const PASSED_KEPT_ELSEWHERE: u32 = 53;

/// The screen probes' walks that step bounded, by program and place, each
/// with the VGPR its body keeps the nearest distance it passes over in,
/// one the walk does not take: the near structure's, the far one's and
/// the near one's again where the far one missed, of the program with a
/// far structure, and the first of the one without.
const BOUNDED_PROBE_WALKS: [(u64, usize, u32); 4] = [
    (SCREEN_PROBES, SCREEN_PROBES_FIRST, PASSED_KEPT),
    (SCREEN_PROBES, 1, PASSED_KEPT_ELSEWHERE),
    (SCREEN_PROBES, 2, PASSED_KEPT),
    (SCREEN_PROBES_NEAR, 0, PASSED_KEPT),
];

/// The screen probes' walk at `place` of `program` around the bounded
/// tests' body, its decision and candidate distance in the walk's own
/// registers and the distance it passes over kept in `kept`: each lane
/// stores whether it hit, the distance, the committed geometry and
/// primitive, the kept distance, and the walk's instance, hit kind and
/// first weight.
fn probe_walk(program: u64, place: usize, kept: u32) -> Shape {
    let shape = Shape {
        program,
        place,
        entries: vec![(kept, FAR.to_bits())],
        body: None,
        results: [23; 8],
    };
    let walked = walk(shape.ordinal()).unwrap();
    let body = walked.body.as_ref().unwrap();
    assert_eq!(walked.flags, CULL_BACK);
    assert_eq!(body.commit, Commit::When(u32::MAX));
    let output = |meaning| {
        let (register, _) = walked
            .outputs
            .iter()
            .find(|&&(_, named)| named == meaning)
            .unwrap();
        u32::from(*register)
    };
    let (distance, named) = body.candidates[0];
    assert_eq!(named, Meaning::CandidateDistance);
    let (decision, distance) = (u32::from(body.decision), u32::from(distance));
    let taken: Vec<u32> = (walked.ray.iter().copied())
        .chain(walked.outputs.iter().map(|&(register, _)| register))
        .chain(body.candidates.iter().map(|&(register, _)| register))
        .map(u32::from)
        .chain([decision])
        .collect();
    assert!(
        [kept, 54, 55, 56, 57]
            .iter()
            .all(|register| !taken.contains(register)),
        "{program:016x} {place}"
    );
    assert!(taken.iter().all(|&register| register < u32::from(SPARE)));
    let words = [
        vec![
            vop2("v_lshrrev_b32", 54, int(3), candidate_geometry()),
            vop2("v_add_nc_u32", 54, vgpr(candidate_primitive()), 54),
            vop2("v_lshlrev_b32", 54, int(2), 54),
            vop2("v_add_nc_u32", 54, LITERAL, 54),
            CLASSES,
        ],
        mubuf("buffer_load_dword", 55, 54, DESCRIPTOR, int(0), 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_and_b32", 56, LITERAL, 55),
            PASSED_CLASS,
        ],
        vop3("v_cmp_eq_u32", 40, int(0), vgpr(56)).to_vec(),
        vop3_three("v_cndmask_b32", decision, int(0), MINUS_ONE, 40).to_vec(),
        vec![
            sop1("s_not_b32", 41, 40),
            vop2("v_min_f32", 57, vgpr(kept), distance),
        ],
        vop3_three("v_cndmask_b32", kept, vgpr(kept), vgpr(57), 41).to_vec(),
    ]
    .concat();
    Shape {
        body: Some(words),
        results: [
            output(Meaning::Hit),
            output(Meaning::Distance),
            committed_geometry(),
            committed_primitive(),
            kept,
            output(Meaning::Instance),
            output(Meaning::HitKind),
            output(Meaning::WeightI),
        ],
        ..shape
    }
}

/// The screen probes' first walk around the bounded tests' body, its
/// registers as the lift lists them.
fn screen_probe_rays() -> Shape {
    let shape = probe_walk(SCREEN_PROBES, SCREEN_PROBES_FIRST, PASSED_KEPT);
    let walked = walk(shape.ordinal()).unwrap();
    let body = walked.body.as_ref().unwrap();
    assert_eq!(body.decision, 59);
    assert_eq!(body.candidates[0], (44, Meaning::CandidateDistance));
    assert_eq!(
        walked.outputs[..4],
        [
            (30, Meaning::Hit),
            (31, Meaning::Instance),
            (28, Meaning::Distance),
            (29, Meaning::HitKind),
        ]
    );
    assert_eq!(walked.outputs[4], (17, Meaning::WeightI));
    assert_eq!(
        shape.results,
        [
            30,
            28,
            committed_geometry(),
            committed_primitive(),
            PASSED_KEPT,
            31,
            29,
            17
        ]
    );
    shape
}

/// Each of the screen probes' walks that step bounded, the three culling
/// back faces of their program with a far structure, the second deciding
/// in v68, and the first of their program without, deciding in v65,
/// stepped bounded and as the card walks candidates, gives the same hit,
/// distance, geometry, primitive, kept distance, instance, hit kind and
/// weight in every lane: before an opaque wall a square not opaque of the
/// class the body passes over leaves the wall as the hit and its own
/// distance kept, an opaque square of that class commits without the
/// body, and a square not opaque the body commits stops the ray. Taking
/// every triangle as opaque, as before, the square the body passes over
/// stops the ray instead.
#[test]
fn the_screen_probes_step_as_their_walk_of_candidates() {
    let scenes = [
        (
            layered(&[(1.0, true, PASSED_CLASS, false), (2.0, true, 0, true)]),
            (OPAQUE_GEOMETRY, 2.0, Some(1.0)),
        ),
        (
            layered(&[(1.0, true, PASSED_CLASS, true), (2.0, true, 0, false)]),
            (OPAQUE_GEOMETRY, 1.0, None),
        ),
        (
            layered(&[(1.0, true, 0, false), (2.0, true, 0, true)]),
            (SEE_THROUGH_GEOMETRY, 1.0, None),
        ),
    ];
    let ways = [Way::Stepped, Way::Candidates];
    let mut shapes = vec![screen_probe_rays()];
    shapes.extend(
        BOUNDED_PROBE_WALKS[1..]
            .iter()
            .map(|&(program, place, kept)| probe_walk(program, place, kept)),
    );
    for shape in &shapes {
        let named = format!("{:016x} walk {}", shape.program, shape.place);
        for (scene, (geometry, depth, kept)) in &scenes {
            for run in walked(shape, &ways, scene) {
                for (lane, ray) in scene.rays.iter().enumerate() {
                    let (stepped, candidates) = (run[0][lane], run[1][lane]);
                    assert_eq!(stepped, candidates, "{named} lane {lane}");
                    assert_eq!(
                        [stepped[0], stepped[2]],
                        [1, *geometry],
                        "{named} lane {lane}"
                    );
                    assert!(
                        near(stepped[1], depth_of(ray, *depth)),
                        "{named} lane {lane}"
                    );
                    match kept {
                        Some(at) => {
                            assert!(near(stepped[4], depth_of(ray, *at)), "{named} lane {lane}");
                        }
                        None => assert_eq!(stepped[4], FAR.to_bits(), "{named} lane {lane}"),
                    }
                }
            }
        }
        for run in walked(shape, &[Way::Opaque], &scenes[0].0) {
            for (lane, ray) in scenes[0].0.rays.iter().enumerate() {
                let forced = run[0][lane];
                assert_eq!(
                    [forced[0], forced[2]],
                    [1, SEE_THROUGH_GEOMETRY],
                    "{named} lane {lane}"
                );
                assert!(near(forced[1], depth_of(ray, 1.0)), "{named} lane {lane}");
            }
        }
    }
}

/// On WARP, whose query from the float past a triangle finds that triangle
/// again for some rays, each of the screen probes' walks that step bounded
/// meets a sloping square not opaque of the class the body passes over
/// 0.008 in front of a parallel opaque wall, as a probe's ray meets a
/// decal or a pane just before a wall: at each of [`SLOPES`] the walk
/// stepped ends at the wall in every lane, the square's distance kept, as
/// its walk of candidates does, so no probe's ray passes through the wall.
#[test]
fn the_screen_probes_further_traces_end_at_the_wall() {
    let layers = layered(&[(4.0, true, PASSED_CLASS, false), (4.008, true, 0, true)]);
    for (program, place, kept) in BOUNDED_PROBE_WALKS {
        let shape = probe_walk(program, place, kept);
        for slope in SLOPES {
            let scene = sloped(layers.clone(), slope);
            let warp = Gpu::warp().into_iter().filter(walks_rays);
            for run in walked_on(warp, &shape, &[Way::Stepped, Way::Candidates], &scene) {
                for (lane, (ours, theirs)) in run[0].iter().zip(&run[1]).enumerate() {
                    let named = format!("{program:016x} walk {place} {slope:?} lane {lane}");
                    assert_eq!([ours[0], ours[2]], [1, OPAQUE_GEOMETRY], "{named}");
                    assert_eq!(ours[..5], theirs[..5], "{named}");
                }
            }
        }
    }
}

/// The card's time for the screen probes' first walk stepped bounded
/// beside taking every triangle as opaque, as before, 4,096 groups of 32
/// rays, median of nine: in a room of opaque walls alone, where the look
/// for the nearest opaque triangle ends where the walk's own query found
/// its triangle; before a wall behind [`CLUTTER`] small opaque triangles,
/// where the card walks many boxes to find the nearest; and before eight
/// squares of the class the body passes over. Run by hand with
/// `--ignored`.
#[test]
#[ignore = "a measurement, printed: run with --ignored --nocapture"]
#[expect(
    clippy::print_stdout,
    reason = "the card time of each way is the test's record"
)]
fn screen_probes_timed() {
    let room = layered(&[(4.0, true, 0, true), (6.0, true, 0, true)]);
    let mut layers: Vec<(f32, bool, u32, bool)> = (1..=8_u8)
        .map(|layer| (f32::from(layer), true, PASSED_CLASS, false))
        .collect();
    layers.push((9.0, true, 0, true));
    let squares_before = layered(&layers);
    let cluttered = clutter();
    let Some(mut gpu) = cards().into_iter().next() else {
        return;
    };
    let scenes = [
        ("room", &room),
        ("clutter", &cluttered),
        ("eight squares", &squares_before),
    ];
    for (name, scene) in scenes {
        let Some(top) = top_level(&mut gpu, scene) else {
            return;
        };
        let start = start_of(scene);
        for way in [Way::Stepped, Way::Opaque] {
            let output = lowered(&screen_probe_rays(), way, HostFacts::default());
            let times = traced_timed(&mut gpu, &output, (&start, &top), (4096, 9));
            println!(
                "screen probes, {name}, {way:?}: median {:.3} ms, least {:.3} ms",
                times[times.len() / 2].as_secs_f64() * 1000.0,
                times[0].as_secs_f64() * 1000.0
            );
        }
    }
}
