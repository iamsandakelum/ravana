//! The card levels' transcriptions on memory of their own standing for the
//! game's class table, slots, job, ring, texinfos and textures, the game's
//! functions standing in as fakes that note each call.

use std::cell::RefCell;

use ravana_graphics::resource::tokens::{self, Image, Layer};

use super::super::game::{Calls, Class, Entry, Game, memory_of, peek, poke};
use super::super::reader::{self, ReaderCalls};
use super::super::{residency, swap};

/// A call of the game's a fake noted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// The pool's use less these bytes.
    Pool(i64),
    /// A read of this many bytes at this offset of the file.
    Read(u64, u64),
    /// A texture made placed at this address with a view of these bytes.
    Create(u64, u64),
    /// A texture took another's storage, or 0.
    Take(u64, u64),
    /// A texture's reference let go.
    Release(u64),
    /// A texture's views from this level.
    View(u64, u64),
    /// A slot's views from this level.
    SlotView(u64, u64),
    /// A slot pushed onto the free list.
    Free(u64),
}

thread_local! {
    /// The calls noted on this thread.
    static CALLS: RefCell<Vec<Call>> = const { RefCell::new(Vec::new()) };
    /// What the rounding gives for a size: none, the size as it is.
    static ROUNDED: RefCell<Option<u32>> = const { RefCell::new(None) };
}

/// Notes `call`.
fn note(call: Call) {
    CALLS.with(|calls| calls.borrow_mut().push(call));
}

/// The calls noted so far, taken.
fn calls() -> Vec<Call> {
    CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()))
}

/// Notes the pool given back these bytes.
unsafe extern "system" fn pool_release(bytes: u64) -> u64 {
    note(Call::Pool(bytes.cast_signed()));
    0
}

/// The size as the rounding of this thread gives it.
unsafe extern "system" fn round_size(bytes: u64) -> u64 {
    ROUNDED.with(|rounded| rounded.borrow().map_or(bytes, u64::from))
}

/// A level entry's place in its file: a mebibyte an entry.
unsafe extern "system" fn file_offset(_texinfo: u64, entry: u64) -> u64 {
    entry << 20
}

/// The one file.
unsafe extern "system" fn file_object(_index: u64) -> u64 {
    0xF11E
}

/// Notes a read of its offset and bytes.
unsafe extern "system" fn read(_file: u64, offset: u64, _to: u64, _at: u64, bytes: u64) -> u64 {
    note(Call::Read(offset, bytes));
    0
}

/// The reads issued: 77.
unsafe extern "system" fn issued_seq() -> u64 {
    77
}

/// A texture of its own placed where asked, noted with its view.
unsafe extern "system" fn create(
    _owner: u64,
    _description: u64,
    _cpu: u64,
    _map: u64,
    placement: u64,
    _bind: u64,
    _gpu: u64,
    _clear: u64,
    _packed: u64,
    _existing: u64,
) -> u64 {
    let address = unsafe { peek::<u64>(usize::try_from(placement).unwrap() + 0x10) };
    let view = unsafe { peek::<u64>(usize::try_from(placement).unwrap() + 0x18) };
    note(Call::Create(address, view));
    let texture = Box::leak(Box::new([0_u8; 0x50]));
    let at = texture.as_mut_ptr().addr();
    unsafe { poke::<u64>(at + 0x18, address) };
    at as u64
}

/// A name hash that is not the reader's.
unsafe extern "system" fn name_hash(_texinfo: u64) -> u64 {
    0x1234
}

/// Notes a texture taking another's storage.
unsafe extern "system" fn take_storage(texture: u64, from: u64) -> u64 {
    note(Call::Take(texture, from));
    0
}

/// Notes a texture let go.
unsafe extern "system" fn release_ref(texture: u64) -> u64 {
    note(Call::Release(texture));
    0
}

/// Notes a texture's views moved.
unsafe extern "system" fn set_min_mip(texture: u64, _kind: u64, first: u64) -> u64 {
    note(Call::View(texture, first));
    0
}

/// Notes a slot's views moved.
unsafe extern "system" fn slot_set_min_mip(slot: u64, first: u64) -> u64 {
    note(Call::SlotView(slot, first));
    0
}

