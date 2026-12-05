//! Tests of the logo on the card: the look over frames that are and are
//! not the start screen, and the logo drawn over a dark target through the
//! verdict.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{CloseHandle, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_RENDER_TARGET_VIEW_DESC_0, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATES, D3D12_RTV_DIMENSION_TEXTURE2D, D3D12_TEX2D_RTV,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12DescriptorHeap, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::gpu::{Kit, Logo, Views};
use super::place::Rect;
use super::screen::{FIELD, Verdict, band};
use super::{Held, Splash, art, make_logo};
use crate::adapter;
use crate::host::Host;
use crate::output::draw::transition;
use crate::output::formats;

/// The chosen card's device with a test's turn at the card, when there is a card.
fn card() -> Option<(Host, ravana_d3d::Turn)> {
    let turn = ravana_d3d::Turn::take();
    let chosen = adapter::chosen()?;
    Host::on(Some(&chosen.adapter))
        .ok()
        .map(|host| (host, turn))
}

/// How long a test waits for the card, in milliseconds.
const WAIT_MS: u32 = 10_000;

/// The slate's colour as a pixel.
const SLATE: [u8; 4] = [FIELD[0], FIELD[1], FIELD[2], 255];

/// The prompts' white as a pixel.
const TEXT: [u8; 4] = [249, 249, 249, 255];

/// A queue and an open list on the test card.
struct Bench {
    /// The device.
    device: ID3D12Device,
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The list's allocator.
    allocator: ID3D12CommandAllocator,
    /// The list, open.
    list: ID3D12GraphicsCommandList,
    /// Signalled as each run is done.
    fence: ID3D12Fence,
    /// Runs so far.
    runs: u64,
    /// What the card may still read until the next run is done.
    kept: Vec<ID3D12Resource>,
}

