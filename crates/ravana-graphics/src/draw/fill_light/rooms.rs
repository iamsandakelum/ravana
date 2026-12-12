//! The reflections' stand-in and the lift's share of the sky on the card
//! over rooms drawn on the processor: boxes of light seen from an eye at a
//! yaw and a pitch, their depth, the light they send out, the camera's rows
//! as the miss program reads them and the glass's own depth, with the tiles
//! and the memory kept from frame to frame as in a run. The stand-in holds
//! still as the view turns past an opening, darkens before dark furniture
//! and under a table but not behind it, mirrors a bike or a figure in the
//! shade with no dark halo around it, keeps the sky where the reflected way
//! reaches it inside the picture or leaves the picture's top where the eye
//! saw the sky, but not under a ceiling it never saw, gives glass its own
//! shading from its own depth, keeps a mirror's light whole, and the room's
//! level settles where the room's own light lies however dark its furniture
//! or bright its windows, and follows a cut within a few frames. With the settled hold a
//! lamp flashing beside a wall at night leaves the wall's light steady. Read
//! from the depth kept from the pre-pass, a lit floor keeps the room's light
//! where a view of the depth holding nothing leaves it the sky; with that
//! depth read before the view at the place the passes read a depth, as the
//! passes choose it, a floor and a glass table under bright windows take the
//! room's light with no grain or blocks where that view read first left the
//! floor the sky and the glass a mosaic, a floor with a window along the
//! picture's top keeps no sky above, and wet ground keeps the sky it keeps
//! from the depth's own view, whatever that view shows. The road under an
//! overpass whose deck lies above the picture takes the memory's say on the
//! sky above softly, with no bars from the top of the picture to its
//! bottom.

use std::ffi::c_void;
use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, D3D12_SRV_DIMENSION_TEXTURE2D,
    D3D12_TEX2D_SRV, ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12QueryHeap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_TYPELESS,
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32A32_FLOAT,
};

use super::find::{
    Depth, Hit, PACKED_FORMAT, REFLECTED_DEPTH, Shape, kept_shape, reflections_depth,
};
use super::passes::{
    GAME_LENS, GRID, GRID_BYTES, Passes, Step, constants, kept_bytes, record, steps, trimmed,
};
use super::scenes::{buffer, described, open_list, read_back, run, texture};
use super::{
    ALPHA_LAYER_RAYS, Amount, CREASES_UNSET, Gloss, OPAQUE_LAYER, Program, Reflected, Settings,
    Targets, filled_by, plan,
};
use crate::host::Host;

/// The picture's depth, in texels across and down.
pub(super) const PICTURE: [u32; 2] = [640, 360];

/// The light surfaces send out and the reflections, half the picture's size.
pub(super) const HALF: [u32; 2] = [320, 180];

/// What the game's misses leave in the reflections: the sky's light.
const MISSED: f32 = 20.0;

/// The light the rooms' surfaces send out.
const ROOM: f32 = 0.05;

/// How high the eye stands over the floor, in metres.
pub(super) const EYE_HEIGHT: f32 = 1.6;

/// The byte the room's level starts at in the tiles: past every tile's
/// light, the slow mean, every tile's point, 25 marks a tile, the slow mean
/// of the surfaces and every tile's normal.
const ROOM_MEAN_BYTE: u64 = (2 * 2304 + 1 + 25 * 2304 + 1 + 2304) * 16;

/// The view heap's slot of the null 2D shader view.
const NULL_VIEW: u32 = 0;

/// The slot of the depth's shader view.
const DEPTH: u32 = 1;

/// The slot of the emitted light's unordered view.
const EMITTED: u32 = 2;

/// The slot of the opaque layer's reflections.
const REFLECTIONS: u32 = 3;

/// The slot of the camera's rows, a raw buffer view.
const CAMERA: u32 = 4;

/// The slot of the glass's depth.
const ORIGIN: u32 = 5;

/// The slot of the glass's reflections.
const GLASS: u32 = 6;

/// The slot of the diffuse light.
const DIFFUSE: u32 = 7;

/// The view heap's slots.
const SLOTS: u32 = 8;

/// `value`, a small whole number, as a float.
pub(super) fn whole(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap())
}

