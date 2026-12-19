//! The records' census: buffer records sorted by their view and the class
//! of the memory they show, split pages found from the copies that answer
//! for them, texture views counted distinct by frame, uploads told by what
//! asked them, slots holding no record told by what they hold, a table's
//! slots read end to end, and the lines' fields.

use std::sync::atomic::Ordering;

use ravana_programs::native::{Binding, ResourceKind, RootKind};

use super::{
    Asked, Asker, BUFFER, BY_HEAP, BYTES, Buffer, Class, Context, DESCRIPTORS, Form, Keys, Live,
    Memory, PAGE, Pages, READS, READYING_ONLY, RECORDS, Sorted, TABLES, TEXTURES, UNMARKED,
    UPLOAD_COUNTS, Unrecorded, WRITES, WRITTEN, asker, bit, cell, class_field, class_of, counted,
    heap_counted, heap_named, held_by, hex_words, page_holders, readying_field, section_field,
    serial_bit, set_bit, share, sort_view, table_in, touches_split, written_in,
};
use crate::descriptor::record::{self, Named, VIEW_TAG};
use crate::descriptor::view::TitleView;
use crate::descriptor::{SAMPLERS, VIEWS};
use crate::draw::plan::{SlotPlan, TablePlan};
use crate::draw::words::BoundHeap;

/// A state of the memory tables of the tests' own: each class's ranges
/// `[start, end)`, the objects the processor writes with whether a write
/// lock is open on each, and the buffer objects' memory by resource.
#[derive(Debug, Default)]
struct Fake {
    /// The fed heap.
    fed: Vec<(u64, u64)>,
    /// The allotments' range.
    allotted: Vec<(u64, u64)>,
    /// Objects the processor writes, each with whether a lock is open.
    objects: Vec<(u64, u64, bool)>,
    /// Takes.
    taken: Vec<(u64, u64)>,
    /// Read-back buffers.
    read_back: Vec<(u64, u64)>,
    /// Every buffer object.
    buffers: Vec<(u64, u64)>,
    /// The owned pool.
    owned: Vec<(u64, u64)>,
    /// Buffer objects' memory by resource: object, start, bytes.
    resources: Vec<(usize, u64, u64)>,
}

/// Whether one of `ranges` holds all of `[at, at + bytes)`.
fn holds(ranges: &[(u64, u64)], at: u64, bytes: u64) -> bool {
    ranges
        .iter()
        .any(|&(start, end)| start <= at && at + bytes.max(1) <= end)
}

impl Memory for Fake {
    fn allotted(&self, at: u64) -> bool {
        holds(&self.allotted, at, 1)
    }

    fn fed(&self, at: u64, bytes: u64) -> bool {
        holds(&self.fed, at, bytes)
    }

    fn object(&self, at: u64, bytes: u64) -> Option<bool> {
        self.objects
            .iter()
            .find(|&&(start, end, _)| start <= at && at + bytes.max(1) <= end)
            .map(|&(.., open)| open)
    }

    fn taken(&self, at: u64, bytes: u64) -> bool {
        holds(&self.taken, at, bytes)
    }

    fn read_back(&self, at: u64, bytes: u64) -> bool {
        holds(&self.read_back, at, bytes)
    }

    fn buffer(&self, at: u64, bytes: u64) -> Option<(u64, u64)> {
        self.buffers
            .iter()
            .filter(|&&(start, end)| start <= at && at + bytes.max(1) <= end)
            .max()
            .copied()
    }

    fn owned(&self, start: u64, end: u64) -> bool {
        holds(&self.owned, start, end - start)
    }

    fn extents(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        self.buffers
            .iter()
            .filter(|&&(from, to)| from < end && to > start)
            .copied()
            .collect()
    }

    fn object_memory(&self, resource: usize) -> Option<(u64, u64)> {
        self.resources
            .iter()
            .find(|&&(object, ..)| object == resource)
            .map(|&(_, start, bytes)| (start, bytes))
    }
}

/// The low word of `value`.
fn low(value: u64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap()
}

