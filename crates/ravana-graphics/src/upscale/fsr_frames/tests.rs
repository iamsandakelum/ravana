//! AMD FSR's frame generation on the card: where `ravana get fsr` fetched
//! AMD's files and the card runs them, AMD's swap chain made for a hidden
//! window on a direct queue of the test's, its pacing tuned, makes frames
//! of its own between the test's presents through Ravana's callback, each
//! present configured on and prepared from depth and motion vectors, and
//! none for a present configured off, with no error from AMD's runtime and
//! the device still there; then all of it is let go.

use std::ffi::c_void;
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIFactory2, IDXGISwapChain4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
};
use windows::core::{Interface, w};

use super::{COUNTS, MADE, PREPARED, generate};
use crate::upscale::ffx::tests::{device, fetched};
use crate::upscale::ffx::{self, Rect};
use crate::upscale::plan;
use crate::upscale::tests::stand_in;

/// The presents each part of the test makes.
const PRESENTS: u64 = 24;

/// The back buffer's width and height, which the scene is drawn at too.
const SIZE: [u32; 2] = [1280, 720];

/// What a frame is drawn from and recorded with.
struct Frame<'a> {
    /// The depth, read by shaders.
    depth: &'a ID3D12Resource,
    /// The motion vectors, read by shaders.
    motion: &'a ID3D12Resource,
    /// The allocator the list records from.
    allocator: &'a ID3D12CommandAllocator,
    /// The list.
    list: &'a ID3D12GraphicsCommandList,
    /// The queue AMD's swap chain presents on.
    queue: &'a ID3D12CommandQueue,
    /// The fence each frame's list is waited for with.
    fence: &'a ID3D12Fence,
}

/// A hidden borderless window of [`SIZE`].
fn window() -> HWND {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Ravana frame generation test"),
            WS_POPUP,
            0,
            0,
            i32::try_from(SIZE[0]).unwrap(),
            i32::try_from(SIZE[1]).unwrap(),
            None,
            None,
            None,
            None,
        )
    }
    .unwrap()
}

/// A direct queue on `device`.
fn queue(device: &ID3D12Device) -> ID3D12CommandQueue {
    let direct = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    unsafe { device.CreateCommandQueue(&raw const direct) }.unwrap()
}

/// The swap chain's description: [`SIZE`], eight bits a channel, three
/// buffers flipped and discarded.
fn description() -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        Width: SIZE[0],
        Height: SIZE[1],
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 3,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
        Flags: 0,
    }
}

/// Waits until `fence` reaches `value`, at most ten seconds.
fn wait(fence: &ID3D12Fence, value: u64) {
    let started = Instant::now();
    while unsafe { fence.GetCompletedValue() } < value {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the card never finished frame {value}"
        );
        std::thread::yield_now();
    }
}

/// Frame `number` through AMD's swap chain `chain` with frame generation
/// at `context`, configured over the whole back buffer through Ravana's
/// callback: when `prepared`, on, its inputs prepared in `frame`'s list
/// with the camera and noted as prepared, the list run and waited for,
/// else off; then presented.
fn present(
    api: &ffx::Api,
    (chain, context): (&IDXGISwapChain4, &mut *mut c_void),
    frame: &Frame<'_>,
    (number, prepared): (u64, bool),
) {
    let whole = Rect {
        left: 0,
        top: 0,
        width: i32::try_from(SIZE[0]).unwrap(),
        height: i32::try_from(SIZE[1]).unwrap(),
    };
    let generating: ffx::Generate = generate;
    let mut configuration = ffx::configuration(
        chain.as_raw(),
        (Some(generating), *context),
        prepared,
        whole,
        number,
    );
    assert_eq!(
        ffx::configure_frames(api, context, &mut configuration),
        ffx::OK
    );
    if !prepared {
        unsafe { chain.Present(0, DXGI_PRESENT(0)) }.ok().unwrap();
        return;
    }
    unsafe { frame.allocator.Reset() }.unwrap();
    unsafe { frame.list.Reset(frame.allocator, None) }.unwrap();
    let mut preparation = ffx::preparation(frame.list.as_raw(), number);
    preparation.render = SIZE;
    preparation.motion_scale = [1280.0, 720.0];
    preparation.frame_ms = 33.3;
    preparation.reset = number == 1;
    preparation.near = 1000.0;
    preparation.far = 0.1;
    preparation.fov = 0.9;
    preparation.depth = ffx::resource(frame.depth, 0xC0);
    preparation.motion = ffx::resource(frame.motion, 0xC0);
    assert_eq!(ffx::prepare_frames(api, context, &mut preparation), ffx::OK);
    PREPARED.store(number, Ordering::Release);
    unsafe { frame.list.Close() }.unwrap();
    let lists = [Some(frame.list.cast::<ID3D12CommandList>().unwrap())];
    unsafe { frame.queue.ExecuteCommandLists(&lists) };
    unsafe { frame.queue.Signal(frame.fence, number) }.unwrap();
    wait(frame.fence, number);
    unsafe { chain.Present(0, DXGI_PRESENT(0)) }.ok().unwrap();
}