/// The dot product of `a` and `b`.
pub(super) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a` and `b` times `scale` added.
pub(super) fn along(a: [f32; 3], b: [f32; 3], scale: f32) -> [f32; 3] {
    [
        a[0] + b[0] * scale,
        a[1] + b[1] * scale,
        a[2] + b[2] * scale,
    ]
}

/// `a` less `b`.
pub(super) fn less(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    along(a, b, -1.0)
}

/// The luminance of `light`.
pub(super) fn luminance(light: [f32; 3]) -> f32 {
    0.2126 * light[0] + 0.7152 * light[1] + 0.0722 * light[2]
}

/// A box of a room: its lowest and highest corners in metres, x right, y
/// up and z ahead of an eye with no yaw, and the light it sends out.
#[derive(Debug, Clone, Copy)]
pub(super) struct Block {
    /// The lowest corner.
    pub(super) low: [f32; 3],
    /// The highest corner.
    pub(super) high: [f32; 3],
    /// The light it sends out.
    pub(super) light: f32,
}

/// A box from `low` to `high` sending out `light`.
pub(super) const fn block(low: [f32; 3], high: [f32; 3], light: f32) -> Block {
    Block { low, high, light }
}

/// A flat pane of glass `height` metres up, over x and z between its
/// corners.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pane {
    /// Its height.
    height: f32,
    /// Its lowest x and z.
    low: [f32; 2],
    /// Its highest x and z.
    high: [f32; 2],
}

/// A room: its boxes, the light of the sky where a ray meets none, and its
/// panes of glass, which the opaque depth does not hold.
#[derive(Debug, Clone)]
pub(super) struct Room {
    /// The boxes.
    pub(super) blocks: Vec<Block>,
    /// The sky's light.
    pub(super) sky: f32,
    /// The panes.
    pub(super) panes: Vec<Pane>,
}

impl Room {
    /// The nearest box the ray from `from` along `way` meets, at what
    /// multiple of `way` and with its light.
    pub(super) fn hit(&self, from: [f32; 3], way: [f32; 3]) -> Option<(f32, f32)> {
        self.nearest(from, way).map(|(away, sent, _)| (away, sent))
    }

    /// The nearest box the ray from `from` along `way` meets, at what
    /// multiple of `way`, with its light and its place among the boxes.
    fn nearest(&self, from: [f32; 3], way: [f32; 3]) -> Option<(f32, f32, usize)> {
        let mut nearest: Option<(f32, f32, usize)> = None;
        for (number, found) in self.blocks.iter().enumerate() {
            let mut enter = f32::NEG_INFINITY;
            let mut leave = f32::INFINITY;
            for axis in 0..3 {
                if way[axis].abs() < 1e-9 {
                    if from[axis] < found.low[axis] || from[axis] > found.high[axis] {
                        enter = f32::INFINITY;
                    }
                    continue;
                }
                let first = (found.low[axis] - from[axis]) / way[axis];
                let second = (found.high[axis] - from[axis]) / way[axis];
                enter = enter.max(first.min(second));
                leave = leave.min(first.max(second));
            }
            if enter <= leave && enter > 1e-4 && nearest.is_none_or(|(at, _, _)| enter < at) {
                nearest = Some((enter, found.light, number));
            }
        }
        nearest
    }

    /// The nearest pane the ray from `from` along `way` meets before
    /// `before`, at what multiple of `way`.
    fn glass(&self, from: [f32; 3], way: [f32; 3], before: f32) -> Option<f32> {
        self.panes
            .iter()
            .filter(|_| way[1].abs() > 1e-9)
            .map(|pane| ((pane.height - from[1]) / way[1], pane))
            .filter(|(at, pane)| {
                let x = from[0] + way[0] * at;
                let z = from[2] + way[2] * at;
                *at > 1e-4
                    && *at < before
                    && (pane.low[0]..=pane.high[0]).contains(&x)
                    && (pane.low[1]..=pane.high[1]).contains(&z)
            })
            .map(|(at, _)| at)
            .reduce(f32::min)
    }
}

/// The eye: where it stands, its yaw to the left and pitch down in
/// radians, and how far its picture is moved, in texels of the picture,
/// as the game moves it from frame to frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct Eye {
    /// Where it stands.
    pub(super) at: [f32; 3],
    /// Its yaw to the left.
    pub(super) yaw: f32,
    /// Its pitch down.
    pub(super) pitch: f32,
    /// How far its picture is moved right and down.
    pub(super) jitter: [f32; 2],
}

impl Eye {
    /// An eye at `at`, turned `yaw` degrees to the left and `pitch`
    /// degrees down, its picture not moved.
    pub(super) fn new(at: [f32; 3], yaw: f32, pitch: f32) -> Self {
        Self {
            at,
            yaw: yaw.to_radians(),
            pitch: pitch.to_radians(),
            jitter: [0.0, 0.0],
        }
    }

    /// Its right, up and ahead in the world.
    pub(super) fn axes(self) -> [[f32; 3]; 3] {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        [
            [cos_yaw, 0.0, sin_yaw],
            [-sin_yaw * sin_pitch, cos_pitch, cos_yaw * sin_pitch],
            [-sin_yaw * cos_pitch, -sin_pitch, cos_yaw * cos_pitch],
        ]
    }

    /// The tangents of half its field of view across and down.
    pub(super) fn spread() -> [f32; 2] {
        let height = GAME_LENS.half_height;
        [height * whole(PICTURE[0]) / whole(PICTURE[1]), height]
    }

    /// The ray through the middle of `texel` of an image of `size`, the
    /// picture moved by the eye's jitter, its part ahead one long, so the
    /// multiple a box is met at is its depth.
    pub(super) fn ray(self, texel: [u32; 2], size: [u32; 2]) -> [f32; 3] {
        let [right, up, ahead] = self.axes();
        let [across, down] = Self::spread();
        let [moved_x, moved_y] = [
            self.jitter[0] / whole(PICTURE[0]),
            self.jitter[1] / whole(PICTURE[1]),
        ];
        let x = (((whole(texel[0]) + 0.5) / whole(size[0]) + moved_x) * 2.0 - 1.0) * across;
        let y = (1.0 - ((whole(texel[1]) + 0.5) / whole(size[1]) + moved_y) * 2.0) * down;
        along(along(ahead, right, x), up, y)
    }

    /// Where `point` lies in an image of `size`, in texels; none behind
    /// the eye or off the image.
    pub(super) fn seen(self, point: [f32; 3], size: [u32; 2]) -> Option<[u32; 2]> {
        let [right, up, ahead] = self.axes();
        let [across, down] = Self::spread();
        let apart = less(point, self.at);
        let depth = dot(apart, ahead);
        if depth <= 0.0 {
            return None;
        }
        let x = f32::midpoint(dot(apart, right) / depth / across, 1.0) * whole(size[0]);
        let y = (1.0 - dot(apart, up) / depth / down) / 2.0 * whole(size[1]);
        if !(x >= 0.0 && y >= 0.0 && x < whole(size[0]) && y < whole(size[1])) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a place checked to lie inside a small image"
        )]
        let texel = [x as u32, y as u32];
        Some(texel)
    }

    /// Where the vanishing point of `way` lies across and up the picture,
    /// -1 to 1 inside it; none for a way not ahead of the eye.
    fn vanishing(self, way: [f32; 3]) -> Option<[f32; 2]> {
        let [right, up, ahead] = self.axes();
        let [across, down] = Self::spread();
        let depth = dot(way, ahead);
        (depth > 1e-6).then(|| {
            [
                dot(way, right) / depth / across,
                dot(way, up) / depth / down,
            ]
        })
    }

    /// The camera's rows the miss program reads for this eye, 72 words:
    /// from word 4 three rows of three, whose columns are the rays for the
    /// right edge, the top and the middle of the picture.
    fn rows(self) -> Vec<u32> {
        let [right, up, ahead] = self.axes();
        let [across, down] = Self::spread();
        let mut words = vec![0_u32; 72];
        for row in 0..3 {
            let at = 4 + row * 3;
            words[at] = (right[row] * across).to_bits();
            words[at + 1] = (up[row] * down).to_bits();
            words[at + 2] = ahead[row].to_bits();
        }
        words
    }
}

/// What `room` shows from `eye` in an image of `size`: at each texel, row
/// by row, the depth stored, reversed about the game's near plane and 0 for
/// the sky, and the light sent out.
pub(super) fn drawn(room: &Room, eye: Eye, size: [u32; 2]) -> (Vec<f32>, Vec<f32>) {
    let mut depth = Vec::new();
    let mut light = Vec::new();
    for y in 0..size[1] {
        for x in 0..size[0] {
            if let Some((away, sent)) = room.hit(eye.at, eye.ray([x, y], size)) {
                depth.push(GAME_LENS.near / away);
                light.push(sent);
            } else {
                depth.push(0.0);
                light.push(room.sky);
            }
        }
    }
    (depth, light)
}

/// The glass's depth at each texel of the reflections of `room` from
/// `eye`, the nearest pane before every box, -1 where no pane is.
fn glass_depth(room: &Room, eye: Eye) -> Vec<f32> {
    let mut depth = Vec::new();
    for y in 0..HALF[1] {
        for x in 0..HALF[0] {
            let way = eye.ray([x, y], HALF);
            let before = room
                .hit(eye.at, way)
                .map_or(f32::INFINITY, |(away, _)| away);
            depth.push(room.glass(eye.at, way, before).unwrap_or(-1.0));
        }
    }
    depth
}

/// Grey `light` at each place as R32G32B32A32 words.
fn grey_words(light: &[f32]) -> Vec<u32> {
    light
        .iter()
        .flat_map(|&level| [level, level, level, 1.0].map(f32::to_bits))
        .collect()
}

/// The light at each texel of R32G32B32A32 `words`.
fn light_of(words: &[u32]) -> Vec<[f32; 3]> {
    words
        .as_chunks::<4>()
        .0
        .iter()
        .map(|texel| [texel[0], texel[1], texel[2]].map(f32::from_bits))
        .collect()
}

/// The light an R9G9B9E5 word holds.
fn shared_light(word: u32) -> [f32; 3] {
    let scale = (whole(word >> 27) - 24.0).exp2();
    [word, word >> 9, word >> 18].map(|part| whole(part & 511) * scale)
}

/// Grey `level` as R9G9B9E5, a power of two from a quarter to two.
fn shared_grey(level: f32) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small exponent"
    )]
    let exponent = (level.log2().floor() + 16.0) as u32;
    let mantissa = 256_u32;
    mantissa | mantissa << 9 | mantissa << 18 | exponent << 27
}

/// A room seen from one eye on a card: its images and the views the
/// passes take them by.
struct Seen {
    /// The heap of the views.
    heap: ID3D12DescriptorHeap,
    /// The bytes between views.
    step: u64,
    /// The depth.
    depth: ID3D12Resource,
    /// The light the surfaces send out.
    emitted: ID3D12Resource,
    /// The opaque layer's reflections, the misses' sky to begin with.
    reflections: ID3D12Resource,
    /// The camera's rows.
    camera: ID3D12Resource,
    /// The glass's depth.
    origin: ID3D12Resource,
    /// The glass's reflections, the misses' sky to begin with.
    glass: ID3D12Resource,
    /// The diffuse light the resolve left.
    diffuse: ID3D12Resource,
}

/// What a frame records after the keeper's passes.
#[derive(Debug, Clone, Copy, Default)]
struct Frame {
    /// Whether the opaque layer's reflections are filled, not only kept
    /// up.
    fill: bool,
    /// Whether the glass's reflections are filled, and with its depth.
    glass: Option<bool>,
    /// Whether the diffuse light is lifted.
    lift: bool,
    /// The card address of a depth kept from the pre-pass the reflections'
    /// passes read in place of the depth's view, none for the view.
    kept: Option<u64>,
}

impl Seen {
    /// `room` from `eye` on `host`: the emitted light scaled by `lit`, the
    /// diffuse light the resolve left `left`.
    fn new(host: &Host, (room, eye): (&Room, Eye), lit: f32, left: f32) -> Self {
        let (depth, _) = drawn(room, eye, PICTURE);
        let (_, light) = drawn(room, eye, HALF);
        let light: Vec<f32> = light.iter().map(|sent| sent * lit).collect();
        let origin = glass_depth(room, eye);
        Self::made(host, (&depth, &light), (&eye.rows(), &origin), left)
    }

    /// [`Seen::new`] with a depth view that holds nothing, 0 at every texel,
    /// as a view of a depth the passes' turn does not find ready may read.
    fn blank(host: &Host, (room, eye): (&Room, Eye), lit: f32, left: f32) -> Self {
        Self::blank_over(host, (room, eye), lit, left, &glass_depth(room, eye))
    }

    /// [`Seen::blank`] with the glass's depth `origin` in place of the one
    /// the room's panes give.
    fn blank_over(
        host: &Host,
        (room, eye): (&Room, Eye),
        lit: f32,
        left: f32,
        origin: &[f32],
    ) -> Self {
        let (_, light) = drawn(room, eye, HALF);
        let light: Vec<f32> = light.iter().map(|sent| sent * lit).collect();
        let nothing = vec![0.0; (PICTURE[0] * PICTURE[1]) as usize];
        Self::made(host, (&nothing, &light), (&eye.rows(), origin), left)
    }

    /// The images on `host` of `depth`, `light` the surfaces send out, the
    /// camera's `rows` and the glass's `origin`, the resolve leaving `left`.
    fn made(
        host: &Host,
        (depth, light): (&[f32], &[f32]),
        (rows, origin): (&[u32], &[f32]),
        left: f32,
    ) -> Self {
        let device = host.device();
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let written = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let float = |values: &[f32]| {
            values
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>()
        };
        let missed = grey_words(&vec![MISSED; (HALF[0] * HALF[1]) as usize]);
        let depth = texture(
            host,
            (DXGI_FORMAT_R32_FLOAT, PICTURE, false),
            &float(depth),
            read,
        );
        let rgba = (DXGI_FORMAT_R32G32B32A32_FLOAT, HALF, true);
        let emitted = texture(host, rgba, &grey_words(light), written);
        let reflections = texture(host, rgba, &missed, written);
        let glass = texture(host, rgba, &missed, written);
        let origin = texture(
            host,
            (DXGI_FORMAT_R32_FLOAT, HALF, false),
            &float(origin),
            read,
        );
        let resolved = vec![shared_grey(left); (PICTURE[0] * PICTURE[1]) as usize];
        let diffuse = texture(
            host,
            (DXGI_FORMAT_R32_UINT, PICTURE, true),
            &resolved,
            written,
        );
        let camera = buffer(
            host,
            288,
            D3D12_HEAP_TYPE_UPLOAD,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        let mut mapped: *mut c_void = std::ptr::null_mut();
        unsafe { camera.Map(0, None, Some(&raw mut mapped)) }.unwrap();
        unsafe { std::ptr::copy_nonoverlapping(rows.as_ptr().cast::<u8>(), mapped.cast(), 288) };
        unsafe { camera.Unmap(0, None) };
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: SLOTS,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const description) }.unwrap();
        let step = u64::from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        });
        let seen = Self {
            heap,
            step,
            depth,
            emitted,
            reflections,
            camera,
            origin,
            glass,
            diffuse,
        };
        seen.views(host);
        seen
    }

    /// Makes the views of every image in its heap on `host`.
    fn views(&self, host: &Host) {
        let device = host.device();
        let view_of = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        };
        let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: 0,
                    NumElements: 72,
                    StructureByteStride: 0,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                },
            },
        };
        let null = view_of(DXGI_FORMAT_R8G8B8A8_UNORM);
        let single = view_of(DXGI_FORMAT_R32_FLOAT);
        let shader = |resource: Option<&ID3D12Resource>,
                      view: &D3D12_SHADER_RESOURCE_VIEW_DESC,
                      slot| {
            unsafe {
                device.CreateShaderResourceView(resource, Some(&raw const *view), self.cpu(slot));
            }
        };
        let unordered = |resource: &ID3D12Resource, slot| {
            unsafe { device.CreateUnorderedAccessView(resource, None, None, self.cpu(slot)) };
        };
        shader(None, &null, NULL_VIEW);
        shader(Some(&self.depth), &single, DEPTH);
        unordered(&self.emitted, EMITTED);
        unordered(&self.reflections, REFLECTIONS);
        shader(Some(&self.camera), &raw, CAMERA);
        shader(Some(&self.origin), &single, ORIGIN);
        unordered(&self.glass, GLASS);
        unordered(&self.diffuse, DIFFUSE);
    }

    /// The processor handle of view `slot`.
    fn cpu(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + usize::try_from(u64::from(slot) * self.step).unwrap(),
        }
    }

    /// The card handle of view `slot`.
    fn gpu(&self, slot: u32) -> u64 {
        let start = unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() };
        start.ptr + u64::from(slot) * self.step
    }

    /// Records on `list` one frame with `settings` over `passes`: the
    /// keeper's sampling and slow means, the opaque layer's reflections'
    /// passes, their image filled as `frame` says, and as it says the
    /// glass's reflections and the diffuse lift.
    fn frame(
        &self,
        list: &ID3D12GraphicsCommandList,
        passes: &Passes,
        settings: &Settings,
        frame: Frame,
    ) {
        unsafe { list.SetDescriptorHeaps(&[Some(self.heap.clone())]) };
        let kept = Targets {
            image: self.gpu(EMITTED),
            depth: self.gpu(NULL_VIEW),
            size: HALF,
            layers: 1,
            depth_size: HALF,
            origin: None,
            camera: None,
            kept: None,
        };
        followed(
            list,
            passes,
            (Program::Emitted, OPAQUE_LAYER),
            &kept,
            settings,
            true,
        );
        let filled = Targets {
            image: self.gpu(REFLECTIONS),
            depth: self.gpu(DEPTH),
            size: HALF,
            layers: 1,
            depth_size: PICTURE,
            origin: None,
            camera: Some(self.gpu(CAMERA)),
            kept: frame.kept,
        };
        let opaque = (Program::Reflections, OPAQUE_LAYER);
        followed(list, passes, opaque, &filled, settings, frame.fill);
        if let Some(with_depth) = frame.glass {
            let glass = Targets {
                image: self.gpu(GLASS),
                origin: with_depth.then(|| self.gpu(ORIGIN)),
                ..filled
            };
            let alpha = (Program::Reflections, ALPHA_LAYER_RAYS);
            followed(list, passes, alpha, &glass, settings, true);
        }
        if frame.lift {
            let lifted = Targets {
                image: self.gpu(DIFFUSE),
                depth: self.gpu(DEPTH),
                size: PICTURE,
                layers: 1,
                depth_size: PICTURE,
                origin: None,
                camera: None,
                kept: None,
            };
            followed(
                list,
                passes,
                (Program::Diffuse, OPAQUE_LAYER),
                &lifted,
                settings,
                true,
            );
        }
    }

    /// Records on `list` the pass after the reflections' pre-pass over this
    /// room's depth with `settings` and `passes`: the depth kept at card
    /// address `kept`.
    fn keep(
        &self,
        list: &ID3D12GraphicsCommandList,
        passes: &Passes,
        settings: &Settings,
        kept: u64,
    ) {
        unsafe { list.SetDescriptorHeaps(&[Some(self.heap.clone())]) };
        let keeping = Targets {
            image: self.gpu(NULL_VIEW),
            depth: self.gpu(DEPTH),
            size: PICTURE,
            layers: 1,
            depth_size: PICTURE,
            origin: None,
            camera: None,
            kept: Some(kept),
        };
        followed(
            list,
            passes,
            (Program::PrePass, OPAQUE_LAYER),
            &keeping,
            settings,
            true,
        );
    }

    /// The opaque layer's reflections after `frames` frames on `host` with
    /// `settings` over `passes`, the last filling them, the picture's depth
    /// each frame kept from `drawn`'s at card address `kept` and read from
    /// card address `read` where the passes take the kept depth, else from
    /// this room's view of it.
    fn reflected_kept(
        &self,
        (host, drawn): (&Host, &Self),
        (passes, settings): (&Passes, &Settings),
        frames: u32,
        (kept, read): (u64, Option<u64>),
    ) -> Vec<[f32; 3]> {
        let (_allocator, list) = open_list(host);
        for number in 0..frames {
            drawn.keep(&list, passes, settings, kept);
            self.frame(
                &list,
                passes,
                settings,
                Frame {
                    fill: number + 1 == frames,
                    kept: read,
                    ..Frame::default()
                },
            );
        }
        let description = described(DXGI_FORMAT_R32G32B32A32_FLOAT, HALF, true);
        light_of(&read_back(
            host,
            &list,
            (&self.reflections, &description),
            4,
        ))
    }

    /// The opaque layer's reflections after `frames` frames on `host` with
    /// `settings` over `passes`, the last filling them.
    fn reflected(
        &self,
        host: &Host,
        passes: &Passes,
        settings: &Settings,
        frames: u32,
    ) -> Vec<[f32; 3]> {
        let (_allocator, list) = open_list(host);
        for number in 0..frames {
            let fill = number + 1 == frames;
            self.frame(
                &list,
                passes,
                settings,
                Frame {
                    fill,
                    ..Frame::default()
                },
            );
        }
        let description = described(DXGI_FORMAT_R32G32B32A32_FLOAT, HALF, true);
        light_of(&read_back(
            host,
            &list,
            (&self.reflections, &description),
            4,
        ))
    }

    /// The glass's reflections, with its depth or without, after `frames`
    /// frames on `host` with `settings` over `passes`.
    fn glazed(
        &self,
        host: &Host,
        (passes, settings): (&Passes, &Settings),
        frames: u32,
        with_depth: bool,
    ) -> Vec<[f32; 3]> {
        let (_allocator, list) = open_list(host);
        for number in 0..frames {
            let glass = (number + 1 == frames).then_some(with_depth);
            self.frame(
                &list,
                passes,
                settings,
                Frame {
                    glass,
                    ..Frame::default()
                },
            );
        }
        let description = described(DXGI_FORMAT_R32G32B32A32_FLOAT, HALF, true);
        light_of(&read_back(host, &list, (&self.glass, &description), 4))
    }

    /// The glass's reflections from its own depth after `frames` frames on
    /// `host` with `settings` over `passes`, the last filling them, the
    /// picture's depth each frame kept from `drawn`'s at card address `kept`
    /// and read from card address `read` where the passes take the kept
    /// depth, else from this room's view of it.
    fn glazed_kept(
        &self,
        (host, drawn): (&Host, &Self),
        (passes, settings): (&Passes, &Settings),
        frames: u32,
        (kept, read): (u64, Option<u64>),
    ) -> Vec<[f32; 3]> {
        let (_allocator, list) = open_list(host);
        for number in 0..frames {
            drawn.keep(&list, passes, settings, kept);
            self.frame(
                &list,
                passes,
                settings,
                Frame {
                    glass: (number + 1 == frames).then_some(true),
                    kept: read,
                    ..Frame::default()
                },
            );
        }
        let description = described(DXGI_FORMAT_R32G32B32A32_FLOAT, HALF, true);
        light_of(&read_back(host, &list, (&self.glass, &description), 4))
    }

    /// The diffuse light after `frames` frames on `host` with `settings`
    /// over `passes`, the last lifting it.
    fn lifted(
        &self,
        host: &Host,
        passes: &Passes,
        settings: &Settings,
        frames: u32,
    ) -> Vec<[f32; 3]> {
        let (_allocator, list) = open_list(host);
        for number in 0..frames {
            let lifting = number + 1 == frames;
            self.frame(
                &list,
                passes,
                settings,
                Frame {
                    lift: lifting,
                    ..Frame::default()
                },
            );
        }
        let description = described(DXGI_FORMAT_R32_UINT, PICTURE, true);
        read_back(host, &list, (&self.diffuse, &description), 1)
            .into_iter()
            .map(shared_light)
            .collect()
    }

    /// Records `frames` frames on `host` with `settings` over `passes`,
    /// nothing filled, and runs them.
    fn settle(&self, host: &Host, passes: &Passes, settings: &Settings, frames: u32) {
        let (_allocator, list) = open_list(host);
        for _ in 0..frames {
            self.frame(&list, passes, settings, Frame::default());
        }
        run(host, &list);
    }

    /// The card's time on `host` for each pass after the keeper and after
    /// the gather or, with the gather left, the diffuse resolve with
    /// `settings` over `passes`, each timed alone by the card's clock: the
    /// median in microseconds over `runs` lists of `frames` frames each.
    fn timed(
        &self,
        host: &Host,
        (passes, settings): (&Passes, &Settings),
        (runs, frames): (u32, u32),
    ) -> Vec<(Step, f64)> {
        let kept = Targets {
            image: self.gpu(EMITTED),
            depth: self.gpu(NULL_VIEW),
            size: HALF,
            layers: 1,
            depth_size: HALF,
            origin: None,
            camera: None,
            kept: None,
        };
        let lifted = Targets {
            image: self.gpu(DIFFUSE),
            depth: self.gpu(DEPTH),
            size: PICTURE,
            depth_size: PICTURE,
            ..kept
        };
        let mut planned = Vec::new();
        let lifting = if settings.gather {
            Program::Gather
        } else {
            Program::Diffuse
        };
        for (program, targets) in [(Program::Emitted, kept), (lifting, lifted)] {
            let Ok((share, even)) = plan(program, settings, true) else {
                continue;
            };
            let settings = settings.for_program(program);
            let given = constants(
                (share, even),
                &targets,
                &settings,
                (GAME_LENS, OPAQUE_LAYER),
            );
            let alone = even > 0.0 || share <= 0.0;
            let chosen = steps(
                program,
                &targets,
                (alone, filled_by(&settings, OPAQUE_LAYER)),
            );
            for chosen in trimmed(chosen, (false, settings.splits())) {
                planned.push((targets, given, chosen));
            }
        }
        let stamps = u32::try_from(2 * planned.len()).unwrap() * frames;
        let queries = timestamps(host, stamps);
        let back = buffer(
            host,
            8 * u64::from(stamps),
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        #[expect(clippy::cast_precision_loss, reason = "the card's clock rate")]
        let rate = unsafe { host.queue().GetTimestampFrequency() }.unwrap() as f64;
        let mut times = vec![Vec::new(); planned.len()];
        for _ in 0..runs {
            let (_allocator, list) = open_list(host);
            unsafe { list.SetDescriptorHeaps(&[Some(self.heap.clone())]) };
            let mut stamp = 0;
            for _ in 0..frames {
                for (targets, given, chosen) in &planned {
                    unsafe { list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, stamp) };
                    record(&list, passes, targets, given, std::slice::from_ref(chosen));
                    unsafe { list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, stamp + 1) };
                    stamp += 2;
                }
            }
            unsafe {
                list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, stamps, &back, 0);
            }
            run(host, &list);
            let mut mapped: *mut c_void = std::ptr::null_mut();
            unsafe { back.Map(0, None, Some(&raw mut mapped)) }.unwrap();
            let count = usize::try_from(stamps).unwrap();
            let ticks = unsafe { std::slice::from_raw_parts(mapped.cast::<u64>(), count) }.to_vec();
            unsafe { back.Unmap(0, None) };
            for (at, pair) in ticks.as_chunks::<2>().0.iter().enumerate() {
                #[expect(clippy::cast_precision_loss, reason = "the ticks of one pass")]
                let taken = pair[1].saturating_sub(pair[0]) as f64;
                times[at % planned.len()].push(taken / rate * 1e6);
            }
        }
        planned
            .iter()
            .zip(times)
            .map(|((_, _, (step, _)), mut each)| {
                each.sort_by(f64::total_cmp);
                (*step, each[each.len() / 2])
            })
            .collect()
    }
}

/// A heap of `count` timestamps of the card's clock on `host`.
fn timestamps(host: &Host, count: u32) -> ID3D12QueryHeap {
    let description = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: count,
        NodeMask: 0,
    };
    let mut made: Option<ID3D12QueryHeap> = None;
    unsafe {
        host.device()
            .CreateQueryHeap(&raw const description, &raw mut made)
    }
    .unwrap();
    made.unwrap()
}

/// Records on `list` the passes of `passes` after `program` over `targets`
/// for rays of `layer` with `settings`, the reflections' own pass left out
/// unless `fill`; none for a program nothing is asked of after.
fn followed(
    list: &ID3D12GraphicsCommandList,
    passes: &Passes,
    (program, layer): (Program, u32),
    targets: &Targets,
    settings: &Settings,
    fill: bool,
) {
    let Ok((share, even)) = plan(program, settings, true) else {
        return;
    };
    let given = constants((share, even), targets, settings, (GAME_LENS, layer));
    let alone = even > 0.0 || share <= 0.0;
    let mut chosen = steps(program, targets, (alone, filled_by(settings, layer)));
    if !fill {
        chosen.retain(|(step, _)| *step != Step::Reflect && *step != Step::Lift);
    }
    record(list, passes, targets, &given, &chosen);
}

/// The room's level the tiles of `passes` hold on `host`: its light's hue
/// at a luminance of 1 and the level's logarithm.
fn room_level(host: &Host, passes: &Passes) -> [f32; 4] {
    let back = buffer(
        host,
        256,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let (_allocator, list) = open_list(host);
    unsafe { list.CopyBufferRegion(&back, 0, &passes.tiles().resource, ROOM_MEAN_BYTE, 16) };
    run(host, &list);
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { back.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let words = unsafe { std::slice::from_raw_parts(mapped.cast::<f32>(), 4) };
    let level = [words[0], words[1], words[2], words[3]];
    unsafe { back.Unmap(0, None) };
    level
}

/// Settings asking only for reflections, `share` 1 and no sky kept, with
/// `gloss`, the creases as the launcher leaves them and an estimate of 0.8
/// for the diffuse light.
fn asking(gloss: Gloss) -> Settings {
    Settings {
        amount: Amount::Estimate(0.8),
        reflected: Some(Reflected {
            share: 1.0,
            sky: 0.0,
        }),
        haze: 0.0,
        particles: 0.0,
        creases: CREASES_UNSET,
        floor: 0.0,
        own_only: false,
        alpha_too: true,
        gloss,
        sky_seen: true,
        game_cones: true,
        sky_far: true,
        sky_steady: true,
        cover: true,
        hold_settle: true,
        gather: true,
        smooth: true,
        thin: true,
        open: true,
        split: true,
        roofs: true,
        open_soft: true,
    }
}

/// Main's stand-in: the estimate along the reflected direction, unshaded,
/// keeping no sky.
const MAINS: Gloss = Gloss {
    room: false,
    shade: None,
    sky_kept: false,
    sky_above: false,
    held: false,
};

/// The mean luminance of the 3 by 3 texels of `light`, an image of
/// `size`, around where `eye` sees `point`.
fn around_point(light: &[[f32; 3]], (eye, size): (Eye, [u32; 2]), point: [f32; 3]) -> f32 {
    let [x, y] = eye
        .seen(point, size)
        .unwrap_or_else(|| panic!("{point:?} is not seen"));
    let mut total = 0.0;
    for row in y.saturating_sub(1)..=(y + 1).min(size[1] - 1) {
        for column in x.saturating_sub(1)..=(x + 1).min(size[0] - 1) {
            total += luminance(light[(row * size[0] + column) as usize]);
        }
    }
    total / 9.0
}

/// The card's host, the test holding the card, or none without a card.
pub(super) fn card() -> Option<(&'static Host, std::sync::MutexGuard<'static, ()>)> {
    let turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    crate::host::host().map(|host| (host, turn))
}

/// A closed hall around the eye: a floor, a ceiling 4 metres up, walls 10
/// metres to each side, 15 ahead and 5 behind, all sending out the room's
/// light, with `more` boxes in it.
fn hall(more: &[Block]) -> Room {
    let mut blocks = vec![
        block([-10.0, -0.1, -5.0], [10.0, 0.0, 15.0], ROOM),
        block([-10.0, 4.0, -5.0], [10.0, 4.1, 15.0], ROOM),
        block([-10.1, 0.0, -5.0], [-10.0, 4.0, 15.0], ROOM),
        block([10.0, 0.0, -5.0], [10.1, 4.0, 15.0], ROOM),
        block([-10.0, 0.0, 15.0], [10.0, 4.0, 15.1], ROOM),
        block([-10.0, 0.0, -5.1], [10.0, 4.0, -5.0], ROOM),
    ];
    blocks.extend_from_slice(more);
    Room {
        blocks,
        sky: 0.0,
        panes: Vec::new(),
    }
}

/// The living room: 8 metres wide, 2.6 high and 9 deep, the eye 3 metres
/// from its back wall; its walls send out 0.05, its floor 0.04 and its
/// ceiling 0.03; an opening in its left wall shows an outside wall 30
/// metres off sending out 16, so no sky shows anywhere; beside the opening
/// the wall nearer the back sends out three times the room's light and the
/// wall nearer the front three tenths of it.
fn living_room() -> Room {
    Room {
        blocks: vec![
            block([-4.0, -0.1, -3.0], [4.0, 0.0, 6.0], 0.04),
            block([-4.0, 2.6, -3.0], [4.0, 2.7, 6.0], 0.03),
            block([-4.0, 0.0, 6.0], [4.0, 2.6, 6.1], ROOM),
            block([-4.0, 0.0, -3.1], [4.0, 2.6, -3.0], ROOM),
            block([4.0, 0.0, -3.0], [4.1, 2.6, 6.0], ROOM),
            block([-4.1, 0.0, -3.0], [-4.0, 2.6, 1.5], 3.0 * ROOM),
            block([-4.1, 0.0, 3.5], [-4.0, 2.6, 6.0], 0.3 * ROOM),
            block([-4.1, 0.0, 1.5], [-4.0, 0.8, 3.5], ROOM),
            block([-4.1, 2.2, 1.5], [-4.0, 2.6, 3.5], ROOM),
            block([-34.1, -50.0, -50.0], [-34.0, 50.0, 50.0], 16.0),
        ],
        sky: 0.0,
        panes: Vec::new(),
    }
}

/// RC3, scene 1: in the living room, a floor point's reflection seen
/// looking ahead, the opening off screen, and after the view turns 35
/// degrees left, the opening and the walls beside it on screen, 90 frames
/// later on the same passes, differ by no more than a quarter, and neither
/// passes twice the walls' light; with main's estimate the two differ more
/// than twice, as the opening on screen brightens it.
#[test]
fn reflections_hold_still_as_the_view_turns() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = living_room();
    let point = [-0.5, 0.0, 3.0];
    let ahead = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 15.0);
    let turned = Eye::new([0.0, EYE_HEIGHT, 0.0], 35.0, 15.0);
    let held = |gloss: Gloss| {
        let passes = Passes::new(host).unwrap();
        let settings = asking(gloss);
        let first = Seen::new(host, (&room, ahead), 1.0, 0.5);
        let before = first.reflected(host, &passes, &settings, 30);
        let second = Seen::new(host, (&room, turned), 1.0, 0.5);
        let after = second.reflected(host, &passes, &settings, 90);
        (
            around_point(&before, (ahead, HALF), point),
            around_point(&after, (turned, HALF), point),
        )
    };
    let (before, after) = held(Gloss::UNSET);
    let ratio = before.max(after) / before.min(after).max(1e-9);
    assert!(
        ratio <= 1.25,
        "turning moved it {ratio}: {before} then {after}"
    );
    assert!(
        before <= 2.0 * ROOM && after <= 2.0 * ROOM,
        "{before}, {after}"
    );
    let (old_before, old_after) = held(MAINS);
    let old_ratio = old_before.max(old_after) / old_before.min(old_after).max(1e-9);
    assert!(
        old_ratio > 2.0,
        "main's estimate moved {old_ratio}: {old_before} then {old_after}"
    );
}

/// The floor points before a block's face, `rows` metres ahead and the
/// given metres across, and those at the same distances `side` metres
/// across.
fn floor_points(rows: &[f32], across: &[f32]) -> Vec<[f32; 3]> {
    rows.iter()
        .flat_map(|&ahead| across.iter().map(move |&x| [x, 0.0, ahead]))
        .collect()
}

/// The mean of the 3 by 3 means around each of `points` in `light`, seen
/// from `eye` at half size.
fn mean_at(light: &[[f32; 3]], eye: Eye, points: &[[f32; 3]]) -> f32 {
    let total: f32 = points
        .iter()
        .map(|&point| around_point(light, (eye, HALF), point))
        .sum();
    total / whole(u32::try_from(points.len()).unwrap())
}

/// Scene 3's furniture: on a floor a block 2 metres wide, 0.8 high and 1
/// deep stands 4 metres ahead; the floor 0.2 to 0.8 metres before its
/// face, whose reflected ways meet the face within a metre. With the
/// holders' light off and everything sending out the room's light, it
/// keeps at most 0.6 of the floor beside it at the same distance, which
/// takes the room's light within a fifth, and with no shading the two lie
/// within a tenth. With the holders' light it mirrors the block: at least
/// 0.85 of beside before a block as bright as the room, at most 0.6
/// before a dark one sending out a tenth of it.
#[test]
fn reflections_darken_before_furniture() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 15.0);
    let before = floor_points(&[3.3, 3.5, 3.7], &[-0.4, 0.0, 0.4]);
    let beside = floor_points(&[3.3, 3.5, 3.7], &[2.0, 2.1]);
    let measured = |gloss: Gloss, sent: f32| {
        let room = hall(&[block([-1.0, 0.0, 4.0], [1.0, 0.8, 5.0], sent)]);
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&room, eye), 1.0, 0.5);
        let light = seen.reflected(host, &passes, &asking(gloss), 20);
        (mean_at(&light, eye, &before), mean_at(&light, eye, &beside))
    };
    let unheld = Gloss {
        held: false,
        ..Gloss::UNSET
    };
    let (front, side) = measured(unheld, ROOM);
    assert!(
        front <= 0.6 * side,
        "before the face {front}, beside {side}"
    );
    assert!((side - ROOM).abs() <= 0.2 * ROOM, "beside {side}");
    let (plain_front, plain_side) = measured(
        Gloss {
            shade: None,
            ..Gloss::UNSET
        },
        ROOM,
    );
    assert!(
        (plain_front - plain_side).abs() <= 0.1 * plain_side,
        "unshaded: before {plain_front}, beside {plain_side}"
    );
    let (bright_front, bright_side) = measured(Gloss::UNSET, ROOM);
    assert!(
        bright_front >= 0.85 * bright_side,
        "before a block as bright as the room {bright_front}, beside {bright_side}"
    );
    let (dark_front, dark_side) = measured(Gloss::UNSET, 0.1 * ROOM);
    assert!(
        dark_front <= 0.6 * dark_side,
        "before a dark block {dark_front}, beside {dark_side}"
    );
}

/// RC4, scene 3: under a table top 0.75 metres up over 3 to 3.9 metres
/// ahead, from the eye pitched 15 degrees down, the floor seen under the
/// top but behind the table keeps at least 0.9 of its light without the
/// table, its reflected ways going away from it; from an eye 2.5 metres
/// ahead pitched 60 degrees down, the floor just under the top's front
/// edge, whose ways meet the top, keeps at most 0.6 of it.
#[test]
fn a_table_darkens_only_the_floor_under_it() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let top = block([-0.8, 0.71, 3.0], [0.8, 0.75, 3.9], ROOM);
    let tabled = hall(&[top]);
    let open = hall(&[]);
    let kept = |eye: Eye, points: &[[f32; 3]]| {
        let light = |room: &Room| {
            let passes = Passes::new(host).unwrap();
            let seen = Seen::new(host, (room, eye), 1.0, 0.5);
            mean_at(
                &seen.reflected(host, &passes, &asking(Gloss::UNSET), 20),
                eye,
                points,
            )
        };
        light(&tabled) / light(&open).max(1e-9)
    };
    let low = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 15.0);
    let behind = kept(low, &floor_points(&[4.6, 5.0, 5.4], &[-0.3, 0.0, 0.3]));
    assert!(behind >= 0.9, "behind the table: {behind}");
    let steep = Eye::new([0.0, EYE_HEIGHT, 2.5], 0.0, 60.0);
    let under = kept(steep, &floor_points(&[3.1, 3.15], &[-0.3, 0.0, 0.3]));
    assert!(under <= 0.6, "under the top: {under}");
}

/// A room with a glass wall of `deep` metres ahead from floor to ceiling,
/// 2.6 metres up, and ground outside under the sky.
fn glass_room(deep: f32) -> Room {
    Room {
        blocks: vec![
            block([-4.0, -0.1, -3.0], [4.0, 0.0, deep], ROOM),
            block([-4.0, 2.6, -3.0], [4.0, 2.7, deep], ROOM),
            block([-4.0, 0.0, -3.1], [4.0, 2.6, -3.0], ROOM),
            block([-4.1, 0.0, -3.0], [-4.0, 2.6, deep], ROOM),
            block([4.0, 0.0, -3.0], [4.1, 2.6, deep], ROOM),
            block([-400.0, -0.1, deep], [400.0, 0.0, 800.0], ROOM),
        ],
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// A corridor 2.4 metres wide and 30 deep whose end wall has a doorway 1.2
/// metres wide and 2.4 high onto ground under the sky.
fn corridor() -> Room {
    Room {
        blocks: vec![
            block([-1.2, -0.1, -2.0], [1.2, 0.0, 30.0], ROOM),
            block([-1.2, 2.8, -2.0], [1.2, 2.9, 30.0], ROOM),
            block([-1.3, 0.0, -2.0], [-1.2, 2.8, 30.0], ROOM),
            block([1.2, 0.0, -2.0], [1.3, 2.8, 30.0], ROOM),
            block([-1.2, 0.0, -2.1], [1.2, 2.8, -2.0], ROOM),
            block([-1.2, 0.0, 30.0], [-0.6, 2.8, 30.1], ROOM),
            block([0.6, 0.0, 30.0], [1.2, 2.8, 30.1], ROOM),
            block([-0.6, 2.4, 30.0], [0.6, 2.8, 30.1], ROOM),
            block([-400.0, -0.1, 30.0], [400.0, 0.0, 800.0], ROOM),
        ],
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// The farthest ground whose reflections are judged, in metres: further
/// off, in a picture this small, a texel of ground spans more depth than a
/// surface may and the depth gives it no slope.
const NEAR_GROUND: f32 = 35.0;

/// Which box of `room` each texel of the picture seen from `eye` shows,
/// row by row; none for the sky.
fn shown(room: &Room, eye: Eye) -> Vec<Option<usize>> {
    (0..PICTURE[1])
        .flat_map(|y| (0..PICTURE[0]).map(move |x| [x, y]))
        .map(|texel| {
            room.nearest(eye.at, eye.ray(texel, PICTURE))
                .map(|(_, _, number)| number)
        })
        .collect()
}

/// The distance from `point` to the box `found`, 0 inside it.
fn box_distance(point: [f32; 3], found: &Block) -> f32 {
    let outside: [f32; 3] = std::array::from_fn(|axis| {
        (found.low[axis] - point[axis])
            .max(point[axis] - found.high[axis])
            .max(0.0)
    });
    dot(outside, outside).sqrt()
}

/// Whether the way from `from` along `way` keeps clear of every box of
/// `room` but the ground's, those numbered `grounds`, by 0.3 metres and a
/// sixtieth of its distance from `eye`, over 2 km: so no step of the
/// passes' march along it lands on a texel showing a box it passes behind.
fn clear_way(room: &Room, eye: Eye, (from, way): ([f32; 3], [f32; 3]), grounds: &[usize]) -> bool {
    let length = dot(way, way).sqrt();
    let mut travelled = 0.1_f32;
    while travelled < 2000.0 {
        let point = along(from, way, travelled / length);
        let margin = 0.3
            + less(point, eye.at)
                .iter()
                .map(|part| part * part)
                .sum::<f32>()
                .sqrt()
                / 60.0;
        let near = room.blocks.iter().enumerate().any(|(number, found)| {
            !grounds.contains(&number) && box_distance(point, found) < margin
        });
        if near {
            return false;
        }
        travelled *= 1.05;
    }
    true
}

/// Whether every texel of the picture within `reach` of `centre` shows
/// what `fits` takes, none of them past its edges.
fn all_within(
    map: &[Option<usize>],
    centre: [i64; 2],
    reach: i64,
    fits: impl Fn(Option<usize>) -> bool,
) -> bool {
    let [width, height] = PICTURE.map(i64::from);
    (centre[1] - reach..=centre[1] + reach).all(|y| {
        (centre[0] - reach..=centre[0] + reach).all(|x| {
            (0..width).contains(&x)
                && (0..height).contains(&y)
                && fits(map[usize::try_from(y * width + x).unwrap()])
        })
    })
}

/// The texels of the ground of `room`, the boxes numbered `grounds`, seen
/// from `eye` at half size, by where their reflected way heads, each as
/// its place in the image: those heading for the sky inside the picture,
/// every texel within 2 of the way's vanishing point showing the sky and
/// every texel the creases' ring around the ground's own place may reach
/// showing that ground or the sky, ground within [`NEAR_GROUND`] metres,
/// the way itself keeping clear of every other box; and those heading
/// above the picture's top, or for a surface every texel within 2 of the
/// vanishing point shows. Texels near the sky's edges are in neither, nor
/// ground further off, which lies so near the horizon that the depth gives
/// it no slope.
fn by_reflected_way(room: &Room, eye: Eye, grounds: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let map = shown(room, eye);
    let mut reaching = Vec::new();
    let mut held = Vec::new();
    for y in 0..HALF[1] {
        for x in 0..HALF[0] {
            let way = eye.ray([x, y], HALF);
            let Some((away, _, number)) = room.nearest(eye.at, way) else {
                continue;
            };
            if !grounds.contains(&number) {
                continue;
            }
            let at = (y * HALF[0] + x) as usize;
            let mirrored = [way[0], -way[1], way[2]];
            let Some([across, up]) = eye.vanishing(mirrored) else {
                continue;
            };
            if up > 1.02 {
                held.push(at);
                continue;
            }
            if across.abs() > 0.98 || up < -0.98 || up > 0.98 {
                continue;
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a place inside the picture"
            )]
            let vanishing = [
                (f32::midpoint(across, 1.0) * whole(PICTURE[0])) as i64,
                ((1.0 - up) / 2.0 * whole(PICTURE[1])) as i64,
            ];
            if all_within(&map, vanishing, 2, |shows| shows.is_some()) {
                held.push(at);
                continue;
            }
            if away > NEAR_GROUND || !all_within(&map, vanishing, 2, |shows| shows.is_none()) {
                continue;
            }
            let ring = (CREASES_UNSET[1] * whole(PICTURE[1])
                / (2.0 * GAME_LENS.half_height * away))
                .min(128.0);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a ring of under 130 texels"
            )]
            let ring = ring.ceil() as i64 + 2;
            let own = [i64::from(2 * x + 1), i64::from(2 * y + 1)];
            let point = along(eye.at, way, away);
            if all_within(&map, own, ring, |shows| {
                shows.is_none_or(|box_number| grounds.contains(&box_number))
            }) && clear_way(room, eye, (point, mirrored), grounds)
            {
                reaching.push(at);
            }
        }
    }
    (reaching, held)
}

/// RC1, scenes 1 and 6: in a room whose glass wall 6 metres ahead shows
/// the sky in the picture's top row while its ceiling lies just above the
/// picture, pitched 10 degrees down, and down a corridor to a doorway onto
/// the sky, every texel of the floor under the ceiling whose reflected way
/// leaves through the top or meets a surface holds at most twice the
/// room's light, the doorway's light none of it, as the eye never saw what
/// lies above the picture; under the glass wall every texel whose way
/// heads for the sky inside the picture, the ground outside, keeps the sky
/// the misses left within a twentieth, and with the sky not kept takes the
/// room's light. Past the doorway the ground lies too far for the picture
/// to give it a slope, so only its hold is judged.
#[test]
fn reflections_keep_no_sky_under_a_ceiling_never_seen() {
    let Some((host, _turn)) = card() else {
        return;
    };
    for (room, eye, grounds, least) in [
        (
            glass_room(6.0),
            Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 10.0),
            [0, 5],
            20,
        ),
        (
            corridor(),
            Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0),
            [0, 8],
            0,
        ),
    ] {
        let (reaching, _) = by_reflected_way(&room, eye, &grounds);
        let (_, leaving) = by_reflected_way(&room, eye, &grounds[..1]);
        assert!(
            reaching.len() >= least && leaving.len() >= 100,
            "{} reaching, {} held",
            reaching.len(),
            leaving.len()
        );
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&room, eye), 1.0, 0.5);
        let light = seen.reflected(host, &passes, &asking(Gloss::UNSET), 20);
        for &at in &leaving {
            let bright = luminance(light[at]);
            assert!(
                bright <= 2.0 * ROOM,
                "texel {at} whose way is held or leaves the top: {bright}"
            );
        }
        for &at in &reaching {
            let bright = luminance(light[at]);
            assert!(
                (bright - MISSED).abs() <= 0.05 * MISSED,
                "texel {at} reaching the sky: {bright}"
            );
        }
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&room, eye), 1.0, 0.5);
        let unkept = Gloss {
            sky_kept: false,
            ..Gloss::UNSET
        };
        let light = seen.reflected(host, &passes, &asking(unkept), 20);
        for &at in &reaching {
            let bright = luminance(light[at]);
            assert!(
                bright <= 2.0 * ROOM,
                "texel {at} with no sky kept: {bright}"
            );
        }
    }
}

/// RC1, scene 5: down a street between walls 6 metres to each side and 30
/// high, from the eye pitched level, the road texels whose reflected way
/// heads for the sky between the walls keep the sky the misses left within
/// a twentieth.
#[test]
fn a_wet_street_keeps_the_sky_between_its_walls() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let street = Room {
        blocks: vec![
            block([-6.0, -0.1, -50.0], [6.0, 0.0, 600.0], ROOM),
            block([-6.1, 0.0, -50.0], [-6.0, 30.0, 600.0], ROOM),
            block([6.0, 0.0, -50.0], [6.1, 30.0, 600.0], ROOM),
        ],
        sky: 2.0,
        panes: Vec::new(),
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let (reaching, held) = by_reflected_way(&street, eye, &[0]);
    assert!(
        reaching.len() >= 20,
        "{} road texels reach the sky",
        reaching.len()
    );
    let passes = Passes::new(host).unwrap();
    let seen = Seen::new(host, (&street, eye), 1.0, 0.5);
    let light = seen.reflected(host, &passes, &asking(Gloss::UNSET), 20);
    for &at in &reaching {
        let bright = luminance(light[at]);
        assert!(
            (bright - MISSED).abs() <= 0.05 * MISSED,
            "texel {at}: {bright}"
        );
    }
    for &at in &held {
        let bright = luminance(light[at]);
        assert!(
            bright <= 2.0 * ROOM,
            "texel {at} whose way meets a wall: {bright}"
        );
    }
}

/// Scene 5's wet ground: under the open sky, with the surfaces lit 0.5,
/// the ground's reflections keep the sky the misses left; before a wall 8
/// metres ahead, which holds their ways, they take the room's light within
/// a fifth, and so does the open ground with the sky not kept; with the
/// surfaces dark the wall's case reads next to nothing.
#[test]
fn wet_ground_keeps_the_sky_under_the_open_sky() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let ground = block([-400.0, -0.1, -50.0], [400.0, 0.0, 800.0], 1.0);
    let open = Room {
        blocks: vec![ground],
        sky: 1.0,
        panes: Vec::new(),
    };
    let walled = Room {
        blocks: vec![ground, block([-400.0, 0.0, 8.0], [400.0, 40.0, 8.1], 1.0)],
        sky: 1.0,
        panes: Vec::new(),
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let points = floor_points(&[5.0, 5.5, 6.0], &[-1.0, 0.0, 1.0]);
    let measured = |room: &Room, gloss: Gloss, lit: f32| {
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (room, eye), lit, 0.5);
        mean_at(
            &seen.reflected(host, &passes, &asking(gloss), 20),
            eye,
            &points,
        )
    };
    let kept = measured(&open, Gloss::UNSET, 0.5);
    assert!(
        (kept - MISSED).abs() <= 0.05 * MISSED,
        "open ground: {kept}"
    );
    let held = measured(&walled, Gloss::UNSET, 0.5);
    assert!((held - 0.5).abs() <= 0.1, "before the wall: {held}");
    let unkept = Gloss {
        sky_kept: false,
        ..Gloss::UNSET
    };
    let plain = measured(&open, unkept, 0.5);
    assert!(
        (plain - 0.5).abs() <= 0.1,
        "open ground with no sky kept: {plain}"
    );
    let dark = measured(&walled, Gloss::UNSET, 0.0);
    assert!(dark <= 0.01, "dark before the wall: {dark}");
}

/// Wet ground beside an overpass: a deck 7 metres up over everything more
/// than 1.5 metres to the left, the ground and the deck lit 0.5 under the
/// sky. The eye looks up 30 degrees for 30 frames, the sky ahead and the
/// deck's underside to the left in view, then down 12 degrees, so the
/// reflected ways of the ground 5 to 7 metres ahead head above the
/// picture's top, which shows the sky right of the deck. The open ground
/// to the right keeps the sky the misses left within a twentieth; the
/// ground under the deck, whose ways meet it, keeps under a tenth of it;
/// with the sky above off the open ground keeps under a tenth too, as
/// before.
#[test]
fn wet_ground_beside_an_overpass_keeps_the_sky_above_the_picture() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let overpass = Room {
        blocks: vec![
            block([-400.0, -0.1, -50.0], [400.0, 0.0, 800.0], 1.0),
            block([-400.0, 7.0, -50.0], [-1.5, 8.0, 800.0], 1.0),
        ],
        sky: 1.0,
        panes: Vec::new(),
    };
    let up = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, -30.0);
    let down = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 12.0);
    let open = floor_points(&[5.0, 6.0, 7.0], &[1.0, 1.5, 2.0]);
    let covered = floor_points(&[6.0, 7.0], &[-3.0, -2.5]);
    let measured = |gloss: Gloss| {
        let passes = Passes::new(host).unwrap();
        let settings = asking(gloss);
        let looking_up = Seen::new(host, (&overpass, up), 0.5, 0.5);
        looking_up.reflected(host, &passes, &settings, 30);
        let looking_down = Seen::new(host, (&overpass, down), 0.5, 0.5);
        let light = looking_down.reflected(host, &passes, &settings, 2);
        (
            mean_at(&light, down, &open),
            mean_at(&light, down, &covered),
        )
    };
    let (kept, under) = measured(Gloss::UNSET);
    assert!(
        (kept - MISSED).abs() <= 0.05 * MISSED,
        "open ground: {kept}"
    );
    assert!(under <= 0.1 * MISSED, "under the deck: {under}");
    let (unkept, _) = measured(Gloss {
        sky_above: false,
        ..Gloss::UNSET
    });
    assert!(
        unkept <= 0.1 * MISSED,
        "open ground with no sky above: {unkept}"
    );
}

/// A buffer on `host` for a depth of the picture's size kept from the
/// pre-pass.
fn kept_buffer(host: &Host) -> crate::memory::factory::Buffer {
    crate::memory::factory::make(
        host,
        crate::memory::factory::Kind::Unordered,
        kept_bytes(PICTURE),
    )
    .unwrap()
}

/// The card address the reflections' passes read the picture's depth
/// from, as [`reflections_depth`] chooses between the depth kept from the
/// pre-pass at card address `kept` and the view at the place they read a
/// depth, a 32-bit depth of the picture's size where `picture`, as while
/// the game traces reflections on water, else a texture of one texel, the
/// kept depth asked for `first` or after that view: the kept depth's, or
/// none for the view, which the room's own view of the depth stands for.
fn read_from(kept: u64, (picture, first): (bool, bool)) -> Option<u64> {
    let flat = |[width, height]: [u32; 2], format| Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D.0,
        width: u64::from(width),
        height,
        layers: 1,
        format,
    };
    let given = Hit {
        place: REFLECTED_DEPTH,
        shape: flat(
            if picture { PICTURE } else { [1, 1] },
            u32::try_from(DXGI_FORMAT_R32_TYPELESS.0).unwrap(),
        ),
    };
    let kept = Depth::Kept {
        address: kept,
        shape: kept_shape(PICTURE),
    };
    let image = flat(HALF, PACKED_FORMAT);
    match reflections_depth(&image, (Some(given), []), (Some(kept), first), || None) {
        Some(Depth::Kept { address, .. }) => Some(address),
        _ => None,
    }
}

/// The places in the half-size image of the texels that show the box
/// numbered `number` of `room` from `eye`.
fn texels_of(room: &Room, eye: Eye, number: usize) -> Vec<usize> {
    (0..HALF[1])
        .flat_map(|y| (0..HALF[0]).map(move |x| [x, y]))
        .filter(|&texel| {
            room.nearest(eye.at, eye.ray(texel, HALF))
                .is_some_and(|(_, _, shown)| shown == number)
        })
        .map(|[x, y]| (y * HALF[0] + x) as usize)
        .collect()
}

/// The frost on a lit room's floor: in the hall, the eye pitched 25
/// degrees down, the reflections' passes given a view of the picture's
/// depth that holds nothing leave the sky the misses left on every floor
/// texel they cover, a white coat over the floor; where the miss program's
/// own place holds a texel, the depth the pre-pass read, kept by the pass
/// after it, is read in place of that view whichever comes first, and
/// every floor texel takes the room's light, under twice its level and
/// within a hundredth of what the depth's own view gives.
#[test]
fn a_lit_floor_keeps_no_sky_with_the_kept_depth() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = hall(&[]);
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 25.0);
    let settings = asking(Gloss::UNSET);
    let floor = texels_of(&room, eye, 0);
    assert!(floor.len() >= 1000, "{} floor texels", floor.len());
    let drawn = Seen::new(host, (&room, eye), 1.0, 0.5);
    let plain = drawn.reflected(host, &Passes::new(host).unwrap(), &settings, 20);
    let blank = Seen::blank(host, (&room, eye), 1.0, 0.5);
    let empty = blank.reflected(host, &Passes::new(host).unwrap(), &settings, 20);
    let buffer = kept_buffer(host);
    let read = read_from(buffer.gpu, (false, true));
    assert_eq!(read, Some(buffer.gpu));
    assert_eq!(read_from(buffer.gpu, (false, false)), read);
    let passes = Passes::new(host).unwrap();
    let kept = blank.reflected_kept((host, &drawn), (&passes, &settings), 20, (buffer.gpu, read));
    for &at in &floor {
        let [bare, given, held] = [&empty, &plain, &kept].map(|light| luminance(light[at]));
        assert!(bare >= 0.9 * MISSED, "texel {at} over nothing: {bare}");
        assert!(held <= 2.0 * ROOM, "texel {at} with the kept depth: {held}");
        assert!(
            (held - given).abs() <= 0.01 * given.max(ROOM),
            "texel {at}: kept {held}, the view {given}"
        );
    }
}

/// Wet ground under the open sky and beside an overpass keeps the same
/// sky from the depth kept from the pre-pass as from the depth's own view,
/// and so where the view at the place the passes read a depth shows no
/// surface, as the kept depth is read first: the open ground's
/// reflections, which keep the sky the misses left, and those under the
/// deck, which keep none, lie within a hundredth of the view's at every
/// ground texel.
#[test]
fn wet_ground_keeps_its_sky_with_the_kept_depth() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let overpass = Room {
        blocks: vec![
            block([-400.0, -0.1, -50.0], [400.0, 0.0, 800.0], 1.0),
            block([-400.0, 7.0, -50.0], [-1.5, 8.0, 800.0], 1.0),
        ],
        sky: 1.0,
        panes: Vec::new(),
    };
    let up = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, -30.0);
    let down = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 12.0);
    let settings = asking(Gloss::UNSET);
    let ground = texels_of(&overpass, down, 0);
    let viewed = {
        let passes = Passes::new(host).unwrap();
        Seen::new(host, (&overpass, up), 0.5, 0.5).reflected(host, &passes, &settings, 30);
        Seen::new(host, (&overpass, down), 0.5, 0.5).reflected(host, &passes, &settings, 2)
    };
    let held = |blank: bool| {
        let passes = Passes::new(host).unwrap();
        let buffer = kept_buffer(host);
        let read = read_from(buffer.gpu, (true, true));
        let seen = |eye: Eye| {
            let drawn = Seen::new(host, (&overpass, eye), 0.5, 0.5);
            let given = if blank {
                Seen::blank(host, (&overpass, eye), 0.5, 0.5)
            } else {
                Seen::new(host, (&overpass, eye), 0.5, 0.5)
            };
            (drawn, given)
        };
        let (drawn, given) = seen(up);
        given.reflected_kept((host, &drawn), (&passes, &settings), 30, (buffer.gpu, read));
        let (drawn, given) = seen(down);
        given.reflected_kept((host, &drawn), (&passes, &settings), 2, (buffer.gpu, read))
    };
    let kept_sky = ground
        .iter()
        .filter(|&&at| luminance(viewed[at]) >= 0.5 * MISSED)
        .count();
    assert!(kept_sky >= 50, "{kept_sky} ground texels keep the sky");
    for blank in [false, true] {
        let held = held(blank);
        for &at in &ground {
            let [given, kept] = [&viewed, &held].map(|light| luminance(light[at]));
            assert!(
                (kept - given).abs() <= 0.01 * given.max(ROOM),
                "texel {at}, the view at the depth's place blank {blank}: kept {kept}, the view {given}"
            );
        }
    }
}

/// The front room of the house the story starts in: 8 metres wide, 2.6
/// high and 9 deep, the eye 3 metres from its back wall, its floor, walls
/// and ceiling sending out the room's light; in its far wall a window 2
/// metres wide from 0.9 to 2.2 metres up and a glass door 1.6 metres wide
/// to 2.1 metres up open onto nothing but the bright sky; a dining table
/// between them, its glass top 0.75 metres up over 3 to 4.5 metres ahead,
/// 1.6 metres wide. The floor is its first box.
fn front_room() -> Room {
    Room {
        blocks: vec![
            block([-4.0, -0.1, -3.0], [4.0, 0.0, 6.0], ROOM),
            block([-4.0, 2.6, -3.0], [4.0, 2.7, 6.0], ROOM),
            block([-4.0, 0.0, -3.1], [4.0, 2.6, -3.0], ROOM),
            block([-4.1, 0.0, -3.0], [-4.0, 2.6, 6.0], ROOM),
            block([4.0, 0.0, -3.0], [4.1, 2.6, 6.0], ROOM),
            block([-4.0, 0.0, 6.0], [-3.0, 2.6, 6.1], ROOM),
            block([-3.0, 0.0, 6.0], [-1.0, 0.9, 6.1], ROOM),
            block([-3.0, 2.2, 6.0], [-1.0, 2.6, 6.1], ROOM),
            block([-1.0, 0.0, 6.0], [1.0, 2.6, 6.1], ROOM),
            block([1.0, 2.1, 6.0], [2.6, 2.6, 6.1], ROOM),
            block([2.6, 0.0, 6.0], [4.0, 2.6, 6.1], ROOM),
        ],
        sky: 2.0,
        panes: vec![Pane {
            height: 0.75,
            low: [-0.8, 3.0],
            high: [0.8, 4.5],
        }],
    }
}

/// The places in the half-size image of `texels`, each showing a surface
/// of `room` from `eye` that faces up, a pane of glass where `on_glass`,
/// else a box, split by where its mirrored way leads: those whose way
/// meets a box, and those whose way reaches the sky.
fn by_way_out(room: &Room, eye: Eye, texels: &[usize], on_glass: bool) -> (Vec<usize>, Vec<usize>) {
    texels.iter().partition(|&&at| {
        let place = u32::try_from(at).unwrap();
        let way = eye.ray([place % HALF[0], place / HALF[0]], HALF);
        let away = if on_glass {
            room.glass(eye.at, way, f32::INFINITY).unwrap()
        } else {
            room.hit(eye.at, way).unwrap().0
        };
        let start = along(along(eye.at, way, away), [0.0, 1.0, 0.0], 0.01);
        room.hit(start, [way[0], -way[1], way[2]]).is_some()
    })
}

/// The steps in luminance between two of `texels` of `light`, an image of
/// half the picture's size, side by side or one over the other, each over
/// the brighter of the two or a hundredth of the room's light.
fn steps_between(light: &[[f32; 3]], texels: &[usize]) -> Vec<f32> {
    let width = HALF[0] as usize;
    let mut inside = vec![false; light.len()];
    for &at in texels {
        inside[at] = true;
    }
    let step = |at: usize, next: usize| {
        let [first, second] = [luminance(light[at]), luminance(light[next])];
        (first - second).abs() / first.max(second).max(0.01 * ROOM)
    };
    let mut steps = Vec::new();
    for &at in texels {
        if at % width + 1 < width && inside[at + 1] {
            steps.push(step(at, at + 1));
        }
        if at + width < light.len() && inside[at + width] {
            steps.push(step(at, at + width));
        }
    }
    steps
}

/// The largest of the steps between `texels` of `light`, 0 where none
/// lie side by side.
fn steepest_step(light: &[[f32; 3]], texels: &[usize]) -> f32 {
    steps_between(light, texels).into_iter().fold(0.0, f32::max)
}

/// A number from 0 to 1 for `index`, unlike its neighbours'.
fn scattered(index: usize) -> f32 {
    let mixed = u32::try_from(index)
        .unwrap()
        .wrapping_mul(0x9E37_79B9)
        .rotate_left(13)
        .wrapping_mul(0x85EB_CA6B);
    whole(mixed >> 16) / 65536.0
}

/// The glass's depth of `room` from `eye` as [`glass_depth`] gives it,
/// each depth on glass moved by up to `share` of itself either way, unlike
/// its neighbours, so the normals the passes find on the glass scatter from
/// texel to texel.
fn rough_glass_depth(room: &Room, eye: Eye, share: f32) -> Vec<f32> {
    glass_depth(room, eye)
        .into_iter()
        .enumerate()
        .map(|(at, away)| {
            if away > 0.0 {
                away * (1.0 + share * (2.0 * scattered(at) - 1.0))
            } else {
                away
            }
        })
        .collect()
}

/// The house's floor under bright windows: in the front room, the eye
/// looking level at the window and the glass door for 30 frames, then
/// pitched 35 degrees down to the floor, the place the passes read a depth
/// at holding a view of the picture's size that shows no surface, as the
/// game gives its miss program in the house while it traces reflections on
/// water. With the depth kept from the pre-pass asked for after that view,
/// as before, every floor texel keeps the sky the misses left, a white
/// frost, and the room's level is never set; asked for first, as
/// [`reflections_depth`] chooses it, every floor texel takes the room's
/// light under twice its level, whether its mirrored way meets the ceiling
/// or a wall or leaves through the window or the door, no two side by side
/// or one over the other differ by more than a tenth, so no grain is left
/// for the game's denoiser, and the room's level settles within a tenth of
/// the room's light.
#[test]
fn a_floor_under_bright_windows_keeps_no_sky_or_grain() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = front_room();
    let level = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let down = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 35.0);
    let settings = asking(Gloss::UNSET);
    let floor = texels_of(&room, down, 0);
    let (held, open) = by_way_out(&room, down, &floor, false);
    assert!(
        held.len() >= 5000 && open.len() >= 1000,
        "{} floor texels whose way meets a box, {} the sky",
        held.len(),
        open.len()
    );
    let seen = |first: bool| {
        let passes = Passes::new(host).unwrap();
        let buffer = kept_buffer(host);
        let read = read_from(buffer.gpu, (true, first));
        let mut light = Vec::new();
        for (eye, frames) in [(level, 30), (down, 2)] {
            let drawn = Seen::new(host, (&room, eye), 1.0, 0.5);
            let given = Seen::blank(host, (&room, eye), 1.0, 0.5);
            light = given.reflected_kept(
                (host, &drawn),
                (&passes, &settings),
                frames,
                (buffer.gpu, read),
            );
        }
        (light, room_level(host, &passes))
    };
    let (frosted, unset) = seen(false);
    let (cleared, set) = seen(true);
    for &at in &floor {
        let bare = luminance(frosted[at]);
        assert!(
            bare >= 0.9 * MISSED,
            "texel {at} with the view first: {bare}"
        );
    }
    assert!(
        luminance([unset[0], unset[1], unset[2]]) < 0.5,
        "the level set over the view: {unset:?}"
    );
    for &at in &floor {
        let kept = luminance(cleared[at]);
        assert!(
            kept <= 2.0 * ROOM,
            "texel {at} with the kept depth first: {kept}"
        );
    }
    let steepest = steepest_step(&cleared, &floor);
    assert!(steepest <= 0.1, "a step of {steepest} between floor texels");
    let settled = set[3].exp();
    assert!(
        (luminance([set[0], set[1], set[2]]) - 1.0).abs() < 0.01
            && (settled - ROOM).abs() <= 0.1 * ROOM,
        "the room's level with the kept depth first: {set:?}"
    );
}

/// The house's glass table under bright windows: in the front room, the
/// eye 6 degrees down for 30 frames, the glass's own depth roughened by
/// three thousandths of itself either way, so the normals the passes find
/// on it scatter from texel to texel, and the place the passes read a
/// depth at holding a view of the picture's size that shows no surface.
/// With the depth kept from the pre-pass asked for after that view, as
/// before, a glass texel whose mirrored way heads for a place inside the
/// picture keeps the sky the misses left and one whose way heads above it
/// takes the room's light, so where the two meet, neighbours flip between
/// them, a mosaic of blocks once the game's upscale spreads each texel;
/// asked for first, as [`reflections_depth`] chooses it, every glass texel
/// takes the room's light under twice its level and no two side by side or
/// one over the other differ by more than a tenth.
#[test]
fn glass_under_bright_windows_keeps_no_sky_or_blocks() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = front_room();
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 6.0);
    let settings = asking(Gloss::UNSET);
    let origin = rough_glass_depth(&room, eye, 0.003);
    let glass: Vec<usize> = (0..origin.len()).filter(|&at| origin[at] > 0.0).collect();
    assert!(glass.len() >= 1000, "{} glass texels", glass.len());
    let glazed = |first: bool| {
        let passes = Passes::new(host).unwrap();
        let buffer = kept_buffer(host);
        let read = read_from(buffer.gpu, (true, first));
        let drawn = Seen::new(host, (&room, eye), 1.0, 0.5);
        let given = Seen::blank_over(host, (&room, eye), 1.0, 0.5, &origin);
        given.glazed_kept((host, &drawn), (&passes, &settings), 30, (buffer.gpu, read))
    };
    let mosaic = glazed(false);
    let smooth = glazed(true);
    let skied = glass
        .iter()
        .filter(|&&at| luminance(mosaic[at]) >= 0.9 * MISSED)
        .count();
    let flips = steps_between(&mosaic, &glass)
        .into_iter()
        .filter(|&step| step > 0.5)
        .count();
    assert!(
        skied >= 100 && skied + 100 <= glass.len() && flips >= 100,
        "{skied} of {} glass texels keep the sky over the view first, {flips} neighbours flip",
        glass.len()
    );
    for &at in &glass {
        let bright = luminance(smooth[at]);
        assert!(
            bright <= 2.0 * ROOM,
            "glass texel {at} with the kept depth first: {bright}"
        );
    }
    let steepest = steepest_step(&smooth, &glass);
    assert!(steepest <= 0.1, "a step of {steepest} between glass texels");
}

/// The house's floor with its window and glass door along the picture's
/// top row: in the front room the eye looks 10 and then 35 degrees up for
/// 15 frames each, so the memory is sure of the ceiling and the walls over
/// the floor's reflected ways, then 15, 20 or 25 degrees down for 2 frames,
/// the window and the door showing the sky in the picture's top row and
/// every floor texel's reflected way heading above the picture, so each is
/// asked whether it keeps the sky above. Every floor texel whose way meets
/// the ceiling or a wall takes the room's light under twice its level, as
/// the memory saw no sky that way.
#[test]
fn a_floor_keeps_no_sky_under_a_window_atop_the_picture() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = front_room();
    let settings = asking(Gloss::UNSET);
    for pitch in [15.0, 20.0, 25.0] {
        let down = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, pitch);
        let top_sky = (0..PICTURE[0])
            .filter(|&x| room.hit(down.at, down.ray([x, 0], PICTURE)).is_none())
            .count();
        let floor = texels_of(&room, down, 0);
        let above = floor
            .iter()
            .filter(|&&at| {
                let place = u32::try_from(at).unwrap();
                let way = down.ray([place % HALF[0], place / HALF[0]], HALF);
                down.vanishing([way[0], -way[1], way[2]])
                    .is_none_or(|[_, up]| up > 1.0)
            })
            .count();
        let (held, _) = by_way_out(&room, down, &floor, false);
        assert!(
            top_sky >= 100 && above == floor.len() && held.len() >= 5000,
            "pitched {pitch}: {top_sky} top row texels show the sky, {above} of {} floor ways head above, {} held",
            floor.len(),
            held.len()
        );
        let passes = Passes::new(host).unwrap();
        let mut light = Vec::new();
        for (eye, frames) in [
            (Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, -10.0), 15),
            (Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, -35.0), 15),
            (down, 2),
        ] {
            light =
                Seen::new(host, (&room, eye), 1.0, 0.5).reflected(host, &passes, &settings, frames);
        }
        for &at in &held {
            let bright = luminance(light[at]);
            assert!(
                bright <= 2.0 * ROOM,
                "pitched {pitch}, texel {at} whose way meets a box: {bright}"
            );
        }
    }
}

/// The coffee table: in the hall a couch 2.4 metres wide, 0.8 high and 0.9
/// deep, in shade, stands 4 metres ahead, and before it a pane of glass
/// 0.45 metres up over 2.6 to 3.8 metres ahead, 1.2 metres wide.
fn coffee_table() -> Room {
    let mut room = hall(&[block([-1.2, 0.0, 4.0], [1.2, 0.8, 4.9], 0.02)]);
    room.panes.push(Pane {
        height: 0.45,
        low: [-0.6, 2.6],
        high: [0.6, 3.8],
    });
    room
}

/// RC5, scene 2: the glass table's reflections from its own depth: the
/// glass near the couch, whose ways meet it, keeps at most 0.7 of the glass
/// nearer the eye, no glass passes twice the room's light, a glass point
/// seen looking ahead and 20 degrees to the left holds within a quarter,
/// and without the glass's depth every glass texel takes the room's light
/// at its level within a tenth.
#[test]
fn glass_takes_its_own_shading_from_its_own_depth() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = coffee_table();
    let ahead = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 20.0);
    let passes = Passes::new(host).unwrap();
    let settings = asking(Gloss::UNSET);
    let seen = Seen::new(host, (&room, ahead), 1.0, 0.5);
    let glass = seen.glazed(host, (&passes, &settings), 20, true);
    let near = mean_at(
        &glass,
        ahead,
        &[[-0.2, 0.45, 3.65], [0.0, 0.45, 3.65], [0.2, 0.45, 3.65]],
    );
    let far = mean_at(
        &glass,
        ahead,
        &[[-0.2, 0.45, 2.75], [0.0, 0.45, 2.75], [0.2, 0.45, 2.75]],
    );
    assert!(
        near <= 0.7 * far,
        "by the couch {near}, nearer the eye {far}"
    );
    let origin = glass_depth(&room, ahead);
    for (at, light) in glass.iter().enumerate() {
        if origin[at] > 0.0 {
            assert!(
                luminance(*light) <= 2.0 * ROOM,
                "glass texel {at}: {light:?}"
            );
        }
    }
    let point = [0.0, 0.45, 3.0];
    let left = Eye::new([0.0, EYE_HEIGHT, 0.0], 20.0, 20.0);
    let turned = Seen::new(host, (&room, left), 1.0, 0.5);
    let after = turned.glazed(host, (&passes, &settings), 60, true);
    let first = around_point(&glass, (ahead, HALF), point);
    let second = around_point(&after, (left, HALF), point);
    let ratio = first.max(second) / first.min(second).max(1e-9);
    assert!(
        ratio <= 1.25,
        "turning moved the glass {ratio}: {first} then {second}"
    );
    let flat = seen.glazed(host, (&passes, &settings), 1, false);
    let [red, green, blue, logged] = room_level(host, &passes);
    let level = luminance([red, green, blue]) * logged.exp();
    for (at, light) in flat.iter().enumerate() {
        if origin[at] > 0.0 {
            let bright = luminance(*light);
            assert!(
                (bright - level).abs() <= 0.1 * level,
                "flat glass texel {at}: {bright}, level {level}"
            );
        }
    }
}

/// F9, scene 7: a figure 0.5 metres wide stands 2.5 metres before a mirror
/// wall 6 metres ahead; the wall's reflections beside the figure, whose
/// ways toward the eye pass behind it, keep at least 0.85 of their light
/// with no figure there, leaving no dark ghost of it.
#[test]
fn a_mirror_keeps_no_ghost_of_a_figure_before_it() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let figure = block([-0.25, 0.0, 2.5], [0.25, 1.8, 2.9], ROOM);
    let walled = |more: &[Block]| {
        let mut room = hall(more);
        room.blocks
            .push(block([-10.0, 0.0, 6.0], [10.0, 4.0, 6.1], ROOM));
        room
    };
    let eye = Eye::new([0.0, 1.7, 0.0], 0.0, 0.0);
    let points: Vec<[f32; 3]> = [-1.4, -1.1, 1.1, 1.4]
        .iter()
        .flat_map(|&x| [1.0, 1.4, 2.0].map(|y| [x, y, 6.0]))
        .collect();
    let light = |room: &Room| {
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (room, eye), 1.0, 0.5);
        mean_at(
            &seen.reflected(host, &passes, &asking(Gloss::UNSET), 20),
            eye,
            &points,
        )
    };
    let kept = light(&walled(&[figure])) / light(&walled(&[])).max(1e-9);
    assert!(kept >= 0.85, "beside the figure: {kept}");
}

/// The surfaces' light for the room's level's tests: a wall 10 metres ahead
/// filling the picture, its upper `rows` tile rows of 36 sending out
/// `upper` and the rest `lower`.
fn wall_lit(rows: u32, upper: f32, lower: f32) -> (Vec<f32>, Vec<f32>) {
    let depth = vec![GAME_LENS.near / 10.0; (PICTURE[0] * PICTURE[1]) as usize];
    let light = (0..HALF[1])
        .flat_map(|y| (0..HALF[0]).map(move |_| if y < rows * 5 { upper } else { lower }))
        .collect();
    (depth, light)
}

/// The room's level, as a luminance, after `frames` frames of the wall lit
/// `rows`, `upper` and `lower`, on `passes`.
fn level_after(
    host: &Host,
    passes: &Passes,
    (rows, upper, lower): (u32, f32, f32),
    frames: u32,
) -> f32 {
    let (depth, light) = wall_lit(rows, upper, lower);
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let origin = vec![-1.0_f32; (HALF[0] * HALF[1]) as usize];
    let seen = Seen::made(host, (&depth, &light), (&eye.rows(), &origin), 0.5);
    seen.settle(host, passes, &asking(Gloss::UNSET), frames);
    let [red, green, blue, logged] = room_level(host, passes);
    assert!(
        (luminance([red, green, blue]) - 1.0).abs() < 0.01,
        "the hue's luminance"
    );
    logged.exp()
}

/// RC2, scene 4: with three tenths of the surfaces 20 and 50 times darker
/// than the room's 0.1, the room's level settles near three quarters of
/// the room's light, so the room's own surfaces, under twice the level,
/// are kept whole.
#[test]
fn dark_furniture_leaves_the_room_its_level() {
    let Some((host, _turn)) = card() else {
        return;
    };
    for darker in [20.0, 50.0] {
        let passes = Passes::new(host).unwrap();
        let level = level_after(host, &passes, (11, 0.1 / darker, 0.1), 240);
        assert!(
            (0.065..=0.085).contains(&level),
            "{darker} times darker: {level}"
        );
    }
}

/// RC2: the room's level settled over a wall of 0.1 stays under twice it
/// through 60 frames before a window over 21 of the 36 tile rows, as bright
/// as the sampling counts at most.
#[test]
fn a_window_wall_moves_the_level_slowly() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let passes = Passes::new(host).unwrap();
    let settled = level_after(host, &passes, (0, 0.1, 0.1), 30);
    assert!((settled - 0.1).abs() <= 0.002, "settled {settled}");
    let level = level_after(host, &passes, (21, 32.0, 0.1), 60);
    assert!(level < 0.2, "before the window: {level}");
}

/// RC2: after a cut to a room a hundred times brighter or darker, the
/// room's level comes within twice the new light in 7 frames.
#[test]
fn the_level_follows_a_cut() {
    let Some((host, _turn)) = card() else {
        return;
    };
    for after in [10.0_f32, 0.001] {
        let passes = Passes::new(host).unwrap();
        level_after(host, &passes, (0, 0.1, 0.1), 30);
        let level = level_after(host, &passes, (0, after, after), 7);
        let ratio = level.max(after) / level.min(after);
        assert!(ratio <= 2.0, "cut to {after}: {level}");
    }
}

/// F11: in the glass room the eye looks around level, 45 degrees left,
/// ahead and 45 degrees right, and the ceiling and walls just under the
/// picture's top are kept in the memory; pitched 10 degrees down, the
/// ceiling above the picture, with a dark estimate the floor's diffuse
/// light is held down as under any roof, with the memory asked or not, the
/// game's light held everywhere (`RAVANA_AMBIENT_OPEN=0`): no share of the
/// sky floors it, so the sky the top row shows keeps none of the game's
/// light on it. Held only under a ceiling, covered places off as they are
/// unless asked, the floor is held as well with the memory, which saw the
/// ceiling over it; without the memory nothing tells a ceiling over it, and
/// what it keeps is told.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the floor's light without the memory is told"
)]
fn the_memory_keeps_the_sky_above_the_picture_honest() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let room = glass_room(6.0);
    let level = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let down = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 10.0);
    let points = floor_points(&[3.5, 4.0, 4.5], &[-1.0, 0.0, 1.0]);
    let floor = |seen_asked: bool, open: bool| {
        let passes = Passes::new(host).unwrap();
        let settings = Settings {
            sky_seen: seen_asked,
            open,
            cover: !open,
            ..asking(Gloss::UNSET)
        };
        for yaw in [45.0, 0.0, -45.0] {
            let around = Eye {
                yaw: f32::to_radians(yaw),
                ..level
            };
            Seen::new(host, (&room, around), 0.0, 0.5).settle(host, &passes, &settings, 12);
        }
        let second = Seen::new(host, (&room, down), 0.0, 0.5);
        let light = second.lifted(host, &passes, &settings, 10);
        let total: f32 = points
            .iter()
            .map(|&point| {
                let [x, y] = down.seen(point, PICTURE).unwrap();
                luminance(light[(y * PICTURE[0] + x) as usize])
            })
            .sum();
        total / whole(u32::try_from(points.len()).unwrap())
    };
    let remembered = floor(true, false);
    assert!(remembered <= 0.1, "with the memory: {remembered}");
    let top_row = floor(false, false);
    assert!(top_row <= 0.1, "without the memory: {top_row}");
    let remembered_open = floor(true, true);
    assert!(
        remembered_open <= 0.1,
        "with the memory, held only under a ceiling: {remembered_open}"
    );
    let unknown = floor(false, true);
    println!("without the memory, held only under a ceiling: {unknown}");
}

/// The rooms the sky's tests judge give enough texels each way: the glass
/// room's ground and the street's road heading for the sky inside the
/// picture, and the glass room's and the corridor's floors held.
#[test]
fn the_rooms_give_ways_to_judge() {
    let level = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let down = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 10.0);
    let street = Room {
        blocks: vec![
            block([-6.0, -0.1, -50.0], [6.0, 0.0, 600.0], ROOM),
            block([-6.1, 0.0, -50.0], [-6.0, 30.0, 600.0], ROOM),
            block([6.0, 0.0, -50.0], [6.1, 30.0, 600.0], ROOM),
        ],
        sky: 2.0,
        panes: Vec::new(),
    };
    let (glass_reaching, glass_held) = by_reflected_way(&glass_room(6.0), down, &[0, 5]);
    let (_, corridor_held) = by_reflected_way(&corridor(), level, &[0, 8]);
    let (street_reaching, _) = by_reflected_way(&street, level, &[0]);
    let counts = [
        glass_reaching.len(),
        glass_held.len(),
        corridor_held.len(),
        street_reaching.len(),
    ];
    assert!(
        counts[0] >= 20 && counts[1] >= 100 && counts[2] >= 100 && counts[3] >= 20,
        "glass reaching and held, corridor held, street reaching: {counts:?}"
    );
}

/// A parking lot in shade: ground sending out 0.05 under a sky of 2, a
/// pillar 3.5 metres wide whose face stands 6 metres ahead and 0.5 to the
/// right, a figure 0.5 metres wide, 1.8 high and 0.35 deep leaning on that
/// face and sending out `figure`, and a bike 2 metres long, 1 high and
/// 0.4 deep 9 metres ahead on the left sending out `bike`.
fn shaded_lot(bike: f32, figure: f32) -> Room {
    Room {
        blocks: vec![
            block([-40.0, -0.1, -10.0], [40.0, 0.0, 80.0], 0.05),
            block([0.5, 0.0, 6.0], [4.0, 7.5, 8.0], 0.05),
            block([1.0, 0.0, 5.62], [1.5, 1.8, 5.97], figure),
            block([-3.0, 0.0, 9.0], [-1.0, 1.0, 9.4], bike),
        ],
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// The halo, scene 1: in the shaded lot, seen 5 degrees down, the ground
/// 0.3 to 0.4 metres before the bike, whose reflected ways meet its face
/// within a metre and a half. With the holders' light it keeps at least
/// 0.75 of open ground nearer the eye before a bike a little darker than
/// the ground, no more than open ground before a bright one, and at most
/// 0.4 before a dark one; with it off, at most 0.4 before the bike a
/// little darker than the ground, the dark blob around it. The sky above
/// the picture is left out: the open ground's ways head just above its
/// top, where the eye saw the sky, and the halo is judged against the
/// stand-in they keep without it.
#[test]
fn reflections_before_an_object_take_its_light() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 5.0);
    let before = [[-2.3, 0.0, 8.6], [-2.0, 0.0, 8.7], [-1.7, 0.0, 8.6]];
    let open = [[-2.3, 0.0, 6.0], [-2.0, 0.0, 6.2], [-1.7, 0.0, 6.0]];
    let kept = |gloss: Gloss, bike: f32| {
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&shaded_lot(bike, 0.04), eye), 1.0, 0.5);
        let light = seen.reflected(host, &passes, &asking(gloss), 20);
        mean_at(&light, eye, &before) / mean_at(&light, eye, &open).max(1e-9)
    };
    let halo = Gloss {
        sky_above: false,
        ..Gloss::UNSET
    };
    let alike = kept(halo, 0.04);
    assert!(alike >= 0.75, "before a bike like the ground: {alike}");
    let bright = kept(halo, 0.2);
    assert!(bright <= 1.05, "before a bright bike: {bright}");
    let dark = kept(halo, 0.005);
    assert!(dark <= 0.4, "before a dark bike: {dark}");
    let unheld = kept(
        Gloss {
            held: false,
            ..halo
        },
        0.04,
    );
    assert!(
        unheld <= 0.4,
        "before the bike, holders' light off: {unheld}"
    );
}

/// The halo, scene 2: in the shaded lot, the pillar's face 0.12 to 0.2
/// metres beside the leaning figure keeps at least 0.97 of the face 1.5
/// metres from it in its reflections with the holders' light.
#[test]
fn a_wall_beside_a_figure_keeps_its_reflections() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 5.0);
    let beside = [[1.62, 0.8, 6.0], [1.62, 1.2, 6.0], [1.7, 1.0, 6.0]];
    let far = [[3.0, 0.8, 6.0], [3.0, 1.2, 6.0], [3.2, 1.0, 6.0]];
    let passes = Passes::new(host).unwrap();
    let seen = Seen::new(host, (&shaded_lot(0.04, 0.04), eye), 1.0, 0.5);
    let light = seen.reflected(host, &passes, &asking(Gloss::UNSET), 20);
    let kept = mean_at(&light, eye, &beside) / mean_at(&light, eye, &far).max(1e-9);
    assert!(kept >= 0.97, "beside the figure: {kept}");
}

/// The halo, scene 3: in the shaded lot the pillar's face, which sees no
/// sky, sits at the lift's ceiling over the game's light, four times the
/// estimate, with that ceiling held in the open too
/// (`RAVANA_AMBIENT_OPEN=0`); 0.12 to 0.2 metres beside the leaning figure
/// it keeps at least 0.9 of the face 1.5 metres from it with the game's
/// cones, the figure's own shade left to them, and at most 0.88 shaded in
/// the creases.
#[test]
fn a_wall_beside_a_figure_keeps_its_diffuse_light() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 5.0);
    let beside = [[1.62, 0.8, 6.0], [1.62, 1.2, 6.0], [1.7, 1.0, 6.0]];
    let far = [[3.0, 0.8, 6.0], [3.0, 1.2, 6.0], [3.2, 1.0, 6.0]];
    let kept = |cones: bool| {
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&shaded_lot(0.04, 0.04), eye), 1.0, 0.5);
        let settings = Settings {
            game_cones: cones,
            open: false,
            ..asking(Gloss::UNSET)
        };
        let light = seen.lifted(host, &passes, &settings, 20);
        let mean = |points: &[[f32; 3]]| {
            points
                .iter()
                .map(|&point| around_point(&light, (eye, PICTURE), point))
                .sum::<f32>()
                / 3.0
        };
        mean(&beside) / mean(&far).max(1e-9)
    };
    let left_to_cones = kept(true);
    assert!(
        left_to_cones >= 0.9,
        "with the game's cones: {left_to_cones}"
    );
    let creased = kept(false);
    assert!(creased <= 0.88, "in the creases: {creased}");
}

/// Thin poles before a low wall under the sky: ground sending out 0.05
/// under a sky of 2, a wall 12 metres ahead and 3 high, and seven poles
/// 0.15 metres wide and 8 high, a metre and a half apart, standing 2 to 4
/// metres before it.
fn poles() -> Room {
    let mut blocks = vec![
        block([-40.0, -0.1, -10.0], [40.0, 0.0, 80.0], 0.05),
        block([-20.0, 0.0, 12.0], [20.0, 3.0, 12.5], 0.05),
    ];
    for k in 0..7_u32 {
        let x = 1.5f32.mul_add(whole(k), -4.5);
        let z = 8.0 + whole(k % 3);
        blocks.push(block([x, 0.0, z], [x + 0.15, 8.0, z + 0.15], 0.05));
    }
    Room {
        blocks,
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// The `index`th of Halton's points in `base`, counted from the one after
/// 0, as the game's jitter steps through them.
pub(super) fn halton(index: u32, base: u32) -> f32 {
    let mut left = index + 1;
    let mut part = 1.0;
    let mut point = 0.0;
    while left > 0 {
        part /= whole(base);
        point += part * whole(left % base);
        left /= base;
    }
    point
}

/// The floats the grid of `passes` holds on `host`.
fn grid_floats(host: &Host, passes: &Passes) -> Vec<f32> {
    let back = buffer(
        host,
        GRID_BYTES,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let (_allocator, list) = open_list(host);
    unsafe { list.CopyBufferRegion(&back, 0, &passes.grid().resource, 0, GRID_BYTES) };
    run(host, &list);
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { back.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let count = usize::try_from(GRID_BYTES / 4).unwrap();
    let floats = unsafe { std::slice::from_raw_parts(mapped.cast::<f32>(), count) }.to_vec();
    unsafe { back.Unmap(0, None) };
    floats
}

/// The depth each point of the grid shows of `room` from `eye`, none on
/// the sky.
fn grid_depths(room: &Room, eye: Eye) -> Vec<Option<f32>> {
    let mut depths = Vec::new();
    for y in 0..GRID[1] {
        for x in 0..GRID[0] {
            let texel = [
                (2 * x + 1) * PICTURE[0] / (2 * GRID[0]),
                (2 * y + 1) * PICTURE[1] / (2 * GRID[1]),
            ];
            depths.push(
                room.hit(eye.at, eye.ray(texel, PICTURE))
                    .map(|(away, _)| away),
            );
        }
    }
    depths
}

/// The poles under a canopy: the poles 2.2 metres high, and a canopy 2.4
/// metres up over the left half of them and of the wall, from 6 to 13
/// metres ahead and from 8 metres left to straight ahead, so the ground
/// under it sees the sky past its edge through the poles.
fn roofed_poles() -> Room {
    let mut room = poles();
    for pole in room.blocks.iter_mut().skip(2) {
        pole.high[1] = 2.2;
    }
    room.blocks
        .push(block([-8.0, 2.4, 6.0], [0.0, 2.6, 13.0], 0.05));
    room
}

/// How far the share of the sky the lift reads moves at each point of the
/// grid under the roofed poles' canopy as they are seen through 32 frames
/// of the game's jitter, 16 of Halton's points twice, steady or not as
/// `steady` says: of the points a ceiling stands over in the first frame
/// that show a depth within three hundredths of the first frame's in every
/// frame, the most and the 99th hundredth of each one's largest move from
/// one frame to the next over the last 16 frames, their mean, and how many
/// points there are.
fn shares_moved(host: &Host, steady: bool) -> [f32; 4] {
    let room = roofed_poles();
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let passes = Passes::new(host).unwrap();
    let settings = Settings {
        sky_steady: steady,
        ..asking(Gloss::UNSET)
    };
    let mut shares: Vec<Vec<f32>> = Vec::new();
    let mut covered: Vec<bool> = Vec::new();
    let mut depths = Vec::new();
    for frame in 0..32_u32 {
        let phase = frame % 16;
        let jittered = Eye {
            jitter: [halton(phase, 2) - 0.5, halton(phase, 3) - 0.5],
            ..eye
        };
        let seen = Seen::new(host, (&room, jittered), 1.0, 8.0);
        seen.lifted(host, &passes, &settings, 1);
        let read = if steady { 16 } else { 12 };
        let floats = grid_floats(host, &passes);
        if frame == 0 {
            covered = floats.chunks(20).map(|point| point[13] > 0.5).collect();
        }
        shares.push(floats.chunks(20).map(|point| point[read]).collect());
        depths.push(grid_depths(&room, jittered));
    }
    let mut largest: Vec<f32> = (0..depths[0].len())
        .filter(|&point| {
            covered[point]
                && depths[0][point].is_some_and(|first| {
                    depths.iter().all(|frame| {
                        frame[point].is_some_and(|depth| (depth - first).abs() <= 0.03 * first)
                    })
                })
        })
        .map(|point| {
            (17..32)
                .map(|frame| (shares[frame][point] - shares[frame - 1][point]).abs())
                .fold(0.0, f32::max)
        })
        .collect();
    largest.sort_by(f32::total_cmp);
    let count = largest.len();
    [
        largest[count - 1],
        largest[count * 99 / 100],
        largest.iter().sum::<f32>() / whole(u32::try_from(count).unwrap()),
        whole(u32::try_from(count).unwrap()),
    ]
}

/// The steady share holds still under the game's jitter: among thin poles
/// under a canopy, at the covered points of the grid that show the same
/// depth every frame, the share of the sky the lift reads moves from one
/// frame to the next at most a tenth, and a twentieth at the 99th hundredth
/// of them, where each point's own share of eight ways flips by an eighth
/// and more.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "how far the share moves is the test's record"
)]
fn the_sky_share_holds_still_under_the_jitter() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let before = shares_moved(host, false);
    let steady = shares_moved(host, true);
    println!(
        "own share of eight ways: most {:.4}, 99th hundredth {:.4}, mean {:.4} over {} points; steady: most {:.4}, 99th hundredth {:.4}, mean {:.4} over {} points",
        before[0], before[1], before[2], before[3], steady[0], steady[1], steady[2], steady[3]
    );
    assert!(before[0] >= 0.125, "{before:?}");
    assert!(steady[0] <= 0.1 && steady[1] <= 0.05, "{steady:?}");
}

/// The card's time for each pass over the porch, the shaded lot, the poles
/// and the hall, without the steady share and the covered places, with
/// the steady share, and with both, the lift after the resolve and the
/// grid spread a thread a point as before; then as the switches stand, the
/// gather lifted, the grid spread split and the open places asked for: a
/// bench, its times printed.
#[test]
#[ignore = "bench: cargo test -p ravana-graphics the_passes_take_their_time -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "the times are the bench's record")]
fn the_passes_take_their_time_on_the_card() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let passes = Passes::new(host).unwrap();
    let scenes = [
        ("porch", porch(), Eye::new([0.0, EYE_HEIGHT, 2.0], 0.0, 0.0)),
        (
            "shaded lot",
            shaded_lot(0.04, 0.04),
            Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 5.0),
        ),
        ("poles", poles(), Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0)),
        (
            "hall",
            hall(&[]),
            Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 15.0),
        ),
    ];
    for (name, room, eye) in &scenes {
        let seen = Seen::new(host, (room, *eye), 2.0, 1.0);
        let before = Settings {
            gather: false,
            smooth: false,
            thin: false,
            open: false,
            split: false,
            roofs: false,
            open_soft: false,
            ..asking(Gloss::UNSET)
        };
        let now = Settings {
            cover: false,
            ..asking(Gloss::UNSET)
        };
        let unmarched = Settings { open: false, ..now };
        let ways = [
            (false, false, before),
            (true, false, before),
            (true, true, before),
            (true, false, unmarched),
            (true, false, now),
        ];
        for (sky_steady, cover, way) in ways {
            let settings = Settings {
                sky_steady,
                cover,
                ..way
            };
            seen.settle(host, &passes, &settings, 4);
            let times = seen.timed(host, (&passes, &settings), (9, 8));
            let told: Vec<String> = times
                .iter()
                .map(|(step, micros)| format!("{step:?} {micros:.1}"))
                .collect();
            let on = |asked: bool| if asked { "on" } else { "off" };
            println!(
                "{name}, steady share {}, covered places {}, gather lifted {}, open places {}: {} us",
                on(sky_steady),
                on(cover),
                on(settings.gather),
                on(settings.open),
                told.join(", ")
            );
        }
    }
}

/// A porch seen from the street: the street sending out the light of sun on
/// stone up to 12 metres ahead, the porch floor beyond it in shade, a
/// building's front wall 20 metres ahead and 6 high, and a canopy 3 metres
/// up over the porch from 12 metres ahead to the wall.
pub(super) fn porch() -> Room {
    Room {
        blocks: vec![
            block([-40.0, -0.1, -10.0], [40.0, 0.0, 12.0], 1.0),
            block([-40.0, -0.1, 12.0], [40.0, 0.0, 30.0], 0.15),
            block([-8.0, 3.0, 12.0], [8.0, 3.2, 20.0], 0.1),
            block([-40.0, 0.0, 20.0], [40.0, 6.0, 20.5], 0.3),
        ],
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// Under a canopy: from the street, where the game's own light is the
/// sky's light its rays all finding nothing, as flat under the canopy as in
/// the street, the porch floor 5 to 6 metres under the canopy falls to at
/// most 0.6 of the street with covered places and the wall under it to at
/// most half, toward the estimate, as rays meeting the canopy would leave
/// them, and the street keeps its light; without them the floor keeps the
/// street's light, the flat grey.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the light under the canopy is the test's record"
)]
fn a_porch_under_a_canopy_darkens() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 2.0], 0.0, 0.0);
    let floor = [[-1.0, 0.0, 17.5], [0.0, 0.0, 18.0], [1.0, 0.0, 17.5]];
    let wall = [[-1.0, 1.0, 20.0], [0.0, 1.5, 20.0], [1.0, 1.0, 20.0]];
    let street = [[-1.0, 0.0, 8.0], [0.0, 0.0, 8.5], [1.0, 0.0, 8.0]];
    let lit = |cover: bool| {
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&porch(), eye), 2.0, 1.0);
        let settings = Settings {
            cover,
            ..asking(Gloss::UNSET)
        };
        let light = seen.lifted(host, &passes, &settings, 20);
        let mean = |points: &[[f32; 3]]| {
            points
                .iter()
                .map(|&point| around_point(&light, (eye, PICTURE), point))
                .sum::<f32>()
                / 3.0
        };
        [mean(&floor), mean(&wall), mean(&street)]
    };
    let [floor, wall, street] = lit(true);
    let [floor_before, wall_before, street_before] = lit(false);
    let told = format!(
        "covered: floor {floor}, wall {wall}, street {street}; before: floor {floor_before}, wall {wall_before}, street {street_before}"
    );
    println!("{told}");
    assert!(floor <= 0.6 * street, "{told}");
    assert!(wall <= 0.5 * street, "{told}");
    assert!(street >= 0.97 * street_before, "{told}");
    assert!(floor_before >= 0.9 * street_before, "{told}");
}

/// A sign on a pillar in an alley open to the sky: sunlit ground, walls 10
/// metres high 3 metres to each side, a pillar 2.4 metres wide and 8 high
/// between them whose face stands 8 metres ahead, and a sign 0.3 metres
/// wide jutting 0.3 metres out of that face, 2 to 2.15 metres up, its
/// underside seen from the eye below it. The walls hold most ways from the
/// pillar's face, so its share of the sky is small.
fn sign_on_pillar() -> Room {
    Room {
        blocks: vec![
            block([-40.0, -0.1, -10.0], [40.0, 0.0, 40.0], 0.6),
            block([-3.5, 0.0, -2.0], [-3.0, 10.0, 12.0], 0.3),
            block([3.0, 0.0, -2.0], [3.5, 10.0, 12.0], 0.3),
            block([-1.2, 0.0, 8.0], [1.2, 8.0, 9.0], 0.3),
            block([-0.15, 2.0, 7.7], [0.15, 2.15, 8.0], 0.1),
        ],
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// A sign is no ceiling: with covered places asked for, the pillar's face
/// 1.2 to 1.4 metres up under the sign keeps at least 0.9 of the light of
/// the face beside it at the same height, where a probe passing behind the
/// sign's underside took it for a roof and cut the light under it to the
/// share of the sky, a dark spot, as a shoe, a mirror or a gutter left on
/// walls in play.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the light under the sign is the test's record"
)]
fn a_sign_on_a_pillar_leaves_no_dark_spot() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let under = [
        [-0.05, 1.2, 8.0],
        [0.05, 1.2, 8.0],
        [-0.05, 1.4, 8.0],
        [0.05, 1.4, 8.0],
    ];
    let beside = [
        [-0.8, 1.2, 8.0],
        [0.8, 1.2, 8.0],
        [-0.8, 1.4, 8.0],
        [0.8, 1.4, 8.0],
    ];
    let lit = |cover: bool| {
        let passes = Passes::new(host).unwrap();
        let seen = Seen::new(host, (&sign_on_pillar(), eye), 2.0, 1.0);
        let settings = Settings {
            cover,
            ..asking(Gloss::UNSET)
        };
        let light = seen.lifted(host, &passes, &settings, 20);
        let mean = |points: &[[f32; 3]]| {
            points
                .iter()
                .map(|&point| around_point(&light, (eye, PICTURE), point))
                .sum::<f32>()
                / 4.0
        };
        mean(&under) / mean(&beside).max(1e-9)
    };
    let covered = lit(true);
    let open = lit(false);
    println!("under the sign over beside it: covered places {covered}, without {open}");
    assert!(covered >= 0.9, "covered places {covered}, without {open}");
}

/// A street at night: ground and a wall 8 metres ahead sending out 0.02
/// under a sky of 0.01, and a lamp 0.3 metres across, 2.2 to 2.5 metres up
/// and 1.2 metres before the wall, a metre to the right, sending out
/// `lamp`.
fn night_street(lamp: f32) -> Room {
    Room {
        blocks: vec![
            block([-40.0, -0.1, -10.0], [40.0, 0.0, 40.0], 0.02),
            block([-20.0, 0.0, 8.0], [20.0, 8.0, 8.5], 0.02),
            block([1.0, 2.2, 6.5], [1.3, 2.5, 6.8], lamp),
        ],
        sky: 0.01,
        panes: Vec::new(),
    }
}

/// The light on the wall beside the night street's lamp through 48 frames
/// of the game's jitter, 16 of Halton's points three times, the lamp
/// sending out 20 for 4 frames after 0.02 for 4, the game's own light flat
/// at 8 and held under four times the estimate in the open too
/// (`RAVANA_AMBIENT_OPEN=0`), with the settled hold or without as
/// `settled` says: in each frame the mean luminance around four points of
/// the wall below and beside the lamp.
fn flashing(host: &Host, settled: bool) -> Vec<f32> {
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let wall = [
        [0.6, 1.2, 8.0],
        [1.6, 1.2, 8.0],
        [0.6, 2.0, 8.0],
        [1.6, 2.0, 8.0],
    ];
    let passes = Passes::new(host).unwrap();
    let settings = Settings {
        hold_settle: settled,
        open: false,
        ..asking(Gloss::UNSET)
    };
    (0..48_u32)
        .map(|frame| {
            let phase = frame % 16;
            let jittered = Eye {
                jitter: [halton(phase, 2) - 0.5, halton(phase, 3) - 0.5],
                ..eye
            };
            let lamp = if (frame / 4) % 2 == 1 { 20.0 } else { 0.02 };
            let seen = Seen::new(host, (&night_street(lamp), jittered), 1.0, 8.0);
            let light = seen.lifted(host, &passes, &settings, 1);
            wall.iter()
                .map(|&point| around_point(&light, (jittered, PICTURE), point))
                .sum::<f32>()
                / 4.0
        })
        .collect()
}

/// The largest move of `light` from one frame to the next from frame 16
/// on, over the less of the two.
fn largest_step(light: &[f32]) -> f32 {
    light[16..]
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs() / pair[0].min(pair[1]).max(1e-9))
        .fold(0.0, f32::max)
}

/// A light flashing beside a wall leaves the wall's light steady with the
/// settled hold: on a street at night, where the game's own light is held
/// under four times the estimate, a lamp 1.2 metres before a wall flashing
/// 4 frames on after 4 off, the wall beside it moves from one frame to the
/// next by at most 6 hundredths of its light once the lamp has flashed
/// twice (0.031 on the card), where without the settled hold it follows
/// the lamp, at least doubling and halving (1.80: 0.064 to 0.081 off, 0.18
/// to 0.23 on).
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the wall's light frame by frame is the test's record"
)]
fn a_flashing_light_leaves_the_wall_beside_it_steady() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let before = flashing(host, false);
    let settled = flashing(host, true);
    let told = format!(
        "largest step from frame 16: without {:.4}, settled {:.4}; without {before:.4?}; settled {settled:.4?}",
        largest_step(&before),
        largest_step(&settled)
    );
    println!("{told}");
    assert!(largest_step(&before) >= 1.0, "{told}");
    assert!(largest_step(&settled) <= 0.06, "{told}");
}

/// A road under an overpass in a city: sunlit ground sending out 1, a deck
/// 6 to 6.6 metres up from 4 to 14 metres ahead and 30 metres either way on
/// pillars 10 metres to each side, and 80 metres off a skyline of towers 40
/// metres high and 8 wide with gaps of 8 between them, all sending out 0.1,
/// under a sky of 2.
fn overpass() -> Room {
    let mut blocks = vec![
        block([-80.0, -0.1, -40.0], [80.0, 0.0, 70.0], 1.0),
        block([-30.0, 6.0, 4.0], [30.0, 6.6, 14.0], 0.1),
        block([-10.4, 0.0, 8.6], [-9.6, 6.0, 9.4], 0.1),
        block([9.6, 0.0, 8.6], [10.4, 6.0, 9.4], 0.1),
    ];
    for k in 0..10_u32 {
        let x = 16.0f32.mul_add(whole(k), -76.0);
        blocks.push(block([x, 0.0, 60.0], [x + 8.0, 40.0, 65.0], 0.1));
    }
    Room {
        blocks,
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// The light the lift leaves on the road under the overpass's deck, over
/// the sky's light the game's gather leaves there, in `light` seen by `eye`:
/// at each fourth column, the grid's spacing, the mean of the rows that show
/// the road from 12.3 to 13.7 metres ahead.
fn road_row(light: &[[f32; 3]]) -> Vec<f32> {
    let row = usize::try_from(PICTURE[0]).unwrap();
    (0..row)
        .step_by(4)
        .map(|x| {
            let total: f32 = (285..330_usize)
                .map(|y| luminance(light[y * row + x]))
                .sum();
            total / 45.0 / 8.0
        })
        .collect()
}

/// The road under the overpass after a drive up to it, run with the soft
/// memory or not as `soft` says: 16 frames in the open 20 metres before the
/// bridge looking level at it and the skyline past it, so the memory learns
/// the towers and the sky between them along the top of the picture; then a
/// camera following 3 metres up under the deck, its deck above the
/// picture's top, looking 10 degrees down, 2 frames, and the same turned
/// half a degree for 1 more. The road's row in the first, as `road_row`
/// gives it, and the light at points of the road 13 metres ahead, every 25
/// centimetres from 3 metres left to 3 right, in both.
fn under_the_deck(host: &Host, soft: bool) -> (Vec<f32>, [Vec<f32>; 2]) {
    let room = overpass();
    let passes = Passes::new(host).unwrap();
    let settings = Settings {
        open_soft: soft,
        cover: false,
        ..asking(Gloss::UNSET)
    };
    let before = Eye::new([0.0, 3.0, -20.0], 0.0, 0.0);
    Seen::new(host, (&room, before), 1.0, 8.0).settle(host, &passes, &settings, 16);
    let following = Eye::new([0.0, 3.0, 6.0], 0.0, 10.0);
    let turned = Eye {
        yaw: f32::to_radians(0.5),
        ..following
    };
    let first = Seen::new(host, (&room, following), 1.0, 8.0).lifted(host, &passes, &settings, 2);
    let second = Seen::new(host, (&room, turned), 1.0, 8.0).lifted(host, &passes, &settings, 1);
    let points: Vec<[f32; 3]> = (0..25_u32)
        .map(|k| [0.25f32.mul_add(whole(k), -3.0), 0.0, 13.0])
        .collect();
    let at = |light: &[[f32; 3]], eye: Eye| -> Vec<f32> {
        points
            .iter()
            .map(|&point| around_point(light, (eye, PICTURE), point) / 8.0)
            .collect()
    };
    (
        road_row(&first),
        [at(&first, following), at(&second, turned)],
    )
}

/// The largest step between neighbours in `row`, and how many steps pass a
/// tenth of the sky's light.
fn steps_along(row: &[f32]) -> (f32, usize) {
    let steps: Vec<f32> = row
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .collect();
    (
        steps.iter().copied().fold(0.0, f32::max),
        steps.iter().filter(|&&step| step > 0.1).count(),
    )
}

/// Under an overpass whose deck lies above the picture, the road takes no
/// bars: where the way up from a place leaves the picture's top the memory
/// of what the eye saw above decides, and the first cell it was sure of
/// along each column, a tower or the sky between two along the skyline seen
/// on the way in, decided the whole column, so the hold cut the road into
/// bars from the top of the picture to its bottom, held at 0.35 of the sky's
/// light under a tower's cell and left at all of it under a gap's, the
/// light stepping by up to 0.216 between neighbouring columns of the grid
/// and past a tenth at 18 steps on the card, and moving at points of the
/// road by up to 0.233 as the camera turned half a degree. Read softly,
/// between cells and over half the picture's width, the road's light slopes
/// from 0.77 at the sides to 0.63 in the middle, stepping by at most 0.05
/// between neighbouring columns (0.007) and moving by at most 0.05 with the
/// turn (0.004).
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the road's steps are the test's record"
)]
fn the_road_under_a_deck_takes_no_bars() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let (row, [still, turned]) = under_the_deck(host, true);
    let (row_before, [still_before, turned_before]) = under_the_deck(host, false);
    let moved = |a: &[f32], b: &[f32]| {
        a.iter()
            .zip(b)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max)
    };
    let least = |row: &[f32]| row.iter().copied().fold(f32::INFINITY, f32::min);
    let most = |row: &[f32]| row.iter().copied().fold(0.0, f32::max);
    let (step, past) = steps_along(&row);
    let (step_before, past_before) = steps_along(&row_before);
    let turn = moved(&still, &turned);
    let turn_before = moved(&still_before, &turned_before);
    let told = format!(
        "over the sky's light, soft: largest step {step:.3}, {past} past a tenth, least {:.3}, most {:.3}, turn {turn:.3}; before: largest step {step_before:.3}, {past_before} past a tenth, least {:.3}, most {:.3}, turn {turn_before:.3}",
        least(&row),
        most(&row),
        least(&row_before),
        most(&row_before)
    );
    println!("{told}");
    assert!(step <= 0.05 && past == 0, "{told}");
    assert!(turn <= 0.05, "{told}");
    assert!(past_before >= 4 && turn_before >= 0.1, "{told}");
}
