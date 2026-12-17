//! DLSS's history through the game's repeated resets: the game's jitter
//! sequence, which upscalings follow the one before, the warm-up of a run,
//! and a cut of the camera, which starts the history again.

use super::{History, MOST_MOVE, MOST_TURN, Sample, WARM_UP, jitter_at, phase_of, phases};
use crate::upscale::camera::Camera;
use crate::upscale::plan::{self, View};
use crate::upscale::record::Request;

/// The game's record of a camera at `place`, turned `heading` degrees to
/// the left about the world's up from looking down +y: its right, up and
/// back directions and its place as rows, its planes far first.
fn camera(place: [f32; 3], heading: f32) -> Camera {
    let (sin, cos) = heading.to_radians().sin_cos();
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

/// The jitter of sample `phase` of the game's sequence, as a dispatch
/// gives it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a dispatch gives its jitter in f32"
)]
fn jitter(phase: u32) -> [f32; 2] {
    jitter_at(phase).map(|axis| axis as f32)
}

/// A dispatch of a frame drawn at 960x544 for 1920x1080 asking to start
/// the history again, jittered by sample `phase` of the game's sequence,
/// its planes far first as the game names them, a field of view of 50
/// degrees and depth 1 near, with the game's camera `seen`.
fn request(phase: u32, seen: Option<Camera>) -> Request {
    Request {
        list: 0,
        textures: [(1, 0), (2, 0), (3, 0), (0, 0), (0, 0), (0, 0), (7, 0)],
        view: View {
            jitter: jitter(phase),
            motion: [960.0, 544.0],
            render: [960, 544],
            output: [1920, 1080],
            near: 10_000.0,
            far: 0.15,
            fov_y: 50_f32.to_radians(),
            reset: true,
            flags: plan::HDR | plan::INVERTED_DEPTH | plan::OWN_EXPOSURE,
        },
        pre_exposure: 1.0,
        frame_ms: 33.3,
        camera: None,
        seen,
    }
}

/// Upscaling `number`, jittered by sample `phase`, its camera `along` units
/// down the world's first axis and turned `heading` degrees.
fn sample(number: u64, phase: u32, along: f32, heading: f32) -> Sample {
    Sample::of(
        number,
        &request(phase, Some(camera([along, -5.0, 2.0], heading))),
    )
    .unwrap()
}

/// The game's jitter sequence: 32 samples for a render of half the output's
/// width, 18 for two thirds and 8 for the whole, eight times the scale
/// squared cut to a whole number, none for an empty render; the first
/// sample at the pixel's centre; every sample found again from its jitter
/// in f32, none for a jitter off the sequence; and over 32 samples x
/// reaches -0.401 to 0.490 and y -0.419 to 0.475, as the game's dispatches
/// reach them at that scale.
#[test]
fn the_game_s_jitter_sequence() {
    assert_eq!(phases(960, 1920), Some(32));
    assert_eq!(phases(1280, 1920), Some(18));
    assert_eq!(phases(1920, 1920), Some(8));
    assert_eq!(phases(1472, 2560), Some(24));
    assert_eq!(phases(0, 1920), None);
    assert_eq!(jitter_at(0), [0.0, 0.0]);
    for phase in 0..32 {
        assert_eq!(phase_of(jitter(phase), 32), Some(phase));
    }
    assert_eq!(phase_of([0.3, 0.3], 32), None);
    assert_eq!(phase_of(jitter(20), 18), None);
    let spread = |axis: usize| {
        (0..32).fold([f64::MAX, f64::MIN], |[least, most], phase| {
            let at = jitter_at(phase)[axis];
            [least.min(at), most.max(at)]
        })
    };
    let rounded = |pair: [f64; 2]| pair.map(|value| (value * 1000.0).round());
    assert_eq!(rounded(spread(0)), [-401.0, 490.0]);
    assert_eq!(rounded(spread(1)), [-419.0, 475.0]);
}

/// An upscaling is told only with the game's camera taken against its
/// dispatch and a jitter of the sequence: none without a camera, with a
/// camera whose field of view is not the dispatch's, or with a jitter off
/// the sequence.
#[test]
fn samples_need_the_camera_and_the_sequence() {
    let seen = camera([100.0, -5.0, 2.0], 0.0);
    let told = Sample::of(5, &request(3, Some(seen))).unwrap();
    assert_eq!((told.number, told.phase, told.phases), (5, 3, 32));
    assert_eq!(told.textures, [1, 2, 3, 7]);
    assert_eq!(Sample::of(5, &request(3, None)), None);
    let wide = Camera {
        fov_degrees: 70.0,
        ..seen
    };
    assert_eq!(Sample::of(5, &request(3, Some(wide))), None);
    let mut off = request(3, Some(seen));
    off.view.jitter = [0.3, 0.3];
    assert_eq!(Sample::of(5, &off), None);
}

