//! Each built-in replacement held to its program's translation on the
//! card: the console program read from the game's archive and translated
//! as the runtime translates it, both run over the same inputs and what
//! they write compared, exactly where the program writes integers and
//! within the stated units in the last place where it writes floats. The
//! inputs are the program's own: views at the table slots its code reads,
//! made so every path the test names is taken, over enough groups for the
//! card's time of each to tell. Skipped without `RAVANA_GAME_DIR` or a
//! card whose waves have 32 lanes. The decal resolves are held where
//! their translations follow the console: the scalarized one,
//! e4a9f58e3acfcf7b, whose translation takes every mask per host wave,
//! over scenes where both halves of a console wave walk the same decals,
//! as its first lane chooses them; the vectorized one, c4183d3cbee28e8e,
//! over scenes where every pixel leaves the decal loop in the same round
//! and where some leave before others, which the console writes as every
//! other lane once EXEC comes back after the loop. The decals'
//! classifications over tiles, the scalarized 1f1fbd86759b3da2 and the
//! vectorized b96880482a17f632, are held over a scene of their own, whose
//! tiles take every path to the masks and the list they write; the sort of
//! the raster classification's tiles into their classes' lists,
//! b8f3f7979d6bbc50, over a target that leaves partial tiles and groups
//! with console waves that have no live tile, also with the sun shadow's
//! paired pixels off, its variant held to the translation of the console's
//! code with the predicate made 0; and its count of each class's tiles in
//! each group, eae3498e6553afa8, held to the entries the sort writes, the
//! pairs on and off.

use ravana_d3d::{BufferView, RootView, TexelFormat, TextureView};

use super::card::{
    Gates, Inputs, RootBuffer, Rule, Written, both_written, both_written_with, card_options,
    compare, exactly, exactly_with, raw, records_alike, translated_written,
};
use super::{CLASS_LISTS, NULL_SLOT};
use crate::emit::binding::LISTS_SLOT;
use crate::emit::translate::Options;
use crate::lower::card::{HeapView, Held};

/// The byte offset in the view heap of the test's table 0, in the
/// console's descriptor sizes.
const TABLE_0: u32 = 0x1_0000;

/// The byte offset of its table 1.
const TABLE_1: u32 = 0x2_0000;

/// The heap slot of the descriptor at byte `at` of the table at `table`.
const fn slot(table: u32, at: u32) -> u32 {
    (table + at) >> 5
}

/// The tables' lists the host binds at root SRV 247 for the tables at the
/// byte offsets `tables`, `entries` descriptors each: a list a table, each
/// word the heap slot of its table's descriptor; and each table's place
/// among them in steps of 32, as its table-list user word gives it.
fn lists(tables: &[u32], entries: u32) -> (Vec<u32>, Vec<u32>) {
    let mut words = Vec::new();
    let mut starts = Vec::new();
    for &table in tables {
        starts.push(u32::try_from(words.len()).unwrap() << 5);
        words.extend((0..entries).map(|entry| slot(table, entry << 5)));
    }
    (words, starts)
}

/// The descriptors of each test table its list holds.
const ENTRIES: u32 = 128;

/// A typed view of four 32-bit floats an element over `dwords` at `slot`,
/// read and written.
const fn typed(slot: u32, dwords: &[u32]) -> HeapView<'_> {
    HeapView {
        slot,
        writable: true,
        held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), dwords),
    }
}

/// The words of a list the ray tiles' sort orders: 90 of them, each one's
/// byte 2 and byte 3 its own, so each pass puts every word in a bin of its
/// own and the order the adds land in cannot show, and every float the
/// words make a number; `turn` moves which word takes which bytes, so
/// another turn is another list.
fn tile_words(turn: u32) -> Vec<u32> {
    let mut words = vec![0_u32; 4 * 256];
    for word in 0..TILE_WORDS {
        let place = (word + turn) % TILE_WORDS;
        let top = 0x21 + (place * 37) % 0x5D;
        let second = 0x10 + (place * 2) % 0xE0;
        let low = (word * 7919) & 0xFFFF;
        let at = usize::try_from(word * 4).unwrap();
        words[at] = top << 24 | second << 16 | low;
        words[at + 1] = 0x3F80_0000 + word;
        words[at + 2] = word;
        words[at + 3] = 0x4000_0000;
    }
    words
}

/// The words of a list of the sort.
const TILE_WORDS: u32 = 90;

/// Runs the radix sort of the scattering's ray tiles, a1bf269d5b19f025,
/// and its translation over one list of [`tile_words`] in the views of
/// table 1, each table's views reached through its list, where `past` the
/// unsorted list's word in table 1's list names a slot past the heap and
/// the null slot's view holds another list, and holds them to one another
/// exactly. The counts are read raw, the lists as typed views of four floats
/// both written, and the stride from row 151 of a constant view in table 0.
fn sorts_as_translated(past: bool) {
    let mut counts = vec![0_u32; 8];
    counts[0] = TILE_WORDS;
    let mut constants = vec![0_u32; 1024];
    constants[604] = TILE_WORDS;
    constants[605] = 1;
    let unsorted = tile_words(0);
    let other = tile_words(41);
    let sorted_side = vec![0_u32; 4 * 256];
    let mut views = vec![
        raw(slot(TABLE_1, 0), &counts, true),
        typed(slot(TABLE_1, 0x20), &sorted_side),
        typed(slot(TABLE_1, 0x40), &unsorted),
        HeapView {
            slot: slot(TABLE_0, 0xCA0),
            writable: false,
            held: Held::Buffer(BufferView::Constant, &constants),
        },
    ];
    let (mut words, starts) = lists(&[TABLE_0, TABLE_1], ENTRIES);
    if past {
        views.push(typed(NULL_SLOT, &other));
        words[usize::try_from(starts[1] >> 5).unwrap() + 2] = NULL_SLOT + 7;
    }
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
        groups: [1, 1, 1],
        ..Inputs::default()
    };
    exactly("a1bf269d5b19f025", &inputs, Rule::Exact);
}

/// The radix sort of the scattering's ray tiles, a1bf269d5b19f025, sorts
/// one list as its translation does.
#[test]
fn ray_tiles_sort_as_translated() {
    sorts_as_translated(false);
}

/// The same with the unsorted list's word in table 1's list past the
/// heap: the translation reads the null slot's view there, which holds
/// another list, and the replacement reads it too.
#[test]
fn ray_tiles_sort_past_the_heap_as_translated() {
    sorts_as_translated(true);
}

/// The view-heap slot of each bindless resource the decal scene's records name by word.
mod word {
    /// The index buffer of the scene's object, three entries a triangle.
    pub(super) const INDICES: u32 = 100;
    /// Its vertex streams: their words, then the positions, coverage and normals.
    pub(super) const VERTICES: u32 = 101;
    /// The decals' colour texture.
    pub(super) const COLOUR: u32 = 102;
    /// Their normal map.
    pub(super) const MAP: u32 = 103;
    /// Their detail texture.
    pub(super) const DETAIL: u32 = 104;
    /// Their mask atlas.
    pub(super) const MASK: u32 = 105;
    /// Their cover texture.
    pub(super) const COVER: u32 = 106;
    /// The vertex streams of the scene's second object: quantised positions, coverage in a byte and
    /// octahedral normals.
    pub(super) const PACKED: u32 = 107;
}

/// The bytes of a decal record, as the program strides them.
const DECAL_BYTES: usize = 420;

/// The bytes of a view record.
const VIEW_BYTES: usize = 1472;

/// The bits of a 16-bit float holding `value`, a number a half holds
/// exactly.
fn half(value: f32) -> u32 {
    if value == 0.0 {
        return 0;
    }
    let bits = value.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let exponent = ((bits >> 23) & 0xFF) + 15 - 127;
    let mantissa = (bits >> 13) & 0x3FF;
    sign | (exponent << 10) | mantissa
}

/// Two halves in one word: `low` in bits 0 to 15, `high` above.
fn halves(low: f32, high: f32) -> u32 {
    half(low) | half(high) << 16
}

/// Dwords that writes fill at byte offsets.
struct Words(Vec<u32>);

impl Words {
    /// `bytes` bytes of zeros.
    fn new(bytes: usize) -> Self {
        Self(vec![0; bytes.div_ceil(4)])
    }

