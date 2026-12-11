//! Spec 05 3.23 at its plainest: rounds follow the title's own writes into
//! its placed shader-visible descriptor heaps, with values of their own.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use super::copy_slots::{pattern, title_texture};
use super::method;
use crate::descriptor::SAMPLERS;
use crate::descriptor::aside::hold_off;
use crate::descriptor::copy::{TESTED, simple};
use crate::descriptor::fills::describe;
use crate::descriptor::heap::{DescriptorHeap, Marked, create};
use crate::descriptor::pc::rebuild_slot;
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::round::{
    Seen, Shape, changed_records, counts, left_to_draws, pieces, round, with_records,
};
use crate::descriptor::write::{sampler, shader_resource};
use crate::draw::backlog::{Backlog, Shadow};
use crate::draw::heap_pass;
use crate::draw::stamps::{Stamps, Switches};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, Copies, copy_of};

/// A heap of `kind` with `count` slots and `flags`, at the placement
/// address and size when they are given: the result and the heap.
pub(super) fn heap(kind: u32, count: u32, flags: u32, placement: (u64, u64)) -> (i32, *mut c_void) {
    ravana_sys::probe::install();
    let description = [
        u64::from(kind) | u64::from(count) << 32,
        u64::from(flags),
        placement.0,
        placement.1,
    ];
    let mut out = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    (made, out)
}

/// Releases the object at `this` once: the references left.
pub(super) fn release(this: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// The slots a range of memory touches are the whole ones under it, cut
/// to the mirrored slots; a range outside them touches none.
#[test]
fn finds_the_slots_a_range_touches() {
    let shape = Shape {
        start: 0x1000,
        step: 32,
        count: 100,
    };
    assert_eq!(shape.end(), 0x1000 + 3_200);
    assert_eq!(shape.slots((0x1000, 0x1040)), (0, 2));
    assert_eq!(shape.slots((0x1010, 0x1041)), (0, 3));
    assert_eq!(shape.slots((0x0, 0x9000)), (0, 100));
    assert_eq!(shape.slots((0x3000, 0x4000)), (0, 0));
    assert_eq!(shape.slots((0x1c40, 0x1c41)), (98, 99));
}

/// A slot holds a record when its first four bytes are the record tag.
#[test]
fn finds_records_in_slots() {
    let shape = Shape {
        start: 0,
        step: 16,
        count: 8,
    };
    let mut bytes = vec![0_u8; 3 * 16];
    bytes[16..20].copy_from_slice(&VIEW_TAG.to_le_bytes());
    bytes[32] = 1;
    assert_eq!(
        with_records(shape, 4, &bytes),
        vec![(4, false), (5, true), (6, false)]
    );
}

/// A point sampler clamping every way, in the PC's thirteen words.
pub(super) fn point_sampler() -> [u32; 13] {
    [0, 3, 3, 3, 0, 1, 1, 0, 0, 0, 0, 0, f32::MAX.to_bits()]
}

/// On the card: a sampler record the title copies as bytes into a placed
/// shader-visible heap with a card side shows only once a round has run,
/// and shows nothing again once the bytes are cleared and a round has
/// run; a heap in Ravana's own memory is left to the title's calls.
#[test]
fn rounds_follow_raw_writes() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, scratch) = heap(1, 4, 0, (0, 0));
    assert_eq!(made, S_OK);
    let source = unsafe { Object::<DescriptorHeap>::state(scratch) }.start();
    let words = point_sampler();
    unsafe { sampler(std::ptr::null_mut(), &raw const words, source) };
    let mut memory = vec![0_u64; 16 * 2];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(1, 16, 1, (at as u64, 16 * 16));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(placed) };
    assert!(title.placed());
    let Some(card) = title.card_side() else {
        panic!("no card side of a placed sampler heap");
    };
    let slot = at + 5 * 16;
    let copy = |to: usize| unsafe {
        std::ptr::copy_nonoverlapping(
            std::ptr::with_exposed_provenance::<u8>(source),
            std::ptr::with_exposed_provenance_mut::<u8>(to),
            16,
        );
    };
    copy(slot);
    assert!(!card.shows(5));
    round(host);
    assert!(card.shows(5));
    assert!(!card.shows(4));
    unsafe { std::ptr::write_bytes(std::ptr::with_exposed_provenance_mut::<u8>(slot), 0, 16) };
    round(host);
    assert!(!card.shows(5));
    let (made, own) = heap(1, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let unplaced = unsafe { Object::<DescriptorHeap>::state(own) };
    assert!(!unplaced.placed());
    let Some(own_card) = unplaced.card_side() else {
        panic!("no card side of a sampler heap");
    };
    copy(unplaced.start() + 2 * 16);
    round(host);
    assert!(!own_card.shows(2));
    assert_eq!((release(scratch), release(placed), release(own)), (0, 0, 0));
    drop(memory);
}