/// A level's bytes: 96 KiB.
unsafe extern "system" fn class_level_bytes(_key: u64, _entry: u64) -> u64 {
    0x1_8000
}

/// A slot's requested bytes: 192 KiB.
unsafe extern "system" fn requested_bytes(_key: u64, _slot: u64) -> u64 {
    0x3_0000
}

/// Notes a slot pushed onto the free list.
unsafe extern "system" fn push_free(texinfo: u64) -> u64 {
    note(Call::Free(texinfo));
    0
}

/// Writes the description of a 2D texture of 256 by 256 texels and nine
/// levels in RGBA8, the console's 14 words.
unsafe extern "system" fn d3d_description(
    out: u64,
    _description: u64,
    _bind: u64,
    _swizzle: u64,
) -> u64 {
    let mut words = [0_u32; 14];
    words[0] = 3;
    words[4] = 256;
    words[6] = 256;
    words[7] = 1 | 9 << 16;
    words[8] = 28;
    words[9] = 1;
    unsafe { poke::<[u32; 14]>(usize::try_from(out).unwrap(), words) };
    0
}

/// Memory standing for the game's: one class, one slot, one texinfo, a job
/// with a ring of four entries, the lists and a file record.
struct World {
    /// The class table, the class at key 1.
    classes: Vec<u8>,
    /// The slots.
    slots: Vec<u8>,
    /// The pointer to the slots.
    slots_at: Box<usize>,
    /// The texinfo.
    texinfo: Vec<u8>,
    /// The job.
    job: Vec<u8>,
    /// The ring's header: its entries and, at +0x10, its capacity.
    ring: Vec<u8>,
    /// The ring's entries.
    entries: Vec<u8>,
    /// The heads of the pending and reading lists and the reading tail.
    lists: Box<[usize; 3]>,
    /// The mip files' records, none.
    files: Vec<usize>,
    /// The token layer.
    tokens: &'static Layer,
}

impl World {
    /// A world whose class has `whole` levels reloading whole of four level
    /// entries, each 16 pages from page `4 * entry`, one slice.
    fn new(whole: u32) -> Self {
        let mut world = Self {
            classes: vec![0; 56 * 2],
            slots: vec![0; 16],
            slots_at: Box::new(0),
            texinfo: vec![0; 8],
            job: vec![0; 0x100],
            ring: vec![0; 0x20],
            entries: vec![0; 16 * 4],
            lists: Box::new([0; 3]),
            files: vec![0; 256],
            tokens: Box::leak(Box::new(Layer::new(false))),
        };
        let class = world.class().0;
        unsafe { poke::<u32>(class, 1) };
        unsafe { poke::<u32>(class + 4, 4 | whole << 24) };
        for entry in 0..4 {
            unsafe { poke::<u16>(class + 24 + 2 * entry, u16::try_from(4 * entry).unwrap()) };
            unsafe { poke::<u16>(class + 32 + 2 * entry, 16) };
        }
        unsafe { poke::<u16>(class + 40, 1) };
        unsafe { poke::<u32>(class + 44, 0x10_0000) };
        unsafe { poke::<u16>(class + 48, 0x10) };
        *world.slots_at = world.slots.as_ptr().addr();
        unsafe { poke::<u32>(world.texinfo.as_ptr().addr(), 1) };
        let ring = world.ring.as_mut_ptr().addr();
        unsafe { poke::<usize>(ring, world.entries.as_ptr().addr()) };
        unsafe { poke::<u32>(ring + 0x10, 4) };
        let job = world.job.as_mut_ptr().addr();
        unsafe { poke::<usize>(job + 0x60, ring) };
        world.lists[0] = job;
        world
    }

    /// The game as the transcriptions see it.
    fn game(&self) -> Game {
        Game {
            calls: Calls {
                pool_release,
                round_size,
                file_offset,
                file_object,
                read,
                issued_seq,
                create,
                name_hash,
                take_storage,
                release_ref,
                set_min_mip,
                slot_set_min_mip,
                class_level_bytes,
                requested_bytes,
                push_free,
                d3d_description,
            },
            classes: self.classes.as_ptr().addr(),
            slots: std::ptr::from_ref(&*self.slots_at).addr(),
            jobs_pending: self.lists.as_ptr().addr(),
            jobs_reading: self.lists.as_ptr().addr() + 8,
            jobs_tail: self.lists.as_ptr().addr() + 16,
            files: self.files.as_ptr().addr(),
            tokens: self.tokens,
        }
    }

