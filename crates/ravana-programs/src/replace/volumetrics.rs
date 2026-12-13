//! The water's transmission volumetrics on the card, each translated as
//! the runtime translates it from the game's archive: every lane writes
//! its in-scatter and transmittance, as the console programs do, in
//! scenes where a copy of a program has no lane holding the greatest key
//! of its group's shared memory and so stores no slice. The forms without
//! skips ran such a copy's slice stores with no lane left, over a slice
//! count read from the first lane of values no lane had computed, until
//! the round limit ended every lane before its outputs, leaving whole
//! groups of 8 by 8 pixels as the targets held them. Each scene runs with
//! the water's own rule and with it off, the skips then kept by every
//! program's forms alone. Skipped without `RAVANA_GAME_DIR` or a card
//! whose waves have 32 lanes.

use ravana_d3d::{BufferView, RootView, TexelFormat, TextureView};

use super::card::{Inputs, RootBuffer, card_options, console, raw, run};
use crate::emit::binding::LISTS_SLOT;
use crate::emit::translate::translate;
use crate::lower::card::{HeapView, Held, gpus_of_wave};

/// The byte offset in the view heap of the programs' first table, in the
/// console's descriptor sizes.
const TABLE_A: u32 = 0x1_0000;

/// The byte offset of their second table.
const TABLE_B: u32 = 0x2_0000;

/// The descriptors each table's list holds.
const ENTRIES: u32 = 128;

/// What every channel of an output holds before the run.
const UNWRITTEN: f32 = -7.0;

/// The image's side, in pixels.
const SIDE: u32 = 32;

/// The groups of 8 by 8 pixels along each side.
const GROUPS: u32 = SIDE / 8;

/// The slices of a column of the volumes the programs feed.
const SLICES: u32 = 68;

/// The bytes of a texel of four floats.
const TEXEL: usize = 16;

/// The heap slot of the descriptor at byte `at` of the table at `table`.
const fn slot(table: u32, at: u32) -> u32 {
    (table + at) >> 5
}

/// The tables' lists the host binds at root SRV 247 for the tables at
/// `tables`, each word its table's descriptor's heap slot, and each
/// table's place among them as its table-list user word gives it.
fn lists(tables: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let mut words = Vec::new();
    let mut starts = Vec::new();
    for &table in tables {
        starts.push(u32::try_from(words.len()).unwrap() << 5);
        words.extend((0..ENTRIES).map(|entry| slot(table, entry << 5)));
    }
    (words, starts)
}

/// A small generator of the scenes' numbers.
struct Numbers(u64);

impl Numbers {
    /// The next 32 bits.
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 >> 32).unwrap()
    }

    /// A float from `low` to `high`.
    fn float(&mut self, low: f32, high: f32) -> f32 {
        let unit = f32::from(u16::try_from(self.next() >> 16).unwrap()) / 65535.0;
        low + (high - low) * unit
    }

    /// `count` dwords of floats from `low` to `high`.
    fn floats(&mut self, count: usize, low: f32, high: f32) -> Vec<u32> {
        (0..count)
            .map(|_| self.float(low, high).to_bits())
            .collect()
    }

    /// The bytes of `count` texels of four floats from `low` to `high`.
    fn texels(&mut self, count: u32, low: f32, high: f32) -> Vec<u8> {
        (0..count * 4)
            .flat_map(|_| self.float(low, high).to_le_bytes())
            .collect()
    }
}

/// A view of a texture of four floats a texel at `at`, read only.
fn texture(at: u32, size: [u32; 3], seen: TextureView, texels: &[u8]) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable: false,
        held: Held::Texture(TexelFormat::Rgba32Float, size, seen, texels),
    }
}

/// A view of a texture of one float a texel at `at`, as a comparing
/// sampler reads one.
fn depths(at: u32, texels: &[u8]) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable: false,
        held: Held::Texture(
            TexelFormat::R32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            texels,
        ),
    }
}

