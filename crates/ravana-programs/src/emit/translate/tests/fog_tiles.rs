//! The atmospheric fog's tile classifier on the card, 022eb4531da1421b, the
//! game's program translated as the runtime translates it from the game's
//! archive, over a grid of 5 by 3 tiles of 4 by 4 pixels: six groups of 8
//! by 8 pixels cover 6 by 4 tiles, nine of them past the grid's last column
//! or row. With its tiles bounded, the two lists' counts add up to the
//! grid's 15 tiles and their places hold each of them once; as the game's
//! code runs, all 24 covered tiles take a place, those past the grid among
//! them, and the first list can run into the second's places. Skipped
//! without `RAVANA_GAME_DIR` or a card whose waves have 32 lanes.

use ravana_d3d::{BufferView, RootView, TexelFormat, TextureView};

use crate::emit::binding::{HostWord, LISTS_SLOT, WordKind};
use crate::emit::translate::{HostProgram, Options, translate};
use crate::lower::card::{HeapView, Held, gpus_of_wave};
use crate::replace::card::{Inputs, RootBuffer, card_options, console, raw, run};

/// The tile classifier's short key.
const FOG: &str = "022eb4531da1421b";

/// The byte offset in the view heap of the classifier's first table, the
/// one the game shares among its passes, in the console's descriptor
/// sizes.
const SHARED: u32 = 0x1_0000;

/// The byte offset of its second table, the pass's own.
const OWN: u32 = 0x2_0000;

/// The descriptors each table's list holds.
const ENTRIES: u32 = 128;

/// The grid's tiles across and down.
const GRID: (u32, u32) = (5, 3);

/// The pixels along a tile's side.
const TILE: u32 = 4;

/// The pixels along a group's side.
const GROUP: u32 = 8;

/// The picture's width in pixels.
const WIDTH: u32 = GRID.0 * TILE;

/// The picture's height in pixels.
const HEIGHT: u32 = GRID.1 * TILE;

/// The groups dispatched: those covering the picture.
const GROUPS: [u32; 3] = [WIDTH.div_ceil(GROUP), HEIGHT.div_ceil(GROUP), 1];

/// The tiles the groups cover, two by two each.
const COVERED: u32 = 4 * GROUPS[0] * GROUPS[1];

/// The byte of the shared table holding the pass's constants.
const CONSTANTS: u32 = 0xCA0;

/// The bytes of the constants.
const CONSTANT_BYTES: usize = 0xC00;

/// The byte of the constants holding the scale of a pixel's place to a
/// place in the textures it gathers, across and down.
const SCALE: usize = 0x1B0;

/// The byte of the constants holding the grid's tiles across and down.
const SIZE: usize = 0xB90;

/// The byte of the second list's counter in the counters' buffer.
const SECOND_COUNTER: usize = 32;

/// What every place of the lists holds before the run.
const UNWRITTEN: u32 = u32::MAX;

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

/// The tiles of the grid.
const fn tiles() -> u32 {
    GRID.0 * GRID.1
}

/// The pass's constants: the gathers' scale, half a texel of a texture of
/// twice the picture's size, and the grid's size.
fn constants() -> Vec<u32> {
    let mut words = vec![0; CONSTANT_BYTES / 4];
    words[SCALE / 4] = (0.5 / f32::from(u16::try_from(WIDTH).unwrap())).to_bits();
    words[SCALE / 4 + 1] = (0.5 / f32::from(u16::try_from(HEIGHT).unwrap())).to_bits();
    words[SIZE / 4] = GRID.0;
    words[SIZE / 4 + 1] = GRID.1;
    words
}

/// A view of a texture of `format`, `size` texels, holding `bytes`, at
/// heap slot `at`, for writing where `writable`.
const fn texture(
    at: u32,
    (format, size): (TexelFormat, [u32; 3]),
    bytes: &[u8],
    writable: bool,
) -> HeapView<'_> {
    HeapView {
        slot: at,
        writable,
        held: Held::Texture(format, size, TextureView::Single, bytes),
    }
}

