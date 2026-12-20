//! The tests of buffers read through their records, lowered tidied and
//! untidied, run on WARP and on the card: a table's views for reading read
//! by address where their records say so, through the fed heap's view or
//! the memory directory, a split page by its sub-pages, the bytes the
//! entries' views read where the records say otherwise or lie past the
//! image; raw loads of one to four dwords, bytes and halves, structures by
//! index and scalar loads, bounded by the console's out-of-range selects; a
//! page with no copy read as zeros and recorded; each lane's own record in
//! a waterfall; and what a translation reads and names, and what it leaves
//! as it was.

use ravana_d3d::BufferView;

use super::LowerOutput;
use super::card::{
    Entry, HeapView, Held, LANES, LOADED, Reached, STORED, TABLE_SLOT, gpus, lane_program,
    lanes_ran_recorded, lowered_with, table_program, validated_with,
};
use super::options::{HostFacts, LowerSwitches};
use crate::emit::binding::{
    BY_ADDRESS, DIRECTORY_PAGES, DIRECTORY_SLOT, FAULTS_SLOT, HostWord, IMAGE_SLOT, LISTS_SLOT,
    NOT_EXACT, SPLIT_SLOT_BYTES, WordKind,
};
use crate::encode::{int, mubuf, smem, smem_offset, sop1, sopp, vgpr, vop1, vop2, vopc};
use crate::native::ResourceKind;

/// The heap slot of the copies' base, value 0's view of nothing.
const BASE: u32 = 8;

/// The slots from a value's view in the tests' copies run to its twin for
/// reading, past every other view the tests place.
const TWINS: u32 = 64;

/// The copies run's value of the object's copy, and of a split page's near
/// part.
const OBJECT: u32 = 2;

/// The copies run's value of a split page's far part.
const SECOND: u32 = 3;

/// The first split value of the tests' host.
const SPLIT: u32 = 16;

/// The title address of the fed heap, page 6, which the tests' small
/// directories hold an empty entry for, as a run's whole directory holds
/// every page's.
const FED: u64 = 0x6_0000;

/// The dwords of the fed heap.
const FED_DWORDS: u32 = 1024;

/// The title address the object's copy starts at, past its page's start.
const OBJECT_AT: u64 = 0x2_0100;

/// The dwords of the object's copy, and of each part of the split page.
const OBJECT_DWORDS: u32 = 1024;

/// The page two copies answer.
const SPLIT_PAGE: u64 = 3;

/// The bytes of the split page its near part answers, from its start.
const NEAR_BYTES: u64 = 0x400;

/// A page no copy answers.
const UNPLACED_PAGE: u32 = 5;

/// The image's slot the table starts at.
const RECORD_SLOT: u32 = 4;

/// The heap slot the view of the table's first entry lies at, its second's
/// after it, as the entries' lists and title slots give them.
const VIEWS_AT: u32 = 20;

/// The tag of a record.
const TAG: u32 = u32::from_le_bytes(*b"Rv:v");

/// The bit of a directory entry that drops stores.
const READ_ONLY: u32 = 1 << 31;

/// The fault list's dwords.
const FAULTS: usize = 4096;

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first SGPR the entries' descriptors are loaded into, four each.
const DESCRIPTORS: u32 = 16;

/// The VGPR a lane's byte or index is made in.
const AT: u32 = 14;

/// The bit of a buffer instruction that takes an offset from an address
/// VGPR.
const OFFEN: u32 = 1 << 12;

/// The bit of a buffer instruction that takes an index from its first
/// address VGPR.
const IDXEN: u32 = 1 << 13;

/// The scalar code of `exec_lo`.
const EXEC_LO: u32 = 126;

/// The scalar offset the programs read from s0.
const SCALAR: u32 = 0x20;

/// Dword 3 of a descriptor of 32-bit words with out-of-range select
/// `select`, as the device methods write one.
const fn fourth(select: u32) -> u32 {
    0x0101_4FAC | select << 28
}

/// The dword `index` of the copy marked `mark`: bits that differ from
/// dword to dword and byte to byte, signs of bytes and halves both ways.
const fn pattern(mark: u32, index: u32) -> u32 {
    index.wrapping_mul(0x9E37_79B1) ^ (mark << 28) ^ index
}

/// The dword of title memory at the dword `address`, as the tests' copies
/// hold it: the fed heap's, the object's, the split page's two parts'; 0
/// anywhere else.
fn memory(address: u64) -> u32 {
    let split = SPLIT_PAGE << 16;
    let copies = [
        (FED, FED_DWORDS, 1),
        (OBJECT_AT, OBJECT_DWORDS, 2),
        (split, u32::try_from(NEAR_BYTES / 4).unwrap(), 3),
        (split + NEAR_BYTES, OBJECT_DWORDS, 4),
    ];
    copies
        .iter()
        .find_map(|&(start, dwords, mark)| {
            let into = address.checked_sub(start)?;
            (into < u64::from(dwords) * 4).then(|| pattern(mark, u32::try_from(into / 4).unwrap()))
        })
        .unwrap_or(0)
}

/// The byte of title memory at `address`.
fn memory_byte(address: u64) -> u32 {
    memory(address & !3) >> (8 * (address & 3)) & 0xFF
}

/// The dwords of title memory from `start` on, `dwords` of them.
fn copy_of(start: u64, dwords: u32) -> Vec<u32> {
    (0..u64::from(dwords))
        .map(|dword| memory(start + 4 * dword))
        .collect()
}

/// The low dword of `address`.
fn low(address: u64) -> u32 {
    u32::try_from(address & 0xFFFF_FFFF).unwrap()
}