    /// The class.
    fn class(&self) -> Class {
        Class(self.classes.as_ptr().addr() + 56)
    }

    /// The texinfo's address.
    fn texinfo(&self) -> usize {
        self.texinfo.as_ptr().addr()
    }

    /// The job's address.
    fn job(&self) -> usize {
        self.job.as_ptr().addr()
    }

    /// Puts one entry in the ring, holding `held` levels and wanting
    /// `wanted`, with `memory`: the entry.
    fn entry(&mut self, held: u64, wanted: u64, memory: u64) -> Entry {
        let at = self.entries.as_mut_ptr().addr();
        unsafe { poke::<u64>(at, held | self.texinfo() as u64 | wanted << 61) };
        unsafe { poke::<u64>(at + 8, memory) };
        let job = self.job();
        unsafe { poke::<u32>(job + 0x68, 0) };
        unsafe { poke::<u32>(job + 0x6C, 1) };
        Entry(at)
    }

    /// Runs the residency update of the job with `game`, the job at the
    /// head of the pending list as the game has it and the reading list
    /// empty: the reads issued.
    fn update(&mut self, game: &Game) -> u64 {
        let job = self.job();
        *self.lists = [job, 0, 0];
        unsafe { poke::<usize>(job, 0) };
        residency::update(game, job)
    }

    /// The slot's address.
    fn slot(&self) -> usize {
        self.slots.as_ptr().addr()
    }
}

/// A first residency of a whole set hands out a whole token, makes the
/// slot's texture at it with a view of the class's bytes, reads the set
/// from its first level entry, settles the pool's count and moves the job
/// to the reading list stamped with the reads issued.
#[test]
fn first_whole_residency() {
    let mut world = World::new(3);
    let entry = world.entry(0, 2, 0);
    let game = world.game();
    assert_eq!(world.update(&game), 77);
    let texture = unsafe { peek::<u64>(world.slot()) };
    let token = memory_of(texture);
    assert!(tokens::is_token(token));
    assert_eq!(entry.memory(), texture);
    assert_eq!(
        calls(),
        [
            Call::Create(token, 0x10_0000),
            Call::Read(2 << 20, 16 << 12),
            Call::Pool(0),
        ]
    );
    assert_eq!(world.lists[1], world.job());
    assert_eq!(world.lists[2], world.job());
    assert_eq!(unsafe { peek::<u64>(world.job() + 0x58) }, 77);
    assert!(world.tokens.reads_pending(token));
}

/// A first residency in place hands out an in-place token of the class's
/// bytes, made into the slot's texture with a view of those bytes less the
/// in-place base, and reads every level from the start to the end of the
/// level entry its levels start at.
#[test]
fn first_residency_in_place() {
    let mut world = World::new(1);
    world.entry(0, 3, 0);
    let game = world.game();
    world.update(&game);
    let token = memory_of(unsafe { peek::<u64>(world.slot()) });
    assert!(tokens::is_token(token));
    assert_eq!(
        calls(),
        [
            Call::Create(token, 0x10_0000 - 0x10),
            Call::Read(3 << 20, (16 + 4) << 12),
            Call::Pool(0),
        ]
    );
}

/// An in-place set grows: the slot texture's token takes the levels from
/// the new first level entry, and the new levels are read from the next
/// entry to the end of the last, into their place in the range.
#[test]
fn in_place_growth() {
    let mut world = World::new(1);
    world.entry(0, 2, 0);
    let game = world.game();
    world.update(&game);
    let texture = unsafe { peek::<u64>(world.slot()) };
    let token = memory_of(texture);
    calls();
    world.entry(2, 3, 0);
    world.update(&game);
    assert_eq!(memory_of(texture), token);
    assert_eq!(
        calls(),
        [Call::Read(1 << 20, (16 + 4 - 4) << 12), Call::Pool(0)]
    );
}