/// The two lists' counts and the words of their places, as the classifier
/// translated with `options` leaves them on the card; none without the
/// game's archive or a card whose waves have 32 lanes.
fn appended(options: &Options) -> Option<((u32, u32), Vec<u32>)> {
    let container = console(FOG)?;
    let mut gpu = gpus_of_wave(32).into_iter().last()?;
    let program: HostProgram = translate(&container, options)
        .unwrap_or_else(|error| panic!("{FOG} does not translate: {error}"));
    let (words, starts) = lists();
    let constants = constants();
    let counters = vec![0; 16];
    let unwritten = vec![UNWRITTEN; 2 * usize::try_from(tiles()).unwrap() + 16];
    let depths = vec![0; usize::try_from(4 * WIDTH * HEIGHT * 4).unwrap()];
    let pictures = vec![0; usize::try_from(WIDTH * HEIGHT * 16).unwrap()];
    let gathered = (TexelFormat::R32Float, [2 * WIDTH, 2 * HEIGHT, 1]);
    let written = (TexelFormat::Rgba32Float, [WIDTH, HEIGHT, 1]);
    let own = |at| slot(OWN, at);
    let views = [
        raw(own(0x80), &counters, true),
        HeapView {
            slot: own(0x60),
            writable: true,
            held: Held::Buffer(BufferView::Typed(TexelFormat::R32Uint), &unwritten),
        },
        HeapView {
            slot: slot(SHARED, CONSTANTS),
            writable: false,
            held: Held::Buffer(BufferView::Constant, &constants),
        },
        texture(own(0x0), gathered, &depths, false),
        texture(own(0x20), gathered, &depths, false),
        texture(own(0x40), gathered, &depths, false),
        texture(own(0xA0), written, &pictures, true),
        texture(own(0xC0), written, &pictures, true),
        texture(own(0xE0), written, &pictures, true),
        texture(own(0x100), written, &pictures, true),
    ];
    let user = user_data(&program, &starts);
    let roots = [RootBuffer {
        kind: RootView::Srv,
        register: LISTS_SLOT,
        dwords: &words,
    }];
    let inputs = Inputs {
        user: &user,
        views: &views,
        roots: &roots,
        groups: GROUPS,
        ..Inputs::default()
    };
    let (made, _) = run(&mut gpu, &program, &program.finished.container, &inputs);
    let mut outputs = made.outputs.into_iter().map(|(bytes, _)| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&word| u32::from_le_bytes(word))
            .collect::<Vec<u32>>()
    });
    let counted = outputs.next().unwrap();
    let placed = outputs.next().unwrap();
    Some(((counted[0], counted[SECOND_COUNTER / 4]), placed))
}

/// The user data of `program`: each table's place among the lists at the
/// word that names its list, 0 in every other word.
fn user_data(program: &HostProgram, starts: &[u32]) -> Vec<u32> {
    let mut user = vec![0; usize::try_from(program.finished.user_dwords).unwrap()];
    for word in &program.user_words {
        if word.kind == WordKind::Host(HostWord::TableList) {
            user[usize::try_from(word.index).unwrap()] =
                starts[usize::try_from(word.slot).unwrap()];
        }
    }
    user
}

/// The tiles the lists hold, column and row, the first list's from place
/// 0 and the second's from the grid's tile count, by their counts.
fn listed((first, second): (u32, u32), placed: &[u32]) -> Vec<(u32, u32)> {
    let at = |from: u32, count: u32| {
        let from = usize::try_from(from).unwrap();
        placed[from..from + usize::try_from(count).unwrap()].to_vec()
    };
    at(0, first)
        .into_iter()
        .chain(at(tiles(), second))
        .map(|word| (word >> 16, word & 0xFFFF))
        .collect()
}

/// Bounded, the classifier's lists count the grid's 15 tiles and hold
/// each of them once, none past the grid; as the game's code runs, the
/// lists count all 24 covered tiles, those past the grid among them.
#[test]
fn the_fog_lists_hold_the_grids_tiles_alone() {
    let Some((counts, placed)) = appended(&card_options()) else {
        return;
    };
    assert_eq!(counts.0 + counts.1, tiles(), "{counts:?}");
    let mut seen = vec![false; usize::try_from(tiles()).unwrap()];
    for (x, y) in listed(counts, &placed) {
        assert!(x < GRID.0 && y < GRID.1, "tile {x}, {y} past the grid");
        let at = usize::try_from(y * GRID.0 + x).unwrap();
        assert!(!seen[at], "tile {x}, {y} listed twice");
        seen[at] = true;
    }
    assert!(seen.iter().all(|&listed| listed), "{seen:?}");
    let mut unbounded = card_options();
    unbounded.switches.fog_tile_bounds = false;
    let Some((counts, placed)) = appended(&unbounded) else {
        return;
    };
    assert_eq!(counts.0 + counts.1, COVERED, "{counts:?}");
    assert!(
        listed(counts, &placed)
            .iter()
            .any(|&(x, y)| x >= GRID.0 || y >= GRID.1),
        "no tile past the grid listed as the game's code runs"
    );
}