/// The bits 32 to 47 of `address`.
fn high(address: u64) -> u32 {
    u32::try_from(address >> 32 & 0xFFFF).unwrap()
}

/// The descriptor of a raw view of `bytes` bytes at `address`.
fn raw(address: u64, bytes: u32) -> [u32; 4] {
    [low(address), high(address), bytes, fourth(3)]
}

/// The descriptor of `records` structures of `stride` bytes at `address`
/// bounded by the out-of-range select `select`.
fn strided(address: u64, (records, stride): (u32, u32), select: u32) -> [u32; 4] {
    [
        low(address),
        high(address) | stride << 16,
        records,
        fourth(select),
    ]
}

/// The slot of a record of kind word `kind` holding `descriptor`.
fn record(kind: u32, descriptor: [u32; 4]) -> [u32; 8] {
    let [first, second, third, fourth] = descriptor;
    [TAG, 0, 0, kind, first, second, third, fourth]
}

/// The image of a view heap holding `records` from the table's slot on.
fn image(records: &[[u32; 8]]) -> Vec<u32> {
    let mut dwords = vec![0; 8 * RECORD_SLOT as usize];
    for slot in records {
        dwords.extend_from_slice(slot);
    }
    dwords.resize(dwords.len() + 64, 0);
    dwords
}

/// The tests' host: records read, the fed heap first and split pages
/// from [`SPLIT`], tables read through lists where `lists`.
fn facts(lists: bool) -> HostFacts {
    HostFacts {
        buffer_records: true,
        split_first: SPLIT,
        copies_run: TWINS,
        fed_path: true,
        table_lists: lists,
        ..HostFacts::default()
    }
}

/// The switches with handles made once where `once`, else in each block.
fn once(once: bool) -> LowerSwitches {
    LowerSwitches {
        handles_once: once,
        ..LowerSwitches::default()
    }
}

/// The user data `output` reads, as the tests' host gives each word: the
/// scalar offset `scalar` in s0, the table's place among the heap's views
/// in s6 and its list at place 0, its records at [`RECORD_SLOT`] of an
/// image of `slots` slots, the copies' base and the fed heap.
fn user_data(output: &LowerOutput, scalar: u32, slots: u32) -> Vec<u32> {
    let mut data = vec![0; 16];
    data[0] = scalar;
    data[6] = VIEWS_AT * 32;
    for word in &output.user_data {
        let value = match word.kind {
            WordKind::Host(HostWord::TableRecords) => RECORD_SLOT * 32,
            WordKind::Host(HostWord::CopiesBase) => BASE,
            WordKind::Host(HostWord::FedStart) => u32::try_from(FED >> 8).unwrap(),
            WordKind::Host(HostWord::FedLength) => FED_DWORDS * 4,
            WordKind::Host(HostWord::ImageSlots) => slots,
            WordKind::Host(HostWord::TableList) => 0,
            _ => continue,
        };
        data[usize::try_from(word.index).unwrap()] = value;
    }
    data
}

/// The words loading the descriptors of the table's first `count` entries
/// into s16 on, four SGPRs each.
fn loaded(count: u32) -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    for entry in 0..count {
        words.extend(smem(
            "s_load_dwordx4",
            DESCRIPTORS + 4 * entry,
            ADDRESS,
            32 * entry,
        ));
    }
    words
}

/// The buffer load `name` into VGPR `data` through entry `entry`, its
/// place VGPR [`AT`] taken as an offset, or an index where `indexed`, with
/// the immediate `offset` and the scalar offset of the SGPR code `scalar`.
fn load(
    name: &str,
    data: u32,
    entry: u32,
    (indexed, offset, scalar): (bool, u32, u32),
) -> [u32; 2] {
    let [head, tail] = mubuf(name, data, AT, DESCRIPTORS + 4 * entry, scalar, offset);
    if indexed {
        [(head & !OFFEN) | IDXEN, tail]
    } else {
        [head, tail]
    }
}

/// What a run binds besides the program.
struct Bound<'a> {
    /// The heap's views: the copies run's and the entries'.
    views: Vec<HeapView<'a>>,
    /// The directory's dwords.
    directory: &'a [u32],
    /// The image's dwords.
    image: &'a [u32],
    /// The image's slots, as its host word gives them.
    slots: u32,
}

/// The dwords each lane stores, `blocks` blocks, and the fault list after
/// one group of `output` runs on `gpu` with `bound`, the lanes' first
/// dwords their numbers, the table read through its list where the
/// program reads one.
fn ran(
    gpu: &mut ravana_d3d::Gpu,
    output: &LowerOutput,
    bound: &Bound<'_>,
    blocks: usize,
) -> (Vec<Vec<u32>>, Vec<u32>) {
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    let lists = [VIEWS_AT, VIEWS_AT + 1];
    let listed = output.finished.root_srvs.contains(&LISTS_SLOT);
    lanes_ran_recorded(
        gpu,
        output,
        &user_data(output, SCALAR, bound.slots),
        (&lanes, blocks),
        (
            &bound.views,
            Reached {
                directory: bound.directory,
                faults: FAULTS,
            },
        ),
        (listed.then_some(&lists[..]), bound.image),
    )
}

/// A view of the buffer `dwords` at heap slot `slot`, for writing where
/// `writable`.
const fn view(slot: u32, writable: bool, dwords: &[u32]) -> HeapView<'_> {
    HeapView {
        slot,
        writable,
        held: Held::Buffer(BufferView::Raw, dwords),
    }
}

