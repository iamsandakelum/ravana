//! The tests of title memory reached by address, on WARP and on the card:
//! the host's heap holding copies of pages past the copies' base, the
//! memory directory giving each page its copy and the byte it starts at,
//! and a fault list. Every lane must store what scalar and global loads
//! read through a page's copy, 0 from a page without one, which the fault
//! list records; what a store wrote through a copy for writing, read back;
//! what a copy only for reading still holds after a store to it; and the
//! old value an atomic sum returns. A buffer view's address a table holds
//! reads as the title address the host gives it, and reaches title memory.
//! A program with a spilled user-data table reaches its root views in
//! title memory, at the title address the host gives each, and an offset
//! past the structure builder's bounds reaches address 0. A descriptor a
//! table entry picked at run time holds, read only as numbers, reads the
//! title's own dwords at the table's title address. A float maximum
//! or minimum puts in what the console's pick gives, NaNs and signed zeros
//! as the console orders them, alone or with every lane on one dword. A
//! constant buffer a table's list gives by address is read through the
//! directory, scalar and per lane, zeros past its bytes, and one its list
//! gives by its view's slot through that view; so is a buffer read raw,
//! and the entries so read are told to the host, but for one also read
//! through its format.

use ravana_d3d::BufferView;

use super::card::{
    DESCRIPTOR, HeapView, Held, LANES, LOADED, Reached, STORED, TABLE_SLOT, UAV_VIEW, gpus,
    group_ran_reaching, lane_program, lanes_ran_listed_reaching, lanes_ran_reaching, parameter,
    table_program, validated_with, viewing,
};
use super::options::{HostFacts, LowerSwitches};
use crate::emit::binding::{HostWord, LISTED_BY_ADDRESS, LISTS_SLOT, WordKind};
use crate::encode::{
    LITERAL, code, int, mubuf, smem, smem_offset, sop1, sop2, sopp, vgpr, vop1, vop2,
};
use crate::native::{self, Binding, Dispatch, ResourceKind, RootKind, Stage, StageIo};

/// The heap slot of the copies' base: the view a page without a copy
/// reads.
const BASE: u32 = 8;

/// The bit of a directory entry that marks a copy only for reading.
const READ_ONLY: u32 = 1 << 31;

/// The VGPR an address's low dword is made in, its high dword next.
const AT: u32 = 14;

/// The VGPR a lane's byte within a page is made in.
const LANE_BYTE: u32 = 21;

/// The VGPR a stored dword is made in.
const DATA: u32 = 20;

/// The scalar code of the null SGPR, which a global access by VGPRs names.
const NULL: u32 = 125;

/// The fault list's dwords.
const FAULTS: usize = 4096;

/// What a case expects a load to read at a byte.
type Expected<'a> = &'a dyn Fn(u32) -> u32;

/// The global instruction `name` at the address in VGPRs `address` and the
/// next, writing `vdst`, storing `data`, returning the old value where
/// `glc`.
fn global(name: &str, vdst: u32, address: u32, data: u32, glc: bool) -> [u32; 2] {
    let [head, tail] = crate::encode::global(name, vdst, address, NULL, 0);
    [head | (u32::from(glc) << 16), tail | (data << 8)]
}

/// The words putting at `AT` the address of page `page` plus `within`
/// plus the lane's byte, its high dword 0.
fn at_page(page: u32, within: u32) -> Vec<u32> {
    vec![
        vop2("v_add_nc_u32", AT, LITERAL, LANE_BYTE),
        (page << 16) | within,
    ]
}

/// The user-data index `output` gives the host word `word`.
fn host_index(output: &super::LowerOutput, word: HostWord) -> usize {
    let index = output
        .user_data
        .iter()
        .find(|read| read.kind == WordKind::Host(word))
        .unwrap()
        .index;
    usize::try_from(index).unwrap()
}

/// The copies the tests' heap holds past the copies' base, a null page's
/// first: dwords marked by copy and place.
fn copies() -> [Vec<u32>; 3] {
    [0, 0xC100_0000, 0xC200_0000].map(|mark| {
        (0..1024)
            .map(|dword| if mark == 0 { 0 } else { mark | dword })
            .collect()
    })
}

/// The directory of the tests' title memory: page 1's copy 1, starting at
/// byte 0x100, and page 2's copy 2 only for reading.
fn directory() -> Vec<u32> {
    let mut directory = vec![0; 16];
    directory[2..4].copy_from_slice(&[1, 0x100]);
    directory[4..6].copy_from_slice(&[2 | READ_ONLY, 0]);
    directory
}

