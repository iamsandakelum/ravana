//! Each built-in replacement held to its program's translation on the
//! card: the console program read from the game's archive and translated
//! as the runtime translates it, both run over the same inputs and what
//! they write compared, exactly where the program writes integers and
//! within the stated units in the last place where it writes floats. The
//! inputs are the program's own: views at the table slots its code reads,
//! made so every path the test names is taken. Skipped without
//! `RAVANA_GAME_DIR` or a card whose waves have 32 lanes. The scalarized
//! decal resolve, e4a9f58e3acfcf7b, has none: its translation runs on the
//! last rung of the ladder, which takes every mask per host wave and so
//! splits a tile's decals between the halves of its console wave, and its
//! replacement follows the console instead.

use ravana_d3d::{BufferView, TexelFormat};

use super::card::{Inputs, Rule, exactly, raw};
use super::{NULL_SLOT, TITLE_SLOTS};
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
/// table 1 at byte `table_1`, with another list in a view at the null slot
/// where `null`, and holds them to one another exactly. The counts are
/// read raw, the lists as typed views of four floats both written, and the
/// stride from row 151 of a constant view in table 0.
fn sorts_as_translated(table_1: u32, null: bool) {
    let mut counts = vec![0_u32; 8];
    counts[0] = TILE_WORDS;
    let mut constants = vec![0_u32; 1024];
    constants[604] = TILE_WORDS;
    constants[605] = 1;
    let unsorted = tile_words(0);
    let other = tile_words(41);
    let sorted_side = vec![0_u32; 4 * 256];
    let mut views = vec![
        raw(slot(table_1, 0), &counts, true),
        typed(slot(table_1, 0x20), &sorted_side),
        typed(slot(table_1, 0x40), &unsorted),
        HeapView {
            slot: slot(TABLE_0, 0xCA0),
            writable: false,
            held: Held::Buffer(BufferView::Constant, &constants),
        },
    ];
    if null {
        views.push(typed(NULL_SLOT, &other));
    }
    let user = [0, 0, 0, 0, TABLE_0, table_1, 0];
    let inputs = Inputs {
        user: &user,
        views: &views,
        groups: [1, 1, 1],
        ..Inputs::default()
    };
    exactly("a1bf269d5b19f025", &inputs, Rule::Exact);
}

/// The radix sort of the scattering's ray tiles, a1bf269d5b19f025, sorts
/// one list as its translation does.
#[test]
fn ray_tiles_sort_as_translated() {
    sorts_as_translated(TABLE_1, false);
}

/// The same with table 1 two slots below the title slots the card's heap
/// keeps, so its unsorted list's view is the first past them: the
/// translation reads the null slot there, which holds another list, and
/// the replacement reads it too.
#[test]
fn ray_tiles_sort_past_the_title_slots_as_translated() {
    sorts_as_translated((TITLE_SLOTS - 2) << 5, true);
}
