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
//! past the structure builder's bounds reaches address 0.

use ravana_d3d::BufferView;

use super::card::{
    DESCRIPTOR, HeapView, Held, LANES, LOADED, Reached, STORED, UAV_VIEW, gpus, group_ran_reaching,
    lane_program, lanes_ran_reaching, parameter, table_program, validated_with, viewing,
};
use super::options::{HostFacts, LowerSwitches};
use crate::emit::binding::{HostWord, WordKind};
use crate::encode::{LITERAL, code, int, mubuf, smem, sop1, sop2, sopp, vop1, vop2};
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