/// The high word of `value`.
fn high(value: u64) -> u32 {
    u32::try_from(value >> 32).unwrap()
}

/// A shader-resource view description of a buffer, the PC's layout:
/// `format`, from element `first`, `count` elements of `stride` bytes, raw
/// where `raw`.
fn srv(format: u32, (first, count, stride): (u32, u32, u32), raw: bool) -> [u32; 10] {
    [
        format,
        BUFFER,
        0x1688,
        0,
        first,
        0,
        count,
        stride,
        u32::from(raw),
        0,
    ]
}

/// An unordered view description of a buffer, the PC's layout, as [`srv`]
/// gives one.
fn uav(format: u32, (first, count, stride): (u32, u32, u32), raw: bool) -> [u32; 10] {
    [
        format,
        BUFFER,
        first,
        0,
        count,
        stride,
        0,
        0,
        u32::from(raw),
        0,
    ]
}

/// A placed view of `width` bytes of buffer memory at `address`, described
/// by `words`, unordered where `unordered`.
fn placed(unordered: bool, (address, width): (u64, u64), words: [u32; 10]) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = BUFFER;
    resource[4] = low(width);
    resource[5] = high(width);
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&words);
    view[10] = low(address);
    view[11] = high(address);
    TitleView::Placed {
        unordered,
        resource,
        view,
    }
}

/// A placed shader-resource view of a 2D texture at `address`.
fn placed_texture(address: u64) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = 3;
    resource[4] = 256;
    resource[6] = 256;
    let mut view = [0_u32; 16];
    view[0] = 28;
    view[1] = 4;
    view[2] = 0x1688;
    view[5] = 1;
    view[10] = low(address);
    view[11] = high(address);
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// The fed heap.
const FED: (u64, u64) = (0x1_0000_0000, 0x1_1000_0000);

/// An object the processor writes under an open write lock, and one with
/// none open.
const OBJECTS: [(u64, u64, bool); 2] = [
    (0x2_0000_0000, 0x2_0001_0000, true),
    (0x2_0010_0000, 0x2_0011_0000, false),
];

/// A take.
const TAKEN: (u64, u64) = (0x3_0000_0000, 0x3_0001_0000);

/// A read-back buffer.
const READ_BACK: (u64, u64) = (0x4_0000_0000, 0x4_0001_0000);

/// A buffer object in the owned pool.
const OWNED: (u64, u64) = (0x5_0000_0000, 0x5_0001_0000);

/// Any other buffer object.
const LOGGED: (u64, u64) = (0x6_0000_0000, 0x6_0001_0000);

/// The allotments' range, past the directory's 128 GiB.
const ALLOTTED: (u64, u64) = (0x40_0000_0000, 0x40_4000_0000);

/// Memory of every class, as the module's tables would answer for it.
fn classes() -> Fake {
    Fake {
        fed: vec![FED],
        allotted: vec![ALLOTTED],
        objects: OBJECTS.to_vec(),
        taken: vec![TAKEN],
        read_back: vec![READ_BACK],
        buffers: vec![
            (OBJECTS[0].0, OBJECTS[0].1),
            (OBJECTS[1].0, OBJECTS[1].1),
            TAKEN,
            READ_BACK,
            OWNED,
            LOGGED,
        ],
        owned: vec![(0x5_0000_0000, 0x5_1000_0000)],
        resources: vec![(0x1000, FED.0 + 0x100, 4096), (0x2000, TAKEN.0, 0x1_0000)],
    }
}

/// A buffer view as [`sort_view`] sorts one of `class`, not yet looked at
/// for splits.
fn sorted(unordered: bool, form: Form, range: (u64, u64), class: Class) -> Sorted {
    Sorted::Buffer {
        buffer: Buffer {
            unordered,
            form,
            range,
        },
        class,
        split: None,
    }
}

