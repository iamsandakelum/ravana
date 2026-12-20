//! The ladder's forms of the game's programs held to one another on the
//! card: the shadow mask's two Poisson-disc denoises, whose eight loops
//! each read a value at a lane each lane names, translated in lane pairs
//! as the runtime translates them, and widened, both exact, run over the
//! same inputs and what they write compared byte for byte; and translated
//! as they were before their loops' closing blocks counted as not run by
//! every lane, whose halves met there at different rounds, which writes
//! otherwise over the same inputs. Skipped without `RAVANA_GAME_DIR` or a
//! card whose waves have 32 lanes.

use std::time::Duration;

use ravana_d3d::{BufferView, Gpu, RootView, TexelFormat, TextureView};

use super::Rung;
use crate::emit::binding::LISTS_SLOT;
use crate::emit::switches::WaveWide;
use crate::emit::translate::{HostProgram, Options, translate_ranked};
use crate::lower::card::{HeapView, Held, gpus_of_wave};
use crate::replace::card::{
    Inputs, RootBuffer, Rule, Written, card_options, compare, console, run,
};

/// The denoises' short keys: the plain one, a tile of 8 by 8 pixels a
/// group, and the packed one, two tiles of 4 by 8.
const DENOISES: [&str; 2] = ["b1eb5db361c10621", "c07823591d4c66c0"];

/// The byte offset in the view heap of the test's table 0, in the
/// console's descriptor sizes.
const TABLE_0: u32 = 0x1_0000;

/// The byte offset of its table 1.
const TABLE_1: u32 = 0x2_0000;

/// The descriptors of each table its list holds.
const ENTRIES: u32 = 256;

/// The texels along each side of every texture.
const SIDE: u32 = 64;

/// The groups dispatched, each one tile record.
const GROUPS: u32 = 4;

/// The tile every record names, in units of 8 pixels: 3 across, 2 down;
/// its cell, the same word read as a cell, lies at 3 across, 8 down.
const TILE: u32 = (2 << 16) | 3;

/// The random inputs each denoise runs over.
const SEEDS: u64 = 6;

/// The heap slot of the descriptor at byte `at` of the table at `table`.
const fn slot(table: u32, at: u32) -> u32 {
    (table + at) >> 5
}

/// A seeded run of pseudo-random words, a shifted xor generator.
struct Noise(u64);

impl Noise {
    /// The next word.
    fn word(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 >> 32).unwrap_or(0)
    }

    /// The next word below `count`.
    fn below(&mut self, count: u32) -> u32 {
        self.word() % count
    }

    /// The next of `count` words, each made by `make`.
    fn words(&mut self, count: u32, make: impl Fn(&mut Self) -> u32) -> Vec<u32> {
        (0..count).map(|_| make(self)).collect()
    }
}

/// The float `whole` as a number below 2^16.
fn float(whole: u32) -> f32 {
    f32::from(u16::try_from(whole).unwrap_or(u16::MAX))
}

/// One run's inputs, owned: the textures by slot, format and texels, the
/// buffers by slot, kind, whether written and dwords, and the tables'
/// lists with each table's place among them.
struct Scene {
    /// The textures read, each a slot, a format and its texels' bytes.
    textures: Vec<(u32, TexelFormat, Vec<u8>)>,
    /// The texture written, its texels' bytes.
    output: Vec<u8>,
    /// The buffers, each a slot, how it is seen, whether written and its
    /// dwords.
    buffers: Vec<(u32, BufferView, bool, Vec<u32>)>,
    /// The tables' lists.
    lists: Vec<u32>,
    /// User data: tables 1 and 0 at dwords 8 and 9.
    user: Vec<u32>,
}