/// A heap's marked slots: ranges marked across words and single slots are
/// taken together, in order and each once, and a second taking finds none;
/// the room is the slots rounded up to a whole 64, what lies past it left
/// out. A slot unmarked says whether it was marked, and the marked slots
/// are listed through a filter without being taken.
#[test]
fn marks_slots_without_a_lock() {
    let marked = Marked::new(200);
    assert_eq!(marked.take_marked(), Vec::<u32>::new());
    marked.mark(60, 70);
    marked.mark(3, 4);
    marked.mark(64, 65);
    marked.mark(250, 300);
    marked.mark(9, 9);
    let mut expected = vec![3];
    expected.extend(60..70);
    expected.extend(250..256);
    assert_eq!(marked.take_marked(), expected);
    assert_eq!(marked.take_marked(), Vec::<u32>::new());
    marked.mark(0, 64);
    assert_eq!(marked.take_marked(), (0..64).collect::<Vec<u32>>());
    assert_eq!(Marked::default().take_marked(), Vec::<u32>::new());
    marked.mark_one(130);
    marked.mark_one(131);
    marked.mark_one(u32::MAX);
    assert!(marked.is_marked(130) && !marked.is_marked(129));
    assert_eq!(marked.marked(|slot| slot % 2 == 1), [131]);
    assert_eq!(marked.marked_in(0xAAAA_AAAA_AAAA_AAAA), [131]);
    assert_eq!(marked.marked_in(u64::MAX), [130, 131]);
    assert!(marked.unmark(130) && !marked.unmark(130) && !marked.unmark(u32::MAX));
    assert_eq!(marked.marked(|_| true), [131]);
}