/// The copies the tests' run holds: value 0's view of nothing, the fed
/// heap's and the object's.
struct Copies {
    /// Zeros for the view of nothing.
    nothing: Vec<u32>,
    /// The fed heap's copy.
    fed: Vec<u32>,
    /// The object's copy.
    object: Vec<u32>,
}

impl Copies {
    /// The copies of the tests' title memory.
    fn new() -> Self {
        Self {
            nothing: vec![0; 64],
            fed: copy_of(FED, FED_DWORDS),
            object: copy_of(OBJECT_AT, OBJECT_DWORDS),
        }
    }

    /// The copies run's views of them, at the copies' base, and their
    /// twins.
    fn views(&self) -> Vec<HeapView<'_>> {
        run(&[(0, &self.nothing), (1, &self.fed), (OBJECT, &self.object)])
    }
}

/// The views of the tests' copies run of `copies`, each a value's and its
/// dwords: its view for writing at the copies' base plus the value, and
/// its twin for reading [`TWINS`] slots past it.
fn run<'a>(copies: &[(u32, &'a [u32])]) -> Vec<HeapView<'a>> {
    copies
        .iter()
        .flat_map(|&(value, dwords)| {
            [
                view(BASE + value, true, dwords),
                view(BASE + TWINS + value, false, dwords),
            ]
        })
        .collect()
}

/// The directory of the tests' title memory: page 2 the object's copy,
/// which starts 256 bytes into it, read only.
fn directory() -> Vec<u32> {
    let mut directory = vec![0; 64];
    directory[4..6].copy_from_slice(&[OBJECT | READ_ONLY, 0xFFFF_FF00]);
    directory
}

