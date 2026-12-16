//! Capped walks of candidates, as the switch of candidate walks makes them,
//! in the lowering and on the card. The tests' walks of the lift's
//! programs, their registers as the lift lists them, are put around bodies
//! of the tests' own ([`super::stepped_tests`], [`super::bounded_tests`])
//! and lowered walking the candidates the card shows them, capped, beside
//! the ways the walks were lowered before: every triangle taken as opaque,
//! stepping through the triangles, and walking candidates with no cap. A
//! capped walk traces with its walk's own flags, compares its count of
//! candidates with the cap, ends its query's walk there, and its loop has no
//! round counter. On the card, of twenty see-through squares before one the
//! body commits and an opaque wall, each the body passes over lets the ray
//! go on and the one it commits stops it, where taking every triangle as
//! opaque stops the ray at the first square and stepping passes the square
//! the body commits once past its own cap; a body taking an address from
//! the wave's first lane reads its own lane's; and a walk meeting more
//! candidates than the cap ends there with what it committed and stores its
//! results, counted where the program reports its events, where the walk
//! with no cap is cut off at the stage's limit and stores nothing.

use std::collections::BTreeMap;

use ravana_d3d::BufferView;

use super::LowerInput;
use super::attempt::Attempt;
use super::bounded_tests::{
    LEFT_LANES, OPAQUE_GEOMETRY, SEE_THROUGH_GEOMETRY, bounded, bounded_first_lane, crossed_halves,
    layered, rectangle, split,
};
use super::card::{HeapView, Held, LANES, traced_ran};
use super::options::{HostFacts, LowerModes};
use super::stepped_tests::{
    FAR, GEOMETRY_CLASSES, KEY, NULL, PASSED_CLASS, PROBES, RECORDED, Scene, Shape, Way, cards,
    depth_of, events_view, lowered, near, results_of, squares, start_of, switches_of, top_level,
    walk_program, walked, walked_form,
};
use crate::dxil::op::Operation;
use crate::dxil::{Op, Predicate, Value};
use crate::emit::binding::{CUT_OFF, EVENT_BYTES, EVENTS, STEPS_CAPPED, events_slot};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{int, vgpr, vop1, vop2};
use crate::lift::{
    CANDIDATE_CAP, Commit, Meaning, OPACITY, SeeThrough, first_ordinal, query_flags, step_flags,
    walk,
};

/// The VGPR the passing body keeps the nearest distance it passes over in.
const KEPT: u32 = 52;

/// The probes' first walk around a body that passes over every candidate,
/// its decision 0, and keeps the nearest distance it passes over in
/// [`KEPT`]; each lane stores whether it hit, the distance and the kept
/// distance.
fn passing() -> Shape {
    let ordinal = first_ordinal(PROBES) + u32::try_from(RECORDED).unwrap();
    let walked = walk(ordinal).unwrap();
    let body = walked.body.as_ref().unwrap();
    assert_eq!((body.decision, body.commit), (60, Commit::When(u32::MAX)));
    assert_eq!(body.candidates[0], (42, Meaning::CandidateDistance));
    assert_eq!(
        walked.outputs[..3],
        [
            (22, Meaning::Hit),
            (21, Meaning::Instance),
            (20, Meaning::Distance)
        ]
    );
    Shape {
        program: PROBES,
        place: RECORDED,
        entries: vec![(KEPT, FAR.to_bits())],
        body: Some(vec![
            vop1("v_mov_b32", 60, int(0)),
            vop2("v_min_f32", KEPT, vgpr(KEPT), 42),
        ]),
        results: [22, 20, KEPT, 22, 22, 22, 22, 22],
    }
}

/// What a program lowered makes, untidied.
#[derive(Debug)]
struct Made {
    /// How many loop headers have a round counter.
    counters: usize,
    /// Whether a value is compared to be at or past the cap.
    compared: bool,
    /// The DXIL operations called, by code.
    called: Vec<u32>,
    /// The flags each query is made with, in order.
    flags: Vec<i64>,
}

