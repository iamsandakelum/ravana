//! The mist pass on the card, 731a39171b568298, the game's program
//! translated as the runtime translates it from the game's archive and run
//! whole over a picture of 32 by 32 pixels whose tile list names the one
//! tile of 16 by 16 pixels at 16 across, 0 down: four groups of 8 by 8
//! lanes, a quarter of the tile each. Where the water mask keeps the
//! pixels out of heat haze, the tile's pixels blend toward the two levels
//! of the mist's blur by their amount, as the console code works it out,
//! its even pixels into the half-size copy too, while every pixel outside
//! the tile, the motion and the rest of the copy keep what they held;
//! where the mask leaves them to the haze and it is strong, the tile's
//! motion moves with it and nothing outside the tile changes. Skipped
//! without `RAVANA_GAME_DIR` or a card whose waves have 32 lanes.

use ravana_d3d::{BufferView, RootView, TexelFormat, TextureView};

use crate::emit::binding::LISTS_SLOT;
use crate::emit::translate::translate;
use crate::lower::card::{HeapView, Held, gpus_of_wave};
use crate::replace::card::{Inputs, RootBuffer, card_options, console, raw, run};

/// The mist pass's short key.
const MIST: &str = "731a39171b568298";

/// The byte offset in the view heap of the pass's first table, the one
/// the game shares among its passes, in the console's descriptor sizes.
const SHARED: u32 = 0x1_0000;

/// The byte offset of its second table, the pass's own.
const OWN: u32 = 0x2_0000;

/// The descriptors each table's list holds.
const ENTRIES: u32 = 128;

/// The picture's side, in pixels.
const SIDE: u32 = 32;

/// The half-size copy's side.
const HALF: u32 = SIDE / 2;

/// The listed tile's first column and row.
const TILE: (u32, u32) = (16, 0);

/// The tile list's one word: the tile's column and row in half-size
/// pixels, the row in the high half.
const TILE_WORD: u32 = ((TILE.1 / 2) << 16) | (TILE.0 / 2);

/// The groups dispatched: four for the one tile.
const GROUPS: u32 = 4;

/// The amount of blur where the first level is all and the second begins.
const SPLIT: f32 = 0.5;

/// The pixel's distance where its depth is 0: 10 over 1.
const DISTANCE: f32 = 10.0;

/// The heat haze's strength in each of its terms where it is strong: past
/// the least the pass takes for haze, 0.00001.
const STRONG: f32 = 0.001;

/// What every channel of the half-size copy holds before the run.
const UNWRITTEN: f32 = -7.0;

/// The first level of the blur, everywhere.
const FIRST: [f32; 3] = [0.2, 0.4, 0.6];

/// The second level of the blur, everywhere.
const SECOND: [f32; 3] = [0.9, 0.7, 0.5];

/// The bytes of a texel of four floats.
const TEXEL: usize = 16;

/// The heap slot of the descriptor at byte `at` of the table at `table`.
const fn slot(table: u32, at: u32) -> u32 {
    (table + at) >> 5
}

/// The tables' lists the host binds at their root view, each word a
/// descriptor's heap slot, and each table's place among them as its user
/// word gives it.
fn lists() -> (Vec<u32>, Vec<u32>) {
    let mut words = Vec::new();
    let mut starts = Vec::new();
    for table in [SHARED, OWN] {
        starts.push(u32::try_from(words.len()).unwrap() << 5);
        words.extend((0..ENTRIES).map(|entry| slot(table, entry << 5)));
    }
    (words, starts)
}

/// The float of `whole`, below 256.
fn float(whole: u32) -> f32 {
    f32::from(u8::try_from(whole).unwrap())
}

/// The bytes of a picture of four floats a texel over a side of `side`,
/// each `texel` gives by column and row.
fn texels(side: u32, texel: impl Fn(u32, u32) -> [f32; 4]) -> Vec<u8> {
    (0..side * side)
        .flat_map(|at| texel(at % side, at / side))
        .flat_map(f32::to_le_bytes)
        .collect()
}

/// The bytes of a picture of one float a texel, each `texel` gives.
fn singles(texel: impl Fn(u32, u32) -> f32) -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|at| texel(at % SIDE, at / SIDE).to_le_bytes())
        .collect()
}

/// The amount of blur at pixel `x`, `y`: none, a quarter, a half, three
/// quarters or all of it in turn.
fn amount(x: u32, y: u32) -> f32 {
    [0.0, 0.25, 0.5, 0.75, 1.0][usize::try_from((x + 2 * y) % 5).unwrap()]
}

/// The picture's colour at pixel `x`, `y` before the run.
fn colour(x: u32, y: u32) -> [f32; 4] {
    [float(x) / 32.0, float(y) / 32.0, 0.5, 0.25]
}

