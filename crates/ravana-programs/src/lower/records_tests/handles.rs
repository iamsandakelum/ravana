//! The tests of buffers read through their handles, lowered tidied and
//! untidied, run on WARP and on the card: a record naming a buffer handle
//! reads the handle's view exactly as the entry's view reads where buffers
//! are read through their lists, raw, by bytes and halves, by index, by
//! scalar loads and through a format; a record naming none reads the null
//! of the access's kind; each lane's own record in a waterfall; no list
//! word is read; a translation without handles is left as it was; and the
//! game's programs measured with handles and without.

use ravana_d3d::{BufferView, TexelFormat};

use super::super::card::{
    Entry, HeapView, Held, LOADED, STORED, TABLE_SLOT, gpus, lane_program, lowered_with,
    table_program, validated_with,
};
use super::super::options::{HostFacts, LowerSwitches};
use super::{
    AT, Bound, Copies, DESCRIPTORS, FED, OBJECT_AT, RECORD_SLOT, SCALAR, VIEWS_AT, copy_of,
    directory, dword_loads, dwords_read, facts, image, load, loaded, memory, memory_byte, once,
    ran, raw, record, strided, view,
};
use crate::emit::binding::{
    BY_ADDRESS, BY_HANDLE, HostWord, LISTS_SLOT, NOT_EXACT, RAW_BUFFER_NULL, TYPED_BUFFER_NULL,
    WordKind,
};
use crate::encode::{int, smem, smem_offset, vgpr, vop1, vop2};
use crate::native::ResourceKind;

/// The heap slot of the tests' handle 0, past every other view the tests
/// place.
const HANDLE_BASE: u32 = 32;

/// The handles of the tests' region.
const HANDLES: u32 = 4;

/// The heap slot of the raw buffer null past the tests' handles.
const RAW_NULL_SLOT: u32 = HANDLE_BASE + HANDLES + RAW_BUFFER_NULL;

/// The heap slot of the typed buffer null of floats past them.
const TYPED_NULL_SLOT: u32 = HANDLE_BASE + HANDLES + TYPED_BUFFER_NULL;

/// The tests' host reading buffers through their handles: records read,
/// the fed heap first and split pages, tables read through lists where
/// `lists`, and the region of [`HANDLES`] handles from [`HANDLE_BASE`].
fn handled(lists: bool) -> HostFacts {
    HostFacts {
        buffer_handles: true,
        handle_base: HANDLE_BASE,
        handles: HANDLES,
        ..facts(lists)
    }
}

/// The kind word of a record naming buffer handle `number`.
const fn by_handle(number: u32) -> u32 {
    BY_HANDLE | number
}

/// The nulls past the tests' handles over `zeros`: a raw one and a typed
/// one of floats.
fn nulls(zeros: &[u32]) -> [HeapView<'_>; 2] {
    [
        view(RAW_NULL_SLOT, false, zeros),
        typed_view(TYPED_NULL_SLOT, zeros),
    ]
}

/// A typed view of four floats an element of `dwords` at heap slot `slot`.
const fn typed_view(slot: u32, dwords: &[u32]) -> HeapView<'_> {
    HeapView {
        slot,
        writable: false,
        held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), dwords),
    }
}

/// The bound run of `views`, the tests' directory and `image` of `slots`
/// slots.
fn bound<'a>(
    views: &[HeapView<'a>],
    directory: &'a [u32],
    (image, slots): (&'a [u32], u32),
) -> Bound<'a> {
    Bound {
        views: views.to_vec(),
        directory,
        image,
        slots,
    }
}