/// An output of four floats a texel at `at`, written.
fn output(at: u32, size: [u32; 3], seen: TextureView, texels: &[u8]) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable: true,
        held: Held::Texture(TexelFormat::Rgba32Float, size, seen, texels),
    }
}

/// A constant view of `dwords` at `at`.
const fn constants(at: u32, dwords: &[u32]) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable: false,
        held: Held::Buffer(BufferView::Constant, dwords),
    }
}

/// A typed view of four floats an element over `dwords` at `at`.
const fn typed(at: u32, dwords: &[u32]) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable: false,
        held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), dwords),
    }
}

/// An output's bytes before the run: every channel [`UNWRITTEN`].
fn unwritten(texels: u32) -> Vec<u8> {
    (0..texels * 4)
        .flat_map(|_| UNWRITTEN.to_le_bytes())
        .collect()
}

/// The pixels of an image output whose texel still holds [`UNWRITTEN`] in
/// every channel, among those `counted` keeps.
fn left(bytes: &[u8], counted: impl Fn(u32, u32) -> bool) -> Vec<(u32, u32)> {
    let unwritten = UNWRITTEN.to_le_bytes().repeat(4);
    (0..SIDE * SIDE)
        .map(|pixel| (pixel % SIDE, pixel / SIDE))
        .filter(|&(x, y)| counted(x, y))
        .filter(|&(x, y)| {
            let at = usize::try_from(y * SIDE + x).unwrap() * TEXEL;
            bytes[at..at + TEXEL] == unwritten[..]
        })
        .collect()
}

/// What the translation of the program of short key `short` writes on
/// the card over `views`, its two tables' lists `words` starting at
/// `starts`, output by output, translated with the water's own rule where
/// `water_rule`, else with every program's forms alone keeping the
/// branches they leave out, as `RAVANA_SKIPS_KEPT=1` has them; none
/// without the game's archive or a card whose waves have 32 lanes.
fn written(
    short: &str,
    views: &[HeapView<'_>],
    (words, starts): (&[u32], &[u32]),
    water_rule: bool,
) -> Option<Vec<Vec<u8>>> {
    let container = console(short)?;
    let mut gpu = gpus_of_wave(32).into_iter().last()?;
    let mut options = card_options();
    options.ladder.water_first = water_rule;
    options.ladder.skips_kept = !water_rule;
    let translation = translate(&container, &options)
        .unwrap_or_else(|error| panic!("{short} does not translate: {error}"));
    let user = [0, 0, 0, 0, 0, 0, 0, 0, starts[1], starts[0]];
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: words,
    }];
    let inputs = Inputs {
        user: &user,
        views,
        roots: &roots,
        groups: [GROUPS, GROUPS, 1],
        ..Inputs::default()
    };
    let (made, _) = run(
        &mut gpu,
        &translation,
        &translation.finished.container,
        &inputs,
    );
    Some(made.outputs.into_iter().map(|(bytes, _)| bytes).collect())
}

/// What the scenes under and above the water read alike from the first
/// table, and the outputs before the run: an empty cluster grid, so no
/// light is taken, random textures and a comparing sampler's depths.
struct Common {
    /// The cluster grid's elements, all zero.
    zeros: Vec<u32>,
    /// A random array of four layers.
    layered: Vec<u8>,
    /// The noise array, three layers of 64 by 64.
    noise: Vec<u8>,
    /// A random volume.
    volume: Vec<u8>,
    /// A random row.
    line: Vec<u8>,
    /// Random depths of one float a texel.
    shadow: Vec<u8>,
    /// An image output before the run.
    image: Vec<u8>,
    /// The slices of a volume output before the run.
    slices: Vec<u8>,
}