/// Buffer views of resource objects and of placed memory are sorted by
/// whether they are unordered, how they read and the bytes they show from
/// their first element, and by the class of that memory in the order the
/// memory table looks: the fed heap, a take, a window, an object under an
/// open lock, the owned pool, any other object, a read-back buffer, an
/// allotment past the directory; memory past it of no allotment, or no
/// buffer known behind a buffer description, is of no class.
#[test]
fn buffer_records_sort_by_view_and_class() {
    let memory = classes();
    let fed = TitleView::Resource {
        resource: 0x1000,
        description: Some(srv(39, (4, 16, 0), true)),
    };
    assert_eq!(
        sort_view(&memory, &fed),
        sorted(false, Form::Raw, (FED.0 + 0x110, 64), Class::Fed)
    );
    let taken = TitleView::Unordered {
        resource: 0x2000,
        counter: 0,
        description: Some(uav(0, (2, 10, 48), false)),
    };
    assert_eq!(
        sort_view(&memory, &taken),
        sorted(true, Form::Structured, (TAKEN.0 + 96, 480), Class::Taken)
    );
    let window = placed(false, (0x7_0000_1000, 256), srv(28, (0, 8, 0), false));
    assert_eq!(
        sort_view(&memory, &window),
        sorted(false, Form::Typed, (0x7_0000_1000, 32), Class::Windows)
    );
    let raw = |address: u64| placed(false, (address, 64), srv(39, (0, 16, 0), true));
    let class = |address: u64| match sort_view(&memory, &raw(address)) {
        Sorted::Buffer { class, .. } => class,
        other => panic!("{other:?}"),
    };
    assert_eq!(class(OBJECTS[0].0 + 0x100), Class::Objects);
    assert_eq!(memory.object(OBJECTS[0].0 + 0x100, 64), Some(true));
    assert_eq!(memory.object(OBJECTS[1].0, 64), Some(false));
    assert_eq!(class(OWNED.0 + 0x40), Class::Owned);
    assert_eq!(class(LOGGED.0 + 0x10), Class::Logged);
    assert_eq!(class(READ_BACK.0), Class::ReadBack);
    assert_eq!(class(ALLOTTED.0 + 0x100), Class::Allotted);
    assert_eq!(class(0x30_0000_0000), Class::Other);
    assert_eq!(class_of(&memory, (0, 64)), Class::Other);
    assert_eq!(class_of(&memory, (LOGGED.0, 0)), Class::Other);
    let unknown = TitleView::Resource {
        resource: 0x3000,
        description: Some(srv(39, (0, 16, 0), true)),
    };
    assert_eq!(
        sort_view(&memory, &unknown),
        sorted(false, Form::Raw, (0, 0), Class::Other)
    );
}

/// Views of no buffer: a resource object's with a texture's description is
/// a texture's, unordered where it is an unordered view, as is a placed
/// view of texture memory; constants and samplers are neither.
#[test]
fn other_records_sort_by_what_they_show() {
    let memory = classes();
    let mut words = srv(28, (0, 1, 0), false);
    words[1] = 4;
    let texture = TitleView::Resource {
        resource: 0x9000,
        description: Some(words),
    };
    assert_eq!(
        sort_view(&memory, &texture),
        Sorted::Texture { unordered: false }
    );
    let written = TitleView::Unordered {
        resource: 0x9000,
        counter: 0,
        description: Some(words),
    };
    assert_eq!(
        sort_view(&memory, &written),
        Sorted::Texture { unordered: true }
    );
    assert_eq!(
        sort_view(&memory, &placed_texture(0x7_2000_0000)),
        Sorted::Texture { unordered: false }
    );
    let constant = TitleView::Constant {
        address: FED.0,
        size: 256,
    };
    assert_eq!(sort_view(&memory, &constant), Sorted::Other);
    assert_eq!(
        sort_view(&memory, &TitleView::PcSampler([0; 13])),
        Sorted::Other
    );
}