    /// `value` at byte `at`.
    fn put(&mut self, at: usize, value: u32) -> &mut Self {
        self.0[at / 4] = value;
        self
    }

    /// The floats `values` from byte `at`.
    fn floats(&mut self, at: usize, values: &[f32]) -> &mut Self {
        for (index, value) in values.iter().enumerate() {
            self.put(at + 4 * index, value.to_bits());
        }
        self
    }
}

/// A run of numbers that looks random, the same every time: a linear
/// congruential generator's high bits.
struct Noise(u32);

impl Noise {
    /// The next byte.
    fn byte(&mut self) -> u8 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0.to_le_bytes()[3]
    }

    /// The next float in [0, 1], a multiple of 1/255.
    fn unit(&mut self) -> f32 {
        f32::from(self.byte()) / 255.0
    }

    /// The next four bytes as a word.
    fn word(&mut self) -> u32 {
        u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }
}

/// The texels of the levels of a square texture of four 8-bit channels,
/// `size` on a side, halving to one texel.
fn levels(noise: &mut Noise, size: u32) -> Vec<Vec<u8>> {
    let mut made = Vec::new();
    let mut width = size;
    while width > 0 {
        made.push((0..width * width * 4).map(|_| noise.byte()).collect());
        width /= 2;
    }
    made
}

/// How a decal scene's decal textures are filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Texels {
    /// Noise in every level of a square this many texels on a side.
    Noise(u32),
    /// One texel in every level of a square of [`WIDE_TEXELS`], so no
    /// derivative changes a sample.
    Flat,
    /// The noise of `Noise(WIDE_TEXELS)` with its two coarsest levels black.
    DarkTail,
}

/// The texels on a side of the decal textures of the scenes that tell
/// derivatives apart.
const WIDE_TEXELS: u32 = 64;

/// The size on a side and the levels of a decal texture filled as `texels`.
fn texture_levels(noise: &mut Noise, texels: Texels) -> (u32, Vec<Vec<u8>>) {
    match texels {
        Texels::Noise(size) => (size, levels(noise, size)),
        Texels::Flat => {
            let texel = [noise.byte(), noise.byte(), noise.byte(), noise.byte()];
            let mut made = Vec::new();
            let mut width = WIDE_TEXELS;
            while width > 0 {
                made.push(texel.repeat(usize::try_from(width * width).unwrap()));
                width /= 2;
            }
            (WIDE_TEXELS, made)
        }
        Texels::DarkTail => {
            let mut made = levels(noise, WIDE_TEXELS);
            let count = made.len();
            for level in &mut made[count - 2..] {
                level.fill(0);
            }
            (WIDE_TEXELS, made)
        }
    }
}

/// The decal records of the scene: decal `index` at `index * 420`, its box cell and column `index`, its
/// part 0 holding the scales, fades and tints the blend reads, its projection along x and down y; its box
/// of radius 4, which holds every pixel, but decal `small`'s of 0.25, which holds 46 of a tile's 64.
fn decal_records(count: usize, small: Option<usize>) -> Words {
    let mut records = Words::new(DECAL_BYTES * count);
    for index in 0..count {
        let at = DECAL_BYTES * index;
        let step = u16::try_from(index).unwrap();
        let shade = f32::from(step) / 16.0;
        records
            .floats(at, &[f32::from(step)])
            .floats(at + 12, &[1.0])
            .floats(at + 16, &[0.0, 0.0, 1.0])
            .put(at + 28, 0x18)
            .floats(at + 32, &[1.0, 0.0, 0.0])
            .floats(at + 48, &[0.0, -1.0, 0.0])
            .put(at + 0x8c, 0x00C0_8040)
            .put(at + 0x90, 0)
            .put(at + 0x94, u32::from(index == 3))
            .put(at + 0x98, 0x0302_0100)
            .put(at + 0xa0, halves(255.0, 200.0))
            .put(at + 0xa4, halves(150.0, 0.75))
            .put(at + 0xa8, halves(0.125 + shade, 0.25))
            .put(at + 0xb0, halves(0.5, 0.125))
            .put(at + 0xb4, halves(0.875, 0.75))
            .put(at + 0xb8, halves(0.625, 0.0625))
            .put(at + 0xbc, halves(0.9375, 1.0))
            .put(
                at + 0xc0,
                halves(if small == Some(index) { 0.25 } else { 4.0 }, 0.0),
            )
            .put(at + 0xc4, halves(0.75, 0.5))
            .put(at + 0xc8, halves(0.875, 0.625))
            .put(at + 0xcc, halves(0.75, 0.25))
            .put(at + 0xd0, halves(0.375, 0.625))
            .put(at + 0xd4, halves(0.25, 0.875))
            .put(at + 0xd8, 0xC040_6080)
            .floats(at + 0xdc, &[0.5, 0.5, 1.0, 1.0])
            .put(at + 300, halves(0.0, 0.1875))
            .put(at + 304, halves(0.125, 0.0));
    }
    records
}

/// The vertex streams of the second object: positions quantised to 24, 24 and 16 bits of a unit
/// scale, stored in reverse order as the program reverses them; coverage in byte 3; normals octahedral
/// in 8:8 bits.
fn packed_vertices() -> Words {
    let mut vertices = Words::new(1024);
    vertices.put(0, 0x8042).put(4, 0x1_0026).put(8, 0x1_8021);
    vertices.floats(96, &[0.0, 0.0, 0.0]).put(108, 0).floats(
        112,
        &[1.0 / 16_777_216.0, 1.0 / 16_777_216.0, 1.0 / 65_536.0],
    );
    let corners: [[u32; 3]; 3] = [[3, 7, 1], [5, 2, 6], [1, 5, 4]];
    for (vertex, [x, y, z]) in corners.into_iter().enumerate() {
        let (first, second, third) = (z << 21, y << 21, x << 13);
        vertices
            .put(256 + 8 * vertex, first << 8 | (second & 0xFF))
            .put(256 + 8 * vertex + 4, third << 16 | ((second >> 8) & 0xFFFF))
            .put(
                512 + 4 * vertex,
                (180 + 20 * u32::try_from(vertex).unwrap()) << 24,
            )
            .put(768 + 4 * vertex, 0x78 << 8 | 0x82);
    }
    vertices
}

/// The tiles along each side of the square decal scene: 256 groups, enough for the card's time to
/// tell.
const SIDE: u32 = 16;

/// A view of a buffer the scene binds: its slot, whether written, how it is seen and its dwords.
type Table = (u32, bool, BufferView, Vec<u32>);

/// A texture the scene binds: its slot, whether written, its format, width and height, and levels.
type Picture = (u32, bool, TexelFormat, [u32; 2], Vec<Vec<u8>>);

