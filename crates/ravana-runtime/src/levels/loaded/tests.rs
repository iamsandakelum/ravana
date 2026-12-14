//! The loaded textures' transcriptions on memory of their own standing for
//! the game's textures, views, caches and objects, the game's functions
//! standing in as fakes that note each call.

use std::cell::RefCell;

use ravana_graphics::resource::tokens::{Image, Layer};

use super::super::game::{peek, poke};
use super::caches::{self, CacheCalls};
use super::place::{self, PlaceCalls};
use super::ramp;
use super::rows::{self, RowsCalls};
use super::views::{self, Fill, Fills, Pick, Source};

/// A call of the game's a fake noted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// A placed texture's base.
    Base,
    /// A state track made: levels, slices, bind.
    Track(u64, u64, u64),
    /// A resource made at this address with these bytes.
    Create(u64, u64),
    /// A view set up.
    ViewInit,
    /// A view's clamp.
    Clamp,
    /// A view written.
    Write,
    /// The thread allocator gave this memory back.
    Free(u64),
}

thread_local! {
    /// The calls noted on this thread.
    static CALLS: RefCell<Vec<Call>> = const { RefCell::new(Vec::new()) };
    /// What the plain size gives.
    static PLAIN: RefCell<u64> = const { RefCell::new(0) };
}

/// Notes `call`.
fn note(call: Call) {
    CALLS.with(|calls| calls.borrow_mut().push(call));
}

/// The calls noted so far, taken.
fn calls() -> Vec<Call> {
    CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()))
}

/// Notes a placed texture's base.
unsafe extern "system" fn base(_texture: u64) -> u64 {
    note(Call::Base);
    0
}

/// Every bind wants a state track.
unsafe extern "system" fn wants_track(_bind: u64) -> u64 {
    1
}

/// Notes a state track made.
unsafe extern "system" fn track(_texture: u64, levels: u64, slices: u64, bind: u64) -> u64 {
    note(Call::Track(levels, slices, bind));
    0
}

/// The plain size this thread was given, less a level each call.
unsafe extern "system" fn plain_size(_description: u64) -> u64 {
    PLAIN.with(|plain| {
        let size = *plain.borrow();
        *plain.borrow_mut() = size / 2;
        size
    })
}

/// Notes a resource made, and sets the texture's memory field as the game's
/// does: the placement's address.
unsafe extern "system" fn create(texture: u64, placement: u64, _a: u64, _b: u64) -> u64 {
    let at = usize::try_from(placement).unwrap();
    let address = unsafe { peek::<u64>(at + 0x10) };
    note(Call::Create(address, unsafe { peek::<u64>(at + 0x18) }));
    unsafe { poke::<u64>(usize::try_from(texture).unwrap() + 0x18, address) };
    1
}

/// Notes a view set up.
unsafe extern "system" fn view_init(_view: u64) -> u64 {
    note(Call::ViewInit);
    0
}

/// Notes a view's clamp.
unsafe extern "system" fn clamp(_texture: u64, _clamp: u64, _params: u64) -> u64 {
    note(Call::Clamp);
    0
}

/// Notes a view written, which succeeds.
unsafe extern "system" fn write(_view: u64, _texture: u64, _params: u64) -> u64 {
    note(Call::Write);
    1
}

/// Writes no description.
unsafe extern "system" fn describe(_out: u64, _description: u64, _bind: u64, _one: u64) -> u64 {
    0
}

/// A texture's 0x80 bytes, 16-byte aligned, with a view of 0x20 at
/// `view`.
fn texture(view: &mut [u64; 4]) -> [u64; 16] {
    let mut texture = [0_u64; 16];
    texture[5] = view.as_mut_ptr().addr() as u64;
    texture
}

