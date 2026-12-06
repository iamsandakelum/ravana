//! An archetype extension's rows of words, in the place of the game's
//! reader of them: its rows let go, then read again from the memory of its
//! drawable's first texture with a view and memory of its own, as many rows
//! as the texture's width says, each of as many words as it says too, up to
//! the word that ends a row. For a texture whose memory is a loaded token
//! the memory's start is made again from its level images, as the title
//! laid it out.

use ravana_graphics::resource::tokens::{self, Layer};

use super::super::game::{peek, poke};

/// The game's functions and places the reader reaches.
#[derive(Debug, Clone, Copy)]
pub(super) struct RowsCalls {
    /// `drawable(object) -> drawable`.
    pub(super) drawable: unsafe extern "system" fn(u64) -> u64,
    /// `alloc(alignment, bytes) -> memory`: the thread allocator's.
    pub(super) alloc: unsafe extern "system" fn(u64, u64) -> u64,
    /// `free(memory)`: the thread allocator's.
    pub(super) free: unsafe extern "system" fn(u64) -> u64,
    /// The global holding the view a texture with none of its own has.
    pub(super) default_view: usize,
}

/// The word that ends a row.
const ROW_END: u32 = 0xFFFF_BBFF;

/// The rows and the words of each a texture of width `width` holds.
const fn measures(width: u32) -> (u32, u32) {
    let rows = width >> (8 - (width & 7));
    (rows, 0x100 >> (width & 7))
}

/// The first texture of the list at `list`, a null-ended list of texture
/// addresses, with a view of its own, memory and some rows; none without.
fn first_texture(calls: &RowsCalls, mut list: usize) -> Option<usize> {
    let default = unsafe { peek::<u64>(calls.default_view) };
    loop {
        let texture = unsafe { peek::<usize>(list) };
        if texture == 0 {
            return None;
        }
        list += 8;
        if unsafe { peek::<u64>(texture + 0x28) } == default
            || unsafe { peek::<u64>(texture + 0x18) } == 0
        {
            continue;
        }
        let (rows, _) = measures(u32::from(unsafe { peek::<u16>(texture + 0x38) }));
        if rows != 0 {
            return Some(texture);
        }
    }
}

/// Where a texture's rows of words are read from.
enum Words {
    /// Its title memory, from this address, read word by word as the game
    /// reads it.
    Title(usize),
    /// The start of a loaded token's memory, made again.
    Plain(Vec<u8>),
}

impl Words {
    /// The word at byte `at`; none past a plain start.
    fn word(&self, at: usize) -> Option<u32> {
        match self {
            Self::Title(start) => Some(unsafe { peek::<u32>(start + at) }),
            Self::Plain(bytes) => bytes
                .get(at..at + 4)
                .and_then(|word| word.try_into().ok())
                .map(u32::from_le_bytes),
        }
    }
}

/// The words of row `row` of `source`, `words` a row, up to the word that
/// ends a row.
fn row_words(source: &Words, row: usize, words: usize) -> Vec<u32> {
    let start = row * words * 4;
    let mut found = Vec::with_capacity(words);
    for index in 0..words {
        let Some(word) = source.word(start + 4 * index) else {
            break;
        };
        if word == ROW_END {
            break;
        }
        found.push(word);
    }
    found
}

/// Where the memory of the texture at `texture` is read from: its title
/// memory, or for a loaded token its first `len` bytes made again from its
/// level images; none when they cannot be had (said).
fn words_of(layer: &Layer, texture: usize, len: usize) -> Option<Words> {
    let memory = unsafe { peek::<u64>(texture + 0x18) };
    if tokens::is_token(memory) {
        let start = layer.memory_start(memory, len);
        if start.is_none() {
            super::super::premise("a loaded texture's rows of words could not be read");
        }
        return start.map(Words::Plain);
    }
    usize::try_from(memory).ok().map(Words::Title)
}

/// Each of the object's `count` rows at `array` let go: its words given
/// back and its counts cleared.
fn let_go(calls: &RowsCalls, array: usize, count: u32) {
    for index in 0..usize::try_from(count).unwrap_or(0) {
        let element = array + 16 * index;
        unsafe { poke::<u32>(element + 4, 0) };
        let words = unsafe { peek::<u64>(element + 8) };
        if words != 0 {
            unsafe { (calls.free)(words) };
        }
        unsafe { poke::<u32>(element, 0) };
        unsafe { poke::<u64>(element + 8, 0) };
    }
}

/// In the place of the reader of the rows of the archetype extension at
/// `object`: its rows, at +0x28, `+0x24` of them in room for `+0x20`, let
/// go; then, from its drawable's first texture with a view and memory of
/// its own and some rows, the array grown where it lacks room and each row
/// read anew, its words copied into memory of the thread allocator's.
pub(super) fn read(calls: &RowsCalls, layer: &Layer, object: usize) {
    let first = unsafe { peek::<u64>(object + 8) };
    if first == 0 {
        return;
    }
    let drawable = usize::try_from(unsafe { (calls.drawable)(first) }).unwrap_or(0);
    if drawable == 0 {
        return;
    }
    let inner = unsafe { peek::<usize>(drawable + 0x10) };
    let list = unsafe { peek::<usize>(inner + 0x30) } & !7;
    let_go(calls, unsafe { peek::<usize>(object + 0x28) }, unsafe {
        peek::<u32>(object + 0x24)
    });
    unsafe { poke::<u32>(object + 0x24, 0) };
    if list == 0 {
        return;
    }
    let Some(texture) = first_texture(calls, list) else {
        return;
    };
    let (rows, words) = measures(u32::from(unsafe { peek::<u16>(texture + 0x38) }));
    if unsafe { peek::<u32>(object + 0x20) } < rows {
        let fresh = unsafe { (calls.alloc)(8, u64::from(rows) * 16) };
        let old = unsafe { peek::<u64>(object + 0x28) };
        if old != 0 {
            unsafe { (calls.free)(old) };
        }
        unsafe { poke::<u64>(object + 0x28, fresh) };
        unsafe { poke::<u32>(object + 0x20, rows) };
    }
    let array = unsafe { peek::<usize>(object + 0x28) };
    let (rows, words) = (
        usize::try_from(rows).unwrap_or(0),
        usize::try_from(words).unwrap_or(0),
    );
    for index in 0..rows {
        unsafe { poke::<[u8; 16]>(array + 16 * index, [0; 16]) };
    }
    unsafe { poke::<u32>(object + 0x24, u32::try_from(rows).unwrap_or(0)) };
    let Some(source) = words_of(layer, texture, rows * words * 4) else {
        return;
    };
    for row in 0..rows {
        let found = row_words(&source, row, words);
        let count = u32::try_from(found.len()).unwrap_or(0);
        let copied = if found.is_empty() {
            0
        } else {
            let made = unsafe { (calls.alloc)(4, u64::from(count) * 4) };
            if made == 0 {
                super::super::premise("the thread allocator had no room for a row of words");
            } else {
                let at = usize::try_from(made).unwrap_or(0);
                for (index, word) in found.iter().enumerate() {
                    unsafe { poke::<u32>(at + 4 * index, *word) };
                }
            }
            made
        };
        let element = array + 16 * row;
        unsafe { poke::<u32>(element + 4, 0) };
        let old = unsafe { peek::<u64>(element + 8) };
        if old != 0 {
            unsafe { (calls.free)(old) };
        }
        let count = if copied == 0 { 0 } else { count };
        unsafe { poke::<u32>(element, count) };
        unsafe { poke::<u32>(element + 4, count) };
        unsafe { poke::<u64>(element + 8, copied) };
    }
}