/// The program loading entry 0's dwords at the lane's dword past the
/// scalar offset, its three after the lane's dword past byte 8, and entry
/// 1's four past byte 4: stored in two blocks.
fn dword_loads() -> crate::native::Program {
    let body = [
        loaded(2),
        vec![vop2("v_lshlrev_b32", AT, int(2), LOADED)],
        load("buffer_load_dword", STORED, 0, (false, 0, 0)).to_vec(),
        load("buffer_load_dwordx3", STORED + 1, 0, (false, 8, int(0))).to_vec(),
        load("buffer_load_dwordx4", STORED + 4, 1, (false, 4, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    table_program(&words, &entries, false)
}

/// What a lane of [`dword_loads`] stores through records of buffers at
/// `first` and `second`, every dword in range.
fn dwords_read(lane: u32, [first, second]: [u64; 2]) -> Vec<u32> {
    let byte = u64::from(lane) * 4;
    let mut read = vec![memory(first + byte + u64::from(SCALAR))];
    read.extend((0..3).map(|dword| memory(first + byte + 8 + 4 * dword)));
    read.extend((0..4).map(|dword| memory(second + byte + 4 + 4 * dword)));
    read
}

/// Raw loads of one to four dwords through a record that reads by address
/// read title memory at its descriptor's base, whatever the entries' views
/// hold: through the fed heap's view for a base the fed heap holds, which
/// the directory does not name, through the directory for one it does
/// not, the object's copy starting inside its page; and through the
/// entries' views, the same bytes, where the records are not exact or lie
/// past the image's slots. Tables read through lists or at their title
/// slots, handles made once or in each block, on WARP and on the card.
#[test]
fn raw_loads_read_by_address_as_through_their_views() {
    let native = dword_loads();
    let copies = Copies::new();
    let bases = [FED + 0x40, OBJECT_AT + 0x80];
    let held: Vec<Vec<u32>> = bases.iter().map(|&base| copy_of(base, 128)).collect();
    let decoy = vec![0xDEAD_BEEF; 128];
    let mut viewed = copies.views();
    let mut decoyed = viewed.clone();
    viewed.extend([
        view(VIEWS_AT, false, &held[0]),
        view(VIEWS_AT + 1, false, &held[1]),
    ]);
    decoyed.extend([
        view(VIEWS_AT, false, &decoy),
        view(VIEWS_AT + 1, false, &decoy),
    ]);
    let directory = directory();
    let records = |kind: u32| image(&bases.map(|base| record(kind, raw(base, 512))));
    let cases = [
        ("by address", records(BY_ADDRESS), 64, &decoyed),
        ("not exact", records(NOT_EXACT), 64, &viewed),
        ("past the image", records(BY_ADDRESS), RECORD_SLOT, &viewed),
    ];
    let mut gpus = gpus();
    for lists in [false, true] {
        for made_once in [true, false] {
            let output = validated_with(&native, facts(lists), once(made_once));
            assert_eq!(output.record_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
            for gpu in &mut gpus {
                for (case, image, slots, views) in &cases {
                    let bound = Bound {
                        views: (*views).clone(),
                        directory: &directory,
                        image,
                        slots: *slots,
                    };
                    let (stored, faults) = ran(gpu, &output, &bound, 2);
                    for (got, lane) in stored.iter().zip(0_u32..) {
                        assert_eq!(
                            *got,
                            dwords_read(lane, bases),
                            "{case}, lists {lists}, once {made_once}, lane {lane}"
                        );
                    }
                    assert!(faults.iter().all(|&page| page == 0), "{case}");
                }
            }
        }
    }
}

/// The directory of the split page: page 3 names split value 16, whose
/// slot gives its first kilobyte, sub-pages 0 to 63, to the near part's
/// copy and the rest to the far part's, which starts there.
fn split_directory() -> Vec<u32> {
    let pages = usize::try_from(DIRECTORY_PAGES).unwrap() * 2;
    let slot_dwords = usize::try_from(SPLIT_SLOT_BYTES / 4).unwrap();
    let mut directory = vec![0; pages + slot_dwords];
    let page = usize::try_from(SPLIT_PAGE).unwrap() * 2;
    directory[page..page + 2].copy_from_slice(&[SPLIT | READ_ONLY, 0]);
    let slot = &mut directory[pages..];
    slot[2..4].copy_from_slice(&[OBJECT | READ_ONLY, 0]);
    slot[4..6].copy_from_slice(&[SECOND | READ_ONLY, 0xFFFF_FC00]);
    let nibbles = &mut slot[32..];
    for (sub, dword) in (0..4096_u32).step_by(8).zip(nibbles.iter_mut()) {
        let entry: u32 = if sub < 64 { 1 } else { 2 };
        *dword = (0..8).fold(0, |word, place| word | entry << (4 * place));
    }
    directory
}

/// Raw loads through records of buffers in a split page read each part
/// through the copy its sub-pages name, whatever the entries' views hold:
/// the near part's from the page's start, the far part's from its first
/// kilobyte, as their views read where the records are not exact.
#[test]
fn split_pages_read_through_their_sub_pages() {
    let native = dword_loads();
    let page = SPLIT_PAGE << 16;
    let near = copy_of(page, u32::try_from(NEAR_BYTES / 4).unwrap());
    let far = copy_of(page + NEAR_BYTES, OBJECT_DWORDS);
    let nothing = vec![0; 64];
    let bases = [page + 0x100, page + NEAR_BYTES + 0x40];
    let held: Vec<Vec<u32>> = bases.iter().map(|&base| copy_of(base, 128)).collect();
    let decoy = vec![0xDEAD_BEEF; 128];
    let copied = run(&[(0, &nothing), (OBJECT, &near), (SECOND, &far)]);
    let mut viewed = copied.clone();
    viewed.extend([
        view(VIEWS_AT, false, &held[0]),
        view(VIEWS_AT + 1, false, &held[1]),
    ]);
    let mut decoyed = copied;
    decoyed.extend([
        view(VIEWS_AT, false, &decoy),
        view(VIEWS_AT + 1, false, &decoy),
    ]);
    let directory = split_directory();
    let output = validated_with(&native, facts(true), LowerSwitches::default());
    for mut gpu in gpus() {
        for kind in [BY_ADDRESS, NOT_EXACT] {
            let image = image(&bases.map(|base| record(kind, raw(base, 512))));
            let views = if kind == BY_ADDRESS {
                &decoyed
            } else {
                &viewed
            };
            let bound = Bound {
                views: views.clone(),
                directory: &directory,
                image: &image,
                slots: 64,
            };
            let (stored, _) = ran(&mut gpu, &output, &bound, 2);
            for (got, lane) in stored.iter().zip(0_u32..) {
                assert_eq!(
                    *got,
                    dwords_read(lane, bases),
                    "kind {kind:#x}, lane {lane}"
                );
            }
        }
    }
}

/// A record reading by address a page no copy answers reads zeros, and
/// the fault list records the page, once; a record in the fed heap beside
/// it reads its bytes.
#[test]
fn a_page_with_no_copy_reads_zeros_and_is_recorded() {
    let native = dword_loads();
    let copies = Copies::new();
    let unplaced = u64::from(UNPLACED_PAGE) << 16;
    let bases = [unplaced + 0x40, FED + 0x80];
    let directory = directory();
    let image = image(&bases.map(|base| record(BY_ADDRESS, raw(base, 512))));
    let output = validated_with(&native, facts(false), LowerSwitches::default());
    for mut gpu in gpus() {
        let bound = Bound {
            views: copies.views(),
            directory: &directory,
            image: &image,
            slots: 64,
        };
        let (stored, faults) = ran(&mut gpu, &output, &bound, 2);
        for (got, lane) in stored.iter().zip(0_u32..) {
            let mut wanted = dwords_read(lane, bases);
            wanted[..4].fill(0);
            assert_eq!(*got, wanted, "lane {lane}");
        }
        let at = usize::try_from(UNPLACED_PAGE % 4095 + 1).unwrap();
        assert_eq!(faults[at], UNPLACED_PAGE);
        assert!(
            faults
                .iter()
                .enumerate()
                .all(|(dword, &page)| dword == at || page == 0),
            "the fault list records nothing else"
        );
    }
}

/// Whether a lane's piece `end` bytes long of an access by `index` at
/// `local` bytes of the offset register and immediate and `scalar` of the
/// scalar offset lies in range of `descriptor`, as the console bounds it.
fn in_range(descriptor: [u32; 4], index: u32, (local, scalar): (u32, u32), end: u32) -> bool {
    let records = descriptor[2];
    let stride = descriptor[1] >> 16 & 0x3FFF;
    match descriptor[3] >> 28 & 3 {
        0 => index < records && local + end <= stride,
        1 => index < records,
        2 => records != 0,
        _ => local + scalar + end <= records,
    }
}

/// Structures by index through records reading by address, bounded by
/// each out-of-range select, no records at all among them: a piece out of
/// range reads 0, one in range the structure's bytes at the index times
/// the binding's stride, every index of a raw descriptor in range of its
/// bytes; entry 1, in range throughout, reads alike by address and
/// through its view.
#[test]
fn structures_by_index_are_bounded_as_the_console_bounds_them() {
    let body = [
        loaded(2),
        vec![vop1("v_mov_b32", AT, vgpr(LOADED))],
        load("buffer_load_dword", STORED, 0, (true, 4, int(0))).to_vec(),
        load("buffer_load_dwordx2", STORED + 1, 0, (true, 12, int(0))).to_vec(),
        load("buffer_load_dword", STORED + 3, 0, (true, 0, 0)).to_vec(),
        load("buffer_load_dwordx4", STORED + 4, 1, (true, 0, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 16), (ResourceKind::Srv, 8, 16)];
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, facts(true), LowerSwitches::default());
    let copies = Copies::new();
    let second_base = OBJECT_AT + 0x40;
    let second_held = copy_of(second_base, 512);
    let mut views = copies.views();
    views.push(view(VIEWS_AT + 1, false, &second_held));
    let directory = directory();
    let first_base = FED + 0x100;
    let second = strided(second_base, (32, 16), 1);
    let firsts = [(0, 20), (1, 20), (2, 20), (3, 200), (1, 0), (0, 0), (3, 7)];
    for mut gpu in gpus() {
        for (select, records) in firsts {
            let first = strided(first_base, (records, 16), select);
            let image = image(&[record(BY_ADDRESS, first), record(NOT_EXACT, second)]);
            let bound = Bound {
                views: views.clone(),
                directory: &directory,
                image: &image,
                slots: 64,
            };
            let (stored, _) = ran(&mut gpu, &output, &bound, 2);
            for (got, lane) in stored.iter().zip(0_u32..) {
                let structure = first_base + u64::from(lane) * 16;
                let piece = |(local, scalar): (u32, u32), dword: u32| {
                    let end = 4 * (dword + 1);
                    if in_range(first, lane, (local, scalar), end) {
                        memory(structure + u64::from(local + scalar + 4 * dword))
                    } else {
                        0
                    }
                };
                let mut wanted = vec![piece((4, 0), 0), piece((12, 0), 0), piece((12, 0), 1)];
                wanted.push(piece((0, SCALAR), 0));
                let own = second_base + u64::from(lane) * 16;
                wanted.extend((0..4).map(|dword| memory(own + 4 * dword)));
                assert_eq!(
                    *got, wanted,
                    "select {select}, records {records}, lane {lane}"
                );
            }
        }
    }
}

/// Bytes and halves through a record reading by address, at byte 5t of
/// lane t, every place in a dword and halves across two among them: each
/// loaded, extended by its sign or not, as through the entry's view; a
/// raw descriptor of fewer bytes reads 0 for each piece ending past them.
#[test]
fn bytes_and_halves_read_by_address() {
    let body = [
        loaded(1),
        vec![vop2("v_mul_u32_u24", AT, int(5), LOADED)],
        load("buffer_load_ubyte", STORED, 0, (false, 0, int(0))).to_vec(),
        load("buffer_load_sbyte", STORED + 1, 0, (false, 0, int(0))).to_vec(),
        load("buffer_load_ushort", STORED + 2, 0, (false, 0, int(0))).to_vec(),
        load("buffer_load_sshort", STORED + 3, 0, (false, 0, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    let output = validated_with(&native, facts(true), LowerSwitches::default());
    let copies = Copies::new();
    let base = FED + 0x13C;
    let held = copy_of(base, 128);
    let mut views = copies.views();
    views.push(view(VIEWS_AT, false, &held));
    let directory = directory();
    for mut gpu in gpus() {
        for (kind, bytes) in [(BY_ADDRESS, 256), (NOT_EXACT, 256), (BY_ADDRESS, 100)] {
            let image = image(&[record(kind, raw(base, bytes))]);
            let bound = Bound {
                views: views.clone(),
                directory: &directory,
                image: &image,
                slots: 64,
            };
            let (stored, _) = ran(&mut gpu, &output, &bound, 1);
            for (got, lane) in stored.iter().zip(0_u32..) {
                let at = u64::from(5 * lane);
                let byte = memory_byte(base + at);
                let half = byte | memory_byte(base + at + 1) << 8;
                let fits = |end: u64| kind == NOT_EXACT || at + end <= u64::from(bytes);
                let signed_byte = i32::from(u8::try_from(byte).unwrap().cast_signed());
                let signed_half = i32::from(u16::try_from(half).unwrap().cast_signed());
                let wanted = [
                    (byte, fits(1)),
                    (signed_byte.cast_unsigned(), fits(1)),
                    (half, fits(2)),
                    (signed_half.cast_unsigned(), fits(2)),
                ]
                .map(|(value, fits)| if fits { value } else { 0 });
                assert_eq!(*got, wanted, "kind {kind:#x}, bytes {bytes}, lane {lane}");
            }
        }
    }
}

/// Scalar loads of one to eight dwords through records reading by
/// address: each dword in range of the records, times the stride where
/// there is one, at the immediate and scalar offsets rounded down to
/// dwords, the dwords past the range 0; through the entries' views, of
/// more bytes than the records, every dword read.
#[test]
fn scalar_loads_read_by_address() {
    let sbase = |entry: u32| DESCRIPTORS + 4 * entry;
    let body = [
        loaded(2),
        smem("s_buffer_load_dword", 24, sbase(0), 0x10).to_vec(),
        smem("s_buffer_load_dwordx2", 26, sbase(0), 0xFC).to_vec(),
        smem_offset("s_buffer_load_dwordx4", 28, sbase(1), 0x8, 0).to_vec(),
        smem("s_buffer_load_dwordx8", 32, sbase(1), 0xF0).to_vec(),
        [24, 26, 27, 28, 29, 31, 32, 35, 36, 39, 34, 30]
            .iter()
            .zip(STORED..)
            .map(|(&from, to)| vop1("v_mov_b32", to, from))
            .collect(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4, STORED + 8], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 16)];
    let mut native = table_program(&words, &entries, false);
    native.vgprs = 32;
    let output = validated_with(&native, facts(true), LowerSwitches::default());
    let copies = Copies::new();
    let bases = [FED + 0x20, OBJECT_AT + 0x40];
    let held: Vec<Vec<u32>> = bases.iter().map(|&base| copy_of(base, 128)).collect();
    let mut views = copies.views();
    views.extend([
        view(VIEWS_AT, false, &held[0]),
        view(VIEWS_AT + 1, false, &held[1]),
    ]);
    let directory = directory();
    let descriptors = [raw(bases[0], 0x100), strided(bases[1], (16, 16), 1)];
    let scalar = SCALAR & !3;
    let reads = [
        (0, 0x10),
        (0, 0xFC),
        (0, 0x100),
        (1, 0x8 + scalar),
        (1, 0xC + scalar),
        (1, 0x14 + scalar),
        (1, 0xF0),
        (1, 0xFC),
        (1, 0x100),
        (1, 0x10C),
        (1, 0xF8),
        (1, 0x10 + scalar),
    ];
    for mut gpu in gpus() {
        for kind in [BY_ADDRESS, NOT_EXACT] {
            let image = image(&descriptors.map(|descriptor| record(kind, descriptor)));
            let bound = Bound {
                views: views.clone(),
                directory: &directory,
                image: &image,
                slots: 64,
            };
            let wanted: Vec<u32> = reads
                .iter()
                .map(|&(entry, byte): &(usize, u32)| {
                    let inside = kind == NOT_EXACT || byte + 4 <= 0x100;
                    if inside {
                        memory(bases[entry] + u64::from(byte))
                    } else {
                        0
                    }
                })
                .collect();
            let (stored, _) = ran(&mut gpu, &output, &bound, 3);
            for (got, lane) in stored.iter().zip(0_u32..) {
                assert_eq!(*got, wanted, "kind {kind:#x}, lane {lane}");
            }
        }
    }
}

/// The console compiler's waterfall over each lane's table entry, 0 for
/// an even lane and 1 for an odd one, a buffer load of the lane's dword
/// in each pass, stored in one block.
fn waterfall_program() -> crate::native::Program {
    const PICKED: u32 = 20;
    const REMAINING: u32 = 30;
    const SAVED: u32 = 50;
    const DESCRIPTOR: u32 = 60;
    const OFFSET: u32 = 18;
    let pass = [
        vec![
            vop1("v_readfirstlane_b32", PICKED, vgpr(OFFSET)),
            sop1("s_mov_b32", REMAINING, EXEC_LO),
            vopc("v_cmpx_eq_u32", PICKED, OFFSET),
        ],
        smem_offset("s_load_dwordx4", DESCRIPTOR, ADDRESS, 0, PICKED).to_vec(),
        mubuf("buffer_load_dword", STORED, AT, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sop1("s_andn2_wrexec_b32", REMAINING, REMAINING)],
    ]
    .concat();
    let back = -i16::try_from(pass.len() + 1).unwrap();
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
            vop2("v_and_b32", OFFSET, int(1), LOADED),
            vop2("v_lshlrev_b32", OFFSET, int(5), OFFSET),
            vop2("v_lshlrev_b32", AT, int(2), LOADED),
            sop1("s_mov_b32", SAVED, EXEC_LO),
        ],
        pass,
        vec![
            sopp("s_cbranch_execnz", back),
            sop1("s_mov_b32", EXEC_LO, SAVED),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    table_program(&words, &entries, false)
}

/// The waterfall of [`waterfall_program`]: each lane reads its own record,
/// entry 0's reading by address in the fed heap and entry 1's through its
/// title slot's view, the two kinds in one wave; the entries, read at a
/// place each lane computes, are named among none.
#[test]
fn a_waterfall_reads_each_lanes_own_record() {
    let native = waterfall_program();
    let output = validated_with(&native, facts(true), LowerSwitches::default());
    assert_eq!(output.record_reads, []);
    let copies = Copies::new();
    let bases = [FED + 0x40, OBJECT_AT + 0x80];
    let odd = copy_of(bases[1], 128);
    let mut views = copies.views();
    views.push(view(VIEWS_AT + 1, false, &odd));
    let directory = directory();
    let image = image(&[
        record(BY_ADDRESS, raw(bases[0], 512)),
        record(NOT_EXACT, raw(bases[1], 512)),
    ]);
    for mut gpu in gpus() {
        let bound = Bound {
            views: views.clone(),
            directory: &directory,
            image: &image,
            slots: 64,
        };
        let (stored, _) = ran(&mut gpu, &output, &bound, 1);
        for (got, lane) in stored.iter().zip(0_u32..) {
            let base = bases[usize::try_from(lane & 1).unwrap()];
            let first = memory(base + u64::from(lane) * 4);
            assert_eq!(got[0], first, "lane {lane}");
        }
    }
}

/// A translation reading records declares the image, the directory and
/// the fault list, reads each table's place in the image, the copies'
/// base, the fed heap and the image's slots, and names the entries it
/// reads through records; read through lists, it names their words too,
/// for the entries' views. Without the fed path it reads no fed heap; with
/// records off it reads none of it and names nothing.
#[test]
fn names_and_binds_what_records_read() {
    let native = dword_loads();
    let kinds = |output: &LowerOutput| -> Vec<WordKind> {
        let mut kinds: Vec<WordKind> = output.user_data.iter().map(|word| word.kind).collect();
        kinds.sort();
        kinds.dedup();
        kinds
    };
    let host = |word| WordKind::Host(word);
    let output = validated_with(&native, facts(true), LowerSwitches::default());
    for slot in [IMAGE_SLOT, DIRECTORY_SLOT, LISTS_SLOT] {
        assert!(output.finished.root_srvs.contains(&slot), "t{slot}");
    }
    assert!(output.finished.root_uavs.contains(&FAULTS_SLOT));
    assert_eq!(output.record_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
    assert_eq!(output.list_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
    let read = kinds(&output);
    for word in [
        HostWord::TableRecords,
        HostWord::CopiesBase,
        HostWord::FedStart,
        HostWord::FedLength,
        HostWord::ImageSlots,
        HostWord::TableList,
    ] {
        assert!(read.contains(&host(word)), "{word:?}");
    }
    let records = output
        .user_data
        .iter()
        .find(|word| word.kind == host(HostWord::TableRecords))
        .unwrap();
    assert_eq!(records.slot, u32::from(TABLE_SLOT));
    let unfed = HostFacts {
        fed_path: false,
        ..facts(true)
    };
    let output = validated_with(&native, unfed, LowerSwitches::default());
    let read = kinds(&output);
    assert!(!read.contains(&host(HostWord::FedStart)));
    assert!(!read.contains(&host(HostWord::FedLength)));
    let plain = HostFacts {
        buffer_records: false,
        ..facts(true)
    };
    let output = validated_with(&native, plain, LowerSwitches::default());
    assert!(!output.finished.root_srvs.contains(&IMAGE_SLOT));
    assert!(!output.finished.root_srvs.contains(&DIRECTORY_SLOT));
    assert_eq!(output.record_reads, []);
    assert!(!kinds(&output).contains(&host(HostWord::TableRecords)));
}

/// Without records the split value and the fed path change nothing; with
/// them a program whose buffers it reads all lie outside them, through
/// views for writing, through a format or as constants, or written, is
/// translated as without, byte for byte.
#[test]
fn what_records_do_not_read_is_translated_as_before() {
    let plain = |lists: bool| HostFacts {
        table_lists: lists,
        ..HostFacts::default()
    };
    let unrecorded = |lists: bool| HostFacts {
        buffer_records: false,
        ..facts(lists)
    };
    let native = dword_loads();
    for lists in [false, true] {
        let before = lowered_with(&native, false, plain(lists), LowerSwitches::default()).unwrap();
        let after =
            lowered_with(&native, false, unrecorded(lists), LowerSwitches::default()).unwrap();
        assert_eq!(after, before, "lists {lists}");
    }
    let body = [
        loaded(3),
        vec![vop2("v_lshlrev_b32", AT, int(2), LOADED)],
        load("buffer_load_dword", STORED, 0, (false, 0, int(0))).to_vec(),
        load("buffer_load_format_x", STORED + 1, 1, (true, 0, int(0))).to_vec(),
        load("buffer_load_dword", STORED + 2, 2, (false, 0, int(0))).to_vec(),
        load("buffer_store_dword", STORED + 3, 0, (false, 64, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let entries: [Entry; 3] = [
        (ResourceKind::Uav, 0, 0),
        (ResourceKind::Srv, 8, 0),
        (ResourceKind::Cbv, 16, 0),
    ];
    let native = table_program(&words, &entries, false);
    for lists in [false, true] {
        let before = lowered_with(&native, false, plain(lists), LowerSwitches::default()).unwrap();
        let after = lowered_with(&native, false, facts(lists), LowerSwitches::default()).unwrap();
        assert_eq!(after, before, "lists {lists}");
    }
}

/// An entry also read through its view outside a record's arm, as by a
/// load through a format, is not named among the entries read through
/// records, as its list word is read whatever its record says; one read
/// through its record alone is.
#[test]
fn entries_read_through_their_views_too_are_not_named() {
    let body = [
        loaded(2),
        vec![vop2("v_lshlrev_b32", AT, int(2), LOADED)],
        load("buffer_load_dword", STORED, 0, (false, 0, int(0))).to_vec(),
        load("buffer_load_format_x", STORED + 1, 0, (true, 0, int(0))).to_vec(),
        load("buffer_load_dword", STORED + 2, 1, (false, 0, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let native = table_program(&words, &entries, false);
    for made_once in [true, false] {
        let output = validated_with(&native, facts(true), once(made_once));
        assert_eq!(output.record_reads, [(TABLE_SLOT, 1)], "once {made_once}");
        assert_eq!(output.list_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
    }
}

/// A buffer's descriptor read as numbers, its address, records and fourth
/// dword, through its record takes the record's dwords, the console's own,
/// where the record holds a descriptor, by address or not; past the image
/// its records are the size of the entry's view and the rest 0. The load
/// through it reads as before.
#[test]
fn descriptors_read_as_numbers_take_their_records_dwords() {
    let body = [
        loaded(1),
        vec![vop2("v_lshlrev_b32", AT, int(2), LOADED)],
        load("buffer_load_dword", STORED, 0, (false, 0, int(0))).to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + 1 + dword, DESCRIPTORS + dword))
            .collect(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    let copies = Copies::new();
    let base = FED + 0x40;
    let held = copy_of(base, 128);
    let mut views = copies.views();
    views.push(view(VIEWS_AT, false, &held));
    let directory = directory();
    let descriptor = raw(base, 512);
    let mut gpus = gpus();
    for lists in [false, true] {
        let output = validated_with(&native, facts(lists), LowerSwitches::default());
        assert!(
            !output
                .user_data
                .iter()
                .any(|word| word.kind == WordKind::Host(HostWord::ViewAddressLow)),
            "no view address is asked"
        );
        for gpu in &mut gpus {
            for (kind, slots) in [(BY_ADDRESS, 64), (NOT_EXACT, 64), (BY_ADDRESS, RECORD_SLOT)] {
                let image = image(&[record(kind, descriptor)]);
                let bound = Bound {
                    views: views.clone(),
                    directory: &directory,
                    image: &image,
                    slots,
                };
                let (stored, _) = ran(gpu, &output, &bound, 2);
                let numbers = if slots == RECORD_SLOT {
                    [0, 0, 512, 0]
                } else {
                    descriptor
                };
                for (got, lane) in stored.iter().zip(0_u32..) {
                    let mut wanted = vec![memory(base + u64::from(lane) * 4)];
                    wanted.extend(numbers);
                    wanted.extend([0; 3]);
                    assert_eq!(
                        *got, wanted,
                        "kind {kind:#x}, slots {slots}, lists {lists}, lane {lane}"
                    );
                }
            }
        }
    }
}

/// The programs [`measures_the_games_programs`] takes, the first so many
/// of the archive's, unless `RAVANA_RECORDS_SAMPLE` names another count;
/// `all` takes every one.
const SAMPLE: usize = 2000;

/// The programs [`measures_the_games_programs`] takes, as
/// `RAVANA_RECORDS_SAMPLE` says, else [`SAMPLE`].
fn sample() -> usize {
    match std::env::var("RAVANA_RECORDS_SAMPLE").ok().as_deref() {
        Some("all") => usize::MAX,
        Some(count) => count.parse().unwrap_or(SAMPLE),
        None => SAMPLE,
    }
}

/// The translations of one program without records and with them, each
/// the fastest of two, and the time each took.
type Both = [(
    Result<crate::emit::translate::HostProgram, String>,
    std::time::Duration,
); 2];

/// The first [`SAMPLE`] programs the game's archive ships, or as many as
/// [`sample`] says, translated as a capped card's runtime translates them,
/// without records and with them, the fed heap first and split pages, each
/// the fastest of two runs: none refused with records that is taken
/// without, every translation with records taken by the validator where it
/// takes the one without, and the programs, the ones reading records, their
/// bytes and the time spent, printed, with the programs the validator
/// refuses both ways. Skipped without `RAVANA_GAME_DIR`.
#[test]
#[ignore = "a measurement, printed: run with --ignored --nocapture and RAVANA_GAME_DIR"]
#[expect(clippy::print_stdout, reason = "a measurement prints what it found")]
fn measures_the_games_programs() {
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let mut plain = crate::replace::card::card_options();
    plain.host.lists_by_address = plain.host.table_lists;
    let mut recorded = plain;
    recorded.host.buffer_records = true;
    recorded.host.split_first = crate::emit::binding::split_first(16_384);
    recorded.host.fed_path = true;
    let mut seen = BTreeSet::new();
    let mut made: Vec<Both> = Vec::new();
    for record in crate::archive::records(&archive) {
        let Ok(container) = record.unpack() else {
            continue;
        };
        if !seen.insert(crate::lift::key(&container)) {
            continue;
        }
        let translated = |options| {
            let began = Instant::now();
            let result = crate::emit::translate::translate(&container, options)
                .map_err(|error| error.to_string());
            (result, began.elapsed())
        };
        let mut both: Both = [translated(&plain), translated(&recorded)];
        for (place, options) in [&plain, &recorded].into_iter().enumerate() {
            let again = translated(options);
            both[place].1 = both[place].1.min(again.1);
        }
        made.push(both);
        if made.len() == sample() {
            break;
        }
    }
    let mut new_refusals = 0;
    let mut invalid = 0;
    let mut both_invalid = 0;
    let mut reading = 0;
    let mut bytes = [0_u64; 2];
    let mut reading_bytes = [0_u64; 2];
    let mut time = [Duration::ZERO; 2];
    let mut reading_time = [Duration::ZERO; 2];
    for [(before, before_time), (after, after_time)] in &made {
        let (Ok(before), Ok(after)) = (before, after) else {
            new_refusals += usize::from(before.is_ok());
            continue;
        };
        let valid = |program: &crate::emit::translate::HostProgram| {
            matches!(
                ravana_d3d::sign_dxil(&program.finished.container),
                Some(Ok(_))
            )
        };
        if !valid(after) {
            if valid(before) {
                invalid += 1;
            } else {
                both_invalid += 1;
            }
        }
        let sizes = [before, after].map(|program| program.finished.container.len() as u64);
        let reads = after.finished.root_srvs.contains(&IMAGE_SLOT);
        for place in 0..2 {
            bytes[place] += sizes[place];
            time[place] += [*before_time, *after_time][place];
            if reads {
                reading_bytes[place] += sizes[place];
                reading_time[place] += [*before_time, *after_time][place];
            }
        }
        reading += usize::from(reads);
    }
    println!(
        "{} programs; with records {reading} read them, {new_refusals} refused that were taken without, {invalid} the validator refuses that it takes without, {both_invalid} it refuses both ways",
        made.len()
    );
    println!(
        "bytes {} -> {}; of those reading records {} -> {}",
        bytes[0], bytes[1], reading_bytes[0], reading_bytes[1]
    );
    println!(
        "time {:?} -> {:?}; of those reading records {:?} -> {:?}",
        time[0], time[1], reading_time[0], reading_time[1]
    );
    assert_eq!(new_refusals, 0);
    assert_eq!(invalid, 0);
}

/// The tests of buffers read through their handles.
mod handles;