/// A loaded texture's place keeps the game's lines with no token to hand
/// out: its table, its state track by levels and slices (one for a
/// volume), its levels cut one at a time while its memory holds less than
/// their plain bytes, its resource made at its memory with its bytes, and
/// its view set up with the kind its dimension says, every slice and
/// level, written with its parameters.
#[test]
fn places_keep_the_games_lines() {
    let params = [7_u8; 16];
    let place_calls = PlaceCalls {
        place_base: base,
        needs_state_track: wants_track,
        alloc_state_track: track,
        plain_size,
        create,
        view_init,
        view_clamp: clamp,
        view_writer: write,
        d3d_description: describe,
        vtable: 0x5150_0000,
        view_params: params.as_ptr().addr(),
    };
    let mut view = [0_u64; 4];
    let mut owned = texture(&mut view);
    let at = owned.as_mut_ptr().addr();
    unsafe { poke::<u16>(at + 0xC, 0x002) };
    unsafe { poke::<u32>(at + 8, 0x1000) };
    unsafe { poke::<u16>(at + 0xE, 0x21) };
    unsafe { poke::<u64>(at + 0x18, 0xABC_0000) };
    unsafe { poke::<u16>(at + 0x3C, 1) };
    unsafe { poke::<u8>(at + 0x3E, 3) };
    unsafe { poke::<u8>(at + 0x42, 6) };
    unsafe { poke::<u16>(at + 0x4C, 0x55) };
    PLAIN.with(|plain| *plain.borrow_mut() = 0x8000);
    let layer = Layer::new(false);
    assert_eq!(place::place(&place_calls, &layer, at, false), at);
    assert_eq!(unsafe { peek::<u64>(at) }, 0x5150_0000);
    assert_eq!(unsafe { peek::<u8>(at + 0x42) }, 4);
    assert_eq!(
        calls(),
        [
            Call::Base,
            Call::Track(6, 1, 0x21),
            Call::Create(0xABC_0000, 0x2000),
            Call::ViewInit,
            Call::Clamp,
            Call::Write
        ]
    );
    let v = view.as_ptr().addr();
    assert_eq!(unsafe { peek::<u64>(v + 8) }, at as u64);
    assert_eq!(unsafe { peek::<u8>(v + 0x10) }, 0xA3);
    assert_eq!(unsafe { peek::<u32>(v + 0x12) }, u32::MAX);
    assert_eq!(unsafe { peek::<u16>(v + 0x16) }, u16::MAX);
}

/// The view kinds a place writes by a texture's dimension, array size,
/// cube flag and the sign of its flags byte, as the game's place writes
/// them.
#[test]
fn views_take_the_games_kinds() {
    for (dimension, array, cube, flags, kind) in [
        (0_u8, 1_u16, 0_u8, 0_i8, 0x20_u8),
        (0, 2, 0, 0, 0x30),
        (1, 1, 0, 0, 0x41),
        (1, 1, 1, 0, 0x51),
        (1, 4, 0, 0, 0x61),
        (1, 1, 1, -1, 0x71),
        (2, 6, 0, 0, 0x82),
        (2, 12, 0, 0, 0x92),
        (3, 1, 0, 0, 0xA3),
        (5, 1, 0, 0, 0x14),
    ] {
        let mut view = [0_u64; 4];
        let mut owned = texture(&mut view);
        let at = owned.as_mut_ptr().addr();
        unsafe { poke::<u16>(at + 0x3C, array) };
        unsafe { poke::<u8>(at + 0x3E, dimension) };
        unsafe { poke::<u8>(at + 0x41, cube) };
        unsafe { poke::<i8>(at + 0x45, flags) };
        assert_eq!(
            place::view_kind(at),
            kind,
            "dimension {dimension}, array {array}"
        );
    }
}

/// Moves memory into the processor's window: one byte on.
unsafe extern "system" fn moved(memory: u64, _object: u64) -> u64 {
    memory + 1
}