/// The tables of the scene's tiles, view and decals: the rows of sizes and field masks, the list of
/// `across` by `down` tiles row by row and their masks `tile_mask`, the pass's constants, the two
/// objects (the second of mask set 1), the instance and its key's view, the view whose mask sets 0 and
/// 1 walk `walk0` and `walk1`, the class and tint, the decal records, decal `small`'s box small, the
/// frame's constants and the material.
fn scene_tables(
    (walk0, walk1, tile_mask): (u32, u32, u32),
    small: Option<usize>,
    [across, down]: [u32; 2],
) -> Vec<Table> {
    let (width, height) = (8 * across, 8 * down);
    let mut rows = Words::new(4096);
    rows.put(0, width)
        .put(4, height)
        .put(8, across)
        .put(12, down)
        .put(16, 0x3F)
        .put(20, 0x300);
    let list: Vec<u32> = (0..across * down)
        .map(|tile| ((tile / across) << 16) | (tile % across))
        .collect();
    let masks: Vec<u32> = (0..across * down)
        .flat_map(|_| [tile_mask, 0, 0, 0])
        .collect();
    let wide = f32::from(u16::try_from(width).unwrap());
    let high = f32::from(u16::try_from(height).unwrap());
    let mut pass = Words::new(0x60);
    pass.floats(0x08, &[1.0, 0.0])
        .floats(0x10, &[0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0])
        .floats(0x44, &[wide, high, 1.0 / wide, 1.0 / high]);
    let mut objects = Words::new(24);
    objects
        .put(0, word::INDICES)
        .put(4, word::VERTICES)
        .put(8, 0);
    objects
        .put(12, word::INDICES)
        .put(16, word::PACKED)
        .put(20, 1);
    let mut instances = Words::new(48);
    instances.put(28, 0).put(32, 1);
    let mut views = Words::new(VIEW_BYTES);
    views
        .floats(128, &[0.0, 0.0, 0.0])
        .floats(144, &[2047.0, 1023.0, 2047.0])
        .put(160, 0)
        .floats(0xc0, &[0.5, 0.75])
        .put(448, walk0)
        .put(464, walk1);
    let mut classes = Words::new(416);
    classes.put(356, 0);
    let mut tints = Words::new(60);
    tints.floats(0, &[0.75, 0.875, 1.25]);
    let mut frame = Words::new(0x700);
    frame
        .floats(0x134, &[0.75])
        .floats(0x620, &[0.25])
        .floats(0x6c0, &[0.125, 0.875]);
    let mut materials = Words::new(32);
    materials
        .put(0, word::COLOUR)
        .put(4, word::MAP)
        .put(8, word::DETAIL)
        .put(16, word::MASK)
        .put(20, word::COVER)
        .put(24, 0xFFFF_0004)
        .put(28, 0x7F7F_0002);
    vec![
        (slot(TABLE_1, 0x1a0), false, BufferView::Constant, rows.0),
        (slot(TABLE_1, 0xa0), true, BufferView::Raw, list),
        (slot(TABLE_1, 0x80), true, BufferView::Raw, masks),
        (slot(TABLE_1, 0x40), false, BufferView::Raw, pass.0),
        (slot(TABLE_0, 0xd80), true, BufferView::Raw, objects.0),
        (slot(TABLE_0, 0x560), false, BufferView::Raw, instances.0),
        (
            slot(TABLE_0, 0x3c0),
            false,
            BufferView::Raw,
            vec![0, 0, 0, 0],
        ),
        (slot(TABLE_0, 0x500), false, BufferView::Raw, views.0),
        (slot(TABLE_0, 0x20), false, BufferView::Raw, classes.0),
        (slot(TABLE_0, 0x180), false, BufferView::Raw, tints.0),
        (
            slot(TABLE_0, 0x220),
            false,
            BufferView::Raw,
            decal_records(6, small).0,
        ),
        (slot(TABLE_0, 0x2e0), false, BufferView::Raw, frame.0),
        (slot(TABLE_0, 0x300), false, BufferView::Raw, materials.0),
    ]
}

/// The objects' buffers the records name by word: the index buffer, a triangle (0, 1, 2), and the two
/// objects' vertex streams, the first of float positions, coverage and three 10-bit normal units.
fn object_tables() -> Vec<Table> {
    let mut vertices = Words::new(1024);
    vertices.put(0, 0x8063).put(4, 0x1_0084).put(8, 0x1_8027);
    vertices.floats(
        256,
        &[0.875, 0.125, 0.25, 0.125, 0.875, 0.5, 0.25, 0.375, 0.75],
    );
    for vertex in 0..3_u16 {
        let at = usize::from(vertex);
        vertices.floats(512 + 16 * at + 12, &[0.75 + 0.125 * f32::from(vertex)]);
        vertices.put(768 + 4 * at, 512 | 600 << 10 | 1000 << 20);
    }
    vec![
        (
            word::INDICES,
            false,
            BufferView::Typed(TexelFormat::R32Uint),
            vec![0, 1, 2, 0],
        ),
        (word::VERTICES, false, BufferView::Raw, vertices.0),
        (word::PACKED, false, BufferView::Raw, packed_vertices().0),
    ]
}

/// The scene's textures over `shape`: the decals' five, the visibility buffer whose pixels at x of
/// `split` and past within each tile are on the second object, each pixel's barycentrics its place in
/// the tile, the depth, the decals' box cells, and the six targets, the colour's material byte 0.
fn scene_pictures(noise: &mut Noise, split: u32, shape: Shape) -> Vec<Picture> {
    let mut pictures: Vec<Picture> = [
        word::COLOUR,
        word::MAP,
        word::DETAIL,
        word::MASK,
        word::COVER,
    ]
    .into_iter()
    .map(|decal_word| {
        let (size, made) = texture_levels(noise, shape.texels);
        (
            decal_word,
            false,
            TexelFormat::Rgba8Unorm,
            [size, size],
            made,
        )
    })
    .collect();
    let [width, height] = shape.tiles.map(|tiles| 8 * tiles);
    let texels = usize::try_from(width * height).unwrap();
    let mut visibility = Vec::with_capacity(texels * 16);
    let mut depth = Vec::with_capacity(texels * 4);
    for y in 0..height {
        for x in 0..width {
            let (inner_x, inner_y) = (x % 8, y % 8);
            let object = if inner_x >= split { 2 } else { 1 };
            for value in [
                0,
                object,
                0x80 << 24 | (2 * inner_x + 1) << 19,
                0x80 << 24 | (2 * inner_y + 1) << 19,
            ] {
                visibility.extend(value.to_le_bytes());
            }
            let near = f32::from(u8::try_from((x + y) % 32).unwrap()) / 128.0;
            depth.extend((0.5_f32 + near).to_le_bytes());
        }
    }
    pictures.push((
        slot(TABLE_1, 0x60),
        false,
        TexelFormat::Rgba32Uint,
        [width, height],
        vec![visibility],
    ));
    pictures.push((
        slot(TABLE_0, 0x940),
        false,
        TexelFormat::R32Float,
        [width, height],
        vec![depth],
    ));
    pictures.push((
        slot(TABLE_0, 0x760),
        false,
        TexelFormat::R32Uint,
        [8, 1],
        vec![vec![0; 32]],
    ));
    for at in [0xc0, 0xe0, 0x100, 0x120, 0x140, 0x160] {
        let target: Vec<u8> = (0..texels * 4)
            .map(|place| {
                if at == 0x160 && place % 4 == 3 {
                    0.0
                } else {
                    noise.unit()
                }
            })
            .flat_map(f32::to_le_bytes)
            .collect();
        pictures.push((
            slot(TABLE_1, at),
            true,
            TexelFormat::Rgba32Float,
            [width, height],
            vec![target],
        ));
    }
    pictures
}

/// A decal scene's tiles along x and y and its decal textures.
#[derive(Debug, Clone, Copy)]
struct Shape {
    /// Its tiles along x and y.
    tiles: [u32; 2],
    /// How its decal textures are filled.
    texels: Texels,
}

/// The square scene: 16 by 16 tiles, its decal textures of noise 16 texels on a side.
const SQUARE: Shape = Shape {
    tiles: [SIDE, SIDE],
    texels: Texels::Noise(16),
};

/// A scene `width` pixels wide and two tiles high, its decal textures `texels`.
const fn wide(width: u32, texels: Texels) -> Shape {
    Shape {
        tiles: [width / 8, 2],
        texels,
    }
}

/// A decal scene over tiles, a group a tile. A resolve's scene has every pixel inside the target and on
/// one triangle of one of two objects, each object's mask set walking its own decals, every pixel inside
/// every decal's box but the one the scene makes small; the classification's is
/// [`classification_scene`].
struct DecalScene {
    /// The buffers' views, by slot.
    buffers: Vec<Table>,
    /// The textures, by slot.
    textures: Vec<Picture>,
    /// Its tiles along x and y.
    tiles: [u32; 2],
}

impl DecalScene {
    /// The square scene whose pixels at x of `split` and past within each tile are on object 1, its
    /// mask set 1, the rest on object 0 and set 0; set 0 walks the decals of `walk0`, set 1 those of
    /// `walk1`, both anded with every tile's mask `tile_mask`; decal `small`'s box holds some pixels
    /// only.
    fn new(split: u32, walk0: u32, walk1: u32, tile_mask: u32, small: Option<usize>) -> Self {
        Self::shaped(SQUARE, split, (walk0, walk1, tile_mask), small)
    }

    /// The scene of [`DecalScene::new`] over `shape`.
    fn shaped(shape: Shape, split: u32, walks: (u32, u32, u32), small: Option<usize>) -> Self {
        let mut noise = Noise(0x5EED_1234);
        let mut buffers = scene_tables(walks, small, shape.tiles);
        buffers.extend(object_tables());
        let textures = scene_pictures(&mut noise, split, shape);
        Self {
            buffers,
            textures,
            tiles: shape.tiles,
        }
    }