impl Common {
    /// Made from `numbers`.
    fn new(numbers: &mut Numbers) -> Self {
        Self {
            zeros: vec![0; 4 * 1100],
            layered: numbers.texels(16 * 16 * 4, 0.0, 1.0),
            noise: numbers.texels(64 * 64 * 3, 0.0, 1.0),
            volume: numbers.texels(8 * 8 * 8, 0.0, 1.0),
            line: numbers.texels(64, 0.0, 1.0),
            shadow: (0..SIDE * SIDE)
                .flat_map(|_| numbers.float(0.0, 1.0).to_le_bytes())
                .collect(),
            image: unwritten(SIDE * SIDE),
            slices: vec![0; usize::try_from(GROUPS * GROUPS * SLICES).unwrap() * TEXEL],
        }
    }

    /// The views of the first table both scenes read alike.
    fn views(&self) -> Vec<HeapView<'_>> {
        let a = |at| slot(TABLE_A, at);
        vec![
            typed(a(0xc0), &self.zeros),
            typed(a(0x2c0), &self.zeros),
            typed(a(0x2e0), &self.zeros),
            texture(a(0x4e0), [16, 16, 4], TextureView::Array, &self.layered),
            texture(a(0x780), [64, 64, 3], TextureView::Array, &self.noise),
            texture(a(0x800), [8, 8, 8], TextureView::Volume, &self.volume),
            texture(a(0x880), [64, 1, 1], TextureView::Row, &self.line),
        ]
    }

    /// A volume output at `at`.
    fn slices_at(&self, at: u32) -> HeapView<'_> {
        output(
            at,
            [GROUPS, GROUPS, SLICES],
            TextureView::Volume,
            &self.slices,
        )
    }

    /// An image output at `at`.
    fn image_at(&self, at: u32) -> HeapView<'_> {
        output(at, [SIDE, SIDE, 1], TextureView::Single, &self.image)
    }
}

/// The copy of the submerged volumetrics the near-plane mask `mask`, 32
/// by 2 words of a bit a row, gives the pixel `x`, `y`: 4 for its own
/// bit, 3 for the next column's, 2 for the next column's in the next row,
/// 1 for the next row's, 0 for none.
fn copy_of(mask: &[u8], x: u32, y: u32) -> u32 {
    let word = |column: u32, row: u32| {
        let at = usize::try_from(row * SIDE + column).unwrap() * 4;
        u32::from_le_bytes([mask[at], mask[at + 1], mask[at + 2], mask[at + 3]])
    };
    let (x0, y0) = (x.min(SIDE - 1), (y >> 4).min(1));
    let (x1, y1) = ((x + 1).min(SIDE - 1), ((y + 1) >> 4).min(1));
    let (bit0, bit1) = (1 << (y & 15), 1 << ((y + 1) & 15));
    [
        (x0, y0, bit0, 4),
        (x1, y0, bit0, 3),
        (x1, y1, bit1, 2),
        (x0, y1, bit1, 1),
    ]
    .into_iter()
    .find(|&(column, row, bit, _)| word(column, row) & bit != 0)
    .map_or(0, |(_, _, _, copy)| copy)
}

/// The depths of the submerged scene, four floats a texel: 0.9 at the
/// pixels the mask `mask` gives copy `far`, 0.1 elsewhere.
fn depths_of(mask: &[u8], far: u32) -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|pixel| {
            let depth: f32 = if copy_of(mask, pixel % SIDE, pixel / SIDE) == far {
                0.9
            } else {
                0.1
            };
            depth.to_le_bytes().repeat(4)
        })
        .collect()
}

/// The water's in-scatter and transmittance seen from under it,
/// 926c46bab3b86bd6, over a 32 by 32 pixel image of random constants and
/// textures and no lights, the near-plane mask random, so the group's
/// lanes take each of its four copies and none, and the lanes of the
/// first copy, which the program runs first, the farthest: every later
/// copy finds a greater key than its own lanes' and stores no slice.
/// Every lane writes its transmittance, and every lane of a copy its
/// in-scatter.
#[test]
fn submerged_lanes_write_their_outputs() {
    submerged_lanes(true);
}