/// Split pages: two objects in one page split it, an object filling its
/// page alone does not, nor does a window in a page no object meets; a
/// window beside an object splits their page, and the object's reads touch
/// the split from then on; the fed heap's pages are one copy but for its
/// end, where an object outside it splits the page. Each page touched and
/// split is counted once.
#[test]
fn split_pages_are_those_more_than_one_copy_answers() {
    let base = 0x10_0000 * PAGE;
    let page = |number: u64| base + number * PAGE;
    let mut memory = Fake {
        buffers: vec![(page(0), page(0) + 256), (page(0) + 256, page(1))],
        ..Fake::default()
    };
    let pages = Pages::new();
    assert!(touches_split(&memory, &pages, (page(0), 64), Class::Logged));
    assert!(bit(&pages.split, base / PAGE));
    memory.buffers.push((page(1), page(2)));
    assert!(!touches_split(
        &memory,
        &pages,
        (page(1) + 16, 64),
        Class::Logged
    ));
    memory.buffers.push((page(2), page(2) + 1024));
    assert!(!touches_split(
        &memory,
        &pages,
        (page(2), 64),
        Class::Logged
    ));
    assert!(touches_split(
        &memory,
        &pages,
        (page(2) + 2048, 64),
        Class::Windows
    ));
    assert!(touches_split(&memory, &pages, (page(2), 64), Class::Logged));
    assert!(!touches_split(
        &memory,
        &pages,
        (page(3), 64),
        Class::Windows
    ));
    memory.fed = vec![(page(8), page(10) + PAGE / 2)];
    memory.buffers.push((page(10) + PAGE / 2, page(11)));
    assert!(!touches_split(
        &memory,
        &pages,
        (page(8), 2 * PAGE),
        Class::Fed
    ));
    assert!(touches_split(
        &memory,
        &pages,
        (page(9), PAGE + 16),
        Class::Fed
    ));
    assert!(!touches_split(&memory, &pages, (0, 0), Class::Logged));
    assert!(!touches_split(&memory, &pages, (page(4), 64), Class::Other));
    assert_eq!(pages.take(), (7, 3));
    assert_eq!(pages.take(), (0, 0));
}

/// The copies answering for a page come from the tables: two buffer objects
/// registered in one page are both its extents and split it, a range in
/// one is that object's and a range beside them a window's.
#[test]
fn live_tables_answer_for_pages() {
    let start = 0x1F_0123_0000_u64;
    crate::memory::table::register(start, 256, 0xC0DE_0001);
    crate::memory::table::register(start + 256, 1024, 0xC0DE_0002);
    let found = (
        Live.buffer(start + 16, 16),
        Live.extents(start, start + PAGE),
        page_holders(&Live, start / PAGE),
        class_of(&Live, (start + 16, 16)),
        class_of(&Live, (start + 0x8000, 16)),
    );
    crate::memory::table::unregister(start, 0xC0DE_0001);
    crate::memory::table::unregister(start + 256, 0xC0DE_0002);
    assert_eq!(found.0, Some((start, start + 256)));
    assert_eq!(
        found.1,
        vec![(start, start + 256), (start + 256, start + 1280)]
    );
    assert_eq!(found.2, 2);
    assert_eq!(found.3, Class::Logged);
    assert_eq!(found.4, Class::Windows);
}

/// Distinct keys are counted by frame from the bits their hashes set, the
/// last frame's when the next begins and the most kept; a thread late with
/// an earlier frame turns nothing; the second's keys are counted and
/// cleared, the run's kept.
#[test]
fn view_keys_count_by_frame() {
    let keys = Keys::new();
    let frame = 1_u64 << 40;
    for key in 0..1000_u64 {
        keys.note(key * 7919 + 1, frame);
    }
    for key in 1..=10_u64 {
        keys.note(key * 7919 + 1, frame + 1);
    }
    for key in 0..5_u64 {
        keys.note(key * 104_729 + 3, frame + 1);
    }
    let last = keys.last.load(Ordering::Relaxed);
    assert!((998..=1000).contains(&last), "{last}");
    keys.note(42, frame);
    assert_eq!(keys.turned.load(Ordering::Relaxed), frame + 1);
    keys.note(1, frame + 2);
    assert_eq!(keys.last.load(Ordering::Relaxed), 15);
    assert_eq!(keys.most.load(Ordering::Relaxed), last);
    let (second, seen) = keys.take();
    assert!((1004..=1006).contains(&second), "{second}");
    assert!((1004..=1006).contains(&seen), "{seen}");
    assert_eq!(keys.take(), (0, seen));
}