/// The half-size copy's colour at `x`, `y` before the run.
fn half(x: u32, y: u32) -> [f32; 4] {
    [0.1 + float(x) / 64.0, 0.3, 0.2 + float(y) / 64.0, 1.0]
}

/// The motion at pixel `x`, `y` before the run.
fn motion(x: u32, y: u32) -> [f32; 4] {
    [float(x) / 8.0, -float(y) / 8.0, 0.0, 0.0]
}

/// `colour` blended as the console code blends it by the amount of blur
/// `amount`, its alpha `alpha`: toward the first level by the amount over
/// the split, then toward the second by what lies past it, each part at
/// most all.
fn blended(colour: [f32; 4], amount: f32, alpha: f32) -> [f32; 4] {
    let first = (amount / SPLIT).clamp(0.0, 1.0);
    let second = ((amount - SPLIT) / (1.0 - SPLIT)).clamp(0.0, 1.0);
    let mut out = [0.0; 4];
    for channel in 0..3 {
        let toward = first.mul_add(FIRST[channel] - colour[channel], colour[channel]);
        out[channel] = second.mul_add(SECOND[channel] - toward, toward);
    }
    out[3] = alpha;
    out
}

/// Whether pixel `x`, `y` lies in the listed tile.
const fn in_tile(x: u32, y: u32) -> bool {
    x >= TILE.0 && x < TILE.0 + 16 && y >= TILE.1 && y < TILE.1 + 16
}

/// The four floats of texel `x`, `y` of `bytes` over a side of `side`.
fn texel(bytes: &[u8], side: u32, x: u32, y: u32) -> [f32; 4] {
    let at = usize::try_from(y * side + x).unwrap() * TEXEL;
    std::array::from_fn(|channel| {
        let from = at + channel * 4;
        f32::from_le_bytes(bytes[from..from + 4].try_into().unwrap())
    })
}

/// Whether `a` and `b` are within a part in ten thousand of one another.
fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= 1e-4)
}

/// Whether `a` and `b` hold the same bits.
fn same(a: [f32; 4], b: [f32; 4]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

/// The dwords of a buffer of `count` zeros with `values` at their bytes.
fn dwords(count: usize, values: &[(usize, f32)]) -> Vec<u32> {
    let mut words = vec![0; count];
    for &(at, value) in values {
        words[at / 4] = value.to_bits();
    }
    words
}

/// What a scene sets apart: the water mask's word for every pixel, and
/// the heat haze's source and noise in every channel.
#[derive(Debug, Clone, Copy)]
struct Scene {
    /// The water mask's word, every bit a row of 16.
    mask: u32,
    /// The heat haze's source.
    haze: f32,
    /// The heat haze's noise.
    noise: f32,
}

/// The buffers the pass reads.
struct Buffers {
    /// The picture's size, the mask's rows and the haze's share of the
    /// motion, from the shared table.
    sizes: Vec<u32>,
    /// The frame's constants: the distance's scale, the blur's split and
    /// the haze's fade.
    frame: Vec<u32>,
    /// The picture's size and its inverse, and the depth weight's scale.
    screen: Vec<u32>,
    /// The pass's constants: the haze's strength by distance and its share
    /// of the motion.
    pass: Vec<u32>,
    /// The camera's rows, looking along one way.
    camera: Vec<u32>,
    /// The tile list.
    tiles: Vec<u32>,
    /// The jitter's noise, eight slices of 128 by 128, all none.
    jitter: Vec<u32>,
}

impl Buffers {
    /// The scenes' buffers.
    fn new() -> Self {
        let mut sizes = dwords(0x620 / 4, &[(0x614, 1.0)]);
        sizes[0x384 / 4] = SIDE;
        sizes[0x388 / 4] = SIDE / 16;
        Self {
            sizes,
            frame: dwords(
                0xc00 / 4,
                &[
                    (0x1a0, 1.0),
                    (0x1a4, 1.0),
                    (0x1a8, DISTANCE),
                    (0xb28, SPLIT),
                    (0xb64, 1.0),
                ],
            ),
            screen: dwords(
                0x60 / 4,
                &[
                    (0x8, 4.0),
                    (0x44, 32.0),
                    (0x48, 32.0),
                    (0x4c, 1.0 / 32.0),
                    (0x50, 1.0 / 32.0),
                ],
            ),
            pass: dwords(
                0x100 / 4,
                &[
                    (0x14, 1.0),
                    (0x18, STRONG),
                    (0x1c, STRONG),
                    (0x44, 1.0),
                    (0x48, STRONG),
                    (0x4c, STRONG),
                    (0x74, 1.0),
                    (0x78, STRONG),
                    (0x7c, STRONG),
                    (0xcc, 1.0),
                ],
            ),
            camera: dwords(0x100 / 4, &[(0xa0, -0.3), (0xa4, -0.4), (0xa8, -0.866)]),
            tiles: vec![TILE_WORD],
            jitter: vec![0; 128 * 128 * 8],
        }
    }
}

/// The textures the pass reads and writes.
struct Pictures {
    /// The water mask, a word a column and 16 rows.
    mask: Vec<u8>,
    /// Depths of 0.
    depth: Vec<u8>,
    /// The amount of blur at each pixel.
    amounts: Vec<u8>,
    /// The heat haze's source.
    haze: Vec<u8>,
    /// The heat haze's noise.
    noise: Vec<u8>,
    /// The blur's first level.
    first: Vec<u8>,
    /// The blur's second level.
    second: Vec<u8>,
    /// The half-size copy the pass reads.
    halves: Vec<u8>,
    /// The picture before the run.
    picture: Vec<u8>,
    /// The motion before the run.
    motion: Vec<u8>,
    /// The half-size copy the pass writes, before the run.
    copy: Vec<u8>,
    /// The packed half-size copy, before the run.
    packed: Vec<u8>,
}

impl Pictures {
    /// The textures of `scene`.
    fn new(scene: Scene) -> Self {
        Self {
            mask: (0..SIDE * SIDE / 16)
                .flat_map(|_| scene.mask.to_le_bytes())
                .collect(),
            depth: singles(|_, _| 0.0),
            amounts: singles(amount),
            haze: texels(SIDE, |_, _| [scene.haze; 4]),
            noise: texels(SIDE, |_, _| [scene.noise, scene.noise, 0.0, 0.0]),
            first: texels(SIDE, |_, _| [FIRST[0], FIRST[1], FIRST[2], 1.0]),
            second: texels(SIDE, |_, _| [SECOND[0], SECOND[1], SECOND[2], 1.0]),
            halves: texels(HALF, half),
            picture: texels(SIDE, colour),
            motion: texels(SIDE, motion),
            copy: texels(HALF, |_, _| [UNWRITTEN; 4]),
            packed: vec![0; usize::try_from(HALF * HALF).unwrap() * TEXEL],
        }
    }
}

/// A view of a texture of `format`, `side` texels square, holding
/// `bytes`, at heap slot `at`, for writing where `writable`.
fn texture(
    at: u32,
    (format, side): (TexelFormat, u32),
    bytes: &[u8],
    writable: bool,
) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable,
        held: Held::Texture(format, [side, side, 1], TextureView::Single, bytes),
    }
}