/// A whole set grows into another whole set: a new whole token in the
/// entry, its set read whole from its first level entry, the slot's texture
/// left to the swap.
#[test]
fn whole_sets_grow_into_a_new_whole_token() {
    let mut world = World::new(3);
    let entry = world.entry(1, 2, 0);
    let game = world.game();
    world.update(&game);
    let token = entry.memory();
    assert!(tokens::is_token(token));
    assert_eq!(unsafe { peek::<u64>(world.slot()) }, 0);
    assert_eq!(calls(), [Call::Read(2 << 20, 16 << 12), Call::Pool(0)]);
    assert!(world.tokens.reads_pending(token));
}

/// A whole set grows past the class's whole levels: a new in-place token in
/// the entry, every level read into it, from the coarsest level entry to
/// the end of the new first one.
#[test]
fn whole_sets_grow_into_an_in_place_token() {
    let mut world = World::new(1);
    let entry = world.entry(1, 3, 0);
    let game = world.game();
    world.update(&game);
    assert!(tokens::is_token(entry.memory()));
    assert_eq!(
        calls(),
        [Call::Read(3 << 20, (16 + 4) << 12), Call::Pool(0)]
    );
}

/// A drop of a whole set to no level gives its token back and lets the
/// slot's texture go; a small size counted at its hand-out is given back at
/// it, so the pool's count comes back to where it was.
#[test]
fn whole_sets_drop_to_none_and_small_sizes_count_at_their_size() {
    let mut world = World::new(3);
    ROUNDED.with(|rounded| *rounded.borrow_mut() = Some(0x1_2000));
    world.entry(0, 2, 0);
    let game = world.game();
    world.update(&game);
    let texture = unsafe { peek::<u64>(world.slot()) };
    let token = memory_of(texture);
    assert_eq!(calls().last(), Some(&Call::Pool(-0x1_2000)));
    world.entry(2, 0, 0);
    world.update(&game);
    assert_eq!(memory_of(texture), 0);
    assert_eq!(unsafe { peek::<u64>(world.slot()) }, 0);
    assert_eq!(calls(), [Call::Release(texture), Call::Pool(0x1_2000)]);
    assert!(!world.tokens.reads_pending(token));
    ROUNDED.with(|rounded| *rounded.borrow_mut() = None);
}

/// A drop of an in-place set to fewer levels shrinks its token's level set,
/// with no read, and holds the slot's resident levels to those left.
#[test]
fn in_place_sets_drop_to_fewer_levels() {
    let mut world = World::new(1);
    world.entry(0, 3, 0);
    let game = world.game();
    world.update(&game);
    let slot = world.slot();
    unsafe { poke::<u8>(slot + 14, 3) };
    calls();
    world.entry(3, 2, 0);
    world.update(&game);
    assert_eq!(unsafe { peek::<u8>(slot + 14) }, 2);
    assert_eq!(calls(), [Call::Pool(0)]);
}

/// A drop to a coarser whole set reads the set again whole into a new
/// whole token in the entry, and the slot asks those levels.
#[test]
fn drops_to_a_coarser_whole_set_read_it_again() {
    let mut world = World::new(3);
    let entry = world.entry(3, 2, 0);
    let game = world.game();
    world.update(&game);
    assert!(tokens::is_token(entry.memory()));
    assert_eq!(unsafe { peek::<u8>(world.slot() + 12) }, 2);
    assert_eq!(calls(), [Call::Read(2 << 20, 16 << 12), Call::Pool(0)]);
}

/// The job's pages reserved and given back settle the pool's count: freed
/// pages first, then the reserved ones less what small ranges counted.
#[test]
fn the_pool_count_settles_reserved_and_freed_pages() {
    let mut world = World::new(3);
    let job = world.job();
    unsafe { poke::<i32>(job + 0x7C, -2) };
    unsafe { poke::<i32>(job + 0x78, 3) };
    world.update(&world.game());
    assert_eq!(calls(), [Call::Pool(0x2_0000), Call::Pool(0x3_0000)]);
}

