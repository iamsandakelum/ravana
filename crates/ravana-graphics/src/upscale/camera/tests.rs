//! The game's camera: what is taken, its projection against the stand-in
//! camera's, the motion of clip space between two cameras, and the
//! constants a frame is given.

use super::{Camera, Refused, Seen, Wide, counts_since, fill, projection, reset_due, single};
use crate::upscale::abi;
use crate::upscale::plan::{self, Lens, SAME, View};

/// The dispatch's view of a frame drawn at 1484x835 for 2560x1440, its
/// planes far first as the game names them, a field of view of 50 degrees
/// and depth 1 near.
fn dispatch() -> View {
    View {
        jitter: [0.25, -0.5],
        motion: [1484.0, 835.0],
        render: [1484, 835],
        output: [2560, 1440],
        near: 10_000.0,
        far: 0.15,
        fov_y: 50_f32.to_radians(),
        reset: false,
        flags: plan::INVERTED_DEPTH,
    }
}

/// The game's record of a camera at `place`, turned `heading` radians to
/// the left about the world's up from looking down +y: its right, up and
/// back directions and its place as rows, its planes far first.
fn camera(place: [f32; 3], heading: f32) -> Camera {
    let (sin, cos) = heading.sin_cos();
    Camera {
        matrix: [
            [cos, sin, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [sin, -cos, 0.0, 0.0],
            [place[0], place[1], place[2], 1.0],
        ],
        near: 10_000.0,
        far: 0.15,
        fov_degrees: 50.0,
        aspect: 16.0 / 9.0,
    }
}

/// Where `camera` puts the world's `point` in clip space, worked out
/// apart from the module: the point's distances along the camera's right,
/// up and forward directions, then the projection's four numbers for depth
/// 1 near.
fn clip_of(camera: &Camera, point: [f64; 3]) -> [f64; 4] {
    let row = |at: usize| camera.matrix[at].map(f64::from);
    let (right, up, back, place) = (row(0), row(1), row(2), row(3));
    let away = [0, 1, 2].map(|at| point[at] - place[at]);
    let along = |axis: [f64; 4]| away[0] * axis[0] + away[1] * axis[1] + away[2] * axis[2];
    let (x, y, z) = (along(right), along(up), -along(back));
    let tall = 1.0 / (f64::from(camera.fov_degrees).to_radians() / 2.0).tan();
    let wide = tall / f64::from(camera.aspect);
    let (near, far) = (0.15, 10_000.0);
    let scale = near / (near - far);
    let shift = near * far / (far - near);
    [x * wide, y * tall, z * scale + shift, z]
}

/// The row `point` times `matrix`.
fn moved(point: [f64; 4], matrix: &Wide) -> [f64; 4] {
    [0, 1, 2, 3].map(|column| (0..4).map(|at| point[at] * matrix[at][column]).sum())
}

/// Whether `a` and `b` agree to `slack` of the larger, or of 1 below it.
fn near_to(a: f64, b: f64, slack: f64) -> bool {
    (a - b).abs() <= slack * a.abs().max(b.abs()).max(1.0)
}

/// The projection a camera taken is given is the stand-in camera's lens
/// for the same numbers, both ways round, with its inverse.
#[test]
fn the_projection_is_the_stand_in_s_lens() {
    for inverted in [false, true] {
        let (to, from) = projection(0.15, 10_000.0, 0.9, 16.0 / 9.0, inverted);
        let lens = Lens::of(0.15, 10_000.0, 0.9, 16.0 / 9.0, inverted).unwrap();
        for (ours, theirs) in [
            (single(&to), lens.matrix()),
            (single(&from), lens.inverse()),
        ] {
            for (row, other) in ours.iter().zip(theirs.iter()) {
                for (value, expected) in row.iter().zip(other.iter()) {
                    assert!(
                        near_to(f64::from(*value), f64::from(*expected), 1e-5),
                        "{ours:?} against {theirs:?}"
                    );
                }
            }
        }
    }
}

/// A camera is taken with its planes in either order, and refused when a
/// number is not finite, its axes stray from length one or right angles,
/// its numbers make no projection, or its planes or field of view are not
/// the dispatch's.
#[test]
fn cameras_are_taken_only_as_the_dispatch_names_them() {
    let view = dispatch();
    let game = camera([1000.0, -2000.0, 35.0], 0.3);
    assert!(Seen::of(&game, &view).is_ok());
    assert!(
        Seen::of(
            &Camera {
                near: 0.15,
                far: 10_000.0,
                ..game
            },
            &view
        )
        .is_ok()
    );
    let refused = |change: fn(&mut Camera)| {
        let mut changed = game;
        change(&mut changed);
        Seen::of(&changed, &view).err()
    };
    assert_eq!(
        refused(|camera| camera.matrix[0][1] = f32::NAN),
        Some(Refused::NotFinite)
    );
    assert_eq!(
        refused(|camera| camera.aspect = f32::INFINITY),
        Some(Refused::NotFinite)
    );
    assert_eq!(
        refused(|camera| camera.matrix[0] = [1.1, 0.0, 0.0, 0.0]),
        Some(Refused::Axes)
    );
    assert_eq!(
        refused(|camera| camera.matrix[1] = [0.2, 0.0, 0.98, 0.0]),
        Some(Refused::Axes)
    );
    assert_eq!(
        refused(|camera| camera.far = 0.0),
        Some(Refused::Projection)
    );
    assert_eq!(
        refused(|camera| camera.aspect = 0.0),
        Some(Refused::Projection)
    );
    assert_eq!(
        refused(|camera| camera.near = 5_000.0),
        Some(Refused::NotTheDispatch)
    );
    assert_eq!(
        refused(|camera| camera.fov_degrees = 60.0),
        Some(Refused::NotTheDispatch)
    );
}

/// The motion of clip space takes a point where this camera sees it to
/// where the earlier camera saw it, and back, for cameras far from the
/// origin: to a millionth in f64, the record's f32 axes being of length
/// one only to f32's own precision, and to a hundred-thousandth of the
/// picture in the constants' f32.
#[test]
fn motion_takes_points_where_the_earlier_camera_saw_them() {
    let view = dispatch().planes_in_order();
    let (before, after) = (
        camera([1000.0, -2000.0, 35.0], 0.30),
        camera([1003.5, -1998.0, 35.4], 0.34),
    );
    let earlier = Seen::of(&before, &view).unwrap();
    let now = Seen::of(&after, &view).unwrap();
    let to_earlier = now.clip_to_clip(&earlier, now.place);
    let from_earlier = earlier.clip_to_clip(&now, now.place);
    let narrow = single(&to_earlier).map(|row| row.map(f64::from));
    for point in [
        [1010.0, -1950.0, 36.0],
        [990.0, -1900.0, 30.0],
        [1003.0, -1990.0, 35.0],
    ] {
        let (seen, saw) = (clip_of(&after, point), clip_of(&before, point));
        let there = moved(seen, &to_earlier);
        let back = moved(saw, &from_earlier);
        for at in 0..4 {
            assert!(
                near_to(there[at], saw[at], 1e-6),
                "{there:?} against {saw:?}"
            );
            assert!(
                near_to(back[at], seen[at], 1e-6),
                "{back:?} against {seen:?}"
            );
        }
        let rough = moved(seen, &narrow);
        for at in 0..2 {
            assert!(
                (rough[at] / rough[3] - saw[at] / saw[3]).abs() < 1e-5,
                "{rough:?} against {saw:?}"
            );
        }
    }
}

/// A frame given the game's camera carries its projection, place, axes and
/// shape, leaving the history's reset to its caller; with none earlier its
/// motion is none and a reset is due, and the next frame carries the motion
/// from it with none due; a camera not taken, or none read, leaves the
/// stand-in's constants with no reset due, and the next camera taken is
/// due one again; each is counted.
#[test]
fn frames_carry_the_game_s_camera() {
    let view = dispatch().planes_in_order();
    let stand_in = view.constants([1.0; 2], [1.0; 2]);
    let unchanged = |constants: &abi::Constants| {
        constants.matrices == stand_in.matrices
            && constants.axes == stand_in.axes
            && constants.planes.map(f32::to_bits) == stand_in.planes.map(f32::to_bits)
            && constants.switches == stand_in.switches
    };
    let _ = counts_since();
    let first = camera([1000.0, -2000.0, 35.0], 0.30);
    assert!(reset_due(Some(&first), &view));
    let mut given = stand_in;
    fill(&mut given, Some(&first), &view);
    assert_eq!(given.switches[abi::RESET], abi::NO);
    assert_eq!((given.matrices[3], given.matrices[4]), (SAME, SAME));
    assert_eq!(
        given.matrices[0],
        single(&Seen::of(&first, &view).unwrap().to_clip)
    );
    assert_eq!(given.axes[0], [1000.0, -2000.0, 35.0]);
    assert_eq!(given.axes[1], [0.0, 0.0, 1.0]);
    let (sin, cos) = 0.30_f32.sin_cos();
    assert_eq!(given.axes[2], [cos, sin, 0.0]);
    assert_eq!(given.axes[3], [-sin, cos, 0.0]);
    assert_eq!(given.planes[3], 16.0 / 9.0);
    let second = camera([1003.5, -1998.0, 35.4], 0.34);
    assert!(!reset_due(Some(&second), &view));
    let mut next = stand_in;
    fill(&mut next, Some(&second), &view);
    let (earlier, now) = (
        Seen::of(&first, &view).unwrap(),
        Seen::of(&second, &view).unwrap(),
    );
    assert_eq!(
        next.matrices[3],
        single(&now.clip_to_clip(&earlier, now.place))
    );
    assert_eq!(
        next.matrices[4],
        single(&earlier.clip_to_clip(&now, now.place))
    );
    let wider = Camera {
        fov_degrees: 70.0,
        ..second
    };
    assert!(!reset_due(Some(&wider), &view));
    let mut kept = stand_in;
    fill(&mut kept, Some(&wider), &view);
    assert!(unchanged(&kept));
    assert!(reset_due(Some(&second), &view));
    assert!(!reset_due(Some(&wider), &view));
    assert!(!reset_due(None, &view));
    let mut again = stand_in;
    fill(&mut again, Some(&second), &view);
    assert_eq!(again.matrices[3], SAME);
    let mut unread = stand_in;
    fill(&mut unread, None, &view);
    assert!(unchanged(&unread));
    assert_eq!(counts_since(), [3, 1, 1]);
}