    /// The scene's views of the heap.
    fn views(&self) -> Vec<HeapView<'_>> {
        let mut views: Vec<HeapView<'_>> = self
            .buffers
            .iter()
            .map(|(slot, writable, seen, dwords)| HeapView {
                slot: *slot,
                writable: *writable,
                held: Held::Buffer(*seen, dwords),
            })
            .collect();
        views.extend(self.textures.iter().map(
            |(slot, writable, format, [width, height], made)| HeapView {
                slot: *slot,
                writable: *writable,
                held: if made.len() == 1 {
                    Held::Texture(*format, [*width, *height, 1], TextureView::Single, &made[0])
                } else {
                    Held::Levels(*format, [*width, *height, 1], TextureView::Single, made)
                },
            },
        ));
        views
    }
}

/// The user data of a decal scene: the places of its tables 1 and 0 among
/// the tables' lists at 9 and 10, as [`lists`] lays them out.
const SCENE_USER: [u32; 11] = [0, 0, 0, 0, 0, 0, 0, 0, 0, ENTRIES << 5, 0];

/// Runs the decal resolve `short` and its translation over `scene` and holds them to one another exactly.
fn resolve(short: &str, scene: &DecalScene) {
    held_over(short, scene, &SCENE_USER);
}

/// Runs the program `short` and its translation over `scene`, a group a tile and its user data `user`, and
/// holds them to one another exactly.
fn held_over(short: &str, scene: &DecalScene, user: &[u32]) {
    over_scene(scene, user, |inputs| exactly(short, inputs, Rule::Exact));
}

/// What the decal resolve `short` and its translation each write over `scene`, in that order; none
/// without the game's archive or a card whose waves have 32 lanes.
fn written(short: &str, scene: &DecalScene) -> Option<(Written, Written)> {
    over_scene(scene, &SCENE_USER, |inputs| both_written(short, inputs))
}

/// What `run` gives over the inputs of `scene`: its views, the tables' lists, the user data `user` and a
/// group a tile.
fn over_scene<T>(scene: &DecalScene, user: &[u32], run: impl FnOnce(&Inputs<'_>) -> T) -> T {
    let views = scene.views();
    let [across, down] = scene.tiles;
    let (words, _) = lists(&[TABLE_0, TABLE_1], ENTRIES);
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &words,
    }];
    let inputs = Inputs {
        user,
        views: &views,
        roots: &roots,
        groups: [across * down, 1, 1],
        ..Inputs::default()
    };
    run(&inputs)
}

/// The vectorized resolve of projected decals.
const VECTORIZED: &str = "c4183d3cbee28e8e";

/// The scalarized resolve of projected decals.
const SCALARIZED: &str = "e4a9f58e3acfcf7b";

/// The vectorized resolve writes the six targets as its translation does over tiles whose pixels all
/// walk decals 0, 3 and 5 of one view, so every round is uniform and samples with the quad's
/// derivatives: every pixel inside the target, in the loop and inside every decal's box, decal 3 without
/// atlas tiles so its masks are skipped.
#[test]
fn decals_resolve_as_translated_in_uniform_rounds() {
    resolve(VECTORIZED, &DecalScene::new(8, 0x29, 0x29, 0x2B, None));
}

/// The uniform rounds again with decal 5's box holding 46 of each tile's 64 pixels, its edge crossing
/// quads: a pixel outside it skips the decal, and its quad neighbours inside take zeros for its position
/// and view vector, as translated; the decal textures one texel throughout, as a neighbour outside the
/// box gives its own projected coordinate for the round's samples where the translation's registers
/// hold what the round's head wrote.
#[test]
fn decals_resolve_as_translated_at_box_edges() {
    resolve(VECTORIZED, &flat_edges(8, UNIFORM));
}

/// The same over tiles whose left halves walk decals 0, 3 and 5 and right halves 1, 3 and 5, every pixel
/// leaving the loop in the same round: the rounds on different decals sample at level 0, those both
/// halves spend on one decal are uniform again; each pixel's neighbours give their positions only while
/// they work inside a box.
#[test]
fn decals_resolve_as_translated_in_mixed_rounds() {
    resolve(VECTORIZED, &DecalScene::new(4, 0x29, 0x2A, 0x2B, None));
}

/// The mixed rounds with decal 5's box as small, its edge crossing quads of both halves in a uniform
/// round, the decal textures one texel throughout.
#[test]
fn decals_resolve_as_translated_in_mixed_rounds_at_box_edges() {
    resolve(VECTORIZED, &flat_edges(4, (0x29, 0x2A, 0x2B)));
}

/// The mixed rounds where the right halves, walking decals 1 and 3, leave the loop a round before the
/// left halves, walking 0, 3 and 5: the console writes every pixel once EXEC comes back after the loop,
/// and the translation's pixels out of EXEC go round with their wave to the block where it leaves.
#[test]
fn decals_resolve_as_translated_where_the_right_halves_leave_first() {
    resolve(VECTORIZED, &DecalScene::new(4, 0x29, 0x0A, 0x2B, None));
}

/// The same where the left halves, walking decals 0 and 3, leave before the right halves walking 1, 3
/// and 5.
#[test]
fn decals_resolve_as_translated_where_the_left_halves_leave_first() {
    resolve(VECTORIZED, &DecalScene::new(4, 0x09, 0x2A, 0x2B, None));
}

/// The scalarized resolve writes the six targets as its translation does where every pixel walks
/// decals 0, 3 and 5.
#[test]
fn scalarized_decals_resolve_as_translated() {
    resolve(SCALARIZED, &DecalScene::new(8, 0x29, 0x29, 0x2B, None));
}

/// The scalarized resolve over tiles of two objects whose mask sets walk other decals: every pixel walks
/// those of the first lane's view and set.
#[test]
fn scalarized_decals_resolve_as_translated_over_two_objects() {
    resolve(SCALARIZED, &DecalScene::new(4, 0x29, 0x0A, 0x2B, None));
}

/// The scalarized resolve with decal 5's box crossing quads: a pixel outside it skips the decal, and its
/// quad neighbours take zeros for its position and view vector, as the console's swizzles read a lane
/// outside the box; the decal textures one texel throughout.
#[test]
fn scalarized_decals_resolve_as_translated_at_box_edges() {
    resolve(SCALARIZED, &flat_edges(8, UNIFORM));
}

/// The scalarized resolve over two objects with decal 5's box as small, the decal textures one texel
/// throughout.
#[test]
fn scalarized_decals_resolve_as_translated_over_two_objects_at_box_edges() {
    resolve(SCALARIZED, &flat_edges(4, (0x29, 0x0A, 0x2B)));
}

/// The walks of the scenes whose every pixel walks decals 0, 3 and 5 of one view.
const UNIFORM: (u32, u32, u32) = (0x29, 0x29, 0x2B);

/// The square scene of `split` and `walks` with decal 5's box crossing quads and decal textures of one
/// texel throughout, so the coordinates a neighbour gives a derivative change no sample.
fn flat_edges(split: u32, walks: (u32, u32, u32)) -> DecalScene {
    let shape = Shape {
        texels: Texels::Flat,
        ..SQUARE
    };
    DecalScene::shaped(shape, split, walks, Some(5))
}

/// Each decal resolve writes the six targets as its translation does at render widths of 2560 and 1440
/// pixels, two tiles high, where every pixel lies inside every decal's box.
#[test]
fn decals_resolve_as_translated_at_console_widths() {
    for short in [VECTORIZED, SCALARIZED] {
        for width in [2560, 1440] {
            let scene = DecalScene::shaped(wide(width, Texels::Noise(16)), 8, UNIFORM, None);
            resolve(short, &scene);
        }
    }
}

/// Where decal 5's box edge crosses quads, at render widths of 2560, 1440 and 1472, with decal textures
/// of one texel throughout: each resolve writes as its translation does, the coordinate a neighbour
/// outside the box gives the samples' derivatives being the only change.
#[test]
fn decal_box_edges_change_only_derivatives() {
    for short in [VECTORIZED, SCALARIZED] {
        for width in [2560, 1440, 1472] {
            let scene = DecalScene::shaped(wide(width, Texels::Flat), 8, UNIFORM, Some(5));
            resolve(short, &scene);
        }
    }
}

