//! NVIDIA Reflex: the frames' numbers carried from the in-game tick to
//! Ravana's present with each marker once and in its order, frames no tick
//! made numbered on their own, what is let go counted; the mode following
//! the ticks and the sleep given up after long ones; and on an NVIDIA card
//! the driver taking the mode, the boost alone, the sleep and the markers.

use super::book::{Book, Counts, Stage};
use super::{Mode, Standing, after_sleep, mode_for};

/// A frame's stages in their order.
const ORDER: [Stage; 6] = [
    Stage::SimulationStart,
    Stage::SimulationEnd,
    Stage::SubmitStart,
    Stage::SubmitEnd,
    Stage::PresentStart,
    Stage::PresentEnd,
];

/// The stages `marks` set for `frame`, in the order set.
fn stages_of(marks: &[(Stage, u64)], frame: u64) -> Vec<Stage> {
    marks
        .iter()
        .filter(|(_, at)| *at == frame)
        .map(|(stage, _)| *stage)
        .collect()
}

/// One frame through the loop as the game's threads hand it on: the tick
/// with its flip, the render thread's post, the origin event, the game's
/// present call of `present` and Ravana's present; the tick's number.
fn one_frame(book: &mut Book, present: u64, marks: &mut Vec<(Stage, u64)>) -> u64 {
    let mut set = |stage: Stage, frame: u64| marks.push((stage, frame));
    let number = book.tick_begins(&mut set);
    book.flipped();
    book.tick_ends(&mut set);
    book.posted(0);
    book.submit_begins(&mut set);
    book.game_presents(present);
    let shown = book.host_presents(present, &mut set);
    assert_eq!(shown, Some(number));
    set(Stage::PresentEnd, number);
    number
}

/// Each tick's frame carries its number from its simulation to its
/// present, every marker set once and in its order, and every present
/// counted as a tick's.
#[test]
fn a_ticks_number_stands_on_its_present() {
    let mut book = Book::new();
    let mut marks = Vec::new();
    for present in 1..=5 {
        let number = one_frame(&mut book, present, &mut marks);
        assert_eq!(number, present);
    }
    for frame in 1..=5 {
        assert_eq!(stages_of(&marks, frame), ORDER, "frame {frame}");
    }
    assert_eq!(
        book.counts_since(),
        Counts {
            ticked: 5,
            ..Counts::default()
        }
    );
    assert_eq!(book.counts_since(), Counts::default());
}

/// With the threads a frame apart, as they run, the next tick starts
/// before the frame before is presented, and each number still reaches its
/// own present: the render thread posts frame 1 once its heaps flipped,
/// tick 2 runs while frame 1 is submitted, and its post waits behind.
#[test]
fn numbers_cross_the_threads_a_frame_apart() {
    let mut book = Book::new();
    let mut marks = Vec::new();
    let mut set = |stage: Stage, frame: u64| marks.push((stage, frame));
    assert_eq!(book.tick_begins(&mut set), 1);
    book.flipped();
    book.flipped();
    book.posted(0);
    book.tick_ends(&mut set);
    assert_eq!(book.tick_begins(&mut set), 2);
    book.submit_begins(&mut set);
    book.flipped();
    book.posted(0);
    book.tick_ends(&mut set);
    book.game_presents(1);
    assert_eq!(book.host_presents(1, &mut set), Some(1));
    set(Stage::PresentEnd, 1);
    book.submit_begins(&mut set);
    book.game_presents(2);
    assert_eq!(book.host_presents(2, &mut set), Some(2));
    set(Stage::PresentEnd, 2);
    assert_eq!(stages_of(&marks, 1), ORDER);
    assert_eq!(stages_of(&marks, 2), ORDER);
    assert_eq!(book.counts_since().ticked, 2);
}

/// Frames no tick made, as the loading screen's, take numbers of their
/// own at the render thread's post, their render submission and present
/// marked and no simulation; counted as their own.
#[test]
fn frames_with_no_tick_are_numbered_on_their_own() {
    let mut book = Book::new();
    let mut marks = Vec::new();
    let mut set = |stage: Stage, frame: u64| marks.push((stage, frame));
    for present in 1..=3 {
        book.posted(0);
        book.submit_begins(&mut set);
        book.game_presents(present);
        let number = book.host_presents(present, &mut set);
        assert_eq!(number, Some(present));
    }
    assert_eq!(
        stages_of(&marks, 2),
        [Stage::SubmitStart, Stage::SubmitEnd, Stage::PresentStart]
    );
    let counts = book.counts_since();
    assert_eq!((counts.ticked, counts.own), (0, 3));
}