/// What `shape`'s program lowered `way` for a plain host makes.
fn made(shape: &Shape, way: Way) -> Made {
    let (native, marks) = walk_program(shape);
    let prepared = walked_form(&native, marks, shape, way);
    let input = LowerInput {
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: HostFacts::default(),
        switches: switches_of(way),
        modes: LowerModes::default(),
        program: KEY,
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    attempt.walk().unwrap();
    let counters = attempt.counters.len();
    let module = &attempt.out.module;
    let cap = i64::from(CANDIDATE_CAP);
    let mut found = Made {
        counters,
        compared: false,
        called: Vec::new(),
        flags: Vec::new(),
    };
    for &at in module.blocks.iter().flat_map(|block| &block.instructions) {
        match &module.instructions[at as usize].op {
            Op::Compare(Predicate::UGe, _, bound) if module.int_value(*bound) == Some(cap) => {
                found.compared = true;
            }
            Op::Call(Value::Function(function), arguments) => {
                let named = module
                    .functions
                    .get(*function as usize)
                    .is_some_and(|function| function.name.starts_with("dx.op."));
                let Some((&code, rest)) = arguments.split_first().filter(|_| named) else {
                    continue;
                };
                let code = u32::try_from(module.int_value(code).unwrap()).unwrap();
                if code == Operation::AllocateRayQuery as u32 {
                    found.flags.push(module.int_value(rest[0]).unwrap());
                }
                found.called.push(code);
            }
            _ => {}
        }
    }
    found
}

/// How many times `made` calls `operation`.
fn calls(made: &Made, operation: Operation) -> usize {
    made.called
        .iter()
        .filter(|&&code| code == operation as u32)
        .count()
}

/// Capped, a walk with a body and a walk splitting its candidates by
/// facing make their queries with their walks' own flags, compare their
/// count of candidates with the cap and end their query's walk once, and
/// the loop around a body has no round counter, as the cap ends it; with no
/// cap neither ends a walk nor compares with the cap, and that loop has its
/// counter. Taking every triangle as opaque, the grid gather's walk is made
/// with every triangle opaque in place of its own flags.
#[test]
fn capped_walks_end_their_queries_at_the_cap() {
    for (shape, looped) in [(passing(), true), (bounded(), true), (split(), false)] {
        let own = i64::from(walk(shape.ordinal()).unwrap().flags);
        let capped = made(&shape, Way::Candidates);
        assert_eq!(capped.counters, 0, "{capped:?}");
        assert!(capped.compared, "{capped:?}");
        assert_eq!(calls(&capped, Operation::RayQueryAbort), 1, "{capped:?}");
        assert_eq!(capped.flags, [own], "{capped:?}");
        let uncapped = made(&shape, Way::Uncapped);
        assert_eq!(uncapped.counters, usize::from(looped), "{uncapped:?}");
        assert!(!uncapped.compared, "{uncapped:?}");
        assert_eq!(
            calls(&uncapped, Operation::RayQueryAbort),
            0,
            "{uncapped:?}"
        );
        assert_eq!(uncapped.flags, [own], "{uncapped:?}");
        for operation in [
            Operation::RayQueryCandidateTriangleRayT,
            Operation::RayQueryCommitNonOpaqueTriangleHit,
        ] {
            assert!(calls(&capped, operation) > 0, "{operation:?}");
        }
    }
    let grid = bounded();
    let own = walk(grid.ordinal()).unwrap().flags;
    let forced = query_flags(grid.ordinal(), own, true, SeeThrough::NONE);
    assert_eq!(forced & OPACITY, step_flags(0));
    assert_ne!(forced, own);
    assert_eq!(made(&grid, Way::Opaque).flags, [i64::from(forced)]);
}

/// Twenty see-through squares of the class the body passes over, then a
/// see-through square of a class it commits, then an opaque wall, every
/// ray crossing one triangle of each square: walking the candidates
/// capped, the body passes over the twenty, the first one's distance kept,
/// and the square it commits stops every ray. Taking every triangle as
/// opaque, as the walks the old path made opaque did, the first square the
/// body passes over stops the ray and no body runs; stepping, as the walks
/// the old path stepped did, the walk takes the nearest opaque triangle
/// once it has shown its body its cap's candidates, so the rays pass the
/// square the body commits and stop at the wall.
#[test]
fn the_test_decides_each_see_through_triangle() {
    let mut layers: Vec<(f32, bool, u32, bool)> = (1..=20_u8)
        .map(|layer| (f32::from(layer) * 0.5, true, PASSED_CLASS, false))
        .collect();
    layers.push((10.5, true, 0, false));
    layers.push((11.0, true, 0, true));
    let scene = crossed_halves(layered(&layers));
    let through = scene.see_through.iter().filter(|&&held| held).count();
    assert!(through <= GEOMETRY_CLASSES);
    let ways = [Way::Candidates, Way::Opaque, Way::Stepped];
    for run in walked(&bounded(), &ways, &scene) {
        for (lane, ray) in scene.rays.iter().enumerate() {
            let [capped, opaque, stepped] = [&run[0][lane], &run[1][lane], &run[2][lane]];
            assert_eq!(
                [capped[0], capped[2], capped[3]],
                [1, SEE_THROUGH_GEOMETRY, 20],
                "lane {lane}: the square the body commits"
            );
            assert!(near(capped[1], depth_of(ray, 10.5)), "lane {lane}");
            assert!(near(capped[4], depth_of(ray, 0.5)), "lane {lane}");
            assert_eq!(
                [opaque[0], opaque[2], opaque[3], opaque[4]],
                [1, SEE_THROUGH_GEOMETRY, 0, FAR.to_bits()],
                "lane {lane}: the first square passed over"
            );
            assert!(near(opaque[1], depth_of(ray, 0.5)), "lane {lane}");
            assert_eq!(
                [stepped[0], stepped[2]],
                [1, OPAQUE_GEOMETRY],
                "lane {lane}: the wall"
            );
            assert!(near(stepped[1], depth_of(ray, 11.0)), "lane {lane}");
        }
    }
}

/// Before an opaque wall at 4, two see-through rectangles side by side at
/// 2, the left one of the class the body passes over and the right one of
/// a class it commits, the first [`LEFT_LANES`] rays crossing the left
/// one, every lane shown its rectangle at its first step: walking the
/// candidates capped, a body taking its class's address from the wave's
/// first lane reads its own lane's, so the left lanes pass over theirs to
/// the wall, the rectangle's distance kept, and the right lanes commit
/// theirs; with no cap it reads the first lane's, and every lane passes
/// over its rectangle to the wall.
#[test]
fn a_capped_body_reads_its_own_lane() {
    let mut scene = squares(&[(4.0, true, 0)]);
    for (side, class) in [((-2.0, 0.5), PASSED_CLASS), ((0.5, 2.0), 0)] {
        scene.triangles.extend(rectangle(2.0, side));
        scene.classes.extend([class; 2]);
    }
    scene.see_through = vec![false, false, true, true, true, true];
    let ways = [Way::Candidates, Way::Uncapped];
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

/// The depth between one triangle of [`stack`] and the next.
const STACKED: f32 = 90.0 / 65_536.0;

/// One triangle more than the cap, each across the way of every ray of
/// [`squares`], facing it, one at each depth from 0.5 on, [`STACKED`]
/// apart, to about 90.5, which the walk takes as not opaque.
fn stack() -> Scene {
    let last = u16::try_from(CANDIDATE_CAP).unwrap();
    let mut scene = squares(&[]);
    scene.triangles = (0..=last)
        .map(|at| {
            let z = 0.5 + f32::from(at) * STACKED;
            [-8.0, -8.0, z, -8.0, 24.0, z, 24.0, -8.0, z]
        })
        .collect();
    scene
}

/// The count of the event at byte `kind` of the tests' program in the
/// events `held`.
fn counted(held: &[u32], kind: u32) -> u32 {
    let place = KEY % u64::from(EVENTS) * u64::from(EVENT_BYTES / 4);
    held[usize::try_from(place + u64::from(kind / 4)).unwrap()]
}

/// Every ray meets one candidate more than the cap and the body passes
/// over each: walking them capped, each lane's walk ends at the cap with
/// nothing committed, its distance the ray's extent and the nearest it
/// kept one of the stack's, stores its results, and is counted once where
/// the program reports its events, none cut off. With no cap, the loop's
/// round counter cuts each lane off at the stage's limit, and the lane
/// stores nothing.
#[test]
fn past_the_cap_a_walk_ends_with_what_it_committed() {
    let scene = stack();
    let host = HostFacts {
        null_slot: NULL,
        events: true,
        ..HostFacts::default()
    };
    let capped = lowered(&passing(), Way::Candidates, host);
    let uncapped = lowered(&passing(), Way::Uncapped, host);
    let start = start_of(&scene);
    let strides = vec![0; 64];
    for mut gpu in cards() {
        let Some(top) = top_level(&mut gpu, &scene) else {
            continue;
        };
        let view = events_view();
        let views = [HeapView {
            slot: events_slot(NULL),
            writable: true,
            held: Held::Buffer(BufferView::Raw, &view),
        }];
        let (after, held) = traced_ran(&mut gpu, &capped, (&start, &top), (&views, Some(&strides)));
        for (lane, got) in results_of(&after).iter().enumerate() {
            let ray = &scene.rays[lane];
            assert_eq!([got[0], got[1]], [0, ray.extent.to_bits()], "lane {lane}");
            let kept = f32::from_bits(got[2]);
            assert!(
                (depth_of(ray, 0.5)..=depth_of(ray, 90.5)).contains(&kept),
                "lane {lane}: {kept}"
            );
        }
        assert_eq!(
            counted(&held[0], STEPS_CAPPED),
            LANES,
            "every lane capped once"
        );
        assert_eq!(counted(&held[0], CUT_OFF), 0, "no lane cut off");
        let (after, held) = traced_ran(
            &mut gpu,
            &uncapped,
            (&start, &top),
            (&views, Some(&strides)),
        );
        for (lane, got) in results_of(&after).iter().enumerate() {
            assert_eq!(got, &[0; 8], "lane {lane}: nothing stored");
        }
        assert_eq!(counted(&held[0], CUT_OFF), LANES, "every lane cut off");
        assert_eq!(counted(&held[0], STEPS_CAPPED), 0);
    }
}