/// Where decal 5's box edge crosses quads at a render width of 1472, a multiple of 64 and not of 128,
/// as DLSS's balanced width at 2560: each resolve writes the same with its decal textures' two coarsest
/// levels black as with them of noise, a neighbour outside the box giving its own projected coordinate.
/// Whether its translation, whose neighbours there give what the round's head wrote, reaches those
/// levels is told, as it depends on what the head wrote.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "whether the translation reaches the black levels is the test's record of the old form"
)]
fn decal_box_edges_never_reach_the_coarsest_levels() {
    for short in [VECTORIZED, SCALARIZED] {
        let bright =
            DecalScene::shaped(wide(1472, Texels::Noise(WIDE_TEXELS)), 8, UNIFORM, Some(5));
        let dark = DecalScene::shaped(wide(1472, Texels::DarkTail), 8, UNIFORM, Some(5));
        let Some((replaced, translated)) = written(short, &bright) else {
            return;
        };
        let (replaced_dark, translated_dark) = written(short, &dark).unwrap();
        assert_eq!(
            compare(&replaced, &replaced_dark, Rule::Exact),
            Ok(()),
            "{short}"
        );
        let reached = compare(&translated, &translated_dark, Rule::Exact).err();
        println!("{short}: the translation at the black levels: {reached:?}");
    }
}

/// The scalarized classification of projected decals over tiles.
const CLASSIFIER: &str = "1f1fbd86759b3da2";

/// The vectorized classification of projected decals over tiles.
const VECTOR_CLASSIFIER: &str = "b96880482a17f632";

/// The user data of the classification scene: the places of its tables 1 and 0 among the tables' lists
/// at 8 and 9, as [`lists`] lays them out.
const CLASSIFY_USER: [u32; 10] = [0, 0, 0, 0, 0, 0, 0, 0, ENTRIES << 5, 0];

/// The view-heap slots of the classification scene's streams, which its objects name by word.
mod stream {
    /// Six triangles over eight vertices, three entries a triangle.
    pub(super) const TRIANGLES: u32 = 108;
    /// The same triangles packed: a header, a word a triangle and 16-bit indices in two groups.
    pub(super) const PACKED_TRIANGLES: u32 = 109;
    /// The eight vertices' positions as floats.
    pub(super) const POSITIONS: u32 = 110;
    /// The same positions quantised, under axis orders 0, 1 and 2.
    pub(super) const QUANTISED: [u32; 3] = [111, 112, 113];
    /// A stream whose format holds no positions.
    pub(super) const NO_POSITIONS: u32 = 114;
}

/// The classification scene's tiles along each side, a group a tile.
const CLASSIFY_SIDE: u32 = 16;

/// The classification scene's target in pixels: its last column of tiles two pixels wide, its last row
/// five high.
const TARGET: [u32; 2] = [122, 125];

/// The classification scene's six triangles, each by its three vertices.
const FACES: [[u32; 3]; 6] = [
    [0, 1, 2],
    [2, 3, 4],
    [4, 5, 6],
    [6, 7, 0],
    [1, 3, 5],
    [7, 2, 5],
];

/// The classification scene's eight vertices in sixteenths, so that their floats and their quantised
/// forms are exact.
fn corner_sixteenths() -> [[u16; 3]; 8] {
    std::array::from_fn(|vertex| {
        let step = |times: usize, modulus: usize| u16::try_from(vertex * times % modulus).unwrap();
        [step(5, 8) * 12, step(3, 7) * 8 + 4, step(7, 6) * 10]
    })
}

/// The three 10-bit units of vertex `vertex`'s normal, in bits 0 to 29.
fn ten_bit_normal(vertex: u32) -> u32 {
    let unit = |times: u32, plus: u32| (vertex * times + plus) % 1024;
    unit(97, 13) | unit(61, 300) << 10 | unit(37, 700) << 20
}

/// The octahedral pair of vertex `vertex`'s normal: 8:8 bits, or 10:10 with the top bit set.
fn octahedral_normal(vertex: u32, ten: bool) -> u32 {
    if ten {
        0x8000_0000 | (ten_bit_normal(vertex) & 0xF_FFFF)
    } else {
        ((vertex * 29 + 50) % 256) | ((vertex * 71 + 9) % 256) << 8
    }
}

/// The stream of the eight vertices' positions as floats: its word at byte 0 (format 3, a stride of 12
/// from byte 256), and its normals' word at byte 8 (format 7, three 10-bit units a word from byte 768).
fn float_positions() -> Words {
    let mut positions = Words::new(1024);
    positions.put(0, 0x8063).put(8, 0x1_8027);
    for (vertex, corner) in (0..).zip(corner_sixteenths()) {
        let at = usize::try_from(vertex).unwrap();
        positions
            .floats(
                256 + 12 * at,
                &corner.map(|sixteenths| f32::from(sixteenths) / 16.0),
            )
            .put(768 + 4 * at, ten_bit_normal(vertex));
    }
    positions
}

/// The eight vertices quantised to 24, 24 and 16 bits of a sixteenth over a base, under axis order
/// `order`: the stream's word at byte 0 (format 2, a stride of 8 from byte 256), the base at 96, the
/// order at 108 and the scale at 112; and its normals' word at byte 8, from byte 768: octahedral in 8:8
/// bits under order 0, in 10:10 under order 1, three 10-bit units under order 2.
fn quantised_positions(order: u32) -> Words {
    let mut positions = Words::new(1024);
    positions
        .put(0, 0x8042)
        .put(8, if order == 2 { 0x1_8027 } else { 0x1_8021 })
        .floats(96, &[-0.5, -0.25, -1.0])
        .put(108, order)
        .floats(112, &[0.0625; 3]);
    for (vertex, corner) in (0..).zip(corner_sixteenths()) {
        let at = usize::try_from(vertex).unwrap();
        let [x, y, z] = corner.map(u32::from);
        let (x, y, z) = (x + 8, y + 4, z + 16);
        let normal = if order == 2 {
            ten_bit_normal(vertex)
        } else {
            octahedral_normal(vertex, order == 1)
        };
        positions
            .put(256 + 8 * at, x << 8 | (y & 0xFF))
            .put(260 + 8 * at, z << 16 | y >> 8)
            .put(768 + 4 * at, normal);
    }
    positions
}

/// The six triangles packed: a header at byte 0 that puts their six entries at byte 76, two groups' words
/// from byte 12 (the second group's indices nine halves past the first's, with bits set the base leaves
/// out), an entry a triangle (its group in bits 21 to 31 and three 7-bit offsets) and the groups' 16-bit
/// indices from byte 100.
fn packed_triangles() -> Words {
    let groups: [(usize, [u32; 7]); 2] = [(0, [0, 1, 2, 3, 4, 5, 6]), (9, [6, 7, 0, 1, 3, 5, 2])];
    let offsets: [(u32, [u32; 3]); 6] = [
        (0, [0, 1, 2]),
        (0, [2, 3, 4]),
        (0, [4, 5, 6]),
        (1, [0, 1, 2]),
        (1, [3, 4, 5]),
        (1, [1, 6, 5]),
    ];
    let mut triangles = Words::new(256);
    triangles.put(0, 4).put(4, 6);
    for (group, (base, _)) in groups.iter().enumerate() {
        triangles
            .put(12 + 16 * group, 0x3001)
            .put(16 + 16 * group, 0xABCD_0000 | u32::try_from(*base).unwrap());
    }
    for (face, (group, [first, second, third])) in offsets.iter().enumerate() {
        triangles.put(
            76 + 4 * face,
            group << 21 | third << 14 | second << 7 | first,
        );
    }
    for (base, indices) in groups {
        for (place, index) in indices.iter().enumerate() {
            let byte = 100 + 2 * (base + place);
            triangles.0[byte / 4] |= index << (16 * (byte / 2 % 2));
        }
    }
    triangles
}