/// The same with the water's own rule off and the skips kept
/// (`RAVANA_SKIPS_KEPT=1`): the branches the console skips for a wave with
/// no lane left are kept by every program's forms alone, the skips widened
/// as built.
#[test]
fn submerged_lanes_write_their_outputs_with_skips_kept() {
    submerged_lanes(false);
}

/// The scene of [`submerged_lanes_write_their_outputs`], translated with
/// the water's own rule where `water_rule`.
fn submerged_lanes(water_rule: bool) {
    let mut numbers = Numbers(0x9E37_79B9_7F4A_7C15);
    let lists = lists(&[TABLE_A, TABLE_B]);
    let a = |at| slot(TABLE_A, at);
    let b = |at| slot(TABLE_B, at);
    let common = Common::new(&mut numbers);
    let raws: Vec<Vec<u32>> = (0..11).map(|_| numbers.floats(4096, 0.05, 1.0)).collect();
    let mut sun = raws[4].clone();
    sun[0x240 / 4] = 2.0_f32.to_bits();
    let mut sizes = raws[5].clone();
    sizes[0x384 / 4] = SIDE;
    sizes[0x388 / 4] = 2;
    let mut scales = raws[10].clone();
    scales[0x44 / 4] = 32.0_f32.to_bits();
    scales[0x48 / 4] = 32.0_f32.to_bits();
    let mut blocks: Vec<Vec<u32>> = (0..6).map(|_| numbers.floats(16384, 0.05, 1.0)).collect();
    blocks[0][0x1d0 / 4] = 4.0_f32.to_bits();
    blocks[0][0x1d4 / 4] = 4.0_f32.to_bits();
    blocks[5][0] = 5;
    blocks[5][0x28 / 4] = (1.0_f32 / 32.0).to_bits();
    blocks[5][0x2c / 4] = (1.0_f32 / 32.0).to_bits();
    blocks[5][0x40 / 4] = 32.0_f32.to_bits();
    blocks[5][0x44 / 4] = 32.0_f32.to_bits();
    blocks[5][0xc0 / 4] = 1;
    let mask: Vec<u8> = (0..SIDE * 2)
        .flat_map(|_| (numbers.next() & 0xffff).to_le_bytes())
        .collect();
    let near = depths_of(&mask, 1);
    let screens: Vec<Vec<u8>> = (0..2)
        .map(|_| numbers.texels(SIDE * SIDE, 0.0, 1.0))
        .collect();
    let smalls: Vec<Vec<u8>> = (0..10).map(|_| numbers.texels(16 * 16, 0.0, 1.0)).collect();
    let mut views = common.views();
    views.extend([
        raw(a(0x180), &sun, false),
        raw(a(0x1e0), &sizes, false),
        raw(b(0x40), &scales, false),
        raw(b(0x0), &raws[9], false),
        HeapView {
            slot: a(0x720),
            writable: false,
            held: Held::Texture(
                TexelFormat::R32Uint,
                [SIDE, 2, 1],
                TextureView::Single,
                &mask,
            ),
        },
        texture(b(0x60), [SIDE, SIDE, 1], TextureView::Single, &near),
        texture(b(0xa0), [SIDE, SIDE, 1], TextureView::Single, &near),
        texture(b(0x100), [SIDE, SIDE, 1], TextureView::Single, &near),
        texture(b(0xc0), [SIDE, SIDE, 1], TextureView::Single, &screens[0]),
        texture(b(0xe0), [SIDE, SIDE, 1], TextureView::Single, &screens[1]),
        depths(b(0x80), &common.shadow),
        common.slices_at(b(0x120)),
        common.slices_at(b(0x140)),
        common.image_at(b(0x160)),
        common.image_at(b(0x180)),
    ]);
    let tables = [a(0x980), a(0x9a0), a(0x9c0), b(0x1a0), b(0x1c0), b(0x1e0)];
    views.extend(
        tables
            .into_iter()
            .zip(&blocks)
            .map(|(at, dwords)| constants(at, dwords)),
    );
    let buffers = [0x0, 0x20, 0x80, 0x120, 0x200, 0x220, 0x240].map(a);
    views.extend(
        buffers
            .into_iter()
            .zip(&raws)
            .map(|(at, dwords)| raw(at, dwords, false)),
    );
    let pictures = [
        0x3e0, 0x440, 0x4a0, 0x5a0, 0x660, 0x680, 0x700, 0x8e0, 0x900, 0x920,
    ]
    .map(a);
    views.extend(
        pictures
            .into_iter()
            .zip(&smalls)
            .map(|(at, texels)| texture(at, [16, 16, 1], TextureView::Single, texels)),
    );
    let Some(outputs) = written("926c46bab3b86bd6", &views, (&lists.0, &lists.1), water_rule)
    else {
        return;
    };
    assert_eq!(left(&outputs[2], |_, _| true), Vec::new(), "transmittance");
    let in_copies = |x, y| copy_of(&mask, x, y) != 0;
    assert_eq!(left(&outputs[3], in_copies), Vec::new(), "in-scatter");
}