/// On the card, with copies left to the rounds on the copying thread: a
/// sampler record copied through the device's simple copy into a placed
/// heap with a card side is made by the next round, not by the copy, and
/// two copied as one range into a heap in Ravana's own memory are made by
/// the round from the copy's marks; one copied into a heap with no card
/// side yet waits for it and is made with it. Copies are left to the
/// rounds by default too, so a later copy shows from the next round on.
/// Unasked rounds are kept off meanwhile.
#[test]
fn copies_left_to_rounds() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = hold_off();
    let state = |this: *mut c_void| unsafe { Object::<DescriptorHeap>::state(this) };
    let (made, scratch) = heap(1, 4, 0, (0, 0));
    assert_eq!(made, S_OK);
    let source = state(scratch).start();
    let words = point_sampler();
    for slot in 0..2 {
        unsafe { sampler(std::ptr::null_mut(), &raw const words, source + slot * 16) };
    }
    let mut memory = vec![0_u64; 16 * 2];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(1, 16, 1, (at as u64, 16 * 16));
    assert_eq!(made, S_OK);
    let Some(card) = state(placed).card_side() else {
        panic!("no card side of a placed sampler heap");
    };
    let (made, own) = heap(1, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let unplaced = state(own);
    let Some(own_card) = unplaced.card_side() else {
        panic!("no card side of a sampler heap");
    };
    let (made, later) = heap(1, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let waiting = state(later);
    let none = std::ptr::null_mut();
    TESTED.set(true);
    unsafe { simple(none, 1, at + 5 * 16, source, SAMPLERS) };
    unsafe { simple(none, 2, unplaced.start() + 2 * 16, source, SAMPLERS) };
    unsafe { simple(none, 1, waiting.start() + 3 * 16, source, SAMPLERS) };
    TESTED.set(false);
    assert!(!card.shows(5));
    assert!(!own_card.shows(2) && !own_card.shows(3));
    assert_eq!(waiting.pending(), vec![3]);
    round(host);
    assert!(card.shows(5) && !card.shows(4));
    assert!(own_card.shows(2) && own_card.shows(3) && !own_card.shows(4));
    let Some(waiting_card) = waiting.card_side() else {
        panic!("no card side of a sampler heap made after its copy");
    };
    assert!(waiting_card.shows(3));
    unsafe { simple(none, 1, unplaced.start() + 7 * 16, source, SAMPLERS) };
    assert!(!own_card.shows(7));
    round(host);
    assert!(own_card.shows(7));
    drop((card, own_card, waiting_card));
    assert_eq!(
        (
            release(scratch),
            release(placed),
            release(own),
            release(later)
        ),
        (0, 0, 0, 0)
    );
    drop(memory);
}

/// The 32 bytes of a slot holding the record `(i, g)`.
fn record_words(i: u32, g: u32) -> Vec<u8> {
    let mut words = vec![0_u8; 32];
    words[..4].copy_from_slice(&VIEW_TAG.to_le_bytes());
    words[4..8].copy_from_slice(&i.to_le_bytes());
    words[8..12].copy_from_slice(&g.to_le_bytes());
    words
}

/// The key a slot keeps of the record `(i, g)`.
fn key(i: u32, g: u32) -> u64 {
    u64::from(g) << 32 | u64::from(i)
}

/// Spec 05 3.23's compare: of the slots read, only those whose record is
/// not the one last seen are found, with the new key, 0 for a record that
/// went; the last seen take the new ones, so the same bytes again find
/// nothing; slots past the last seen are passed by.
#[test]
fn compares_records_with_the_last_seen() {
    let shape = Shape {
        start: 0,
        step: 32,
        count: 5,
    };
    let mut bytes = Vec::new();
    bytes.extend(record_words(7, 1));
    bytes.extend(record_words(8, 1));
    bytes.extend(vec![0_u8; 32]);
    bytes.extend(record_words(6, 2));
    let mut last = vec![0, 0, key(7, 1), key(9, 1), key(5, 1)];
    assert_eq!(
        changed_records(shape, 2, &bytes, &mut last),
        vec![(3, key(8, 1)), (4, 0)]
    );
    assert_eq!(last, [0, 0, key(7, 1), key(8, 1), 0]);
    assert_eq!(
        changed_records(shape, 2, &bytes, &mut last),
        Vec::<(u32, u64)>::new()
    );
}

/// Spec 05 3.16: a new record of a slot a draw read through a table is
/// left to the draws for 8 frames after the read, and a slot no table
/// read is not.
#[test]
fn leaves_tables_to_draws() {
    let shadow = Arc::new(Shadow::new(16));
    let queue = Mutex::new(Backlog::new(Arc::clone(&shadow)));
    let stamps = Stamps::new(16);
    let plain = Switches {
        kept: false,
        reread: false,
    };
    stamps.table((3, 100, true), (&queue, &shadow), plain);
    stamps.table((4, 100, false), (&queue, &shadow), plain);
    assert!(left_to_draws(&stamps, 3, 100));
    assert!(left_to_draws(&stamps, 3, 108));
    assert!(!left_to_draws(&stamps, 3, 109));
    assert!(left_to_draws(&stamps, 4, 104));
    assert!(!left_to_draws(&stamps, 5, 100));
}

/// New records of constant and placed views wait 4 frames for a draw:
/// those found in a frame come back together 4 frames on, in order and
/// each once, and later ones wait their own 4 frames.
#[test]
fn waits_four_frames_for_a_draw() {
    let mut seen = Seen::default();
    seen.wait(10, vec![9, 4, 9]);
    seen.wait(12, vec![4]);
    assert_eq!(seen.take_waited(13), Vec::<u32>::new());
    assert_eq!(seen.take_waited(14), vec![4, 9]);
    assert_eq!(seen.take_waited(15), Vec::<u32>::new());
    assert_eq!(seen.take_waited(16), vec![4]);
    assert_eq!(seen.take_waited(40), Vec::<u32>::new());
}

/// On the card, with the textures' copies made as a draw's first use makes
/// them: of two view records the title copies as bytes into a placed view
/// heap, the one in a slot no table read is made by the round and the one
/// in a slot a draw read through a table is left to the draw; a new record
/// copied over a made slot a draw reads through a table is left too, the
/// slot showing what it was made from until the draw makes it from the new
/// record. Each slot is stamped before its record is copied, so a round
/// run aside in between finds it a table's too. Unasked rounds are kept
/// off meanwhile: one running beside the test's own takes the record it
/// copied, and makes the slot only after the test looks.
#[test]
fn rounds_leave_draws_tables() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = hold_off();
    let textures = [title_texture(&pattern(23)), title_texture(&pattern(24))];
    let (made, scratch) = heap(0, 4, 0, (0, 0));
    assert_eq!(made, S_OK);
    let scratch_heap = unsafe { Object::<DescriptorHeap>::state(scratch) };
    let sources = [
        scratch_heap.handle(0).unwrap(),
        scratch_heap.handle(1).unwrap(),
    ];
    for (source, (_, texture)) in sources.into_iter().zip(&textures) {
        unsafe { shader_resource(std::ptr::null_mut(), *texture, std::ptr::null(), source) };
    }
    let keys = sources.map(|source| {
        let (i, g) = unsafe { record::read(source, VIEW_TAG) }.unwrap();
        key(i, g)
    });
    assert_ne!(keys[0], keys[1]);
    let mut memory = vec![0_u64; 16 * 4];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(0, 16, 1, (at as u64, 16 * 32));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(placed) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a placed view heap");
    };
    let copy = |source: usize, slot: usize| unsafe {
        std::ptr::copy_nonoverlapping(
            std::ptr::with_exposed_provenance::<u8>(source),
            std::ptr::with_exposed_provenance_mut::<u8>(at + slot * 32),
            32,
        );
    };
    let copies: Vec<_> = textures
        .iter()
        .filter_map(|&(_, texture)| unsafe { copy_of(texture.expose_provenance(), Ask::Make) })
        .collect();
    assert_eq!(copies.len(), 2);
    copy(sources[0], 5);
    round(host);
    assert_eq!(card.built_key(5), keys[0]);
    heap_pass::table_slot(title, 6, true);
    copy(sources[0], 6);
    round(host);
    assert!(!card.shows(6));
    heap_pass::table_slot(title, 5, true);
    copy(sources[1], 5);
    round(host);
    assert_eq!(card.built_key(5), keys[0]);
    rebuild_slot(host, &card, title, 5, true);
    assert_eq!(card.built_key(5), keys[1]);
    drop((card, copies));
    assert_eq!((release(scratch), release(placed)), (0, 0));
    for (texture_memory, texture) in textures {
        assert_eq!(release(texture), 0);
        drop(texture_memory);
    }
    drop(memory);
}