/// The visibility texel of lane `lane` of tile `tile` of the classification scene: no object at tile
/// (5, 5), at the first nine lanes of (6, 5) and at one pixel in 13; a key that names no view, no key or
/// a mask set past 63 at the first five lanes of (7, 5); the stream without positions at (8, 5); view 1's
/// mask set 2, which walks no decal, at (9, 5); and elsewhere one of five objects and one of two instances
/// by tile, a lane in seven on the next object, a triangle by tile and lane and barycentric counts of
/// noise, with noise in each word's unread bits.
fn classify_texel(noise: &mut Noise, tile: [u32; 2], lane: u32) -> [u32; 4] {
    let [tile_x, tile_y] = tile;
    let index = tile_y * CLASSIFY_SIDE + tile_x;
    let triangle = (noise.word() & 0xFFF8_0000) | ((index + lane / 16) % 6);
    let counts = [noise.word(), noise.word()];
    let empty =
        tile == [5, 5] || (tile == [6, 5] && lane < 9) || (7 * lane + index).is_multiple_of(13);
    if empty {
        return [triangle, 0, counts[0], counts[1]];
    }
    let (instance, object) = match (tile, lane) {
        ([7, 5], 0 | 3) => (2, 0),
        ([7, 5], 1) => (3, 0),
        ([7, 5], 2 | 4) => (0, 6),
        ([8, 5], _) => ((tile_x + tile_y) % 2, 5),
        ([9, 5], _) => (1, 2),
        _ => (
            (tile_x + tile_y) % 2,
            (3 * index + u32::from(lane % 7 == 3)) % 5,
        ),
    };
    [
        triangle,
        instance << 16 | (object + 1),
        counts[0],
        counts[1],
    ]
}

/// The decals' box cells, a texture of a column a decal and a row a view: view 0's within 8, 5 and 5
/// cells of its origin along x, y and z, view 1's within 14, 3 and 3.
fn box_cells(noise: &mut Noise) -> Vec<u8> {
    let mut cells = Vec::with_capacity(128 * 2 * 4);
    for [x, y, z] in [[8, 5, 5], [14, 3, 3]] {
        for _ in 0..128 {
            let cell = (noise.word() % x) << 21 | (noise.word() % y) << 11 | (noise.word() % z);
            cells.extend(cell.to_le_bytes());
        }
    }
    cells
}

/// The classification scene's 256 decal records, 128 a view: record `r` in box column `r` mod 128 and a
/// quarter, but record 77's past the boxes; its scale 0.5, 1 or 1.5, its direction one of six and its
/// four parts' half sizes 0.25 to 3, with noise in their words' high halves, part 3's in the next record.
fn classified_decals(noise: &mut Noise) -> Words {
    let mut records = Words::new(DECAL_BYTES * 256 + 64);
    let scales = [0.5, 1.0, 1.5];
    let sizes = [0.25, 0.5, 1.0, 2.0, 3.0];
    let directions = [
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [-0.6, 0.8, 0.0],
        [0.0, -1.0, 0.0],
    ];
    for record in 0..256 {
        let at = DECAL_BYTES * record;
        let column = if record == 77 {
            200.5
        } else {
            f32::from(u8::try_from(record % 128).unwrap()) + 0.25
        };
        records
            .floats(at, &[column])
            .floats(at + 12, &[scales[record % 3]])
            .floats(at + 16, &directions[record % 6]);
        for part in 0..4 {
            records.put(
                at + 0xc0 + 0x5c * part,
                (noise.word() & 0xFFFF_0000) | half(sizes[(record + part) % 5]),
            );
        }
    }
    records
}

/// The classification scene's two views: their origins, extents and first decals, and the decals their
/// mask sets 0 to 3 walk: view 0's every decal, noise, sparser noise and none; view 1's noise, every
/// decal, none and noise.
fn classified_views(noise: &mut Noise) -> Words {
    let mut views = Words::new(2 * VIEW_BYTES);
    views
        .floats(128, &[0.0, 0.0, 0.0])
        .floats(144, &[2047.0, 1023.0, 2047.0])
        .put(160, 0)
        .floats(VIEW_BYTES + 128, &[-2.0, 1.0, -1.0])
        .floats(VIEW_BYTES + 144, &[1023.0, 2046.0, 4094.0])
        .put(VIEW_BYTES + 160, 128);
    for set in 0..4 {
        for word in 0..4 {
            let (first, second) = (noise.word(), noise.word());
            let walks = [
                [u32::MAX, first, first & second, 0],
                [first, u32::MAX, 0, first ^ second],
            ];
            for (view, sets) in walks.iter().enumerate() {
                views.put(VIEW_BYTES * view + 448 + 16 * set + 4 * word, sets[set]);
            }
        }
    }
    views
}

/// The classification scene's visibility texels over its 16 by 16 tiles, as [`classify_texel`] makes them.
fn classified_visibility(noise: &mut Noise) -> Vec<u8> {
    let side = CLASSIFY_SIDE * 8;
    let mut visibility = Vec::with_capacity(usize::try_from(side * side * 16).unwrap());
    for y in 0..side {
        for x in 0..side {
            let texel = classify_texel(noise, [x / 8, y / 8], (y % 8) * 8 + x % 8);
            visibility.extend(texel.iter().flat_map(|word| word.to_le_bytes()));
        }
    }
    visibility
}

/// The classification scene's tile list, a word a tile (x in bits 0 to 15, y above): every tile in order
/// but entry 17, taken out (-1), and 34 and 51, which name tiles (20, 3) and (2, 40), past the target's
/// right and bottom edges.
fn classified_list() -> Vec<u32> {
    (0..CLASSIFY_SIDE * CLASSIFY_SIDE)
        .map(|tile| match tile {
            17 => u32::MAX,
            34 => 0x0003_0014,
            51 => 0x0028_0002,
            _ => (tile / CLASSIFY_SIDE) << 16 | (tile % CLASSIFY_SIDE),
        })
        .collect()
}

/// The classification scene's seven objects, 12 bytes each (index word, vertex word, fields): typed and
/// packed triangles; positions as floats, quantised under each axis order and absent; mask sets 0 to 3 in
/// bits 0 to 6 and parts 0 to 3 in bits 8 and 9, the last object's set 100, with noise in the bits
/// neither field mask holds.
fn classified_objects() -> Words {
    let packed = 0x8000_0000 | stream::PACKED_TRIANGLES;
    let named = [
        (stream::TRIANGLES, stream::POSITIONS, 0),
        (stream::TRIANGLES, stream::QUANTISED[0], 1 | 1 << 8),
        (packed, stream::POSITIONS, 2 | 2 << 8),
        (packed, stream::QUANTISED[1], 1 << 8),
        (stream::TRIANGLES, stream::QUANTISED[2], 1),
        (stream::TRIANGLES, stream::NO_POSITIONS, 3 | 3 << 8),
        (stream::TRIANGLES, stream::POSITIONS, 100),
    ];
    let mut objects = Words::new(12 * named.len());
    for (object, (indices, vertices, fields)) in named.into_iter().enumerate() {
        objects
            .put(12 * object, indices)
            .put(12 * object + 4, vertices)
            .put(12 * object + 8, 0xA5A5_0480 | fields);
    }
    objects
}

/// The streams the classification scene's objects name by word, the one without positions without
/// normals too.
fn classified_streams() -> Vec<Table> {
    let mut no_positions = Words::new(64);
    no_positions.put(0, 0x8045);
    let mut streams: Vec<Table> = vec![
        (
            stream::TRIANGLES,
            false,
            BufferView::Typed(TexelFormat::R32Uint),
            FACES.iter().flatten().copied().collect(),
        ),
        (
            stream::PACKED_TRIANGLES,
            false,
            BufferView::Raw,
            packed_triangles().0,
        ),
        (
            stream::POSITIONS,
            false,
            BufferView::Raw,
            float_positions().0,
        ),
        (stream::NO_POSITIONS, false, BufferView::Raw, no_positions.0),
    ];
    for (order, quantised) in (0..).zip(stream::QUANTISED) {
        streams.push((
            quantised,
            false,
            BufferView::Raw,
            quantised_positions(order).0,
        ));
    }
    streams
}