/// An upload is told by what asked it since its copy's last staging: a
/// readying alone, anything else with or without one, or nothing seen; a
/// staging clears both asks, and one copy's asks are not another's.
#[test]
fn uploads_tell_what_asked_them() {
    let asked = Asked::new();
    let serial = 0x5EED;
    set_bit(&asked.readied, serial_bit(serial));
    assert_eq!(asker(&asked, serial), Asker::Readying);
    assert_eq!(asker(&asked, serial), Asker::Unseen);
    set_bit(&asked.readied, serial_bit(serial));
    set_bit(&asked.otherwise, serial_bit(serial));
    assert_eq!(asker(&asked, serial), Asker::Otherwise);
    set_bit(&asked.otherwise, serial_bit(serial + 1));
    assert_eq!(asker(&asked, serial), Asker::Unseen);
    assert_eq!(asker(&asked, serial + 1), Asker::Otherwise);
}

/// Where no kind words are written, a slot holding no record holds nothing
/// past its first word, where the pool's link may lie; a record naming a
/// view under that link, freed; or bytes no device method wrote, such as a
/// buffer descriptor of the console's.
#[test]
fn slots_without_records_tell_what_they_hold() {
    let mut linked = [0_u32; 8];
    linked[0] = 0x1234;
    assert_eq!(held_by(&linked, false), Unrecorded::Unwritten);
    let (i, g) = record::words(Named::Constant {
        address: 0x1_0000,
        size: 256,
    })
    .unwrap();
    assert_eq!(
        held_by(&[0x1234, i, g, 0, 0, 0, 0, 0], false),
        Unrecorded::Freed
    );
    let console = [0x8000_0000, 0x0010_0003, 0x1000, 0x2700_0FAC, 0, 0, 0, 0];
    assert_eq!(held_by(&console, false), Unrecorded::Foreign);
}

/// Where kind words are written, a slot with no record is freed by the
/// magic its kind word keeps under the pool's link, whatever its record's
/// words name, and foreign without it, even where words after the first
/// would name a view; a slot holding nothing past its first word is never
/// written. A console descriptor's dword 3 never holds the magic.
#[test]
fn slots_without_records_tell_foreign_by_the_magic() {
    let (i, g) = record::words(Named::Constant {
        address: 0x1_0000,
        size: 256,
    })
    .unwrap();
    let kind = record::kind_word(record::Kind::Inexact, 0);
    let linked = [0x1234, i, g, kind, 0x1_0000, 0x0010_0000, 16, 0x0002_403C];
    assert_eq!(held_by(&linked, true), Unrecorded::Freed);
    let gone = [0x1234, 0x0FFF_FFFF, 0x0000_0007, kind, 0, 0, 0, 0];
    assert_eq!(held_by(&gone, true), Unrecorded::Freed);
    assert_eq!(held_by(&gone, false), Unrecorded::Freed);
    let unmarked = [0x1234, i, g, 0, 0, 0, 0, 0];
    assert_eq!(held_by(&unmarked, true), Unrecorded::Foreign);
    let console = [0x8000_0000, 0x0010_0003, 0x1000, 0x2700_0FAC, 0, 0, 0, 0];
    assert_eq!(held_by(&console, true), Unrecorded::Foreign);
    let image = [
        0x0800_0000,
        0x00F0_0000,
        0x0FF3_FC3F,
        0x9200_0FAC,
        0,
        0,
        0,
        0,
    ];
    assert_eq!(held_by(&image, true), Unrecorded::Foreign);
    let mut never = [0_u32; 8];
    never[0] = 0x1234;
    assert_eq!(held_by(&never, true), Unrecorded::Unwritten);
}