impl Bench {
    /// A queue and an open list on `device`.
    fn new(device: &ID3D12Device) -> Self {
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        let queue = unsafe { device.CreateCommandQueue(&raw const desc) }.unwrap();
        let allocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
        let list = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        }
        .unwrap();
        let fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        Self {
            device: device.clone(),
            queue,
            allocator,
            list,
            fence,
            runs: 0,
            kept: Vec::new(),
        }
    }

    /// Runs what the list holds, waits for it, and opens the list again.
    fn run(&mut self) {
        unsafe { self.list.Close() }.unwrap();
        let list: ID3D12CommandList = self.list.cast().unwrap();
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        self.runs += 1;
        unsafe { self.queue.Signal(&self.fence, self.runs) }.unwrap();
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap();
        unsafe { self.fence.SetEventOnCompletion(self.runs, event) }.unwrap();
        let waited = unsafe { WaitForSingleObject(event, WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        assert_eq!(waited, WAIT_OBJECT_0, "the card did not finish");
        self.kept.clear();
        unsafe { self.allocator.Reset() }.unwrap();
        unsafe { self.list.Reset(&self.allocator, None) }.unwrap();
    }

    /// A committed resource of `desc` on a heap of `kind`, starting in
    /// `state`.
    fn resource(
        &self,
        kind: windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        unsafe {
            self.device.CreateCommittedResource(
                &raw const heap,
                D3D12_HEAP_FLAG_NONE,
                desc,
                state,
                None,
                &raw mut made,
            )
        }
        .unwrap();
        made.unwrap()
    }

    /// A buffer of `bytes` on a heap of `kind`, starting in `state`.
    fn buffer(
        &self,
        kind: windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE,
        bytes: u64,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        self.resource(kind, &desc, state)
    }

    /// Where the first level of `desc` goes in a buffer, and the buffer's
    /// bytes.
    fn footprint(&self, desc: &D3D12_RESOURCE_DESC) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u64) {
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0;
        unsafe {
            self.device.GetCopyableFootprints(
                desc,
                0,
                1,
                0,
                Some(&raw mut footprint),
                None,
                None,
                Some(&raw mut total),
            );
        }
        (footprint, total)
    }

    /// A frame of `width` by `height` pixels in `format` holding `pixels`,
    /// copied in by the list and readable by programs after it.
    fn frame(
        &mut self,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        pixels: &[[u8; 4]],
    ) -> ID3D12Resource {
        let desc = texture_desc(width, height, format, D3D12_RESOURCE_FLAG_NONE);
        let texture = self.resource(
            D3D12_HEAP_TYPE_DEFAULT,
            &desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let (footprint, total) = self.footprint(&desc);
        let upload = self.buffer(
            D3D12_HEAP_TYPE_UPLOAD,
            total,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        let mut mapped = std::ptr::null_mut();
        unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.unwrap();
        let pitch = footprint.Footprint.RowPitch as usize;
        for (row, line) in pixels
            .chunks_exact(usize::try_from(width).unwrap())
            .enumerate()
        {
            let start = mapped.cast::<u8>().wrapping_add(row * pitch);
            let bytes = line.as_flattened();
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), start, bytes.len()) };
        }
        unsafe { upload.Unmap(0, None) };
        copy(&self.list, &texture, &upload, footprint, true);
        unsafe {
            self.list.ResourceBarrier(&[transition(
                &texture,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        self.kept.push(upload);
        texture
    }

    /// The pixels of `texture`, copied back once it is in `state`.
    fn read(&mut self, texture: &ID3D12Resource, state: D3D12_RESOURCE_STATES) -> Vec<[u8; 4]> {
        let desc = unsafe { texture.GetDesc() };
        let (footprint, total) = self.footprint(&desc);
        let read = super::readback(&self.device, total).unwrap();
        unsafe {
            self.list.ResourceBarrier(&[transition(
                texture,
                state,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
        }
        copy(&self.list, texture, &read, footprint, false);
        self.run();
        let width = usize::try_from(desc.Width).unwrap();
        let pitch = footprint.Footprint.RowPitch as usize;
        let whole = D3D12_RANGE {
            Begin: 0,
            End: usize::try_from(total).unwrap(),
        };
        let mut mapped = std::ptr::null_mut();
        unsafe { read.Map(0, Some(&raw const whole), Some(&raw mut mapped)) }.unwrap();
        let mut pixels = Vec::with_capacity(width * desc.Height as usize);
        for row in 0..desc.Height as usize {
            let start = mapped.cast::<u8>().wrapping_add(row * pitch);
            let line = unsafe { std::slice::from_raw_parts(start, width * 4) };
            pixels.extend(line.as_chunks::<4>().0.iter().copied());
        }
        unsafe { read.Unmap(0, None) };
        pixels
    }
}

/// The description of a texture of `width` by `height` in `format`.
fn texture_desc(
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    flags: D3D12_RESOURCE_FLAGS,
) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: flags,
        ..Default::default()
    }
}

/// Records a copy between `texture` and `buffer`, laid out as `footprint`:
/// into the texture when `inward`, else out of it.
fn copy(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    buffer: &ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    inward: bool,
) {
    let placed = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    let whole = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let (to, from) = if inward {
        (&whole, &placed)
    } else {
        (&placed, &whole)
    };
    unsafe { list.CopyTextureRegion(to, 0, 0, 0, from, None) };
    drop(ManuallyDrop::into_inner(placed.pResource));
    drop(ManuallyDrop::into_inner(whole.pResource));
}

/// A start screen of `width` by `height`: the slate, with a block of the
/// prompts' white 40 by 10 pixels in the band's right half.
fn start_screen(width: u32, height: u32) -> Vec<[u8; 4]> {
    let first = band(height);
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| {
            let prompt = (width * 3 / 4..width * 3 / 4 + 40).contains(&x)
                && (first + 3..first + 13).contains(&y);
            if prompt { TEXT } else { SLATE }
        })
        .collect()
}

/// The verdict the look gives `pixels`, a frame of `width` by `height`.
fn verdict(bench: &mut Bench, kit: &Kit, width: u32, height: u32, pixels: &[[u8; 4]]) -> Verdict {
    let frame = bench.frame((width, height), DXGI_FORMAT_R8G8B8A8_UNORM, pixels);
    kit.look(
        &bench.list,
        (&frame, DXGI_FORMAT_R8G8B8A8_UNORM),
        [0, 0, width, height],
        0,
    );
    bench.kept.push(frame);
    bench.run();
    kit.verdict(0).unwrap()
}

/// Until the start screen is seen, a frame without prompts, with prompts on
/// the left, or black is not it; the start screen is, and once it was the
/// bare slate passes too, while a frame with one stray pixel just above the
/// band or in the last column, or black, does not; a slate within its
/// slack still does.
#[test]
fn finds_the_start_screen() {
    let Some((card, _turn)) = card() else {
        return;
    };
    let mut bench = Bench::new(card.device());
    let kit = Kit::new(card.device(), 1).unwrap();
    let (width, height) = (384, 216);
    let at = |x: u32, y: u32| usize::try_from(y * width + x).unwrap();
    let screen = start_screen(width, height);
    let bare = vec![SLATE; screen.len()];
    let mut left = bare.clone();
    for (x, y) in (10..50).flat_map(|x| (band(height) + 3..band(height) + 13).map(move |y| (x, y)))
    {
        left[at(x, y)] = TEXT;
    }
    let black = vec![[0, 0, 0, 255]; screen.len()];
    for unseen in [&bare, &left, &black] {
        assert!(!verdict(&mut bench, &kit, width, height, unseen).found);
    }
    let found = verdict(&mut bench, &kit, width, height, &screen);
    assert_eq!(
        found,
        Verdict {
            found: true,
            strays: 0,
            lit: 400,
        }
    );
    assert!(verdict(&mut bench, &kit, width, height, &bare).found);
    for (x, y) in [
        (10, band(height) - 1),
        (width - 1, 0),
        (width - 1, band(height) - 1),
    ] {
        let mut stray = screen.clone();
        stray[at(x, y)] = [36, 32, 44, 255];
        let seen = verdict(&mut bench, &kit, width, height, &stray);
        assert!(
            !seen.found && seen.strays == 1,
            "a stray at {x}, {y}: {seen:?}"
        );
    }
    let mut close = screen.clone();
    close[at(5, 5)] = [34, 30, 46, 255];
    assert!(verdict(&mut bench, &kit, width, height, &close).found);
    assert!(!verdict(&mut bench, &kit, width, height, &black).found);
}

/// `level`, an sRGB-encoded 8-bit value, in linear light.
fn linear(level: u8) -> f64 {
    let value = f64::from(level) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// `value`, in linear light, sRGB-encoded as an 8-bit value, unrounded.
fn encoded(value: f64) -> f64 {
    let curve = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    curve * 255.0
}

/// The target's width and height.
const TARGET: (u32, u32) = (1100, 560);

/// The prompts' block in the target: left, top, right and bottom.
const PROMPTS: [u32; 4] = [900, 523, 940, 533];

/// A target of a swap chain's `format`, its bytes in order or reversed,
/// cleared to the slate through a plain view, with the prompts' block lit
/// when `prompts`, looked at as the presenter looks at a buffer and the
/// logo then drawn into it at `rect`, read back in red, green, blue and
/// alpha order.
fn drawn_over(
    bench: &mut Bench,
    (kit, format): (&Kit, u32),
    logo: &mut Logo,
    prompts: bool,
    rect: Rect,
) -> Vec<[u8; 4]> {
    let reversed = format == formats::BYTES_REVERSED;
    let (typeless, plain_format) = if reversed {
        (DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM)
    } else {
        (DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM)
    };
    let desc = texture_desc(
        TARGET.0,
        TARGET.1,
        typeless,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    );
    let target = bench.resource(
        D3D12_HEAP_TYPE_DEFAULT,
        &desc,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { bench.device.CreateDescriptorHeap(&raw const heap_desc) }.unwrap();
    let plain: D3D12_CPU_DESCRIPTOR_HANDLE = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let view = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: plain_format,
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_RTV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    };
    unsafe {
        bench
            .device
            .CreateRenderTargetView(&target, Some(&raw const view), plain);
    }
    let colour = |pixel: [u8; 4]| pixel.map(|level| f32::from(level) / 255.0);
    unsafe {
        bench
            .list
            .ClearRenderTargetView(plain, &colour(SLATE), None);
    }
    if prompts {
        let [left, top, right, bottom] = PROMPTS.map(u32::cast_signed);
        let block = RECT {
            left,
            top,
            right,
            bottom,
        };
        unsafe {
            bench
                .list
                .ClearRenderTargetView(plain, &colour(TEXT), Some(&[block]));
        }
    }
    let views = Views::of(format).unwrap();
    kit.look_at_buffer(&bench.list, (&target, views), [0, 0, TARGET.0, TARGET.1], 0);
    if let Some(upload) = logo.upload(&bench.list) {
        bench.kept.push(upload);
    }
    kit.draw(&bench.list, logo, (&target, views.write), 0, rect, 1.0);
    let read = bench.read(&target, D3D12_RESOURCE_STATE_RENDER_TARGET);
    if reversed {
        read.into_iter()
            .map(|[blue, green, red, alpha]| [red, green, blue, alpha])
            .collect()
    } else {
        read
    }
}

/// What the target holds before the logo, at `x`, `y`: the slate, or the
/// prompts' white in their block when they are lit.
fn ground(x: u32, y: u32, prompts: bool) -> [u8; 4] {
    let [left, top, right, bottom] = PROMPTS;
    let lit = prompts && (left..right).contains(&x) && (top..bottom).contains(&y);
    if lit { TEXT } else { SLATE }
}

/// Over a buffer showing the start screen the logo's full pixels are white,
/// its edges the coverage blended over the slate in linear light to within
/// a level and far from a blend of the encoded values, the rest of the
/// buffer and every alpha untouched; over one without the prompts it is
/// drawn the same once the start screen was seen, and not at all before;
/// into a buffer of reversed bytes, through its own pipeline, it is drawn
/// the same.
#[test]
fn draws_the_logo_over_the_start_screen() {
    let Some((card, _turn)) = card() else {
        return;
    };
    let mut bench = Bench::new(card.device());
    let kit = Kit::new(card.device(), 1).unwrap();
    let (mut logo, _) = make_logo(card.device(), 1024).unwrap();
    let coverage = art::cover(&art::decode(art::LOGO).unwrap(), 1024).unwrap();
    let rect = Rect {
        x: 38,
        y: 20,
        width: coverage.width,
        height: coverage.height,
    };
    assert!(rect.bottom() <= band(TARGET.1));
    let pixels = drawn_over(&mut bench, (&kit, formats::BYTES), &mut logo, true, rect);
    let (mut edges, mut worst, mut off, mut gamma) = (0_u32, 0.0_f64, 0.0_f64, 0.0_f64);
    for (at, pixel) in pixels.iter().enumerate() {
        let at = u32::try_from(at).unwrap();
        let (x, y) = (at % TARGET.0, at / TARGET.0);
        let inside = (rect.x..rect.right()).contains(&x) && (rect.y..rect.bottom()).contains(&y);
        let level = if inside {
            coverage.pixels[((y - rect.y) * rect.width + x - rect.x) as usize]
        } else {
            0
        };
        assert_eq!(pixel[3], 255, "alpha at {x}, {y}");
        match level {
            0 => assert_eq!(*pixel, ground(x, y, true), "untouched at {x}, {y}"),
            255 => assert_eq!(*pixel, [255; 4], "full at {x}, {y}"),
            _ => {
                edges += 1;
                let share = f64::from(level) / 255.0;
                for channel in 0..3 {
                    let want = encoded(share + (1.0 - share) * linear(SLATE[channel]));
                    let got = f64::from(pixel[channel]);
                    worst = worst.max((got - want.round()).abs());
                    off += (got - want).abs();
                    gamma +=
                        (got - (share * 255.0 + (1.0 - share) * f64::from(SLATE[channel]))).abs();
                }
            }
        }
    }
    let samples = f64::from(edges * 3);
    assert!(edges >= 20_000, "{edges} edge pixels");
    assert!(
        worst <= 1.0,
        "an edge {worst} levels from the blend in linear light"
    );
    assert!(
        off / samples <= 0.6,
        "edges {} levels from the blend in linear light",
        off / samples
    );
    assert!(
        gamma / samples >= 10.0,
        "edges {} levels from the blend of encoded values",
        gamma / samples
    );
    let held = drawn_over(&mut bench, (&kit, formats::BYTES), &mut logo, false, rect);
    for (at, (pixel, first)) in held.iter().zip(&pixels).enumerate() {
        let at = u32::try_from(at).unwrap();
        let (x, y) = (at % TARGET.0, at / TARGET.0);
        let want = if ground(x, y, true) == TEXT {
            SLATE
        } else {
            *first
        };
        assert_eq!(*pixel, want, "held at {x}, {y}");
    }
    let unseen = Kit::new(card.device(), 1).unwrap();
    let (mut again, _) = make_logo(card.device(), 1024).unwrap();
    let untouched = drawn_over(
        &mut bench,
        (&unseen, formats::BYTES),
        &mut again,
        false,
        rect,
    );
    assert!(untouched.iter().all(|pixel| *pixel == SLATE));
    let reversed = Kit::new(card.device(), 1).unwrap();
    let (mut other, _) = make_logo(card.device(), 1024).unwrap();
    let swapped = drawn_over(
        &mut bench,
        (&reversed, formats::BYTES_REVERSED),
        &mut other,
        true,
        rect,
    );
    assert!(
        swapped == pixels,
        "the logo drawn into reversed bytes differs"
    );
}

/// An upload is let go only once the presenter's fence reaches the frame
/// that copied it, everything else only once it reaches the last frame
/// that drew, and the logo goes when nothing is held, once.
#[test]
fn frees_only_what_the_card_is_done_with() {
    let Some((card, _turn)) = card() else {
        return;
    };
    let bench = Bench::new(card.device());
    let mut splash = Splash::new(card.device(), 3).unwrap();
    let upload = bench.buffer(
        D3D12_HEAP_TYPE_UPLOAD,
        256,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    splash.held.push((5, Held::Upload(upload)));
    splash.used = 7;
    assert!(splash.before(0, 4, None));
    assert_eq!(splash.held.len(), 1);
    splash.state.fail();
    assert!(splash.before(1, 5, None));
    assert!(matches!(splash.held.as_slice(), [(7, Held::All(..))]));
    assert!(splash.before(2, 6, None));
    assert!(!splash.before(0, 7, None));
    assert!(splash.held.is_empty());
    assert!(!splash.before(1, 8, None));
    assert!(splash.held.is_empty());
}

/// A start screen held blue, green, red and alpha, as swap chains of
/// reversed bytes hold it, is found through those chains' views as the
/// other order is; ten-bit and half-float chains have none.
#[test]
fn finds_the_start_screen_in_reversed_bytes() {
    assert!(Views::of(formats::TEN_BITS).is_none() && Views::of(formats::HALF_FLOATS).is_none());
    let Some((card, _turn)) = card() else {
        return;
    };
    let mut bench = Bench::new(card.device());
    let kit = Kit::new(card.device(), 1).unwrap();
    let (width, height) = (384, 216);
    let reversed: Vec<[u8; 4]> = start_screen(width, height)
        .iter()
        .map(|&[red, green, blue, alpha]| [blue, green, red, alpha])
        .collect();
    let views = Views::of(formats::BYTES_REVERSED).unwrap();
    assert_eq!(views.read, DXGI_FORMAT_B8G8R8A8_UNORM);
    let frame = bench.frame((width, height), views.read, &reversed);
    kit.look(&bench.list, (&frame, views.read), [0, 0, width, height], 0);
    bench.kept.push(frame);
    bench.run();
    assert_eq!(
        kit.verdict(0).unwrap(),
        Verdict {
            found: true,
            strays: 0,
            lit: 400,
        }
    );
}