/// A round looks only at the pages the write log shows written since it
/// last looked: every page of the heap the first time, then none while no
/// write comes, then only the page written, once.
#[test]
fn looks_only_at_pages_written_since() {
    let page = 64_u64 << 10;
    let from = 0x1_0000_0000_u64;
    let to = from + 3 * page;
    let mut seen = Seen::default();
    assert_eq!(seen.written_since((from, to), &[], 5), vec![(from, to)]);
    assert_eq!(
        seen.written_since((from, to), &[], 6),
        Vec::<(u64, u64)>::new()
    );
    let written = [(from / page + 1, 7)];
    assert_eq!(
        seen.written_since((from, to), &written, 8),
        vec![(from + page, from + 2 * page)]
    );
    assert_eq!(
        seen.written_since((from, to), &written, 9),
        Vec::<(u64, u64)>::new()
    );
}

/// A round reads the written runs in pieces of 8 pages of 64 KiB at most,
/// or 2 in fine jobs, each within its run and cut to the mirrored slots.
#[test]
fn reads_runs_in_pieces_of_eight_pages() {
    let page = 64_u64 << 10;
    let shape = Shape {
        start: 0x10_0000,
        step: 32,
        count: 20 * 2048,
    };
    let start = shape.start;
    let runs = [
        (start, start + 2 * page),
        (start + 4 * page, start + 21 * page),
    ];
    assert_eq!(
        pieces(shape, &runs, 8),
        vec![(0, 2 * 2048), (4 * 2048, 12 * 2048), (12 * 2048, 20 * 2048),]
    );
    let fine = pieces(shape, &runs, 2);
    assert_eq!(fine.len(), 1 + 8);
    assert_eq!(fine[0], (0, 2 * 2048));
    assert_eq!(fine[1], (4 * 2048, 6 * 2048));
    assert_eq!(fine[8], (18 * 2048, 20 * 2048));
}

/// Two texture view records the title could copy into its heaps, made in a
/// heap of Ravana's own, their textures' copies made as a draw's first use
/// makes them, so a round makes a slot showing one: what holds them, let go
/// after the test.
struct Records {
    /// The heap of Ravana's own holding the records.
    scratch: *mut c_void,
    /// The two records' handles.
    sources: [usize; 2],
    /// Their keys.
    keys: [u64; 2],
    /// The textures' memory and the textures.
    textures: [(Vec<u8>, *mut c_void); 2],
    /// The textures' copies.
    copies: Vec<Copies>,
}

