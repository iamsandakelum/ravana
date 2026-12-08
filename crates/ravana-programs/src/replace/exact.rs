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
//! other lane once EXEC comes back after the loop.

use ravana_d3d::{BufferView, RootView, TexelFormat, TextureView};

use super::NULL_SLOT;
use super::card::{Inputs, RootBuffer, Rule, both_written, compare, exactly, raw};
use crate::emit::binding::LISTS_SLOT;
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

/// A decal scene over tiles, every pixel inside the target and on one triangle of one of two objects,
/// each object's mask set walking its own decals, every pixel inside every decal's box but the one the
/// scene makes small.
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
    let views = scene.views();
    let [across, down] = scene.tiles;
    let (words, _) = lists(&[TABLE_0, TABLE_1], ENTRIES);
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &words,
    }];
    let inputs = Inputs {
        user: &SCENE_USER,
        views: &views,
        roots: &roots,
        groups: [across * down, 1, 1],
        ..Inputs::default()
    };
    exactly(short, &inputs, Rule::Exact);
}

/// What the decal resolve `short` and its translation each write over `scene`, in that order; none
/// without the game's archive or a card whose waves have 32 lanes.
fn written(
    short: &str,
    scene: &DecalScene,
) -> Option<(super::card::Written, super::card::Written)> {
    let views = scene.views();
    let [across, down] = scene.tiles;
    let (words, _) = lists(&[TABLE_0, TABLE_1], ENTRIES);
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &words,
    }];
    let inputs = Inputs {
        user: &SCENE_USER,
        views: &views,
        roots: &roots,
        groups: [across * down, 1, 1],
        ..Inputs::default()
    };
    both_written(short, &inputs)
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