/// A scalar load of a buffer view's first two dwords from a table entry,
/// its high dword's stride masked away as the title masks it, then a scalar
/// load of title memory 4 bytes past that address and a global load at the
/// lane's dword past it: the view's address is the host's title address of
/// the view at that table dword, page 1's start.
#[test]
fn title_memory_at_a_views_address() {
    let [null, first, second] = copies();
    let views =
        [(BASE, &null), (BASE + 1, &first), (BASE + 2, &second)].map(|(slot, dwords)| HeapView {
            slot,
            writable: true,
            held: Held::Buffer(BufferView::Raw, dwords),
        });
    let directory = directory();
    let body = [
        vec![sop1("s_mov_b32", 12, 6), sop1("s_mov_b32", 13, int(0))],
        smem("s_load_dwordx2", 16, 12, 0).to_vec(),
        vec![sop2("s_and_b32", 17, 17, LITERAL), 0xFFFF],
        smem("s_load_dword", 18, 16, 4).to_vec(),
        vec![
            vop1("v_mov_b32", STORED, 18),
            vop2("v_lshlrev_b32", LANE_BYTE, int(2), LOADED),
            vop2("v_add_nc_u32", AT, 16, LANE_BYTE),
            vop1("v_mov_b32", AT + 1, 17),
        ],
        global("global_load_dword", STORED + 1, AT, 0, false).to_vec(),
        vec![
            vop1("v_mov_b32", STORED + 2, int(0)),
            vop1("v_mov_b32", STORED + 3, int(0)),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let mut user_data = vec![0; 16];
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    user_data[host_index(&output, HostWord::ViewAddressLow)] = 0x0001_0000;
    user_data[host_index(&output, HostWord::ViewAddressHigh)] = 0;
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    for mut gpu in gpus() {
        let (ran, _) = lanes_ran_reaching(
            &mut gpu,
            &output,
            &user_data,
            (&lanes, 1),
            (&views, reached),
        );
        for (got, lane) in ran.iter().zip(0_usize..) {
            assert_eq!(
                got.as_slice(),
                [first[65], first[64 + lane], 0, 0].as_slice(),
                "lane {lane}"
            );
        }
    }
}

/// Scalar loads of two dwords from page 1 at byte 8; global loads from page
/// 1 at the lane's dword and from page 3, which has no copy; a store at the
/// lane's dword of page 1 past byte 0x200 read back; a store at the lane's
/// dword of page 2, a copy only for reading, past byte 0x800, read back;
/// and an atomic sum of 5 at the lane's dword of page 1 past byte 0x400,
/// returning the old value. The fault list records page 3.
#[test]
fn title_memory_by_address() {
    let [null, first, second] = copies();
    let views =
        [(BASE, &null), (BASE + 1, &first), (BASE + 2, &second)].map(|(slot, dwords)| HeapView {
            slot,
            writable: true,
            held: Held::Buffer(BufferView::Raw, dwords),
        });
    let directory = directory();
    let body = [
        smem("s_load_dwordx2", 16, 0, 0).to_vec(),
        vec![
            vop1("v_mov_b32", STORED, 16),
            vop1("v_mov_b32", STORED + 1, 17),
            vop2("v_lshlrev_b32", LANE_BYTE, int(2), LOADED),
            vop1("v_mov_b32", AT + 1, int(0)),
        ],
        at_page(1, 0),
        global("global_load_dword", STORED + 2, AT, 0, false).to_vec(),
        at_page(3, 0),
        global("global_load_dword", STORED + 3, AT, 0, false).to_vec(),
        at_page(1, 0x200),
        vec![vop2("v_or_b32", DATA, LITERAL, LOADED), 0xAB00],
        global("global_store_dword", 0, AT, DATA, false).to_vec(),
        global("global_load_dword", STORED + 4, AT, 0, false).to_vec(),
        at_page(2, 0x800),
        global("global_store_dword", 0, AT, LOADED, false).to_vec(),
        global("global_load_dword", STORED + 5, AT, 0, false).to_vec(),
        at_page(1, 0x400),
        vec![vop1("v_mov_b32", STORED + 6, int(5))],
        global("global_atomic_add", STORED + 6, AT, STORED + 6, true).to_vec(),
        vec![vop1("v_mov_b32", STORED + 7, int(0))],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let mut user_data = vec![0; 16];
    user_data[0] = 0x0001_0008;
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    for mut gpu in gpus() {
        let (ran, faults) = lanes_ran_reaching(
            &mut gpu,
            &output,
            &user_data,
            (&lanes, 2),
            (&views, reached),
        );
        for (got, lane) in ran.iter().zip(0_u32..) {
            let at = |dword: u32| usize::try_from(dword).unwrap();
            let expected = [
                first[66],
                first[67],
                first[at(64 + lane)],
                0,
                lane | 0xAB00,
                second[at(0x200 + lane)],
                first[at(0x140 + lane)],
                0,
            ];
            assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
        }
        assert_eq!(faults[4], 3, "the fault list records page 3");
        assert!(
            faults
                .iter()
                .enumerate()
                .all(|(dword, &page)| dword == 4 || page == 0),
            "the fault list records nothing else"
        );
    }
}

/// The root slot of a spilled program's root view.
const SPILLED_SLOT: u8 = 3;

/// The byte of page 1 a spilled program's root view starts at.
const VIEW_IN_PAGE: u32 = 0x40;

/// An offset past the structure builder's bounds: 100 MiB.
const PAST_BOUNDS: u32 = 100 << 20;

/// The bytes of an element of a spilled program's root view.
const ELEMENT: u32 = 16;

/// The bit of a buffer instruction's first dword saying its address VGPR
/// holds an index.
const IDXEN: u32 = 1 << 13;

/// The bit of a buffer instruction's first dword saying its address VGPR
/// holds an offset.
const OFFEN: u32 = 1 << 12;

/// A compute program of `LANES` threads with a spilled user-data table,
/// its table's address in s0 and s1, running `words`, its one root view at
/// user data 16 a UAV of elements of [`ELEMENT`] bytes.
fn spilled_program(words: &[u32]) -> native::Program {
    native::Program {
        stage: Stage::Cs,
        wave64: false,
        vgprs: 16,
        sgprs: 32,
        lds_bytes: 0,
        layout: vec![parameter(RootKind::Descriptor, 16, 2, SPILLED_SLOT)],
        bindings: vec![Binding {
            kind: ResourceKind::Uav,
            root: RootKind::Descriptor,
            table_offset: 0,
            lower_bound: 0,
            stride: ELEMENT,
            descriptor_dwords: 4,
            user_data: 16,
            slot: SPILLED_SLOT,
        }],
        io: StageIo::Compute(Dispatch {
            rsrc2: 2 << 1,
            threads: [LANES, 1, 1],
        }),
        code: code(words),
    }
}

/// A spilled program's root view reached in title memory: each lane reads
/// its dword of the view, at page 1's byte 0x40, adds 0x1000 and writes it
/// 0x200 bytes on, reads 0 through the view moved past the builder's
/// bounds, written past that, and reads dword 2 of its element of 16
/// bytes by index, written past that.
#[test]
fn spilled_root_views_reach_title_memory() {
    let [null, first, _] = copies();
    let mut directory = vec![0; 16];
    directory[2..4].copy_from_slice(&[1, 0x100]);
    let words = [
        vec![
            sop1("s_mov_b32", 2, 0),
            sop2("s_and_b32", 3, 1, LITERAL),
            0xFF,
        ],
        smem("s_load_dwordx2", 4, 2, 0).to_vec(),
        vec![
            sop1("s_mov_b32", DESCRIPTOR, 4),
            sop1("s_mov_b32", DESCRIPTOR + 1, 5),
            sop1("s_mov_b32", DESCRIPTOR + 2, LITERAL),
            u32::MAX,
            sop1("s_mov_b32", DESCRIPTOR + 3, LITERAL),
            0x1101_4FAC,
            sop2("s_add_u32", DESCRIPTOR + 4, 4, LITERAL),
            PAST_BOUNDS,
            sop2("s_addc_u32", DESCRIPTOR + 5, 5, int(0)),
            sop1("s_mov_b32", DESCRIPTOR + 6, LITERAL),
            u32::MAX,
            sop1("s_mov_b32", DESCRIPTOR + 7, LITERAL),
            0x1101_4FAC,
            vop2("v_lshlrev_b32", 1, int(2), 0),
        ],
        mubuf("buffer_load_dword", 2, 1, DESCRIPTOR, int(0), 0).to_vec(),
        mubuf("buffer_load_dword", 3, 1, DESCRIPTOR + 4, int(0), 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_add_nc_u32", 2, LITERAL, 2),
            0x1000,
        ],
        mubuf("buffer_store_dword", 2, 1, DESCRIPTOR, int(0), 0x200).to_vec(),
        mubuf("buffer_store_dword", 3, 1, DESCRIPTOR, int(0), 0x400).to_vec(),
        indexed(mubuf("buffer_load_dword", 4, 0, DESCRIPTOR, int(0), 8)).to_vec(),
        vec![sopp("s_waitcnt", 0)],
        mubuf("buffer_store_dword", 4, 1, DESCRIPTOR, int(0), 0x600).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let output = validated_with(
        &spilled_program(&words),
        HostFacts::default(),
        LowerSwitches::default(),
    );
    let mut user_data = vec![0; 16];
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    let slot = |word: HostWord| {
        output
            .user_data
            .iter()
            .find(|read| read.kind == WordKind::Host(word) && read.slot == u32::from(SPILLED_SLOT))
            .map(|read| usize::try_from(read.index).unwrap())
            .unwrap()
    };
    user_data[slot(HostWord::RootAddressLow)] = 0x0001_0000 | VIEW_IN_PAGE;
    user_data[slot(HostWord::RootAddressHigh)] = 0;
    let views = [(BASE, &null), (BASE + 1, &first)].map(|(slot, dwords)| HeapView {
        slot,
        writable: true,
        held: Held::Buffer(BufferView::Raw, dwords),
    });
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    for mut gpu in gpus() {
        let held = group_ran_reaching(&mut gpu, &output, &user_data, (&views, reached));
        let copy = &held[1];
        let view = |byte: u32| usize::try_from((0x100 + VIEW_IN_PAGE + byte) / 4).unwrap();
        for lane in 0..LANES {
            let at = usize::try_from(lane).unwrap();
            assert_eq!(
                copy[view(0x200) + at],
                first[view(0) + at] + 0x1000,
                "lane {lane}"
            );
            assert_eq!(copy[view(0x400) + at], 0, "lane {lane}");
            assert_eq!(
                copy[view(0x600) + at],
                first[view(0) + 4 * at + 2],
                "lane {lane}"
            );
        }
    }
}

/// The buffer instruction `words` addressed by an index in its address
/// VGPR instead of an offset.
const fn indexed([head, tail]: [u32; 2]) -> [u32; 2] {
    [(head & !OFFEN) | IDXEN, tail]
}

/// The quiet bit of a float NaN.
const QUIET: u32 = 0x0040_0000;

/// The byte of page 1 the float maximum tests start at.
const MAXIMA: u32 = 0x800;

/// The byte of page 1 the float minimum tests start at.
const MINIMA: u32 = 0xA00;

/// What the console's float maximum, where `greatest`, else minimum, puts
/// in a dword holding `seen` for `value`.
pub(super) fn console_pick(seen: u32, value: u32, greatest: bool) -> u32 {
    let nan = |bits: u32| bits & 0x7FFF_FFFF > 0x7F80_0000;
    let signalling = |bits: u32| nan(bits) && bits & QUIET == 0;
    if signalling(value) {
        return value | QUIET;
    }
    if signalling(seen) {
        return seen | QUIET;
    }
    if nan(value) && !nan(seen) {
        return seen;
    }
    if nan(seen) {
        return value;
    }
    let key = |bits: u32| {
        (bits ^ ((bits.cast_signed() >> 31).cast_unsigned() & 0x7FFF_FFFF)).cast_signed()
    };
    let better = if greatest {
        key(value) > key(seen)
    } else {
        key(value) < key(seen)
    };
    if better { value } else { seen }
}

/// The pairs of a dword's bits and a lane's data the float tests take, a
/// lane each: ordered both ways, signed zeros, infinities, quiet and
/// signalling NaNs in either place, both NaNs.
pub(super) fn pick_cases() -> Vec<(u32, u32)> {
    let f = f32::to_bits;
    let quiet = 0x7FC0_0001;
    let signalling = 0x7F80_0005;
    let negative_quiet = 0xFFC0_0002;
    let mut cases = vec![
        (f(1.0), f(2.0)),
        (f(2.0), f(1.0)),
        (f(-1.0), f(-2.0)),
        (f(-2.0), f(-1.0)),
        (f(0.0), f(-0.0)),
        (f(-0.0), f(0.0)),
        (f(5.0), f(5.0)),
        (f(f32::INFINITY), f(1.0)),
        (f(1.0), f(f32::NEG_INFINITY)),
        (f(f32::NEG_INFINITY), f(f32::INFINITY)),
        (quiet, f(3.0)),
        (f(3.0), quiet),
        (signalling, f(3.0)),
        (f(3.0), signalling),
        (quiet, signalling),
        (signalling, quiet),
        (quiet, negative_quiet),
        (negative_quiet, f(-7.0)),
        (0x0000_0001, 0x8000_0001),
        (0x8000_0001, 0x0000_0001),
        (f(-0.5), 0x0000_0010),
    ];
    while cases.len() < 32 {
        let lane = u32::try_from(cases.len()).unwrap();
        let value = f32::from(u16::try_from(lane).unwrap());
        cases.push((f(value - 20.0), f(15.0 - value)));
    }
    cases
}

/// A float maximum and a minimum, each lane on its own dword of page 1,
/// return the dword seen and leave the console's pick, for every case.
#[test]
fn float_extremes_pick_as_the_console() {
    let cases = pick_cases();
    let [null, _, second] = copies();
    let mut first = vec![0_u32; 1024];
    for (lane, &(seen, _)) in cases.iter().enumerate() {
        first[(MAXIMA / 4) as usize + lane] = seen;
        first[(MINIMA / 4) as usize + lane] = seen;
    }
    let views =
        [(BASE, &null), (BASE + 1, &first), (BASE + 2, &second)].map(|(slot, dwords)| HeapView {
            slot,
            writable: true,
            held: Held::Buffer(BufferView::Raw, dwords),
        });
    let directory = directory();
    let body = [
        vec![
            vop2("v_lshlrev_b32", LANE_BYTE, int(2), LOADED + 1),
            vop1("v_mov_b32", AT + 1, int(0)),
        ],
        at_page(1, MAXIMA - 0x100),
        global("global_atomic_fmax", STORED, AT, LOADED, true).to_vec(),
        global("global_load_dword", STORED + 1, AT, 0, false).to_vec(),
        at_page(1, MINIMA - 0x100),
        global("global_atomic_fmin", STORED + 2, AT, LOADED, true).to_vec(),
        global("global_load_dword", STORED + 3, AT, 0, false).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let mut user_data = vec![0; 16];
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    let lanes: Vec<[u32; 4]> = (0..LANES)
        .zip(&cases)
        .map(|(lane, &(_, value))| [value, lane, 0, 0])
        .collect();
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    for mut gpu in gpus() {
        let (ran, _) = lanes_ran_reaching(
            &mut gpu,
            &output,
            &user_data,
            (&lanes, 1),
            (&views, reached),
        );
        for (lane, (got, &(seen, value))) in ran.iter().zip(&cases).enumerate() {
            let expected = [
                seen,
                console_pick(seen, value, true),
                seen,
                console_pick(seen, value, false),
            ];
            assert_eq!(
                got.as_slice(),
                expected.as_slice(),
                "lane {lane}: {seen:#x} and {value:#x}"
            );
        }
    }
}

/// Every lane's float maximum and minimum of its own value on one dword
/// each, its address from root constant 0, leave the greatest and the
/// least of them and the dword's start.
#[test]
fn float_extremes_meet_on_one_dword() {
    let [null, _, second] = copies();
    let mut first = vec![0_u32; 1024];
    first[(MAXIMA / 4) as usize] = (-100.0_f32).to_bits();
    first[(MINIMA / 4) as usize] = 100.0_f32.to_bits();
    let views =
        [(BASE, &null), (BASE + 1, &first), (BASE + 2, &second)].map(|(slot, dwords)| HeapView {
            slot,
            writable: true,
            held: Held::Buffer(BufferView::Raw, dwords),
        });
    let directory = directory();
    let words = [
        vec![
            vop1("v_cvt_f32_u32", DATA, vgpr(0)),
            vop2("v_mul_f32", DATA, LITERAL, DATA),
            1.5_f32.to_bits(),
            vop2("v_add_f32", DATA, LITERAL, DATA),
            (-10.0_f32).to_bits(),
            vop1("v_mov_b32", LANE_BYTE, 0),
            vop1("v_mov_b32", AT + 1, int(0)),
        ],
        at_page(1, MAXIMA - 0x100),
        global("global_atomic_fmax", 0, AT, DATA, false).to_vec(),
        at_page(1, MINIMA - 0x100),
        global("global_atomic_fmin", 0, AT, DATA, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let mut user_data = vec![0; 16];
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    let values: Vec<f32> = (0..LANES)
        .map(|lane| f32::from(u16::try_from(lane).unwrap()) * 1.5 - 10.0)
        .collect();
    let greatest = values.iter().copied().fold(-100.0_f32, f32::max);
    let least = values.iter().copied().fold(100.0_f32, f32::min);
    for mut gpu in gpus() {
        let held = group_ran_reaching(&mut gpu, &output, &user_data, (&views, reached));
        let copy = &held[1];
        assert_eq!(copy[(MAXIMA / 4) as usize], greatest.to_bits());
        assert_eq!(copy[(MINIMA / 4) as usize], least.to_bits());
    }
}

/// The title address the tests' table starts at: 64 bytes into page 1.
const TABLE_START: u32 = 0x0001_0040;

/// A scalar load of four dwords from the table, at 32 bytes times root
/// constant 0, its first two only stored, as programs that pick a buffer
/// view or an acceleration structure at run time read its address: each
/// lane stores the title's own dwords at the table's title address the
/// host gives plus that byte, through page 1's copy, for two entries.
#[test]
fn descriptor_dwords_read_from_the_titles_heap() {
    let [null, first, second] = copies();
    let views =
        [(BASE, &null), (BASE + 1, &first), (BASE + 2, &second)].map(|(slot, dwords)| HeapView {
            slot,
            writable: true,
            held: Held::Buffer(BufferView::Raw, dwords),
        });
    let directory = directory();
    let body = [
        vec![
            sop1("s_mov_b32", 12, 6),
            sop1("s_mov_b32", 13, int(0)),
            sop2("s_lshl_b32", 20, 0, int(5)),
        ],
        smem_offset("s_load_dwordx4", 16, 12, 0, 20).to_vec(),
        vec![
            vop1("v_mov_b32", STORED, 16),
            vop1("v_mov_b32", STORED + 1, 17),
            vop1("v_mov_b32", STORED + 2, int(0)),
            vop1("v_mov_b32", STORED + 3, int(0)),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[], false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    for entry in [1, 3] {
        let skip = 32 * entry;
        let mut user_data = vec![0; 16];
        user_data[0] = entry;
        user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
        user_data[host_index(&output, HostWord::TableAddressLow)] = TABLE_START;
        user_data[host_index(&output, HostWord::TableAddressHigh)] = 0;
        let dword = usize::try_from((0x100 + (TABLE_START & 0xFFFF) + skip) / 4).unwrap();
        let expected = [first[dword], first[dword + 1], 0, 0];
        for mut gpu in gpus() {
            let (ran, _) = lanes_ran_reaching(
                &mut gpu,
                &output,
                &user_data,
                (&lanes, 1),
                (&views, reached),
            );
            for (got, lane) in ran.iter().zip(0_usize..) {
                assert_eq!(
                    got.as_slice(),
                    expected.as_slice(),
                    "lane {lane}, byte {skip}"
                );
            }
        }
    }
}

/// A buffer at a table's first entry, a constant buffer or a view read
/// raw as `kind` says, as the host lists it with buffers by address.
/// Given by address, its word names the three dwords after it, the buffer
/// at page 1's byte 0x20 of 48 bytes: a scalar load of four dwords at byte
/// 0x14 and a buffer load of two at the byte each lane computes read the
/// title memory there through the directory, as page 1's copy holds it
/// from its byte 0x100, the dwords at or past the buffer's 48 bytes zeros.
/// Given by its view's slot instead, the same loads read that view, `view`
/// of the same dwords. The program reads the lists and the directory and
/// no table word, and tells the entry read by address.
fn buffers_a_list_gives(kind: ResourceKind, view: BufferView) {
    let [null, first, second] = copies();
    let dwords: Vec<u32> = (0..64).map(|dword| 0xC0B0_0000 | dword).collect();
    let mut views: Vec<HeapView<'_>> = [(BASE, &null), (BASE + 1, &first), (BASE + 2, &second)]
        .map(|(slot, dwords)| HeapView {
            slot,
            writable: true,
            held: Held::Buffer(BufferView::Raw, dwords),
        })
        .to_vec();
    views.push(HeapView {
        slot: 40,
        writable: false,
        held: Held::Buffer(view, &dwords),
    });
    let directory = directory();
    let (loads, index) = (16, 22);
    let [head, tail] = mubuf("buffer_load_dwordx2", STORED + 4, index, loads, int(0), 8);
    let body = [
        vec![sop1("s_mov_b32", 12, 6), sop1("s_mov_b32", 13, int(0))],
        smem("s_load_dwordx4", loads, 12, 0).to_vec(),
        smem("s_buffer_load_dwordx4", loads + 4, loads, 0x14).to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, loads + 4 + dword))
            .collect(),
        vec![
            vop2("v_and_b32", index, int(15), LOADED),
            vop2("v_lshlrev_b32", index, int(2), index),
            head,
            tail,
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(kind, 0, 0)], false);
    let facts = HostFacts {
        table_lists: true,
        lists_by_address: true,
        ..HostFacts::default()
    };
    let output = validated_with(&native, facts, LowerSwitches::default());
    assert!(output.finished.root_srvs.contains(&LISTS_SLOT));
    assert!(
        !output
            .user_data
            .iter()
            .any(|word| word.kind == WordKind::Table)
    );
    assert_eq!(output.listed, [(TABLE_SLOT, 0)]);
    let mut user_data = vec![0; 16];
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    user_data[host_index(&output, HostWord::TableList)] = 32;
    let given = [0, LISTED_BY_ADDRESS | 1, 0x0001_0020, 0, 48];
    let viewed = [0, 40];
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane * 5 + 1, lane, 0, 0]).collect();
    let by_address = |byte: u32| {
        if byte < 48 {
            first[usize::try_from((0x120 + byte) / 4).unwrap()]
        } else {
            0
        }
    };
    let through_view = |byte: u32| dwords[usize::try_from(byte / 4).unwrap()];
    let cases: [(&[u32], Expected<'_>); 2] = [(&given, &by_address), (&viewed, &through_view)];
    for mut gpu in gpus() {
        for &(lists, read) in &cases {
            let reached = Reached {
                directory: &directory,
                faults: FAULTS,
            };
            let ran = lanes_ran_listed_reaching(
                &mut gpu,
                &output,
                &user_data,
                (&lanes, 2),
                (&views, lists, reached),
            );
            for (got, lane) in ran.iter().zip(&lanes) {
                let byte = (lane[0] & 15) * 4 + 8;
                let wanted = [
                    read(0x14),
                    read(0x18),
                    read(0x1C),
                    read(0x20),
                    read(byte),
                    read(byte + 4),
                    0,
                    0,
                ];
                assert_eq!(
                    got.as_slice(),
                    wanted.as_slice(),
                    "{kind:?}, lists {lists:?}, lane {lane:?}"
                );
            }
        }
    }
}

/// A constant buffer a table's list gives is read by address or through
/// its view, as [`buffers_a_list_gives`] says.
#[test]
fn constants_a_list_gives_are_read_by_address_or_through_their_view() {
    buffers_a_list_gives(ResourceKind::Cbv, BufferView::Constant);
}

/// A buffer read raw that a table's list gives is read by address or
/// through its view, as [`buffers_a_list_gives`] says.
#[test]
fn raw_buffers_a_list_gives_are_read_by_address_or_through_their_view() {
    buffers_a_list_gives(ResourceKind::Srv, BufferView::Raw);
}

/// A view a table's list gives that the program reads raw and also through
/// its format is told to the host as read by no address, so the host gives
/// it as a view.
#[test]
fn entries_also_read_through_a_format_are_given_as_views() {
    let (loads, index) = (16, 22);
    let [head, tail] = mubuf("buffer_load_format_x", STORED + 4, index, loads, int(0), 0);
    let body = [
        vec![sop1("s_mov_b32", 12, 6), sop1("s_mov_b32", 13, int(0))],
        smem("s_load_dwordx4", loads, 12, 0).to_vec(),
        smem("s_buffer_load_dwordx4", loads + 4, loads, 0x14).to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, loads + 4 + dword))
            .collect(),
        vec![
            vop2("v_and_b32", index, int(15), LOADED),
            (head & !(1 << 12)) | 1 << 13,
            tail,
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    let facts = HostFacts {
        table_lists: true,
        lists_by_address: true,
        ..HostFacts::default()
    };
    let output = validated_with(&native, facts, LowerSwitches::default());
    assert_eq!(output.listed, [] as [(u8, u32); 0]);
}