/// A record shown again posts no frame, and the frame built and waiting
/// is counted never begun; a frame built twice before a post counts the
/// first; a second flip in a tick builds nothing more.
#[test]
fn frames_never_begun_are_counted() {
    let mut book = Book::new();
    let mut set = |_: Stage, _: u64| {};
    book.tick_begins(&mut set);
    book.flipped();
    book.tick_ends(&mut set);
    book.posted(7);
    assert_eq!(book.counts_since().not_begun, 1);
    book.tick_begins(&mut set);
    book.flipped();
    book.flipped();
    book.tick_ends(&mut set);
    book.tick_begins(&mut set);
    book.flipped();
    book.tick_ends(&mut set);
    book.posted(0);
    assert_eq!(book.counts_since().not_begun, 1);
    let mut marks = Vec::new();
    book.submit_begins(&mut |stage, frame| marks.push((stage, frame)));
    assert_eq!(marks, [(Stage::SubmitStart, 3)]);
}

/// The submit thread holds four posted frames at most: past them the
/// oldest are let go, counted, and the newest four begin in their order.
#[test]
fn posts_past_four_let_the_oldest_go() {
    let mut book = Book::new();
    for _ in 0..6 {
        book.posted(0);
    }
    assert_eq!(book.counts_since().not_run, 2);
    let mut begun = Vec::new();
    for _ in 0..4 {
        book.submit_begins(&mut |_, frame| begun.push(frame));
    }
    assert_eq!(begun, [3, 4, 5, 6]);
}

/// Until a flip is heard, the tick's own number waits for the render
/// thread; once one is, only the flip builds.
#[test]
fn without_flips_the_tick_builds_its_frame() {
    let mut book = Book::new();
    let mut set = |_: Stage, _: u64| {};
    assert_eq!(book.tick_begins(&mut set), 1);
    book.tick_ends(&mut set);
    book.posted(0);
    let mut begun = Vec::new();
    book.submit_begins(&mut |_, frame| begun.push(frame));
    book.flipped();
    assert_eq!(book.tick_begins(&mut set), 2);
    book.tick_ends(&mut set);
    book.posted(0);
    book.submit_begins(&mut |_, frame| begun.push(frame));
    assert_eq!(begun, [1, 3]);
}

/// Ravana's present of a game's present no longer waiting, or of one
/// never called, sets nothing and is counted; one called with no frame
/// begun on the submit thread carries a number of its own.
#[test]
fn presents_with_no_call_waiting_are_counted() {
    let mut book = Book::new();
    let mut marks = Vec::new();
    let mut set = |stage: Stage, frame: u64| marks.push((stage, frame));
    assert_eq!(book.host_presents(1, &mut set), None);
    book.game_presents(2);
    book.game_presents(10);
    assert_eq!(book.host_presents(2, &mut set), None);
    assert_eq!(book.host_presents(10, &mut set), Some(2));
    assert!(marks.iter().all(|&(_, frame)| frame == 2));
    let counts = book.counts_since();
    assert_eq!((counts.unmatched, counts.own), (2, 1));
}

/// Low latency with the boost while ticks run within a quarter of a second
/// and the sleep may run; the boost alone before any tick, after a quarter
/// of a second with none, with the sleep not allowed, or with FSR's frame
/// generation.
#[test]
fn the_mode_follows_the_ticks() {
    assert_eq!(mode_for(true, Some(0), false), Mode::LowLatency);
    assert_eq!(mode_for(true, Some(250), false), Mode::LowLatency);
    assert_eq!(mode_for(true, Some(251), false), Mode::Boost);
    assert_eq!(mode_for(true, None, false), Mode::Boost);
    assert_eq!(mode_for(false, Some(0), false), Mode::Boost);
    assert_eq!(mode_for(true, Some(0), true), Mode::Boost);
    assert!(Mode::LowLatency.sleep_mode().low_latency && Mode::LowLatency.sleep_mode().boost);
    assert!(!Mode::Boost.sleep_mode().low_latency && Mode::Boost.sleep_mode().boost);
    assert_eq!(Mode::Boost.sleep_mode().minimum_interval_us, 0);
    for mode in [Mode::Off, Mode::Boost, Mode::LowLatency] {
        assert_eq!(Mode::of(mode as u8), Some(mode));
    }
    assert_eq!(Mode::of(9), None);
}