/// A swap of a whole set puts the entry's token in the texture's memory
/// field with the set's pitch and count word, keeps the old memory in the
/// entry and counts a swap pending; the view moves at once without a late
/// view. A swap in place moves only the counters.
#[test]
fn swaps_take_the_entrys_levels() {
    let mut world = World::new(3);
    let texture = Box::leak(Box::new([0_u8; 0x50]));
    let at = texture.as_mut_ptr().addr();
    unsafe { poke::<u64>(at + 0x18, 0xAAAA) };
    unsafe { poke::<u16>(at + 0xC, 0x7123) };
    unsafe { poke::<u64>(world.slot(), at as u64) };
    let token = tokens::TOKEN_BIT | 1 << 24 | 5;
    let entry = world.entry(1, 2, token);
    let game = world.game();
    swap::swap_in(&game, world.texinfo(), entry);
    assert_eq!(memory_of(at as u64), token);
    assert_eq!(unsafe { peek::<u16>(at + 0xC) }, 0x7400);
    assert_eq!(unsafe { peek::<u32>(at + 8) }, (16 << 12) >> 10);
    assert_eq!(entry.memory(), 0xAAAA);
    assert_eq!(unsafe { peek::<u8>(world.slot() + 11) }, 1);
    assert_eq!(calls(), [Call::View(at as u64, 15)]);
    let first = World::new(1);
    let slot = first.slot();
    unsafe { poke::<u64>(slot, at as u64) };
    let mut first = first;
    let entry = first.entry(0, 3, 0);
    swap::swap_in(&first.game(), first.texinfo(), entry);
    assert_eq!(unsafe { peek::<u8>(slot + 14) }, 3);
    assert_eq!(unsafe { peek::<u8>(slot + 12) }, 3);
    assert_eq!(calls(), [Call::View(at as u64, 1)]);
}

/// The release after a whole swap gives the old token back with the pool's
/// count, and at the last swap pending moves the resident levels and the
/// slot's view.
#[test]
fn releases_give_old_memory_back() {
    let mut world = World::new(3);
    let game = world.game();
    let token = game.tokens.hand_out(&tokens::Range {
        kind: tokens::Kind::Whole,
        texinfo: world.texinfo(),
        class: 1,
        description: [0; 14],
        first: 3,
        size: 16 << 12,
        cpu_read: false,
        shifted: false,
        content: None,
    });
    let slot = world.slot();
    unsafe { poke::<u8>(slot + 11, 1) };
    let entry = world.entry(1, 2, token);
    swap::release_levels(&game, world.texinfo(), entry);
    assert_eq!(unsafe { peek::<u8>(slot + 11) }, 0);
    assert_eq!(unsafe { peek::<u8>(slot + 14) }, 2);
    assert_eq!(unsafe { peek::<u8>(slot + 12) }, 2);
    assert_eq!(calls(), [Call::SlotView(0, 2), Call::Pool(16 << 12)]);
    assert!(!game.tokens.reads_pending(token));
}

/// The questions before a release and a drop: yes with no level held, for
/// a set in place staying in place, and for anything that is no token
/// (said); else while no read into the token is still to land.
#[test]
fn ready_questions_follow_the_tokens_reads() {
    let mut world = World::new(1);
    world.entry(0, 3, 0);
    let game = world.game();
    world.update(&game);
    let token = memory_of(unsafe { peek::<u64>(world.slot()) });
    assert!(swap::release_ready(&game, 1, 0, token));
    assert!(swap::release_ready(&game, 1, 2 | 3 << 61, token));
    assert!(!swap::release_ready(&game, 1, 1 | 3 << 61, token));
    assert!(swap::release_ready(&game, 1, 1 | 3 << 61, 0x1234));
    assert!(swap::drop_ready(&game, world.texinfo(), 0));
    assert!(!swap::drop_ready(&game, world.texinfo(), 3 | 2 << 61));
    calls();
}