/// A view of `dwords` seen as `seen` at heap slot `at`.
const fn buffer(at: u32, seen: BufferView, dwords: &[u32]) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable: false,
        held: Held::Buffer(seen, dwords),
    }
}

/// The views of the two tables over `buffers` and `pictures`: the
/// outputs, the half-size copy, the motion, the picture and the packed
/// copy, in that order among them.
fn views<'a>(buffers: &'a Buffers, pictures: &'a Pictures) -> Vec<HeapView<'a>> {
    let shared = |at| slot(SHARED, at);
    let own = |at| slot(OWN, at);
    let rgba = (TexelFormat::Rgba32Float, SIDE);
    let single = (TexelFormat::R32Float, SIDE);
    let halves = (TexelFormat::Rgba32Float, HALF);
    let packed = (TexelFormat::Rgba32Uint, HALF);
    let words = BufferView::Typed(TexelFormat::R32Uint);
    vec![
        raw(shared(0x120), &buffers.sizes, false),
        buffer(shared(0x1e0), words, &buffers.jitter),
        texture(shared(0x780), single, &pictures.depth, false),
        HeapView {
            slot: shared(0x8e0),
            writable: false,
            held: Held::Texture(
                TexelFormat::R32Uint,
                [SIDE, SIDE / 16, 1],
                TextureView::Single,
                &pictures.mask,
            ),
        },
        buffer(shared(0xca0), BufferView::Constant, &buffers.frame),
        buffer(own(0x0), words, &buffers.tiles),
        raw(own(0x20), &buffers.screen, false),
        texture(own(0x40), rgba, &pictures.haze, false),
        texture(own(0x60), rgba, &pictures.first, false),
        texture(own(0x80), single, &pictures.amounts, false),
        texture(own(0xa0), single, &pictures.depth, false),
        texture(own(0xc0), halves, &pictures.halves, false),
        texture(own(0xe0), rgba, &pictures.noise, false),
        texture(own(0x100), rgba, &pictures.second, false),
        texture(own(0x120), single, &pictures.depth, false),
        texture(own(0x140), halves, &pictures.copy, true),
        texture(own(0x160), rgba, &pictures.motion, true),
        texture(own(0x180), rgba, &pictures.picture, true),
        texture(own(0x1a0), packed, &pictures.packed, true),
        buffer(own(0x1c0), BufferView::Constant, &buffers.camera),
        buffer(own(0x1e0), BufferView::Constant, &buffers.pass),
    ]
}