/// A fill sets its view once, from the texture its global holds: the layout
/// its index picks among the swizzle mode's ten, the texture's measures and
/// its memory in the processor's window; one picking by height takes its
/// first layout for that height; a view with texels is left as it is.
#[test]
fn fills_set_their_views_once() {
    let layouts: Vec<u64> = (0..20).map(|index| 0x1000 + index).collect();
    let fills = Fills {
        layouts: layouts.as_ptr().addr(),
        cpu_address: moved,
    };
    let mut owned = Box::new([0_u64; 16]);
    let texture = owned.as_mut_ptr().addr();
    unsafe { poke::<u16>(texture + 0x38, 256) };
    unsafe { poke::<u16>(texture + 0x3A, 2112) };
    unsafe { poke::<u64>(texture + 0x18, 0x7000) };
    unsafe { poke::<u8>(texture + 0x40, 9) };
    let global = [texture as u64];
    let mut view = [0_u64; 4];
    let fill = Fill {
        view: view.as_mut_ptr().addr(),
        source: Source::Global(global.as_ptr().addr()),
        pick: Pick::ByHeight(2112, 1, 6),
    };
    let layer = Layer::new(false);
    views::fill(&fills, &layer, &fill);
    assert_eq!(view[1], 0x7001);
    assert_eq!(view[2], 256 | 2112 << 32);
    assert_eq!(view[3], 0x1000 + 11);
    view[3] = 0;
    views::fill(&fills, &layer, &fill);
    assert_eq!(view[3], 0);
}

/// A plain layout finds an element row by row and slice by slice, at the
/// bytes of an element, of a row and of a slice of its image.
#[test]
fn plain_layouts_find_texels_row_by_row() {
    let image = Image {
        bytes: vec![0_u8; 4 * 8 * 2 * 3].into(),
        width: 8,
        height: 2,
        depth: 3,
        row_bytes: 32,
        rows: 2,
    };
    let (layout, texels) = views::plain_layout(&image, 4);
    assert_eq!(texels, image.bytes.as_ptr().addr());
    let methods = unsafe { peek::<usize>(layout) };
    let offset = unsafe { peek::<usize>(methods + 16) };
    let offset = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(u64, u64, u64, u64, u64) -> u64>(
            offset,
        )
    };
    assert_eq!(
        unsafe { offset(layout as u64, 3, 1, 2, 0) },
        3 * 4 + 32 + 2 * 64
    );
    let element = unsafe { peek::<usize>(methods + 8) };
    let element =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64) -> u64>(element) };
    assert_eq!(unsafe { element(layout as u64) }, 4);
}

/// Memory of the general heap's, aligned to 16 bytes, kept for the run.
unsafe extern "system" fn new16(bytes: u64) -> u64 {
    let words = usize::try_from(bytes.div_ceil(16)).unwrap();
    Box::leak(vec![0_u128; words].into_boxed_slice())
        .as_mut_ptr()
        .addr() as u64
}

/// The game's item of a level: the level plus 0x1000.
unsafe extern "system" fn level_item(_texture: u64, level: u64, _wait: u64) -> u64 {
    0x1000 + level
}

/// No item made without a copy.
unsafe extern "system" fn no_item(_texture: u64, _kind: u64, _level: u64) -> u64 {
    0
}

/// Room for `count` pointers in the array at `array`: a fresh one.
unsafe extern "system" fn reserve(array: u64, count: u64) -> u64 {
    let at = usize::try_from(array).unwrap();
    let fresh = Box::leak(vec![0_u64; usize::try_from(count).unwrap()].into_boxed_slice());
    unsafe { poke::<u64>(at + 8, fresh.as_mut_ptr().addr() as u64) };
    unsafe { poke::<u32>(at, u32::try_from(count).unwrap()) };
    0
}

/// Nothing, as a fake of any of the reader's functions of one argument.
unsafe extern "system" fn none_of(_value: u64) -> u64 {
    0
}

/// Nothing, as a fake of the dictionary's texture getter.
unsafe extern "system" fn no_texture(_dictionary: u64, _hash: u64) -> u64 {
    0
}

/// Nothing, as a fake of the thread's storage maker.
unsafe extern "system" fn no_storage() -> u64 {
    0
}

/// No static storage block.
const fn no_block(_index: u32) -> usize {
    0
}

/// The one readback's calls, on fakes that do nothing: the caches of title
/// memory never reach them.
fn reader_calls() -> super::super::reader::ReaderCalls {
    super::super::reader::ReaderCalls {
        dictionary_ready: none_of,
        texture_by_hash: no_texture,
        item_create: none_of,
        item_destination_free: none_of,
        item_destructor: none_of,
        bits: none_of,
        thread_storage: no_storage,
        static_storage: no_block,
        linear_offset: 0,
        readback: 0,
        thread_index: 0,
        hash: 0,
    }
}