/// A table plan of root slot 1 reading one descriptor of each of `kinds`
/// in turn.
fn plan(kinds: &[ResourceKind]) -> SlotPlan {
    let bindings: Vec<Binding> = (0_u32..)
        .zip(kinds)
        .map(|(number, &kind)| Binding {
            kind,
            root: RootKind::Table,
            table_offset: number * 8,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 8,
            user_data: 0,
            slot: 1,
        })
        .collect();
    TablePlan::of(&bindings, &[]).slots.remove(0)
}

/// A table's slots read end to end: a record of placed buffer memory in a
/// window, counted by its cell and bytes, a record of a texture, a slot
/// never written and one of a console descriptor, both by heap; a sampler
/// the plan reads is left alone, and a table outside the heap counts
/// nothing. The same record written counts in the writes.
#[test]
fn tables_count_the_slots_their_programs_read() {
    let memory = Fake::default();
    let window = placed(false, (0x7_1234_0000, 64), srv(39, (0, 16, 0), true));
    let mut slots = vec![[0_u32; 8]; 5];
    let base = slots.as_mut_ptr().expose_provenance();
    let buffer = crate::descriptor::table::encode(window);
    let texture = crate::descriptor::table::encode(placed_texture(0x7_2000_0000));
    unsafe { record::write(base, VIEW_TAG, buffer) };
    unsafe { record::write(base + 64, VIEW_TAG, texture) };
    slots[3] = [0x8000_0000, 0x0010_0003, 0x1000, 0x2700_0FAC, 0, 0, 0, 0];
    let start = u64::try_from(base).unwrap();
    let heap = BoundHeap {
        start,
        descriptor: 32,
        count: 5,
    };
    let read = plan(&[
        ResourceKind::Srv,
        ResourceKind::Srv,
        ResourceKind::Srv,
        ResourceKind::Srv,
        ResourceKind::Sampler,
    ]);
    let (pages, keys) = (Pages::new(), Keys::new());
    let context = Context {
        memory: &memory,
        pages: &pages,
        keys: &keys,
        frame: 1 << 41,
        marked: false,
    };
    let before = counted();
    table_in(context, (start, &read), heap, "7e57c0de00000002");
    table_in(context, (start + 5 * 32, &read), heap, "7e57c0de00000002");
    written_in(&memory, buffer);
    let after = counted();
    let grew = |which: usize| after[which] - before[which];
    let raw_window = cell(Class::Windows, false, Form::Raw);
    assert_eq!(
        [TABLES, DESCRIPTORS, RECORDS, TEXTURES, UNMARKED].map(grew),
        [1, 4, 2, 1, 0]
    );
    assert_eq!(grew(READS + raw_window), 1);
    assert_eq!(grew(READS + BYTES + Class::Windows as usize), 64);
    assert_eq!(grew(WRITTEN), 1);
    assert_eq!(grew(WRITES + raw_window), 1);
    assert_eq!(held_in(start), [1, 0, 1]);
    assert_eq!(BY_HEAP.slots[heap_at(start)].load(Ordering::Relaxed), 5);
    drop(slots);
}

/// The place of the heap whose first slot is at `start` among those the
/// census tells apart.
fn heap_at(start: u64) -> usize {
    BY_HEAP
        .starts
        .iter()
        .position(|known| known.load(Ordering::Relaxed) == start)
        .unwrap()
}