/// Three sleeps over 200 ms in a row give the sleep up; a short one
/// between starts the count again.
#[test]
fn long_sleeps_in_a_row_give_the_sleep_up() {
    assert_eq!(after_sleep(0, 200_000), (0, false));
    assert_eq!(after_sleep(0, 200_001), (1, false));
    assert_eq!(after_sleep(1, 300_000), (2, false));
    assert_eq!(after_sleep(2, 1_000), (0, false));
    assert_eq!(after_sleep(2, 250_000), (3, true));
}

/// Each standing has a name for the log and one for the panels, apart
/// from the others'.
#[test]
fn standings_are_named_apart() {
    let all = [
        Standing::LowLatency,
        Standing::Boost,
        Standing::WithGeneration,
        Standing::ForGeneration,
        Standing::Off,
        Standing::Waiting,
        Standing::Absent,
    ];
    for (at, standing) in all.iter().enumerate() {
        for other in &all[at + 1..] {
            assert_ne!(standing.name(), other.name());
            assert_ne!(standing.shown(), other.shown());
        }
    }
    assert_eq!(Standing::LowLatency.shown(), "ON + BOOST");
}

/// A hidden window, a direct queue on `device` and a swap chain of two
/// small buffers for it, flipped and discarded.
fn presenting(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
) -> (
    windows::Win32::Foundation::HWND,
    windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
    windows::Win32::Graphics::Dxgi::IDXGISwapChain1,
) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
    use windows::core::w;

    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Ravana Reflex test"),
            WS_POPUP,
            0,
            0,
            320,
            180,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    let direct = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&raw const direct) }.unwrap();
    let factory: IDXGIFactory2 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: 320,
        Height: 180,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    };
    let chain = unsafe {
        factory.CreateSwapChainForHwnd(&queue, window, &raw const description, None, None)
    }
    .unwrap();
    (window, queue, chain)
}

/// On an NVIDIA card whose driver offers it, with a swap chain of the
/// test's own for a hidden window: the driver takes low latency with the
/// boost, sleeps once a frame for less than 200 ms and takes every marker
/// of six frames, each present between its present's markers, and answers
/// what it holds; then takes the boost alone, the low latency mode not
/// held, and off. The driver holds the low latency mode only at presents a
/// window shows, which a hidden one never does.
#[test]
fn the_driver_takes_the_mode_the_sleep_and_the_markers() {
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    use ravana_sys::nvapi;
    use windows::Win32::Graphics::Dxgi::DXGI_PRESENT;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
    use windows::core::Interface;

    if !crate::host::nvidia_card() || !nvapi::latency_offered() {
        return;
    }
    let Some(card) = crate::adapter::chosen() else {
        return;
    };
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
    let (window, queue, chain) = presenting(&device);
    let raw: *mut c_void = device.as_raw();
    assert_eq!(
        unsafe { nvapi::set_sleep_mode(raw, Mode::LowLatency.sleep_mode()) },
        0
    );
    let mut book = Book::new();
    let mut refused = Vec::new();
    let mut longest = Duration::ZERO;
    for present in 1..=6 {
        let began = Instant::now();
        let slept = unsafe { nvapi::sleep(raw) };
        longest = longest.max(began.elapsed());
        if slept != 0 {
            refused.push((Stage::SimulationStart, 0, slept));
        }
        let mut set = |stage: Stage, frame: u64| {
            let status = unsafe { nvapi::latency_marker(raw, frame, stage as u32) };
            if status != 0 {
                refused.push((stage, frame, status));
            }
        };
        let number = book.tick_begins(&mut set);
        book.flipped();
        book.tick_ends(&mut set);
        book.posted(0);
        book.submit_begins(&mut set);
        book.game_presents(present);
        assert_eq!(book.host_presents(present, &mut set), Some(number));
        let _ = unsafe { chain.Present(0, DXGI_PRESENT(0)) };
        set(Stage::PresentEnd, number);
    }
    assert!(refused.is_empty(), "{refused:?}");
    assert!(longest < Duration::from_millis(200), "{longest:?}");
    assert!(unsafe { nvapi::sleep_status(raw) }.is_some());
    assert_eq!(
        unsafe { nvapi::set_sleep_mode(raw, Mode::Boost.sleep_mode()) },
        0
    );
    let held = unsafe { nvapi::sleep_status(raw) };
    assert!(held.is_none_or(|status| !status.low_latency), "{held:?}");
    assert_eq!(
        unsafe { nvapi::set_sleep_mode(raw, Mode::Off.sleep_mode()) },
        0
    );
    drop((chain, queue));
    let _ = unsafe { DestroyWindow(window) };
}