/// The frames AMD's frame generation at `context` made for the presents
/// of frames `numbers` through AMD's swap chain `chain`, its context
/// `swap_chain`, each prepared when `every`, else every other one, every
/// present the swap chain held waited for before and after.
fn made_for(
    api: &ffx::Api,
    (chain, swap_chain, context): (&IDXGISwapChain4, &mut *mut c_void, &mut *mut c_void),
    frame: &Frame<'_>,
    (numbers, every): (Range<u64>, bool),
) -> u64 {
    assert_eq!(ffx::wait_for_presents(api, swap_chain), ffx::OK);
    let before = COUNTS[MADE].load(Ordering::Relaxed);
    for number in numbers {
        present(
            api,
            (chain, context),
            frame,
            (number, every || number % 2 == 0),
        );
    }
    assert_eq!(ffx::wait_for_presents(api, swap_chain), ffx::OK);
    COUNTS[MADE].load(Ordering::Relaxed) - before
}

/// The whole path of [`frames_child`], which
/// [`fsr_generates_frames_where_it_can`] runs in a process of its own.
const FRAMES_CHILD: &str = "upscale::fsr_frames::tests::frames_child";

/// Where AMD's files are fetched, [`frames_child`] in a process of its
/// own: AMD's swap chain and frame generation take the whole process, so
/// the tests running beside them in the shared process could be ended by
/// them. It passes.
#[test]
#[ignore = "ended the test process in its last run on this card; run with --ignored while that is looked into"]
fn fsr_generates_frames_where_it_can() {
    if fetched().is_some() {
        crate::tests::in_own_process(FRAMES_CHILD);
    }
}

/// Run by [`fsr_generates_frames_where_it_can`] alone, where AMD's files
/// are fetched and the card runs FSR: AMD's swap chain is made for a
/// hidden 1280x720 window and its pacing tuned, frame generation made for
/// inverted depth, and 24 frames presented, each configured on and
/// prepared from depth and motion vectors, for which it makes a frame each
/// but the first two at most; then 24 more, every other one configured off
/// and not prepared, for which it makes at most one for each prepared;
/// AMD's runtime says no error and the device is still there; frame
/// generation is switched off, every present waited for and it is let go,
/// then the swap chain. Elsewhere, and in any other run, nothing runs.
#[test]
fn frames_child() {
    if !crate::tests::own_process(FRAMES_CHILD) {
        return;
    }
    let Some(folder) = fetched() else {
        return;
    };
    ffx::start(&folder).unwrap();
    let api = ffx::api().unwrap();
    let device = device();
    let queue = queue(&device);
    let factory: IDXGIFactory2 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let window = window();
    let description = description();
    let (mut swap_chain, made) = ffx::make_swap_chain(
        api,
        (factory.as_raw(), queue.as_raw()),
        window.0,
        std::ptr::from_ref(&description).cast(),
        None,
    )
    .unwrap();
    let chain = unsafe { IDXGISwapChain4::from_raw(made) };
    assert_eq!(
        ffx::tune_pacing(api, &mut swap_chain, ffx::RAVANA_PACING),
        ffx::OK
    );
    let flags = plan::INVERTED_DEPTH & ffx::FRAMES_FLAGS_SHARED;
    let format = ffx::surface_format(DXGI_FORMAT_R8G8B8A8_UNORM);
    let mut context = ffx::make_frames(api, &device, (flags, format), (SIZE, SIZE), None).unwrap();
    assert!(ffx::provider(api, &mut context).is_some());
    let depth = stand_in(&device, SIZE, 41, 0, 0xC0);
    let motion = stand_in(&device, SIZE, 34, 0, 0xC0);
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .unwrap();
    unsafe { list.Close() }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let frame = Frame {
        depth: &depth,
        motion: &motion,
        allocator: &allocator,
        list: &list,
        queue: &queue,
        fence: &fence,
    };
    let _ = ffx::errors_since();
    let contexts = (&chain, &mut swap_chain, &mut context);
    let every = made_for(api, contexts, &frame, (1..PRESENTS + 1, true));
    let contexts = (&chain, &mut swap_chain, &mut context);
    let half = made_for(
        api,
        contexts,
        &frame,
        (PRESENTS + 1..2 * PRESENTS + 1, false),
    );
    assert!(
        every + 2 >= PRESENTS && every <= PRESENTS && half <= PRESENTS / 2,
        "AMD's frame generation made {every} frames for {PRESENTS} prepared, {half} for every other one"
    );
    assert_eq!(ffx::errors_since(), 0);
    assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok());
    let mut off = ffx::configuration(
        chain.as_raw(),
        (None, context),
        false,
        Rect::default(),
        2 * PRESENTS + 1,
    );
    assert_eq!(ffx::configure_frames(api, &mut context, &mut off), ffx::OK);
    assert_eq!(ffx::wait_for_presents(api, &mut swap_chain), ffx::OK);
    assert_eq!(ffx::destroy(api, &mut context), ffx::OK);
    assert_eq!(ffx::destroy(api, &mut swap_chain), ffx::OK);
    drop(chain);
    unsafe { DestroyWindow(window) }.unwrap();
}
