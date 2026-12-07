//! The latency markers: each set once and in their order for every frame,
//! from the game's side and the present's, as before with the game's side
//! off, and on the card through Streamline from the game's threads and the
//! present's, with the constants of the game's camera.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use super::Frames;
use crate::upscale::abi;

/// The markers of a frame up to its present start, in their order.
const ORDER: [u32; 4] = [
    abi::SIMULATION_START,
    abi::SIMULATION_END,
    abi::RENDER_SUBMIT_START,
    abi::RENDER_SUBMIT_END,
];

/// Whether `marks` hold each of [`ORDER`] once for each of `frames`, in
/// that order within the frame.
fn each_once_in_order(marks: &[(u32, u64)], frames: RangeInclusive<u64>) -> bool {
    frames.into_iter().all(|frame| {
        let of: Vec<u32> = marks
            .iter()
            .filter(|(_, at)| *at == frame)
            .map(|(marker, _)| *marker)
            .collect();
        of == ORDER
    })
}

/// With the game's side on, the first frame's markers come from its
/// present; each frame after starts its simulation as the game's present
/// call before it returns, ends it with its render submission's start at
/// the game's first origin event or submission, a second setting nothing,
/// and ends its render submission at its own present call, the present
/// then finding nothing missing; with no origin event or submission
/// between, the present call sets them.
#[test]
fn the_game_s_frame_loop_sets_each_marker_once() {
    let mut frames = Frames::new();
    let mut marks = Vec::new();
    let mut set = |marker: u32, frame: u64| marks.push((marker, frame));
    assert!(frames.up_to_submitted(1, &mut set));
    frames.presented(1, true, &mut set);
    assert!(frames.awaited);
    frames.submits(&mut set);
    assert!(!frames.awaited);
    frames.submits(&mut set);
    assert!(frames.up_to_submitted(2, &mut set));
    assert!(!frames.up_to_submitted(2, &mut set));
    frames.presented(2, true, &mut set);
    assert!(frames.up_to_submitted(3, &mut set));
    assert!(each_once_in_order(&marks, 1..=3));
    assert_eq!(marks.len(), 12);
    assert_eq!(
        &marks[4..7],
        &[
            (abi::SIMULATION_START, 2),
            (abi::SIMULATION_END, 2),
            (abi::RENDER_SUBMIT_START, 2)
        ]
    );
}

/// A present made after the game's present call returned sets nothing for
/// its frame and leaves the next frame's simulation awaited.
#[test]
fn a_late_present_leaves_the_next_frame_awaited() {
    let mut frames = Frames::new();
    let mut marks = Vec::new();
    let mut set = |marker: u32, frame: u64| marks.push((marker, frame));
    assert!(frames.up_to_submitted(1, &mut set));
    frames.presented(1, true, &mut set);
    assert!(!frames.up_to_submitted(1, &mut set));
    assert!(frames.awaited);
    frames.submits(&mut set);
    assert!(frames.up_to_submitted(2, &mut set));
    assert!(each_once_in_order(&marks, 1..=2));
    assert_eq!(marks.len(), 8);
}

/// With the game's side off, a present's end starts the next frame's
/// simulation, the game's submissions set nothing, and the next present
/// sets the rest of that frame's markers, as before.
#[test]
fn without_the_game_s_side_presents_set_them_as_before() {
    let mut frames = Frames::new();
    let mut marks = Vec::new();
    let mut set = |marker: u32, frame: u64| marks.push((marker, frame));
    assert!(frames.up_to_submitted(1, &mut set));
    frames.presented(1, false, &mut set);
    assert!(!frames.awaited);
    frames.submits(&mut set);
    assert!(frames.up_to_submitted(2, &mut set));
    frames.presented(2, false, &mut set);
    assert!(frames.up_to_submitted(3, &mut set));
    assert!(each_once_in_order(&marks, 1..=3));
    assert_eq!(marks[4], (abi::SIMULATION_START, 2));
    assert_eq!(marks[5], (abi::SIMULATION_END, 2));
}

/// The variable that runs [`frame_generation_child`] in a process of its
/// own.
const CHILD: &str = "RAVANA_TEST_FRAME_GENERATION_CHILD";

/// Streamline's folder under the home of this PC's user, where `ravana
/// get dlss` puts it; none when it is not there.
fn fetched() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Ravana");
    let folder = crate::upscale::library::folder(&home);
    folder.join("sl.interposer.dll").is_file().then_some(folder)
}