/// Raw loads of one to four dwords through records naming buffer handles
/// read the handles' views, whatever the entries' views hold, exactly as
/// the entries' views read where the records are not exact and buffers are
/// read through their lists; a record that reads by address reads as
/// before; one not exact, one naming a number past the region and one past
/// the image read the raw null. The program reads no list word. Tables
/// read through lists or at their title slots, handles made once or in
/// each block, on WARP and on the card.
#[test]
fn raw_loads_read_the_handles_views_as_the_lists_do() {
    let native = dword_loads();
    let copies = Copies::new();
    let bases = [FED + 0x40, OBJECT_AT + 0x80];
    let held: Vec<Vec<u32>> = bases.iter().map(|&base| copy_of(base, 128)).collect();
    let decoy = vec![0xDEAD_BEEF; 128];
    let zeros = vec![0; 128];
    let mut listed = copies.views();
    listed.extend([
        view(VIEWS_AT, false, &held[0]),
        view(VIEWS_AT + 1, false, &held[1]),
    ]);
    let mut views = copies.views();
    views.extend([
        view(VIEWS_AT, false, &decoy),
        view(VIEWS_AT + 1, false, &decoy),
        view(HANDLE_BASE + 2, false, &held[0]),
        view(HANDLE_BASE + 3, false, &held[1]),
    ]);
    views.extend(nulls(&zeros));
    let directory = directory();
    let records = |kinds: [u32; 2]| {
        image(&[
            record(kinds[0], raw(bases[0], 512)),
            record(kinds[1], raw(bases[1], 512)),
        ])
    };
    let inexact = records([NOT_EXACT; 2]);
    let cases = [
        ("by handle", records([by_handle(2), by_handle(3)]), 64, true),
        ("by address", records([BY_ADDRESS; 2]), 64, true),
        ("not exact", records([NOT_EXACT; 2]), 64, false),
        (
            "past the region",
            records([by_handle(HANDLES), by_handle(HANDLES + 7)]),
            64,
            false,
        ),
        (
            "past the image",
            records([by_handle(2), by_handle(3)]),
            RECORD_SLOT,
            false,
        ),
    ];
    let mut gpus = gpus();
    for lists in [false, true] {
        for made_once in [true, false] {
            let through_lists = validated_with(&native, facts(lists), once(made_once));
            let output = validated_with(&native, handled(lists), once(made_once));
            assert_eq!(output.record_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
            assert_eq!(output.list_reads, []);
            assert!(!output.finished.root_srvs.contains(&LISTS_SLOT));
            for gpu in &mut gpus {
                let before = bound(&listed, &directory, (&inexact, 64));
                let (from_lists, _) = ran(gpu, &through_lists, &before, 2);
                for (case, image, slots, reads) in &cases {
                    let (stored, faults) =
                        ran(gpu, &output, &bound(&views, &directory, (image, *slots)), 2);
                    for (got, lane) in stored.iter().zip(0_u32..) {
                        let wanted = if *reads {
                            dwords_read(lane, bases)
                        } else {
                            vec![0; 8]
                        };
                        assert_eq!(
                            *got, wanted,
                            "{case}, lists {lists}, once {made_once}, lane {lane}"
                        );
                    }
                    if *case == "by handle" {
                        assert_eq!(stored, from_lists, "lists {lists}, once {made_once}");
                    }
                    assert!(faults.iter().all(|&page| page == 0), "{case}");
                }
            }
        }
    }
}

/// What each lane of `outputs` stores, `blocks` blocks, on `gpu`, its
/// entries' records holding `descriptors` and their buffers `held`, tables
/// read through lists: the first output's, reading buffers through their
/// lists, of records not exact over entries' views holding the buffers;
/// the second's, reading buffers through their handles, of records naming
/// handles 1 on whose views hold the buffers, over entries' views of
/// decoys.
fn both_ways(
    gpu: &mut ravana_d3d::Gpu,
    outputs: [&super::super::LowerOutput; 2],
    (descriptors, held): (&[[u32; 4]], &[Vec<u32>]),
    blocks: usize,
) -> [Vec<Vec<u32>>; 2] {
    let copies = Copies::new();
    let decoy = vec![0xDEAD_BEEF; 512];
    let zeros = vec![0; 128];
    let directory = directory();
    let mut listed = copies.views();
    let mut handles = copies.views();
    for (entry, dwords) in (0..).zip(held) {
        listed.push(view(VIEWS_AT + entry, false, dwords));
        handles.push(view(VIEWS_AT + entry, false, &decoy));
        handles.push(view(HANDLE_BASE + 1 + entry, false, dwords));
    }
    handles.extend(nulls(&zeros));
    let records = |kind: &dyn Fn(u32) -> u32| {
        let slots: Vec<[u32; 8]> = (0..)
            .zip(descriptors)
            .map(|(entry, &descriptor)| record(kind(entry), descriptor))
            .collect();
        image(&slots)
    };
    let inexact = records(&|_| NOT_EXACT);
    let named = records(&|entry| by_handle(1 + entry));
    let through_lists = bound(&listed, &directory, (&inexact, 64));
    let through_handles = bound(&handles, &directory, (&named, 64));
    [
        ran(gpu, outputs[0], &through_lists, blocks).0,
        ran(gpu, outputs[1], &through_handles, blocks).0,
    ]
}

/// Bytes and halves through a record naming a buffer handle, at byte 5t of
/// lane t: each loaded through the handle's view, extended by its sign or
/// not, exactly as through the entry's view where buffers are read through
/// their lists.
#[test]
fn bytes_and_halves_read_through_handles_as_through_lists() {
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
    let listed = validated_with(&native, facts(true), LowerSwitches::default());
    let output = validated_with(&native, handled(true), LowerSwitches::default());
    let base = OBJECT_AT + 0x13C;
    let held = [copy_of(base, 128)];
    for mut gpu in gpus() {
        let [from_lists, stored] =
            both_ways(&mut gpu, [&listed, &output], (&[raw(base, 512)], &held), 1);
        assert_eq!(stored, from_lists);
        for (got, lane) in stored.iter().zip(0_u32..) {
            let at = u64::from(5 * lane);
            let byte = memory_byte(base + at);
            let half = byte | memory_byte(base + at + 1) << 8;
            let signed_byte = i32::from(u8::try_from(byte).unwrap().cast_signed());
            let signed_half = i32::from(u16::try_from(half).unwrap().cast_signed());
            let wanted = [
                byte,
                signed_byte.cast_unsigned(),
                half,
                signed_half.cast_unsigned(),
            ];
            assert_eq!(*got, wanted, "lane {lane}");
        }
    }
}

/// Structures by index through records naming buffer handles read the
/// structure's bytes through the handle's view at the index times the
/// binding's stride, exactly as through the entries' views where buffers
/// are read through their lists.
#[test]
fn structures_by_index_read_through_handles_as_through_lists() {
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
    let listed = validated_with(&native, facts(true), LowerSwitches::default());
    let output = validated_with(&native, handled(true), LowerSwitches::default());
    let bases = [OBJECT_AT + 0x100, OBJECT_AT + 0x40];
    let held = bases.map(|base| copy_of(base, 512));
    let descriptors = bases.map(|base| strided(base, (128, 16), 1));
    for mut gpu in gpus() {
        let [from_lists, stored] =
            both_ways(&mut gpu, [&listed, &output], (&descriptors, &held), 2);
        assert_eq!(stored, from_lists);
        for (got, lane) in stored.iter().zip(0_u32..) {
            let [first, second] = bases.map(|base| base + u64::from(lane) * 16);
            let mut wanted = vec![memory(first + 4), memory(first + 12), memory(first + 16)];
            wanted.push(memory(first + u64::from(SCALAR)));
            wanted.extend((0..4).map(|dword| memory(second + 4 * dword)));
            assert_eq!(*got, wanted, "lane {lane}");
        }
    }
}

/// Scalar loads of one to eight dwords through records naming buffer
/// handles read through the handles' views at the immediate and scalar
/// offsets rounded down to dwords, exactly as through the entries' views
/// where buffers are read through their lists.
#[test]
fn scalar_loads_read_through_handles_as_through_lists() {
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
    let listed = validated_with(&native, facts(true), LowerSwitches::default());
    let output = validated_with(&native, handled(true), LowerSwitches::default());
    let bases = [OBJECT_AT + 0x20, OBJECT_AT + 0x40];
    let held = bases.map(|base| copy_of(base, 128));
    let descriptors = [raw(bases[0], 0x200), strided(bases[1], (32, 16), 1)];
    let scalar = SCALAR & !3;
    let reads: [(usize, u32); 12] = [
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
    let wanted: Vec<u32> = reads
        .iter()
        .map(|&(entry, byte)| memory(bases[entry] + u64::from(byte)))
        .collect();
    for mut gpu in gpus() {
        let [from_lists, stored] =
            both_ways(&mut gpu, [&listed, &output], (&descriptors, &held), 3);
        assert_eq!(stored, from_lists);
        for (got, lane) in stored.iter().zip(0_u32..) {
            assert_eq!(*got, wanted, "lane {lane}");
        }
    }
}

/// The floats of element `index` of the tests' typed buffer marked
/// `mark`, as bits: whole numbers and halves, never a NaN or a subnormal.
fn element(mark: u32, index: u32) -> [u32; 4] {
    std::array::from_fn(|channel| {
        let value = f32::from(u16::try_from(mark * 1000 + index * 4).unwrap())
            + f32::from(u8::try_from(channel).unwrap()) * 0.5;
        value.to_bits()
    })
}

/// The tests' typed buffer marked `mark`: 64 elements of four floats.
fn typed_buffer(mark: u32) -> Vec<u32> {
    (0..64).flat_map(|index| element(mark, index)).collect()
}

/// The program loading entry 0's four channels at the lane's element and
/// entry 1's at the lane's element plus 3, through their formats: stored in
/// two blocks.
fn typed_loads() -> crate::native::Program {
    let body = [
        loaded(2),
        vec![vop1("v_mov_b32", AT, vgpr(LOADED))],
        load("buffer_load_format_xyzw", STORED, 0, (true, 0, int(0))).to_vec(),
        vec![vop2("v_add_nc_u32", AT, int(3), AT)],
        load("buffer_load_format_xyzw", STORED + 4, 1, (true, 0, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    table_program(&words, &entries, false)
}

/// Typed loads of 32-bit channels through records naming buffer handles
/// read the handles' typed views, whatever the entries' views hold,
/// exactly as the entries' views read where buffers are read through their
/// lists; a record naming no handle, by address or not exact, reads the
/// typed null. With handles the entries are read through records alone;
/// without, through their views as before.
#[test]
fn typed_loads_read_the_handles_views_as_the_lists_do() {
    let native = typed_loads();
    let marked = [typed_buffer(5), typed_buffer(6)];
    let decoy = vec![0xDEAD_BEEF; 256];
    let zeros = vec![0; 256];
    let copies = Copies::new();
    let mut listed = copies.views();
    listed.extend([
        typed_view(VIEWS_AT, &marked[0]),
        typed_view(VIEWS_AT + 1, &marked[1]),
    ]);
    let mut views = copies.views();
    views.extend([
        typed_view(VIEWS_AT, &decoy),
        typed_view(VIEWS_AT + 1, &decoy),
        typed_view(HANDLE_BASE, &marked[0]),
        typed_view(HANDLE_BASE + 3, &marked[1]),
    ]);
    views.extend(nulls(&zeros));
    let directory = directory();
    let descriptor = raw(OBJECT_AT, 1024);
    let records =
        |kinds: [u32; 2]| image(&[record(kinds[0], descriptor), record(kinds[1], descriptor)]);
    let wanted = |lane: u32| {
        let mut read = element(5, lane).to_vec();
        read.extend(element(6, lane + 3));
        read
    };
    let mut gpus = gpus();
    for lists in [false, true] {
        let through_lists = validated_with(&native, facts(lists), LowerSwitches::default());
        assert_eq!(through_lists.record_reads, []);
        let output = validated_with(&native, handled(lists), LowerSwitches::default());
        assert_eq!(output.record_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
        assert_eq!(output.list_reads, []);
        for gpu in &mut gpus {
            let inexact = records([NOT_EXACT; 2]);
            let (from_lists, _) = ran(
                gpu,
                &through_lists,
                &bound(&listed, &directory, (&inexact, 64)),
                2,
            );
            let by_handles = records([by_handle(0), by_handle(3)]);
            let (stored, _) = ran(
                gpu,
                &output,
                &bound(&views, &directory, (&by_handles, 64)),
                2,
            );
            for (got, lane) in stored.iter().zip(0_u32..) {
                assert_eq!(*got, wanted(lane), "lists {lists}, lane {lane}");
            }
            assert_eq!(stored, from_lists, "lists {lists}");
            for kinds in [[BY_ADDRESS; 2], [NOT_EXACT; 2]] {
                let image = records(kinds);
                let (stored, _) = ran(gpu, &output, &bound(&views, &directory, (&image, 64)), 2);
                for (got, lane) in stored.iter().zip(0_u32..) {
                    assert_eq!(*got, [0; 8], "kinds {kinds:x?}, lane {lane}");
                }
            }
        }
    }
}

/// The console compiler's waterfall over each lane's table entry, 0 for
/// an even lane and 1 for an odd one: each lane reads its own record, entry
/// 0's by address in the fed heap and entry 1's through its buffer handle,
/// the two kinds in one wave, the handle's index differing between lanes.
#[test]
fn a_waterfall_reads_each_lanes_own_handle() {
    let native = super::waterfall_program();
    let output = validated_with(&native, handled(true), LowerSwitches::default());
    assert_eq!(output.record_reads, []);
    assert_eq!(output.list_reads, []);
    let copies = Copies::new();
    let bases = [FED + 0x40, OBJECT_AT + 0x80];
    let odd = copy_of(bases[1], 128);
    let decoy = vec![0xDEAD_BEEF; 128];
    let zeros = vec![0; 128];
    let mut views = copies.views();
    views.extend([
        view(VIEWS_AT + 1, false, &decoy),
        view(HANDLE_BASE + 1, false, &odd),
    ]);
    views.extend(nulls(&zeros));
    let directory = directory();
    let image = image(&[
        record(BY_ADDRESS, raw(bases[0], 512)),
        record(by_handle(1), raw(bases[1], 512)),
    ]);
    for mut gpu in gpus() {
        let (stored, _) = ran(
            &mut gpu,
            &output,
            &bound(&views, &directory, (&image, 64)),
            1,
        );
        for (got, lane) in stored.iter().zip(0_u32..) {
            let base = bases[usize::try_from(lane & 1).unwrap()];
            assert_eq!(got[0], memory(base + u64::from(lane) * 4), "lane {lane}");
        }
    }
}

/// A translation reading buffers through their handles binds no lists and
/// reads no list word, nor a table's place among the lists; a load through
/// a format of 16-bit channels still reads its entry's view, whose list
/// word it names. Without a region of handles it is translated as without
/// handles, and without handles the region changes nothing, byte for byte.
#[test]
fn handles_read_no_list_and_change_nothing_unasked() {
    let native = dword_loads();
    let host = |word| WordKind::Host(word);
    let output = validated_with(&native, handled(true), LowerSwitches::default());
    assert!(
        !output
            .user_data
            .iter()
            .any(|word| word.kind == host(HostWord::TableList)),
        "no list's place is read"
    );
    let regionless = HostFacts {
        handles: 0,
        ..handled(true)
    };
    let unhandled = HostFacts {
        buffer_handles: false,
        ..handled(true)
    };
    for lists in [false, true] {
        let before = lowered_with(&native, false, facts(lists), LowerSwitches::default()).unwrap();
        for told in [regionless, unhandled] {
            let told = HostFacts {
                table_lists: lists,
                ..told
            };
            let after = lowered_with(&native, false, told, LowerSwitches::default()).unwrap();
            assert_eq!(after, before, "lists {lists}");
        }
    }
    let body = [
        loaded(2),
        vec![vop2("v_lshlrev_b32", AT, int(2), LOADED)],
        load("buffer_load_format_d16_xy", STORED, 0, (true, 0, int(0))).to_vec(),
        load("buffer_load_format_x", STORED + 1, 1, (true, 0, int(0))).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let entries: [Entry; 2] = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, handled(true), LowerSwitches::default());
    assert_eq!(output.record_reads, [(TABLE_SLOT, 1)]);
    assert_eq!(output.list_reads, [(TABLE_SLOT, 0)]);
}

/// The programs [`measures_handles_on_the_games_programs`] takes, the first
/// so many of the archive's.
const SAMPLE: usize = 2000;

/// The handles of a capped card's region, as a game run lays it out
/// unless asked.
const REGION_HANDLES: u32 = 32_768;

/// The nulls past a region's handles, ending at the slot of the programs'
/// events.
const REGION_NULLS: u32 = 64;

/// The translations of one program reading records without handles and
/// with them, each the fastest of two, and the time each took.
type Both = [(
    Result<crate::emit::translate::HostProgram, String>,
    std::time::Duration,
); 2];

/// The first [`SAMPLE`] programs the game's archive ships translated as a
/// capped card's runtime translates them, buffers read through their
/// records with the fed heap first and split pages, without buffer handles
/// and with them, each the fastest of two runs: none refused with handles
/// that is taken without, every translation with handles taken by the
/// validator, none reading a list word for an entry it reads through
/// records alone, and the programs, those reading records, their bytes and
/// the time spent, printed. Skipped without `RAVANA_GAME_DIR`.
#[test]
#[ignore = "a measurement, printed: run with --ignored --nocapture and RAVANA_GAME_DIR"]
#[expect(clippy::print_stdout, reason = "a measurement prints what it found")]
fn measures_handles_on_the_games_programs() {
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let mut recorded = crate::replace::card::card_options();
    recorded.host.lists_by_address = recorded.host.table_lists;
    recorded.host.buffer_records = true;
    recorded.host.split_first = crate::emit::binding::split_first(16_384);
    recorded.host.fed_path = true;
    let nulls = crate::emit::binding::events_slot(crate::replace::NULL_SLOT) - REGION_NULLS;
    let mut with_handles = recorded;
    with_handles.host.buffer_handles = true;
    with_handles.host.handle_base = nulls - REGION_HANDLES;
    with_handles.host.handles = REGION_HANDLES;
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
        let mut both: Both = [translated(&recorded), translated(&with_handles)];
        for (place, options) in [&recorded, &with_handles].into_iter().enumerate() {
            let again = translated(options);
            both[place].1 = both[place].1.min(again.1);
        }
        made.push(both);
        if made.len() == SAMPLE {
            break;
        }
    }
    let mut new_refusals = 0;
    let mut invalid = 0;
    let mut reading = 0;
    let mut listed = 0;
    let mut bytes = [0_u64; 2];
    let mut reading_bytes = [0_u64; 2];
    let mut time = [Duration::ZERO; 2];
    let mut reading_time = [Duration::ZERO; 2];
    for [(before, before_time), (after, after_time)] in &made {
        let (Ok(before), Ok(after)) = (before, after) else {
            new_refusals += usize::from(before.is_ok());
            continue;
        };
        if !matches!(
            ravana_d3d::sign_dxil(&after.finished.container),
            Some(Ok(_))
        ) {
            invalid += 1;
        }
        let words = after.list_reads.as_deref().unwrap_or_default();
        listed += after
            .record_reads
            .iter()
            .filter(|entry| words.contains(entry))
            .count();
        let sizes = [before, after].map(|program| program.finished.container.len() as u64);
        let reads = after
            .finished
            .root_srvs
            .contains(&crate::emit::binding::IMAGE_SLOT);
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
        "{} programs; {reading} read records, {new_refusals} refused with handles that were taken without, {invalid} the validator refuses, {listed} entries read through records whose list word is read",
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