/// The water's in-scatter and transmittance seen from above,
/// `short`, over a 32 by 32 pixel image of random constants and textures
/// and no lights: the front depth empty on the left half and the back
/// depth on the top quarter, so lanes take the store of none, the first
/// copy and the second, which in some groups finds a greater key than its
/// own lanes'. Every lane but those at the image's last row and column,
/// whose gathers the sampler's edge decides, writes its transmittance and
/// in-scatter, and every lane of the second copy, the right half's, its
/// distance; of the program through the portals, `portals`, only the
/// lanes whose front depth is no greater than their back one, as the
/// others leave. Translated with the water's own rule where `water_rule`,
/// else with every program's forms alone, the skips kept.
fn from_above_lanes_write_their_outputs(short: &str, portals: bool, water_rule: bool) {
    let mut numbers = Numbers(12);
    let lists = lists(&[TABLE_A, TABLE_B]);
    let a = |at| slot(TABLE_A, at);
    let b = |at| slot(TABLE_B, at);
    let common = Common::new(&mut numbers);
    let raws: Vec<Vec<u32>> = (0..11).map(|_| numbers.floats(4096, 0.05, 1.0)).collect();
    let mut sun = raws[4].clone();
    sun[0x240 / 4] = 2.0_f32.to_bits();
    let mut blocks: Vec<Vec<u32>> = (0..8).map(|_| numbers.floats(16384, 0.05, 1.0)).collect();
    blocks[0][0x1d0 / 4] = 4.0_f32.to_bits();
    blocks[0][0x1d4 / 4] = 4.0_f32.to_bits();
    blocks[6][0x10 / 4] = 32.0_f32.to_bits();
    blocks[6][0x14 / 4] = 32.0_f32.to_bits();
    blocks[6][0x18 / 4] = (1.0_f32 / 32.0).to_bits();
    blocks[6][0x1c / 4] = (1.0_f32 / 32.0).to_bits();
    let (front, back) = depth_pair(&mut numbers);
    let screens: Vec<Vec<u8>> = (0..10)
        .map(|_| numbers.texels(SIDE * SIDE, 0.0, 1.0))
        .collect();
    let mut views = common.views();
    views.extend([
        raw(a(0x180), &sun, false),
        raw(b(0x0), &raws[9], false),
        raw(b(0x40), &raws[10], false),
        texture(b(0x160), [SIDE, SIDE, 1], TextureView::Single, &front),
        texture(b(0x100), [SIDE, SIDE, 1], TextureView::Single, &back),
        depths(b(0xa0), &common.shadow),
        common.slices_at(b(0x1e0)),
        common.slices_at(b(0x200)),
        common.image_at(b(0x1c0)),
        common.image_at(b(0x220)),
        common.image_at(b(0x240)),
        common.image_at(b(0x260)),
    ]);
    let buffers = [0x0, 0x20, 0x80, 0x120, 0x1e0, 0x200, 0x220, 0x240].map(a);
    views.extend(
        buffers
            .into_iter()
            .zip(&raws)
            .map(|(at, dwords)| raw(at, dwords, false)),
    );
    let tables = [
        a(0x980),
        a(0x9a0),
        a(0x9c0),
        a(0x9e0),
        b(0x280),
        b(0x2a0),
        b(0x2c0),
        b(0x2e0),
    ];
    views.extend(
        tables
            .into_iter()
            .zip(&blocks)
            .map(|(at, dwords)| constants(at, dwords)),
    );
    let pictures = [
        a(0x3e0),
        a(0x440),
        a(0x4a0),
        a(0x5a0),
        a(0x660),
        a(0x680),
        a(0x700),
        a(0x8a0),
        a(0x8c0),
        a(0x8e0),
        a(0x900),
        a(0x920),
        b(0x60),
        b(0x80),
        b(0xc0),
        b(0xe0),
        b(0x120),
        b(0x140),
        b(0x180),
        b(0x1a0),
    ];
    views.extend(
        pictures
            .into_iter()
            .zip(screens.iter().cycle())
            .map(|(at, texels)| texture(at, [SIDE, SIDE, 1], TextureView::Single, texels)),
    );
    let Some(outputs) = written(short, &views, (&lists.0, &lists.1), water_rule) else {
        return;
    };
    let stays = |x: u32, y: u32| {
        x + 1 < SIDE && y + 1 < SIDE && !(portals && greatest(&front, x, y) > greatest(&back, x, y))
    };
    for (index, name) in [(4, "transmittance"), (5, "in-scatter")] {
        assert_eq!(left(&outputs[index], stays), Vec::new(), "{short} {name}");
    }
    let fronted = |x, y| x >= SIDE / 2 && stays(x, y);
    assert_eq!(left(&outputs[2], fronted), Vec::new(), "{short} distance");
}