/// Where Streamline's files are, [`frame_generation_child`] in a process of
/// its own, as Streamline starts once a process: it passes.
#[test]
fn frame_generation_takes_the_markers_and_the_camera() {
    if fetched().is_none() {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "upscale::markers::tests::frame_generation_child",
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Run by [`frame_generation_takes_the_markers_and_the_camera`] alone,
/// where the card runs DLSS Frame Generation: Streamline starts with it,
/// takes a device made after it, takes the markers of six frames
/// ([`markers_from_two_threads`]) and the constants of the game's camera
/// ([`camera_constants`]), then shuts down. Elsewhere, and in any other
/// run, nothing runs.
#[test]
fn frame_generation_child() {
    use crate::upscale::library;

    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let folder = fetched().unwrap();
    match library::start(&folder, true) {
        Ok(()) => {}
        Err(why) if why == library::NOT_HERE => return,
        Err(why) => panic!("Streamline did not start: {why}"),
    }
    if !library::generation_here() {
        library::shut_down();
        return;
    }
    let card = crate::adapter::chosen().unwrap();
    let mut device: Option<windows::Win32::Graphics::Direct3D12::ID3D12Device> = None;
    unsafe {
        windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(
            &card.adapter,
            windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0,
            &raw mut device,
        )
    }
    .unwrap();
    let device = device.unwrap();
    assert!(library::device_made(&device).is_some());
    let streamline = library::library().unwrap();
    assert!(library::generation().is_some());
    markers_from_two_threads(streamline);
    camera_constants(streamline);
    library::shut_down();
}

/// Every marker of six frames set from a game thread and a present thread,
/// each with a token of its own, is taken by `streamline` while a third
/// thread takes a token for a frame of its own each millisecond, as DLSS's
/// upscaling takes them: the first frame marked by its present, the five
/// after by the game's side.
fn markers_from_two_threads(streamline: &crate::upscale::library::Library) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    let _ = super::counts_since();
    super::present_begins(1);
    super::present_starts(1);
    super::present_ends(1);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let (to_present, presents) = mpsc::channel::<u64>();
        let (to_game, presented) = mpsc::channel::<u64>();
        scope.spawn(|| {
            let mut frame = 1_000_u32;
            while !stop.load(Ordering::Relaxed) {
                let mut token: *mut abi::Token = std::ptr::null_mut();
                assert_eq!(
                    unsafe { (streamline.new_token)(&raw mut token, &raw const frame) },
                    0
                );
                frame += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        scope.spawn(move || {
            for frame in presents {
                super::present_begins(frame);
                super::present_starts(frame);
                super::present_ends(frame);
                to_game.send(frame).unwrap();
            }
        });
        super::game_presented(1);
        for frame in 2..=6 {
            super::game_submits();
            super::game_submits();
            super::game_presents(frame);
            to_present.send(frame).unwrap();
            assert_eq!(presented.recv().unwrap(), frame);
            super::game_presented(frame);
        }
        drop(to_present);
        stop.store(true, Ordering::Relaxed);
    });
    assert_eq!(super::counts_since(), [5, 1, 0]);
}

/// The constants of the game's camera for two frames, the second moving
/// from the first, are taken by `streamline` for frame generation's
/// viewport.
fn camera_constants(streamline: &crate::upscale::library::Library) {
    let view = crate::upscale::plan::View {
        jitter: [0.25, -0.5],
        motion: [1484.0, 835.0],
        render: [1484, 835],
        output: [2560, 1440],
        near: 0.15,
        far: 10_000.0,
        fov_y: 50_f32.to_radians(),
        reset: false,
        flags: crate::upscale::plan::INVERTED_DEPTH,
    };
    let viewport = abi::Viewport::numbered(0);
    for (frame, heading) in [(7_u32, 0.30_f32), (8, 0.34)] {
        let (sin, cos) = heading.sin_cos();
        let camera = crate::upscale::camera::Camera {
            matrix: [
                [cos, sin, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [sin, -cos, 0.0, 0.0],
                [1000.0, -2000.0 + heading, 35.0, 1.0],
            ],
            near: 10_000.0,
            far: 0.15,
            fov_degrees: 50.0,
            aspect: 16.0 / 9.0,
        };
        let due = crate::upscale::camera::reset_due(Some(&camera), &view);
        assert_eq!(due, frame == 7, "frame {frame}");
        let mut constants = view.constants([1.0; 2], [1.0; 2]);
        crate::upscale::camera::fill(&mut constants, Some(&camera), &view);
        if due {
            constants.switches[abi::RESET] = abi::YES;
        }
        let mut token: *mut abi::Token = std::ptr::null_mut();
        assert_eq!(
            unsafe { (streamline.new_token)(&raw mut token, &raw const frame) },
            0
        );
        let code =
            unsafe { (streamline.set_constants)(&raw const constants, token, &raw const viewport) };
        assert_eq!(code, 0, "{}", abi::result(code));
    }
}