/// A slot's memory freed: an in-place texture gives its token back with no
/// count; then the field is cleared and the slot pushed onto the free list.
#[test]
fn slots_free_their_memory() {
    let mut world = World::new(1);
    world.entry(0, 3, 0);
    let game = world.game();
    world.update(&game);
    let texture = unsafe { peek::<u64>(world.slot()) };
    let token = memory_of(texture);
    unsafe { poke::<u8>(world.slot() + 12, 3) };
    calls();
    let field = world.slot();
    assert_eq!(swap::slot_free(&game, world.texinfo(), field), texture);
    assert_eq!(memory_of(texture), 0);
    assert_eq!(unsafe { peek::<u64>(field) }, 0);
    assert_eq!(calls(), [Call::Free(world.texinfo() as u64)]);
    assert!(!game.tokens.reads_pending(token));
}

/// The dictionary is ready.
unsafe extern "system" fn ready(_dictionary: u64) -> u64 {
    1
}

/// The texture of this thread for the reader.
unsafe extern "system" fn by_hash(_dictionary: u64, _hash: u64) -> u64 {
    THE_TEXTURE.with(|texture| *texture.borrow())
}

/// No readback item.
unsafe extern "system" fn no_item(_texture: u64) -> u64 {
    0
}

/// Does nothing.
unsafe extern "system" fn nothing(_value: u64) -> u64 {
    0
}

/// Thirty-two bits an element.
unsafe extern "system" fn bits(_format: u64) -> u64 {
    32
}

/// The thread's storage made: nothing to do.
unsafe extern "system" fn storage() -> u64 {
    0
}

/// No static storage block.
const fn no_storage(_index: u32) -> usize {
    0
}

thread_local! {
    /// The texture the dictionary gives the reader.
    static THE_TEXTURE: RefCell<u64> = const { RefCell::new(0) };
    /// The readback item the fake makes.
    static THE_ITEM: RefCell<u64> = const { RefCell::new(0) };
    /// The thread's static storage block.
    static THE_BLOCK: RefCell<usize> = const { RefCell::new(0) };
    /// Whether the item was made while the reader said it was reading back.
    static MADE_READING: RefCell<bool> = const { RefCell::new(false) };
}

/// The readback item of this thread, noting whether the reader said it was
/// reading back while it was made.
unsafe extern "system" fn item_of(_texture: u64) -> u64 {
    MADE_READING.with(|made| *made.borrow_mut() = reader::reading());
    THE_ITEM.with(|item| *item.borrow())
}

/// The static storage block of this thread.
fn storage_block(_index: u32) -> usize {
    THE_BLOCK.with(|block| *block.borrow())
}

/// The fake item's texel reader: the four bytes of texel (x, y) of its
/// plain image, at its layout object's row pitch, the first four of the
/// texel written.
unsafe extern "system" fn texel_at(
    item: usize,
    out: usize,
    x: u64,
    y: u64,
    _z: u64,
    _slice: u64,
    _level: u64,
    _mode: u64,
    _flags: u64,
) -> u64 {
    let plain = unsafe { peek::<usize>(item + 0x18) };
    let object = unsafe { peek::<usize>(item + 0x38) };
    let pitch = u64::from(unsafe { peek::<u32>(object + 32) });
    let at = plain + usize::try_from(y * pitch + 4 * x).unwrap();
    let mut texel = [0_u8; 16];
    texel[..4].copy_from_slice(&unsafe { peek::<[u8; 4]>(at) });
    unsafe { poke::<[u8; 16]>(out, texel) };
    0
}

/// The reader does nothing once done; stores the texture it finds; and
/// while its texture's token has no plain image yet it returns, counted,
/// to be called again.
#[test]
fn the_reader_waits_for_its_image() {
    let mut globals = vec![0_u8; 0x30];
    let mut index = 0_u32;
    let calls = ReaderCalls {
        dictionary_ready: ready,
        texture_by_hash: by_hash,
        item_create: no_item,
        item_destination_free: nothing,
        item_destructor: nothing,
        bits,
        thread_storage: storage,
        static_storage: no_storage,
        linear_offset: 0,
        readback: globals.as_mut_ptr().addr(),
        thread_index: std::ptr::from_mut(&mut index).addr(),
        hash: 0x5EED,
    };
    let layer: &'static Layer = Box::leak(Box::new(Layer::new(false)));
    let token = layer.hand_out(&tokens::Range {
        kind: tokens::Kind::Whole,
        texinfo: 0x1000,
        class: 1,
        description: [0; 14],
        first: 0,
        size: 0x1000,
        cpu_read: true,
        shifted: false,
        content: None,
    });
    let texture = Box::leak(Box::new([0_u8; 0x50]));
    let at = texture.as_mut_ptr().addr();
    unsafe { poke::<u64>(at + 0x18, token) };
    THE_TEXTURE.with(|texture| *texture.borrow_mut() = at as u64);
    let before = reader::waited();
    reader::read_once(&calls, layer);
    assert_eq!(
        unsafe { peek::<u64>(globals.as_ptr().addr() + 8) },
        at as u64
    );
    assert!(reader::waited() > before);
    globals[4] = 1;
    let done = reader::waited();
    reader::read_once(&calls, layer);
    assert_eq!(reader::waited(), done);
}