/// The slots read with no record in the heap whose first slot is at
/// `start`, by what they held.
fn held_in(start: u64) -> [u64; 3] {
    BY_HEAP.counts[heap_at(start)]
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

/// Where kind words are written, a table's records read with none after
/// them are counted apart, and its slots under the pool's link are freed
/// with the magic and foreign without it; where they are not, no record is
/// counted apart and the link's slots are told by their record's words.
#[test]
fn tables_count_records_with_no_kind_word() {
    let memory = Fake::default();
    let mut slots = vec![[0_u32; 8]; 4];
    let base = slots.as_mut_ptr().expose_provenance();
    let texture = crate::descriptor::table::encode(placed_texture(0x7_3000_0000));
    let none = [record::kind_word(record::Kind::None, 0), 0, 0, 0, 0];
    unsafe { record::write_slot(base, VIEW_TAG, texture, none) };
    unsafe { record::write(base + 32, VIEW_TAG, texture) };
    unsafe { record::write_slot(base + 64, VIEW_TAG, texture, none) };
    unsafe { record::write(base + 96, VIEW_TAG, texture) };
    slots[2][0] = 0x1234;
    slots[3][0] = 0x1234;
    let start = u64::try_from(base).unwrap();
    let heap = BoundHeap {
        start,
        descriptor: 32,
        count: 4,
    };
    let read = plan(&[ResourceKind::Srv; 4]);
    let (pages, keys) = (Pages::new(), Keys::new());
    let marked = Context {
        memory: &memory,
        pages: &pages,
        keys: &keys,
        frame: 1 << 42,
        marked: true,
    };
    let before = counted();
    table_in(marked, (start, &read), heap, "7e57c0de00000003");
    let between = counted();
    let held = held_in(start);
    table_in(
        Context {
            marked: false,
            ..marked
        },
        (start, &read),
        heap,
        "7e57c0de00000003",
    );
    let after = counted();
    let grew = |which: usize, from: &[u64], to: &[u64]| to[which] - from[which];
    assert_eq!(
        [DESCRIPTORS, RECORDS, UNMARKED].map(|which| grew(which, &before, &between)),
        [4, 2, 1]
    );
    assert_eq!(held, [0, 1, 1]);
    assert_eq!(
        [DESCRIPTORS, RECORDS, UNMARKED].map(|which| grew(which, &between, &after)),
        [4, 2, 0]
    );
    assert_eq!(held_in(start), [0, 3, 1]);
    drop(slots);
}

/// The lines' fields: a class's six counts and megabytes joined by
/// slashes, over the frames with the places asked; a section's class taken
/// from its cells; heaps named by kind, slots, address and place; a heap's
/// slots with no record by what they held; uploads by where their textures
/// lie; words in hexadecimal; a share in hundredths.
#[test]
fn lines_give_their_fields() {
    assert_eq!(
        class_field(&[12, 3, 0, 0, 1, 0], 4 << 20, 1.0, 0),
        "12/3/0/0/1/0/4.00"
    );
    assert_eq!(
        class_field(&[12, 3, 1, 0, 1, 0], 3 << 20, 2.0, 1),
        "6.0/1.5/0.5/0.0/0.5/0.0/1.50"
    );
    let mut counts = [0; super::COUNTED];
    counts[READS + cell(Class::Fed, false, Form::Raw)] = 30;
    counts[READS + cell(Class::Fed, true, Form::Structured)] = 6;
    counts[READS + BYTES + Class::Fed as usize] = 3 << 20;
    counts[READS + cell(Class::Taken, false, Form::Raw)] = 9;
    assert_eq!(
        section_field(&counts, READS, Class::Fed, (3.0, 1)),
        "10.0/0.0/0.0/0.0/2.0/0.0/1.00"
    );
    assert_eq!(
        heap_named(VIEWS, 1_245_184, 0x2_8000_0000, true),
        "views 1245184 at 0x280000000 placed"
    );
    assert_eq!(
        heap_named(SAMPLERS, 2048, 0x1D8E_0040, false),
        "samplers 2048 at 0x1d8e0040 own"
    );
    assert_eq!(
        heap_counted((0x2_8000_0000, 1_245_184), [0, 3, 6], 3.0),
        "0x280000000/1245184: freed 1.0 foreign 2.0"
    );
    let mut uploads = [0; UPLOAD_COUNTS];
    uploads[READYING_ONLY] = 3;
    uploads[READYING_ONLY + 1] = 1;
    uploads[READYING_ONLY + 5] = 2;
    assert_eq!(readying_field(&uploads), "heap 3 pool 1 arena 2");
    assert_eq!(hex_words(&[1, 0xDEAD_BEEF]), "00000001 deadbeef");
    assert!((share(1, 4) - 25.0).abs() < f64::EPSILON);
    assert!(share(1, 0).abs() < f64::EPSILON);
}