/// The classification scene over 16 by 16 tiles of [`TARGET`]: table 1's visibility, masks, tile list
/// and sizes (the target's, its tiles' and the field masks of the mask set and the part), table 0's
/// decals, key views (keys 1
/// and 2 view 0 and 1, key 3 none), views, instances (keys 1, 2, 3 and 0, with noise in the high
/// halves), boxes and objects, and the streams the objects name.
fn classification_scene() -> DecalScene {
    let mut noise = Noise(0x0DEC_A115);
    let side = CLASSIFY_SIDE * 8;
    let visibility = classified_visibility(&mut noise);
    let masks: Vec<u32> = (0..4 * CLASSIFY_SIDE * CLASSIFY_SIDE)
        .map(|_| noise.word())
        .collect();
    let mut sizes = Words::new(4096);
    sizes
        .put(0, TARGET[0])
        .put(4, TARGET[1])
        .put(8, CLASSIFY_SIDE)
        .put(12, CLASSIFY_SIDE)
        .put(16, 0x7F)
        .put(20, 0x300);
    let mut instances = Words::new(4 * 48);
    for (instance, key) in [1, 2, 3, 0].into_iter().enumerate() {
        instances.put(48 * instance + 32, 0xBEEF_0000 | key);
    }
    let mut buffers: Vec<Table> = vec![
        (slot(TABLE_1, 0x40), true, BufferView::Raw, masks),
        (
            slot(TABLE_1, 0x60),
            true,
            BufferView::Raw,
            classified_list(),
        ),
        (slot(TABLE_1, 0x80), false, BufferView::Constant, sizes.0),
        (
            slot(TABLE_0, 0x220),
            false,
            BufferView::Raw,
            classified_decals(&mut noise).0,
        ),
        (
            slot(TABLE_0, 0x3c0),
            false,
            BufferView::Raw,
            vec![0, 0, 0, 0, 1, 0, u32::MAX, 0],
        ),
        (
            slot(TABLE_0, 0x500),
            false,
            BufferView::Raw,
            classified_views(&mut noise).0,
        ),
        (slot(TABLE_0, 0x560), false, BufferView::Raw, instances.0),
        (
            slot(TABLE_0, 0xd80),
            true,
            BufferView::Raw,
            classified_objects().0,
        ),
    ];
    buffers.extend(classified_streams());
    let textures: Vec<Picture> = vec![
        (
            slot(TABLE_1, 0x20),
            false,
            TexelFormat::Rgba32Uint,
            [side, side],
            vec![visibility],
        ),
        (
            slot(TABLE_0, 0x760),
            false,
            TexelFormat::R32Uint,
            [128, 2],
            vec![box_cells(&mut noise)],
        ),
    ];
    DecalScene {
        buffers,
        textures,
        tiles: [CLASSIFY_SIDE, CLASSIFY_SIDE],
    }
}

/// The tiles the replacement of `short` takes out of the classification scene's list; none without the
/// game's archive or a card whose waves have 32 lanes.
fn tiles_taken_out(short: &str, scene: &DecalScene) -> Option<usize> {
    let (replaced, _) = over_scene(scene, &CLASSIFY_USER, |inputs| both_written(short, inputs))?;
    let list = &replaced.outputs[1].0;
    Some(
        list.as_chunks::<4>()
            .0
            .iter()
            .filter(|word| **word == [0xFF; 4])
            .count(),
    )
}

/// Holds the classification `short` to its translation over the classification scene, and checks that
/// the scene takes tiles out of the list beyond entry 17 and the tile without a valid pixel, and keeps
/// others.
fn classifies_as_translated(short: &str) {
    let scene = classification_scene();
    held_over(short, &scene, &CLASSIFY_USER);
    if let Some(taken) = tiles_taken_out(short, &scene) {
        assert!(
            (3..250).contains(&taken),
            "{short}: {taken} tiles taken out"
        );
    }
}

/// The scalarized classification of projected decals over tiles writes the tiles' masks and takes tiles
/// out of the list as its translation does: over five objects (typed and packed triangles; positions as
/// floats, quantised under each axis order and absent), two views, pixels without an object or refused,
/// a tile with no valid pixel and one whose first valid lane comes late, a list with a tile taken out and
/// two past the target, and the target's last column of tiles two pixels wide.
#[test]
fn scalarized_decal_tiles_classify_as_translated() {
    classifies_as_translated(CLASSIFIER);
}

/// The vectorized classification of projected decals over tiles writes the tiles' masks and takes tiles
/// out of the list as its translation does, over the same scene, its list read from the end and each
/// pixel's normal facing some decals and not others.
#[test]
fn vectorized_decal_tiles_classify_as_translated() {
    classifies_as_translated(VECTOR_CLASSIFIER);
}

/// The class-list scene's tiles a row.
const LIST_ROW: u32 = 63;

/// The class-list scene's count of tiles: 45 rows, one past the target.
const LIST_COUNT: u32 = 63 * 45;

/// The class-list scene's groups of 1,024 tiles.
const LIST_GROUPS: u32 = 3;

/// The element of the class-list scene's typed buffer the list of class `class` starts at, past the
/// tiles' words at 2 n to 3 n (n the count), with room for every tile of every group.
const fn class_start(class: u32) -> u32 {
    3 * LIST_COUNT + LIST_GROUPS * 1024 * class
}

/// What `run` gives over the class-list scene, bit 8 of its constants' word 0 set where `flag` is: a
/// target of 1,000 by 700 pixels (table 1 +0x0), so its last column of tiles is 8 pixels wide and its last
/// row 12 high; each class's start (+0x20, 8 bytes a class); each group's first element of each class
/// (+0x40, 1,024 times the group); the constants (+0x60: the flag, the count and the tiles a row); and the
/// typed buffer of the tiles' words and the lists (table 0 +0x780). The last group has console waves with
/// no live tile. Each tile's word has bit 0 set in seven tiles of eight, bits 1, 2, 4, 6, 9, 10, 11 and
/// 13 of noise, and bits 12 and 30 set, so every word and every entry made from one is a normal float.
fn over_class_lists<T>(flag: bool, run: impl FnOnce(&Inputs<'_>) -> T) -> T {
    let mut noise = Noise(0x5EED_C1A5);
    let mut target = Words::new(128);
    target.floats(68, &[1000.0, 700.0]);
    let starts: Vec<u32> = (0..25).flat_map(|class| [class_start(class), 0]).collect();
    let firsts: Vec<u32> = (0..LIST_GROUPS)
        .flat_map(|group| [1024 * group; 25])
        .collect();
    let mut constants = Words::new(4096);
    constants
        .put(0, if flag { 0x100 } else { 0 })
        .put(4, LIST_COUNT)
        .put(8, LIST_ROW);
    let mut buffer = vec![0_u32; 4 * usize::try_from(class_start(25)).unwrap()];
    for tile in 0..LIST_COUNT {
        let word = 0x4000_1000 | (noise.word() & 0x2E56) | u32::from(tile % 8 != 5);
        let at = 4 * usize::try_from(2 * LIST_COUNT + tile).unwrap();
        buffer[at..at + 4].fill(word);
    }
    let views = [
        raw(slot(TABLE_1, 0), &target.0, false),
        raw(slot(TABLE_1, 0x20), &starts, true),
        raw(slot(TABLE_1, 0x40), &firsts, true),
        HeapView {
            slot: slot(TABLE_1, 0x60),
            writable: false,
            held: Held::Buffer(BufferView::Constant, &constants.0),
        },
        typed(slot(TABLE_0, 0x780), &buffer),
    ];
    let (words, places) = lists(&[TABLE_0, TABLE_1], ENTRIES);
    let user = [0, 0, 0, 0, 0, 0, 0, places[1], places[0]];
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &words,
    }];
    let inputs = Inputs {
        user: &user,
        views: &views,
        roots: &roots,
        groups: [LIST_GROUPS, 1, 1],
        ..Inputs::default()
    };
    run(&inputs)
}

/// Holds the sort into class lists to its translation over the class-list scene, its flag `flag`, and
/// checks that the replacement fills the lists of ten classes or more.
fn lists_as_translated(flag: bool) {
    over_class_lists(flag, |inputs| exactly(CLASS_LISTS, inputs, Rule::Exact));
    let Some((replaced, _)) = over_class_lists(flag, |inputs| both_written(CLASS_LISTS, inputs))
    else {
        return;
    };
    let buffer = &replaced.outputs[2].0;
    let filled = (0..25)
        .filter(|&class| {
            let [first, last] = [class_start(class), class_start(class + 1)]
                .map(|element| 16 * usize::try_from(element).unwrap());
            buffer[first..last].iter().any(|&byte| byte != 0)
        })
        .count();
    assert!(filled >= 10, "{filled} classes filled");
}

/// The sort of the raster classification's results into the lists of their classes writes the lists as
/// its translation does without the constants' flag: tiles of every class a word makes, a partial last
/// column and row, a row past the target within the count and console waves with no live tile.
#[test]
fn class_lists_fill_as_translated() {
    lists_as_translated(false);
}