/// The front and back depths of the scene seen from above, four floats a
/// texel: the front's from 0.1 to 0.45 and empty on the left half, the
/// back's from 0.5 to 0.9 and empty on the top quarter.
fn depth_pair(numbers: &mut Numbers) -> (Vec<u8>, Vec<u8>) {
    let mut front = numbers.texels(SIDE * SIDE, 0.1, 0.45);
    let mut back = numbers.texels(SIDE * SIDE, 0.5, 0.9);
    for pixel in 0..SIDE * SIDE {
        let at = usize::try_from(pixel).unwrap() * TEXEL;
        if pixel % SIDE < SIDE / 2 {
            front[at..at + TEXEL].fill(0);
        }
        if pixel / SIDE < SIDE / 4 {
            back[at..at + TEXEL].fill(0);
        }
    }
    (front, back)
}

/// The greatest depth of the four texels a gather at the centre of the
/// pixel `x`, `y` reads, the pixel and those right of and below it, of an
/// image of four floats a texel.
fn greatest(texels: &[u8], x: u32, y: u32) -> f32 {
    [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)]
        .into_iter()
        .map(|(column, row)| {
            let at = usize::try_from(row * SIDE + column).unwrap() * TEXEL;
            f32::from_le_bytes([texels[at], texels[at + 1], texels[at + 2], texels[at + 3]])
        })
        .fold(0.0, f32::max)
}

/// The water's volumetrics seen from above, 6871d6e4b3ac9a10, write
/// every lane's outputs, with the water's own rule and with every
/// program's forms alone, the skips kept.
#[test]
fn from_above_lanes_write_their_outputs_plain() {
    from_above_lanes_write_their_outputs("6871d6e4b3ac9a10", false, true);
    from_above_lanes_write_their_outputs("6871d6e4b3ac9a10", false, false);
}

/// The same for its twin through the volumes' portals only,
/// a10179ab7eda0dc3.
#[test]
fn from_above_lanes_write_their_outputs_through_portals() {
    from_above_lanes_write_their_outputs("a10179ab7eda0dc3", true, true);
    from_above_lanes_write_their_outputs("a10179ab7eda0dc3", true, false);
}