/// The bytes of `words`, little-endian.
fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The inputs of seed `seed`: every record the same tile; the cells' six
/// textures, read as words, with the value the eight reads are taken
/// above 10 in half of the texels and 0 or 5 in the rest, the cells' atlas
/// numbers 256 to 271, small numbers in the others, below 4 or below 300
/// by the seed; the pixels' depths 0.25 to 0.75 and random normals; the
/// atlas tiles 8 wide, 4 where the seed sets the pass's flag; the taps'
/// turns and depth bounds random.
fn scene(seed: u64) -> Scene {
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x0012_3456_789A_BCDE));
    let texels = SIDE * SIDE;
    let wide = seed.is_multiple_of(2);
    let small = if wide { 300 } else { 4 };
    let values = noise.words(texels, |noise| match noise.below(4) {
        0 => 0,
        1 => 5.0_f32.to_bits(),
        _ => (11.0 + float(noise.below(40))).to_bits(),
    });
    let cells = noise.words(texels, |noise| 256 + noise.below(16));
    let classes: Vec<Vec<u32>> = (0..4)
        .map(|_| noise.words(texels, |noise| noise.below(small)))
        .collect();
    let atlas = noise.words(texels, |noise| noise.below(256));
    let depths = noise.words(texels, |noise| {
        (0.25 + float(noise.below(1000)) / 2000.0).to_bits()
    });
    let normals = noise.words(texels, Noise::word);
    let mut turns = vec![0; 0x700 / 4];
    turns[0x5FC / 4] = noise.below(7);
    turns[0x600 / 4] = noise.below(7);
    let bounds = noise.words(64, |noise| {
        (0.05 + float(noise.below(100)) / 400.0).to_bits()
    });
    let mut pass = vec![0; 0x40];
    pass[0x50 / 4] = 8;
    pass[0x88 / 4] = u32::from(wide);
    let mut lists = Vec::new();
    let mut starts = Vec::new();
    for table in [TABLE_0, TABLE_1] {
        starts.push(u32::try_from(lists.len()).unwrap() << 5);
        lists.extend((0..ENTRIES).map(|entry| slot(table, entry << 5)));
    }
    let mut user = vec![0; 12];
    user[8] = starts[1];
    user[9] = starts[0];
    let read = |at: u32, format: TexelFormat, words: &[u32]| (at, format, bytes(words));
    Scene {
        textures: vec![
            read(slot(TABLE_0, 0xDC0), TexelFormat::R32Float, &depths),
            read(slot(TABLE_0, 0x1240), TexelFormat::Rgba8Unorm, &normals),
            read(slot(TABLE_1, 0x20), TexelFormat::R32Float, &classes[0]),
            read(slot(TABLE_1, 0x40), TexelFormat::R32Float, &classes[1]),
            read(slot(TABLE_1, 0x60), TexelFormat::R32Float, &classes[2]),
            read(slot(TABLE_1, 0x80), TexelFormat::R32Float, &atlas),
            read(slot(TABLE_1, 0xA0), TexelFormat::R32Float, &values),
            read(slot(TABLE_1, 0xC0), TexelFormat::R32Float, &cells),
            read(slot(TABLE_1, 0xE0), TexelFormat::R32Float, &classes[3]),
        ],
        output: vec![0; 16 * usize::try_from(texels).unwrap()],
        buffers: vec![
            (slot(TABLE_0, 0x300), BufferView::Raw, false, turns),
            (slot(TABLE_0, 0x1640), BufferView::Constant, false, pass),
            (slot(TABLE_1, 0), BufferView::Raw, false, bounds),
            (slot(TABLE_1, 0x100), BufferView::Raw, true, vec![TILE; 192]),
            (
                slot(TABLE_1, 0x140),
                BufferView::Constant,
                false,
                vec![0; 64],
            ),
        ],
        lists,
        user,
    }
}

/// What `program` writes over `scene` on `gpu`, and its card time.
fn written(gpu: &mut Gpu, program: &HostProgram, scene: &Scene) -> (Written, Duration) {
    let mut views: Vec<HeapView<'_>> = scene
        .textures
        .iter()
        .map(|(at, format, texels)| HeapView {
            slot: *at,
            writable: false,
            held: Held::Texture(*format, [SIDE, SIDE, 1], TextureView::Single, texels),
        })
        .collect();
    views.push(HeapView {
        slot: slot(TABLE_1, 0x120),
        writable: true,
        held: Held::Texture(
            TexelFormat::Rgba32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &scene.output,
        ),
    });
    views.extend(
        scene
            .buffers
            .iter()
            .map(|(at, seen, writable, dwords)| HeapView {
                slot: *at,
                writable: *writable,
                held: Held::Buffer(*seen, dwords),
            }),
    );
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &scene.lists,
    }];
    let inputs = Inputs {
        user: &scene.user,
        views: &views,
        samplers: &[],
        roots: &roots,
        groups: [GROUPS, 1, 1],
        unread: &[],
    };
    run(gpu, program, &program.finished.container, &inputs)
}

/// The options the runtime translates with, and those widening every
/// program with no more lane pairs, and those before the loops' closing
/// blocks counted as not run by every lane, no more lane pairs either.
fn forms() -> [Options; 3] {
    let paired = card_options();
    let mut widened = paired;
    widened.ladder.more_pairs = false;
    widened.ladder.wide = WaveWide::Every;
    let mut before = paired;
    before.ladder.more_pairs = false;
    before.switches.lane_loops = false;
    [paired, widened, before]
}

/// Each denoise, in lane pairs as the runtime translates it, writes what
/// its widened form writes over every seed's inputs, and as before over
/// at least one seed writes otherwise; the card time of each form.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the card time of each form is the test's record of what the lane pairs cost"
)]
fn the_shadow_mask_denoises_in_lane_pairs_write_what_they_write_widened() {
    let Some(mut gpu) = gpus_of_wave(32).into_iter().last() else {
        return;
    };
    for short in DENOISES {
        let Some(container) = console(short) else {
            return;
        };
        let translated: Vec<(HostProgram, Option<Rung>)> = forms()
            .iter()
            .map(|options| {
                let (made, rung) = translate_ranked(&container, options);
                (made.unwrap(), rung)
            })
            .collect();
        assert_eq!(translated[0].1, Some(Rung::LanePairs), "{short}");
        assert_eq!(translated[1].1, Some(Rung::Widened), "{short}");
        let mut differed = false;
        for seed in 1..=SEEDS {
            let scene = scene(seed);
            let runs: Vec<(Written, Duration)> = translated
                .iter()
                .map(|(program, _)| written(&mut gpu, program, &scene))
                .collect();
            println!(
                "{short} seed {seed}: lane pairs {:.3} ms, widened {:.3} ms, before {:.3} ms on the card",
                runs[0].1.as_secs_f64() * 1000.0,
                runs[1].1.as_secs_f64() * 1000.0,
                runs[2].1.as_secs_f64() * 1000.0
            );
            if let Err(why) = compare(&runs[0].0, &runs[1].0, Rule::Exact) {
                panic!("{short}, seed {seed}: lane pairs write otherwise than widened: {why}");
            }
            differed |= compare(&runs[0].0, &runs[2].0, Rule::Exact).is_err();
        }
        assert!(differed, "{short}: no seed reached the loops");
    }
}
