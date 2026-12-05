//! Spec 15 case 91, the display check: run by hand through the lock, as it
//! takes the screen, with `--ignored`. A borderless window over the main
//! display presents on the host device at interval 0 with tearing, 70 times
//! a second for three seconds; the median interval between the display's
//! refreshes, from the swap chain's statistics, is printed with what
//! NVIDIA's driver answers for the display: near 14.3 ms where the display
//! follows the frames, near its fixed refresh's interval where it does not.

use std::time::{Duration, Instant};

use ravana_core::refresh::median;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_FRAME_STATISTICS,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW,
    ShowWindow, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use super::vrr::{intervals, ticks_a_second};

/// Presents a second: inside 48 to 240 Hz and no divisor of 240.
const RATE: f64 = 70.0;

/// Presents in all: three seconds.
const PRESENTS: u32 = 210;

/// Presents before the statistics are read.
const SETTLE: u32 = 30;

/// Spec 15 case 91: the median refresh interval of frames presented at
/// once 70 times a second over the main display, and NVIDIA's answer for
/// it, printed for the run's record.
#[test]
#[ignore = "takes the screen for three seconds: run through the lock with --ignored"]
#[expect(clippy::print_stdout, reason = "the figures are the check's record")]
fn display_check() {
    let Some(host) = crate::host::host() else {
        return;
    };
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("STATIC"),
            w!("Ravana display check"),
            WS_POPUP,
            0,
            0,
            width,
            height,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    let _ = unsafe { ShowWindow(window, SW_SHOW) };
    let factory: IDXGIFactory2 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: u32::try_from(width).unwrap(),
        Height: u32::try_from(height).unwrap(),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
        Flags: u32::try_from(DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0).unwrap(),
        ..Default::default()
    };
    let chain: IDXGISwapChain1 = unsafe {
        factory.CreateSwapChainForHwnd(host.queue(), window, &raw const description, None, None)
    }
    .unwrap();
    let interval = Duration::from_secs_f64(1.0 / RATE);
    let start = Instant::now();
    let mut statistics = Vec::new();
    for present in 0..PRESENTS {
        let _ = unsafe { chain.Present(0, DXGI_PRESENT_ALLOW_TEARING) };
        if present >= SETTLE {
            let mut read = DXGI_FRAME_STATISTICS::default();
            if unsafe { chain.GetFrameStatistics(&raw mut read) }.is_ok() {
                statistics.push((read.SyncRefreshCount, read.SyncQPCTime));
            }
        }
        let due = start + interval * (present + 1);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    let found = intervals(&statistics, ticks_a_second());
    let middle = median(&found).map(|seconds| seconds * 1000.0);
    let device = unsafe { chain.GetContainingOutput() }
        .ok()
        .and_then(|output| unsafe { output.GetDesc() }.ok())
        .map(|output| super::display::text(&output.DeviceName));
    let answer = device.as_deref().and_then(ravana_sys::nvapi::vrr);
    println!(
        "display check: {} intervals, median {middle:?} ms, display {device:?}, NVIDIA's answer {answer:?}",
        found.len()
    );
    drop(chain);
    let _ = unsafe { DestroyWindow(window) };
}