/// The caches' calls on fakes.
fn cache_calls() -> CacheCalls {
    CacheCalls {
        new16,
        readback_level: level_item,
        item_level: no_item,
        array_reserve: reserve,
    }
}

/// A block texture's cache of level 0 holds the game's item of level 0 at
/// its start, its 0x400 tags none and the locks after them clear.
#[test]
fn block_caches_are_made_as_the_games() {
    let mut owned = Box::new([0_u64; 16]);
    let texture = owned.as_mut_ptr().addr();
    unsafe { poke::<u64>(texture + 0x18, 0x7000) };
    unsafe { poke::<u8>(texture + 0x3F, 71) };
    let layer = Layer::new(false);
    let reading = reader_calls();
    let cache = caches::bc_cache(&cache_calls(), &reading, &layer, texture);
    let at = usize::try_from(cache).unwrap();
    assert_eq!(unsafe { peek::<u64>(at) }, 0x1000);
    assert_eq!(unsafe { peek::<[u8; 0x400]>(at + 0x4008) }, [0xFF; 0x400]);
    assert_eq!(unsafe { peek::<[u8; 0x100]>(at + 0x4408) }, [0; 0x100]);
}

/// A wind entry asking every level gets a cache for each of its texture's,
/// each with its 256 tags empty, their count and the level's item; one
/// asking level 0 alone gets one; one with caches already is left.
#[test]
fn wind_entries_get_a_cache_a_level() {
    let mut owned = Box::new([0_u64; 16]);
    let texture = owned.as_mut_ptr().addr();
    unsafe { poke::<u64>(texture + 0x18, 0x7000) };
    unsafe { poke::<u8>(texture + 0x42, 3) };
    let layer = Layer::new(false);
    let reading = reader_calls();
    for (every, count) in [(1_u8, 3_u32), (0, 1)] {
        let mut entry = vec![0_u64; 0x100 / 8];
        let at = entry.as_mut_ptr().addr();
        unsafe { poke::<u8>(at + 0xB9, every) };
        unsafe { poke::<u64>(at + 0xD0, texture as u64) };
        caches::wind_caches(&cache_calls(), &reading, &layer, at);
        assert_eq!(unsafe { peek::<u32>(at + 0xDC) }, count);
        let array = unsafe { peek::<usize>(at + 0xE0) };
        for level in 0..usize::try_from(count).unwrap() {
            let cache = unsafe { peek::<usize>(array + 8 * level) };
            assert_eq!(unsafe { peek::<u32>(cache) }, u32::MAX);
            assert_eq!(unsafe { peek::<u64>(cache + 4) }, 0xDEAD_BEEF_DEAD_BEEF);
            assert_eq!(unsafe { peek::<u32>(cache + 0x1000) }, 0x100);
            assert_eq!(
                unsafe { peek::<u64>(cache + 0x1008) },
                0x1000 + level as u64
            );
        }
        let before = unsafe { peek::<u64>(at + 0xE0) };
        caches::wind_caches(&cache_calls(), &reading, &layer, at);
        assert_eq!(unsafe { peek::<u64>(at + 0xE0) }, before);
    }
}

thread_local! {
    /// The drawable the fake gives.
    static DRAWABLE: RefCell<u64> = const { RefCell::new(0) };
}

/// The drawable of this thread.
unsafe extern "system" fn drawable(_object: u64) -> u64 {
    DRAWABLE.with(|drawable| *drawable.borrow())
}

/// Memory of the thread allocator's, kept for the run.
unsafe extern "system" fn alloc(_alignment: u64, bytes: u64) -> u64 {
    let words = usize::try_from(bytes.div_ceil(8)).unwrap().max(1);
    Box::leak(vec![0_u64; words].into_boxed_slice())
        .as_mut_ptr()
        .addr() as u64
}

/// Notes memory given back.
unsafe extern "system" fn free(memory: u64) -> u64 {
    note(Call::Free(memory));
    0
}