/// The reader hands its image to the item in its plain-image mode, laid out
/// at the item's row pitch, tells the game's context so, reads every texel
/// through the item's reader, column by column, into the game's table, then
/// lets the item go and is done; the item is made while the reader says it
/// is reading back, so the sizing's read of the token is no premise broken,
/// and only then.
#[test]
fn the_reader_reads_its_image_through_the_item() {
    let mut globals = vec![0_u64; 0x40];
    let readback = globals.as_mut_ptr().addr();
    let mut index = 0_u32;
    let functions = [0_usize, 0, 0, 0x4321];
    let mut object = vec![0_u64; 9];
    let object_at = object.as_mut_ptr().addr();
    unsafe { poke::<usize>(object_at, functions.as_ptr().addr()) };
    unsafe { poke::<u32>(object_at + 32, 32) };
    unsafe { poke::<u32>(object_at + 36, 64) };
    unsafe { poke::<u32>(object_at + 48, 4) };
    let item_functions = [texel_at as *const () as usize, 0];
    let mut item = vec![0_u64; 12];
    let item_at = item.as_mut_ptr().addr();
    unsafe { poke::<usize>(item_at, item_functions.as_ptr().addr()) };
    unsafe { poke::<[u16; 3]>(item_at + 8, [4, 2, 1]) };
    unsafe { poke::<[u8; 2]>(item_at + 0xE, [2, 28]) };
    unsafe { poke::<usize>(item_at + 0x38, object_at) };
    let mut context = vec![0_u8; 0x1_21A8];
    let mut block = vec![0_u64; 0x12B0 / 8];
    let block_at = block.as_mut_ptr().addr();
    unsafe { poke::<u8>(block_at + 8, 1) };
    unsafe { poke::<usize>(block_at + 0x12A8, context.as_mut_ptr().addr()) };
    THE_ITEM.with(|made| *made.borrow_mut() = item_at as u64);
    THE_BLOCK.with(|made| *made.borrow_mut() = block_at);
    let calls = ReaderCalls {
        dictionary_ready: ready,
        texture_by_hash: by_hash,
        item_create: item_of,
        item_destination_free: nothing,
        item_destructor: nothing,
        bits,
        thread_storage: storage,
        static_storage: storage_block,
        linear_offset: 0x4321,
        readback,
        thread_index: std::ptr::from_mut(&mut index).addr(),
        hash: 0x5EED,
    };
    let image = Image {
        bytes: (0..32_u8).collect::<Vec<_>>().into(),
        width: 4,
        height: 2,
        depth: 1,
        row_bytes: 16,
        rows: 2,
    };
    reader::hand_over(&calls, 0x7E57, &image);
    for x in 0..4_u8 {
        for y in 0..2_u8 {
            let at = readback + 0x20 + 16 * usize::from(x * 2 + y);
            let first = y * 16 + x * 4;
            let texel = unsafe { peek::<[u8; 16]>(at) };
            assert_eq!(texel[..4], [first, first + 1, first + 2, first + 3]);
        }
    }
    assert_eq!(context[0x1_21A4], 1);
    assert_eq!(unsafe { peek::<u8>(item_at + 0x4A) }, 1);
    assert_eq!(globals[2], 0);
    assert_eq!(unsafe { peek::<u8>(readback + 4) }, 1);
    assert!(MADE_READING.with(|made| *made.borrow()));
    assert!(!reader::reading());
    drop((item, object, block));
}