/// What the pass wrote: the half-size copy, the motion and the picture.
struct Outputs {
    /// The half-size copy, four floats a texel.
    copy: Vec<u8>,
    /// The motion, four floats a pixel.
    motion: Vec<u8>,
    /// The picture, four floats a pixel.
    picture: Vec<u8>,
}

/// What the pass writes over `scene` on the card, translated as the
/// runtime translates it; none without the game's archive or a card whose
/// waves have 32 lanes.
fn written(scene: Scene) -> Option<Outputs> {
    let container = console(MIST)?;
    let mut gpu = gpus_of_wave(32).into_iter().last()?;
    let program = translate(&container, &card_options())
        .unwrap_or_else(|error| panic!("{MIST} does not translate: {error}"));
    let (words, starts) = lists();
    let buffers = Buffers::new();
    let pictures = Pictures::new(scene);
    let views = views(&buffers, &pictures);
    let user = [0, 0, 0, 0, 0, 0, 0, starts[1], starts[0]];
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &words,
    }];
    let inputs = Inputs {
        user: &user,
        views: &views,
        roots: &roots,
        groups: [GROUPS, 1, 1],
        ..Inputs::default()
    };
    let (made, _) = run(&mut gpu, &program, &program.finished.container, &inputs);
    let mut outputs = made.outputs.into_iter().map(|(bytes, _)| bytes);
    Some(Outputs {
        copy: outputs.next().unwrap(),
        motion: outputs.next().unwrap(),
        picture: outputs.next().unwrap(),
    })
}

/// With the water mask keeping every pixel out of heat haze, the listed
/// tile's pixels take the blur's two levels by their amount and keep their
/// alpha, its even pixels' texels of the half-size copy too with an alpha
/// of 0, while every pixel outside the tile, every other texel of the
/// copy and all the motion keep what they held.
#[test]
fn the_mist_pass_blends_its_listed_tile_alone() {
    let Some(outputs) = written(Scene {
        mask: u32::MAX,
        haze: 0.0,
        noise: 0.0,
    }) else {
        return;
    };
    for (x, y) in (0..SIDE * SIDE).map(|at| (at % SIDE, at / SIDE)) {
        let before = colour(x, y);
        let wanted = if in_tile(x, y) {
            blended(before, amount(x, y), before[3])
        } else {
            before
        };
        let got = texel(&outputs.picture, SIDE, x, y);
        assert!(near(got, wanted), "pixel {x}, {y}: {got:?}, not {wanted:?}");
        let moved = texel(&outputs.motion, SIDE, x, y);
        assert!(same(moved, motion(x, y)), "motion {x}, {y}: {moved:?}");
    }
    for (x, y) in (0..HALF * HALF).map(|at| (at % HALF, at / HALF)) {
        let wanted = if in_tile(2 * x, 2 * y) {
            blended(half(x, y), amount(2 * x, 2 * y), 0.0)
        } else {
            [UNWRITTEN; 4]
        };
        let got = texel(&outputs.copy, HALF, x, y);
        assert!(near(got, wanted), "texel {x}, {y}: {got:?}, not {wanted:?}");
    }
}

/// With the water mask leaving every pixel to heat haze and the haze
/// strong everywhere, all of the listed tile's motion moves with it and
/// its pixels keep numbers, while nothing outside the tile changes.
#[test]
fn the_mist_pass_moves_its_tile_with_heat_haze_alone() {
    let Some(outputs) = written(Scene {
        mask: 0,
        haze: 1.0,
        noise: 1.0,
    }) else {
        return;
    };
    let mut moved = 0_u32;
    for (x, y) in (0..SIDE * SIDE).map(|at| (at % SIDE, at / SIDE)) {
        let picture = texel(&outputs.picture, SIDE, x, y);
        let now = texel(&outputs.motion, SIDE, x, y);
        if in_tile(x, y) {
            assert!(
                picture.iter().chain(&now).all(|value| value.is_finite()),
                "pixel {x}, {y}: {picture:?}, motion {now:?}"
            );
            moved += u32::from(!same(now, motion(x, y)));
        } else {
            assert!(same(picture, colour(x, y)), "pixel {x}, {y}: {picture:?}");
            assert!(same(now, motion(x, y)), "motion {x}, {y}: {now:?}");
        }
    }
    assert_eq!(moved, 16 * 16, "the tile's motion moved in {moved} pixels");
}