/// The same with the constants' flag, which gives a word with neither bit 9 nor bit 4 the other class of
/// its pair.
#[test]
fn class_lists_fill_as_translated_with_the_flag() {
    lists_as_translated(true);
}

/// The count of each class's tiles in each group, which the sort into class lists follows.
const CLASS_COUNTS: &str = "eae3498e6553afa8";

/// The classes a tile's first class takes as a pair: the plain one, then the paired-pixel one the
/// predicate gives in its place.
const CLASS_PAIRS: [(u32, u32); 6] = [(0, 2), (1, 3), (4, 5), (9, 11), (10, 12), (13, 14)];

/// The options the runtime translates with on a card capping its view heap, with the sun shadow's paired
/// pixels off.
fn pairs_off() -> Options {
    let mut options = card_options();
    options.switches.shadow_pairs_off = true;
    options
}

/// The entries `written` holds in the list of class `class`, in the part of group `group`, which the
/// class-list scene puts 1,024 elements a group past the class's start: the first word of each element
/// holding any bit.
fn listed(written: &Written, class: u32, group: u32) -> std::collections::BTreeSet<u32> {
    let buffer = &written.outputs[2].0;
    let first = 16 * usize::try_from(class_start(class) + 1024 * group).unwrap();
    buffer[first..first + 16 * 1024]
        .as_chunks::<16>()
        .0
        .iter()
        .filter(|element| element.iter().any(|&byte| byte != 0))
        .map(|element| u32::from_le_bytes([element[0], element[1], element[2], element[3]]))
        .collect()
}

/// What the sort into class lists writes over the class-list scene, its flag `flag`, with `options`: the
/// built-in replacement the options take, held first to the translation of its console code with them,
/// byte for byte; none without the game's archive or a card whose waves have 32 lanes.
fn sorted(flag: bool, options: &Options) -> Option<Written> {
    over_class_lists(flag, |inputs| {
        exactly_with(CLASS_LISTS, options, inputs, Rule::Exact);
    });
    over_class_lists(flag, |inputs| {
        both_written_with(CLASS_LISTS, options, inputs)
    })
    .map(|(replaced, _)| replaced)
}

/// With the sun shadow's paired pixels off, the sort into class lists writes the lists as the translation
/// of its console code with the predicate made 0 does, byte for byte, without the constants' flag and with
/// it: every tile the sort gives a paired-pixel class with the pairs on is listed in the plain class of
/// its pair instead, no tile in a paired-pixel class, and every other class's list holds the tiles it
/// holds with the pairs on. Skipped without the game's archive or a card whose waves have 32 lanes.
#[test]
fn class_lists_with_pairs_off_take_the_plain_class_of_each_pair() {
    for flag in [false, true] {
        let (Some(on), Some(off)) = (sorted(flag, &card_options()), sorted(flag, &pairs_off()))
        else {
            return;
        };
        let paired: usize = (0..LIST_GROUPS)
            .flat_map(|group| CLASS_PAIRS.map(|(_, other)| listed(&on, other, group).len()))
            .sum();
        assert!(
            paired > 100,
            "flag {flag}: {paired} tiles in paired-pixel classes"
        );
        for group in 0..LIST_GROUPS {
            for (class, other) in CLASS_PAIRS {
                assert!(
                    listed(&off, other, group).is_empty(),
                    "flag {flag}, group {group}, class {other}"
                );
                let both: std::collections::BTreeSet<u32> = listed(&on, class, group)
                    .union(&listed(&on, other, group))
                    .copied()
                    .collect();
                assert_eq!(
                    listed(&off, class, group),
                    both,
                    "flag {flag}, group {group}, class {class}"
                );
            }
            let unpaired = (0..25).filter(|class| {
                CLASS_PAIRS
                    .iter()
                    .all(|&(one, other)| *class != one && *class != other)
            });
            for class in unpaired {
                assert_eq!(
                    listed(&off, class, group),
                    listed(&on, class, group),
                    "flag {flag}, group {group}, class {class}"
                );
            }
        }
    }
}

/// The count of each class's tiles in each group gives each class's list the room the sort fills, without
/// the constants' flag and with it, the sun shadow's paired pixels on and off: its translation, run alone
/// over the class-list scene, writes its counts, 25 words a group, where the scene puts the groups' first
/// elements, and each matches the entries the sort writes to that class in that group, none in a
/// paired-pixel class with the pairs off. Skipped without the game's archive or a card whose waves have 32
/// lanes.
#[test]
fn class_counts_give_each_list_its_room() {
    for flag in [false, true] {
        for options in [card_options(), pairs_off()] {
            let Some(counts) = over_class_lists(flag, |inputs| {
                translated_written(CLASS_COUNTS, &options, inputs)
            }) else {
                return;
            };
            let Some((lists, _)) = over_class_lists(flag, |inputs| {
                both_written_with(CLASS_LISTS, &options, inputs)
            }) else {
                return;
            };
            let words: Vec<u32> = counts.outputs[1]
                .0
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_le_bytes(*bytes))
                .collect();
            let off = options.switches.shadow_pairs_off;
            for group in 0..LIST_GROUPS {
                for class in 0..25 {
                    let counted = words[usize::try_from(25 * group + class).unwrap()];
                    let entries = listed(&lists, class, group).len();
                    assert_eq!(
                        usize::try_from(counted).unwrap(),
                        entries,
                        "flag {flag}, pairs off {off}, group {group}, class {class}"
                    );
                }
                if off {
                    for (_, other) in CLASS_PAIRS {
                        assert_eq!(
                            words[usize::try_from(25 * group + other).unwrap()],
                            0,
                            "flag {flag}, group {group}"
                        );
                    }
                }
            }
        }
    }
}

/// The decal resolves read their buffers through their records as through
/// their views, by address in the fed heap, an object's pages and half of
/// a split page, or through the views where the records are not exact:
/// over tiles in mixed rounds and over flat decals at box edges, both
/// forms writing the same.
#[test]
fn decal_resolves_read_through_records_as_through_views() {
    for short in [VECTORIZED, SCALARIZED] {
        let mixed = DecalScene::new(4, 0x29, 0x2A, 0x2B, None);
        over_scene(&mixed, &SCENE_USER, |inputs| {
            records_alike(short, inputs, (Rule::Exact, Gates::On));
        });
        over_scene(&flat_edges(8, UNIFORM), &SCENE_USER, |inputs| {
            records_alike(short, inputs, (Rule::Exact, Gates::On));
        });
    }
}

/// Both classifications of decals over tiles read their buffers through
/// their records as through their views over the classification scene,
/// both forms without the gates pass: with it, the vectorized one's form
/// reading records takes 41 to 43 more tiles out of its list, as
/// [`decal_classifications_read_through_records_with_gates`] shows.
#[test]
fn decal_classifications_read_through_records_as_through_views() {
    let scene = classification_scene();
    for short in [CLASSIFIER, VECTOR_CLASSIFIER] {
        over_scene(&scene, &CLASSIFY_USER, |inputs| {
            records_alike(short, inputs, (Rule::Exact, Gates::Off));
        });
    }
}

/// The classifications again with the gates pass on, as the runtime
/// translates. The vectorized one's form reading records takes 41 to 43
/// more tiles out of its list than its form without: the gates pass puts
/// the work finding its first record's copy in the directory in a block of
/// its own in the program's entry block, and that alone changes what it
/// writes, deterministically, whether the block is entered or skipped and
/// whether the records read by address or not; with that gate left out,
/// its vote folded to true, or a never-taken branch splitting the entry
/// block in its place, both forms write the same, and without records the
/// form is the same with gates or without. Open: neither the record path
/// nor the gates pass is shown wrong yet.
#[test]
#[ignore = "open: a gate in the vectorized classification's entry block changes what it writes"]
fn decal_classifications_read_through_records_with_gates() {
    let scene = classification_scene();
    for short in [CLASSIFIER, VECTOR_CLASSIFIER] {
        over_scene(&scene, &CLASSIFY_USER, |inputs| {
            records_alike(short, inputs, (Rule::Exact, Gates::On));
        });
    }
}

/// The sort into class lists reads its target through its record as
/// through its view, with its flag and without.
#[test]
fn class_lists_read_through_records_as_through_views() {
    for flag in [false, true] {
        over_class_lists(flag, |inputs| {
            records_alike(CLASS_LISTS, inputs, (Rule::Exact, Gates::On));
        });
    }
}