/// An upscaling follows the one before when it is the very next, of the
/// same textures, sizes and lens, its jitter the next sample, the last
/// sample followed by the first, and its camera moved or turned within
/// [`MOST_MOVE`] units and [`MOST_TURN`] degrees; it does not where a number
/// or a sample is skipped or repeated, a texture, the render or the field
/// of view differ, the camera stands still, or it moves or turns further.
#[test]
fn samples_follow_only_the_one_before() {
    let before = sample(10, 4, 100.0, 0.0);
    assert!(sample(11, 5, 100.2, 0.0).follows(&before));
    assert!(sample(11, 5, 100.0, 1.0).follows(&before));
    assert!(sample(11, 0, 100.2, 0.0).follows(&sample(10, 31, 100.0, 0.0)));
    assert!(!sample(12, 5, 100.2, 0.0).follows(&before));
    assert!(!sample(10, 5, 100.2, 0.0).follows(&before));
    assert!(!sample(11, 6, 100.2, 0.0).follows(&before));
    assert!(!sample(11, 4, 100.2, 0.0).follows(&before));
    assert!(!sample(11, 5, 100.0, 0.0).follows(&before));
    assert!(!sample(11, 5, 100.0 + MOST_MOVE + 0.5, 0.0).follows(&before));
    assert!(!sample(11, 5, 100.0, MOST_TURN + 1.0).follows(&before));
    let mut other = sample(11, 5, 100.2, 0.0);
    other.textures[3] = 8;
    assert!(!other.follows(&before));
    let mut smaller = sample(11, 5, 100.2, 0.0);
    smaller.render = [944, 528];
    assert!(!smaller.follows(&before));
    let mut zoomed = sample(11, 5, 100.2, 0.0);
    zoomed.lens[2] = 40_f32.to_radians();
    zoomed.camera.fov_degrees = 40.0;
    assert!(!zoomed.follows(&before));
}

/// A run of upscalings each asking to start the history again and each
/// following the one before passes the first [`WARM_UP`] resets on and
/// keeps DLSS's history from the next; an upscaling asking for none starts
/// nothing and ends the run, so the next run warms up again.
#[test]
fn a_run_keeps_the_history_past_its_warm_up() {
    let mut history = History::default();
    let started: Vec<bool> = (0..6)
        .map(|at| {
            let step = u32::try_from(at).unwrap();
            let along = 100.0 + 0.25 * f32::from(u16::try_from(at).unwrap());
            history.started(true, Some(sample(20 + at, step, along, 0.0)))
        })
        .collect();
    assert_eq!(started, [true, true, true, false, false, false]);
    assert_eq!(WARM_UP, 3);
    assert!(!history.started(false, None));
    assert!(history.started(true, Some(sample(27, 7, 102.0, 0.0))));
    assert!(history.started(true, Some(sample(28, 8, 102.25, 0.0))));
}

/// A cut of the camera starts the history again inside a run already
/// keeping it: an upscaling whose camera jumps 40 units, or turns 30
/// degrees, passes its reset on, as does every reset without a sample, and
/// the run warms up again from it.
#[test]
fn a_cut_starts_the_history_again() {
    let mut history = History::default();
    for (at, phase) in (0..5).zip(0_u32..) {
        let along = 100.0 + 0.25 * f32::from(u16::try_from(at).unwrap());
        history.started(true, Some(sample(30 + at, phase, along, 0.0)));
    }
    assert!(!history.started(true, Some(sample(35, 5, 101.5, 0.0))));
    assert!(history.started(true, Some(sample(36, 6, 141.5, 0.0))));
    assert!(history.started(true, Some(sample(37, 7, 141.75, 0.0))));
    assert!(history.started(true, Some(sample(38, 8, 142.0, 0.0))));
    assert!(!history.started(true, Some(sample(39, 9, 142.25, 0.0))));
    assert!(history.started(true, Some(sample(40, 10, 142.25, 30.0))));
    assert!(history.started(true, None));
    assert!(history.started(true, Some(sample(42, 12, 142.5, 30.0))));
}