impl Records {
    /// Records of textures of the patterns of `seeds`.
    fn new(seeds: [u8; 2]) -> Self {
        let textures = seeds.map(|seed| title_texture(&pattern(seed)));
        let (made, scratch) = heap(0, 4, 0, (0, 0));
        assert_eq!(made, S_OK);
        let held = unsafe { Object::<DescriptorHeap>::state(scratch) };
        let sources = [held.handle(0).unwrap(), held.handle(1).unwrap()];
        for (source, (_, texture)) in sources.into_iter().zip(&textures) {
            unsafe { shader_resource(std::ptr::null_mut(), *texture, std::ptr::null(), source) };
        }
        let keys = sources.map(|source| {
            let (i, g) = unsafe { record::read(source, VIEW_TAG) }.unwrap();
            key(i, g)
        });
        assert_ne!(keys[0], keys[1]);
        let copies: Vec<Copies> = textures
            .iter()
            .filter_map(|&(_, texture)| unsafe { copy_of(texture.expose_provenance(), Ask::Make) })
            .collect();
        assert_eq!(copies.len(), 2);
        Self {
            scratch,
            sources,
            keys,
            textures,
            copies,
        }
    }

    /// Copies record `record` over the slot at `to`, as the title's own
    /// copies do.
    fn copy(&self, record: usize, to: usize) {
        unsafe {
            std::ptr::copy_nonoverlapping(
                std::ptr::with_exposed_provenance::<u8>(self.sources[record]),
                std::ptr::with_exposed_provenance_mut::<u8>(to),
                32,
            );
        }
    }

    /// Lets the records, their heap, the textures and their copies go.
    fn let_go(self) {
        drop(self.copies);
        assert_eq!(release(self.scratch), 0);
        for (memory, texture) in self.textures {
            assert_eq!(release(texture), 0);
            drop(memory);
        }
    }
}

/// Tells the next round of the table of `count` slots at `table` that a
/// fill of the game's filled, as a bind does once it took the fill's note:
/// the layout it reads the count from is made here.
fn tell(table: usize, count: u16) {
    let mut layout = [0_u8; 16];
    layout[8..10].copy_from_slice(&count.to_le_bytes());
    describe(table as u64, layout.as_ptr().expose_provenance() as u64);
}

/// On the card, the textures' copies made: the slots of a table the game's
/// fills told are left to the draws by the round that takes the table and
/// by each round after that reads them again, as rounds over memory the
/// write log cannot answer for read the whole heap every time; a record the
/// title copies over one of them afterwards, which no fill tells, is made
/// by the next round. Unasked rounds are kept off meanwhile.
#[test]
fn told_tables_stay_the_draws() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = hold_off();
    let records = Records::new([25, 26]);
    let mut memory = vec![0_u64; 16 * 4];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(0, 16, 1, (at as u64, 16 * 32));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(placed) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a placed view heap");
    };
    round(host);
    records.copy(0, at + 5 * 32);
    records.copy(1, at + 6 * 32);
    tell(at + 5 * 32, 2);
    round(host);
    assert_eq!((card.built_key(5), card.built_key(6)), (0, 0));
    round(host);
    assert_eq!((card.built_key(5), card.built_key(6)), (0, 0));
    records.copy(1, at + 5 * 32);
    round(host);
    assert_eq!((card.built_key(5), card.built_key(6)), (records.keys[1], 0));
    drop(card);
    assert_eq!(release(placed), 0);
    records.let_go();
    drop(memory);
}

/// On the card: a round over a heap the game keeps writing, which reads
/// every slot again, makes only the slot whose record changed since the
/// round before, and counts every slot it read as looked at. Unasked
/// rounds are kept off meanwhile.
#[test]
fn a_changed_slot_alone_is_made_again() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = hold_off();
    let records = Records::new([27, 28]);
    let mut memory = vec![0_u64; 16 * 4];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(0, 16, 1, (at as u64, 16 * 32));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(placed) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a placed view heap");
    };
    records.copy(0, at + 3 * 32);
    records.copy(1, at + 9 * 32);
    round(host);
    assert_eq!(
        (card.built_key(3), card.built_key(9)),
        (records.keys[0], records.keys[1])
    );
    let (looked, made) = counts();
    records.copy(0, at + 9 * 32);
    round(host);
    let (looked_now, made_now) = counts();
    assert_eq!(made_now - made, 1);
    assert!(looked_now - looked >= 16);
    assert_eq!(
        (card.built_key(3), card.built_key(9)),
        (records.keys[0], records.keys[0])
    );
    drop(card);
    assert_eq!(release(placed), 0);
    records.let_go();
    drop(memory);
}