/// An archetype extension's rows are let go and read again from its
/// drawable's first texture with a view and memory of its own: a texture of
/// width 513 holds four rows of 128 words, each read up to the word that
/// ends a row, into memory of the thread allocator's; read again, the
/// words of the three rows that had some are given back first.
#[test]
fn rows_are_read_up_to_their_end_word() {
    let default_view = [0xD0_u64];
    let rows_calls = RowsCalls {
        drawable,
        alloc,
        free,
        default_view: default_view.as_ptr().addr(),
    };
    let mut memory = vec![7_u32; 4 * 128];
    for (row, end) in [(0_usize, 3_usize), (1, 0), (2, 127)] {
        memory[row * 128 + end] = 0xFFFF_BBFF;
    }
    let mut skipped = Box::new([0_u64; 16]);
    let first = skipped.as_mut_ptr().addr();
    unsafe { poke::<u64>(first + 0x28, 0xD0) };
    let mut owned = Box::new([0_u64; 16]);
    let texture = owned.as_mut_ptr().addr();
    unsafe { poke::<u64>(texture + 0x18, memory.as_ptr().addr() as u64) };
    unsafe { poke::<u64>(texture + 0x28, 0x99) };
    unsafe { poke::<u16>(texture + 0x38, 513) };
    let list = [first as u64, texture as u64, 0];
    let mut inner = [0_u64; 8];
    inner[6] = list.as_ptr().addr() as u64;
    let mut outer = [0_u64; 4];
    outer[2] = inner.as_ptr().addr() as u64;
    DRAWABLE.with(|drawable| *drawable.borrow_mut() = outer.as_ptr().addr() as u64);
    let mut object = vec![0_u64; 8];
    let at = object.as_mut_ptr().addr();
    unsafe { poke::<u64>(at + 8, 1) };
    let layer = Layer::new(false);
    rows::read(&rows_calls, &layer, at);
    assert_eq!(unsafe { peek::<u32>(at + 0x24) }, 4);
    assert_eq!(unsafe { peek::<u32>(at + 0x20) }, 4);
    let array = unsafe { peek::<usize>(at + 0x28) };
    let counts: Vec<u32> = (0..4)
        .map(|row| unsafe { peek::<u32>(array + 16 * row) })
        .collect();
    assert_eq!(counts, [3, 0, 127, 128]);
    let words = unsafe { peek::<usize>(array + 8) };
    assert_eq!(unsafe { peek::<[u32; 3]>(words) }, [7; 3]);
    calls();
    rows::read(&rows_calls, &layer, at);
    assert_eq!(calls().len(), 3);
}

/// The colour ramp's calls of title memory are the game's, a layout asked
/// after them too.
#[test]
fn ramp_calls_of_title_memory_are_the_games() {
    let calls = ramp::RampCalls {
        cpu_address: moved,
        layout_create: level_item_layout,
    };
    let layer = Layer::new(false);
    assert_eq!(ramp::address(&calls, &layer, 0x7000, 0), 0x7001);
    assert_eq!(ramp::layout(&calls, 0x40), 0x41);
}

/// The game's layout of a key: the key plus 1.
unsafe extern "system" fn level_item_layout(key: u64) -> u64 {
    key + 1
}

/// The pages in the maps' card chunks are given up with
/// `RAVANA_LOADED_PAGES=1` on every PC, never with `0`, and unset as the
/// memory tier asks: on a PC of 16 GiB or less.
#[test]
fn card_pages_follow_the_tier() {
    use ravana_sys::memory::{Tier, Tiered};
    let tier = |tier| Tiered::of(tier).loaded_card_pages;
    assert!(super::card_pages(None, tier(Tier::Small)));
    assert!(!super::card_pages(None, tier(Tier::Limited)));
    assert!(!super::card_pages(None, tier(Tier::Large)));
    assert!(super::card_pages(Some("1"), tier(Tier::Large)));
    assert!(!super::card_pages(Some("0"), tier(Tier::Small)));
    assert!(super::card_pages(Some("yes"), tier(Tier::Small)));
}
