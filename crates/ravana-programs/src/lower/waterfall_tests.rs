//! The waterfall tests, on WARP and on the card, lowered tidied and
//! untidied: the console's compiler loops over descriptors that differ by
//! lane, each pass reading the first lane's and running the access for the
//! lanes that hold the same. Run once with every lane's own descriptor,
//! each lane must read the texture of its own table entry, whether the
//! loop loads the entry at the first lane's offset, each lane fetches its
//! descriptor with global loads and the loop narrows `EXEC` by compares,
//! a lane mask picks each lane's of two loaded descriptors, or an if sets
//! some lanes' descriptor over the one every lane holds. Structured buffers
//! chosen by nested arms read each lane's element through its own view. A
//! relative move indexed by a first-lane M0 in such a loop picks each
//! lane's own register in console waves of 64, and a loop over a descriptor
//! every lane copied from loads of one address reads it once in every lane.

use ravana_d3d::{BufferView, TexelFormat, TextureView};

use super::card::{
    Around, DESCRIPTOR as VIEWED, HeapView, Held, LANES, LOADED, STORED, UAV_VIEW, descriptor,
    gpus, group_ran_in_heap, lane_program, lanes_ran_in_heap, ran, table_program, validated,
    validated_with, viewing,
};
use super::options::{HostFacts, LowerSwitches};
use crate::encode::{
    global, int, mimg, mubuf, smem, smem_offset, sop1, sop2, sopp, vgpr, vop1, vop2, vop3, vopc,
};
use crate::isa::fields::M0;
use crate::native::{Dispatch, ResourceKind, StageIo};

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The user data a program is given: the table's start in the heap, in
/// bytes of console descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The scalar code of `exec_lo`.
const EXEC_LO: u32 = 126;

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The SGPR a pass's first-lane offset is read into.
const PICKED: u32 = 20;

/// The SGPR the lanes left for later passes are kept in.
const REMAINING: u32 = 30;

/// The SGPR `EXEC` is saved in before the loop.
const SAVED: u32 = 50;

/// The first SGPR a pass's descriptor is loaded into.
const DESCRIPTOR: u32 = 60;

/// The VGPR each lane's table offset is made in.
const OFFSET: u32 = 18;

/// The first of the VGPRs holding a lane's texel coordinates, 0 and 0.
const AT: u32 = 21;

/// The dimension of a 2D texture.
const FLAT: u32 = 1;

/// A one-texel texture of one float, `value`, at heap slot `slot`.
fn texel(slot: u32, value: &[u8]) -> HeapView<'_> {
    HeapView {
        slot,
        writable: false,
        held: Held::Texture(TexelFormat::R32Float, [1, 1, 1], TextureView::Single, value),
    }
}

/// `body` closed into a loop that runs again while some lane is left.
fn looped(body: &[u32]) -> Vec<u32> {
    let mut words = body.to_vec();
    let back = -i16::try_from(words.len() + 1).unwrap();
    words.push(sopp("s_cbranch_execnz", back));
    words
}

/// The image load of one channel at the lanes' texel coordinates through
/// the descriptor in the SGPRs from `descriptor`.
fn texel_load(descriptor: u32) -> Vec<u32> {
    let [head, tail] = mimg("image_load", STORED, AT, descriptor, 0);
    vec![
        (head & !(0x7 << 3) & !(0xF << 8)) | (FLAT << 3) | (1 << 8),
        tail,
    ]
}

/// Checks that every lane of a lane program running `body`, through the
/// table of two image entries, each a one-texel texture, reads 1.0 where
/// its lane is even and 2.0 where odd, in VGPR 6.
fn check(body: &[u32]) {
    check_with(body, |lane| lane & 1 == 0, 24);
}

/// Checks that every lane of a lane program of `vgprs` VGPRs running
/// `body`, through the table of two image entries, each a one-texel
/// texture, reads 1.0 where `first` says its lane takes the first entry
/// and 2.0 elsewhere, in VGPR 6.
fn check_with(body: &[u32], first: impl Fn(u32) -> bool, vgprs: u16) {
    let one = 1.0_f32.to_le_bytes();
    let two = 2.0_f32.to_le_bytes();
    let views = [texel(TABLE, &one), texel(TABLE + 1, &two)];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let words = lane_program(body, &[STORED], None);
    let mut native = table_program(&words, &entries, false);
    native.vgprs = vgprs;
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        for (got, lane) in ran.iter().zip(0_u32..) {
            let value = if first(lane) { 1.0_f32 } else { 2.0 };
            assert_eq!(
                got.as_slice(),
                [value.to_bits(), 0, 0, 0].as_slice(),
                "lane {lane}"
            );
        }
    }
}

/// The first VGPR a lane's fetched descriptor is put in.
const FETCHED: u32 = 8;

/// Each lane fetching its entry's eight-dword descriptor with two global
/// loads at its parity's entry of the table, then a waterfall of
/// `v_cmpx_eq_u64` narrowings over the eight first-lane reads, keeping the
/// other lanes by `s_andn2_wrexec_b32` when `folded`, else by `s_andn2_b32`
/// into `EXEC`: every lane must read its own entry's texture.
#[test]
fn waterfall_over_fetched_descriptors() {
    for folded in [false, true] {
        let mut pass: Vec<u32> = (0..8)
            .map(|dword| vop1("v_readfirstlane_b32", PICKED + dword, vgpr(FETCHED + dword)))
            .collect();
        pass.push(sop1("s_mov_b32", REMAINING, EXEC_LO));
        pass.extend(
            (0..4).map(|pair| vopc("v_cmpx_eq_u64", PICKED + 2 * pair, FETCHED + 2 * pair)),
        );
        pass.extend(texel_load(PICKED));
        pass.push(if folded {
            sop1("s_andn2_wrexec_b32", REMAINING, REMAINING)
        } else {
            sop2("s_andn2_b32", EXEC_LO, REMAINING, EXEC_LO)
        });
        let body = [
            vec![
                sop1("s_mov_b32", ADDRESS, 6),
                sop1("s_mov_b32", ADDRESS + 1, int(0)),
                vop2("v_and_b32", OFFSET, int(1), LOADED),
                vop2("v_lshlrev_b32", OFFSET, int(5), OFFSET),
            ],
            global("global_load_dwordx4", FETCHED, OFFSET, ADDRESS, 0).to_vec(),
            global("global_load_dwordx4", FETCHED + 4, OFFSET, ADDRESS, 16).to_vec(),
            vec![
                vop1("v_mov_b32", AT, int(0)),
                vop1("v_mov_b32", AT + 1, int(0)),
                sop1("s_mov_b32", SAVED, EXEC_LO),
            ],
            looped(&pass),
            vec![sop1("s_mov_b32", EXEC_LO, SAVED)],
            (STORED + 1..STORED + 4)
                .map(|register| vop1("v_mov_b32", register, int(0)))
                .collect(),
        ]
        .concat();
        check(&body);
    }
}

/// The SGPR code of VCC's low dword.
const VCC_LO: u32 = 106;

/// The first VGPR a lane's picked descriptor is made in.
const PICKS: u32 = 10;

/// The first VGPR the first entry's descriptor is copied into.
const COPIES: u32 = 30;

/// Each lane picking, by its bit of a compare's mask, the first entry's
/// descriptor below lane 16 and the second's from there, then a waterfall
/// of 64-bit compares of the first lane's eight dwords combined by AND in an SGPR,
/// `EXEC` saved and narrowed to them and the others kept by an XOR: every
/// lane must read its picked entry's texture.
#[test]
fn waterfall_over_picked_descriptors() {
    let mut entry = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    entry.extend(smem("s_load_dwordx8", DESCRIPTOR, ADDRESS, 0));
    entry.extend(smem("s_load_dwordx8", DESCRIPTOR + 8, ADDRESS, 32));
    entry.push(vopc("v_cmp_gt_u32", int(16), LOADED));
    entry.extend((0..8).map(|dword| vop1("v_mov_b32", COPIES + dword, DESCRIPTOR + dword)));
    entry.extend((0..8).map(|dword| {
        vop2(
            "v_cndmask_b32",
            PICKS + dword,
            DESCRIPTOR + 8 + dword,
            COPIES + dword,
        )
    }));
    entry.extend([
        vop1("v_mov_b32", AT, int(0)),
        vop1("v_mov_b32", AT + 1, int(0)),
        sop1("s_mov_b32", SAVED, EXEC_LO),
    ]);
    check_with(&combined_waterfall(entry), |lane| lane < 16, 48);
}

/// `entry`, then the waterfall over the descriptor each lane holds in
/// VGPRs 10 to 17: a pass of 64-bit compares of the first lane's eight
/// dwords combined by AND in an SGPR, `EXEC` saved and narrowed to them, the
/// texel loaded and the others kept by an XOR; `EXEC` restored after.
fn combined_waterfall(entry: Vec<u32>) -> Vec<u32> {
    let mut pass: Vec<u32> = (0..8)
        .map(|dword| vop1("v_readfirstlane_b32", PICKED + dword, vgpr(PICKS + dword)))
        .collect();
    pass.push(vopc("v_cmp_eq_u64", PICKED, PICKS));
    pass.extend(vop3("v_cmp_eq_u64", REMAINING, PICKED + 2, vgpr(PICKS + 2)));
    pass.push(sop2("s_and_b32", REMAINING, VCC_LO, REMAINING));
    for pair in [4, 6] {
        pass.extend(vop3(
            "v_cmp_eq_u64",
            REMAINING + 2,
            PICKED + pair,
            vgpr(PICKS + pair),
        ));
        pass.push(sop2("s_and_b32", REMAINING, REMAINING, REMAINING + 2));
    }
    pass.push(sop1("s_and_saveexec_b32", REMAINING + 2, REMAINING));
    pass.extend(texel_load(PICKED));
    pass.push(sop2("s_xor_b32", EXEC_LO, EXEC_LO, REMAINING + 2));
    [
        entry,
        looped(&pass),
        vec![sop1("s_mov_b32", EXEC_LO, SAVED)],
        (STORED + 1..STORED + 4)
            .map(|register| vop1("v_mov_b32", register, int(0)))
            .collect(),
    ]
    .concat()
}

/// The SGPR `EXEC` is saved in around the if.
const AROUND: u32 = 34;

/// Every lane copying the second entry's descriptor into VGPRs, then an if
/// over the lanes below 16, branched around when it holds none, copying the
/// first entry's over it: the descriptors join per lane, and the waterfall
/// over them leaves every lane reading its own entry's texture.
#[test]
fn waterfall_over_descriptors_joined_per_lane() {
    let mut entry = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    entry.extend(smem("s_load_dwordx8", DESCRIPTOR, ADDRESS, 0));
    entry.extend(smem("s_load_dwordx8", DESCRIPTOR + 8, ADDRESS, 32));
    entry.extend((0..8).map(|dword| vop1("v_mov_b32", PICKS + dword, DESCRIPTOR + 8 + dword)));
    entry.extend([
        vopc("v_cmp_gt_u32", int(16), LOADED),
        sop1("s_and_saveexec_b32", AROUND, VCC_LO),
        sopp("s_cbranch_execz", 8),
    ]);
    entry.extend((0..8).map(|dword| vop1("v_mov_b32", PICKS + dword, DESCRIPTOR + dword)));
    entry.extend([
        sop2("s_or_b32", EXEC_LO, EXEC_LO, AROUND),
        vop1("v_mov_b32", AT, int(0)),
        vop1("v_mov_b32", AT + 1, int(0)),
        sop1("s_mov_b32", SAVED, EXEC_LO),
    ]);
    check_with(&combined_waterfall(entry), |lane| lane < 16, 48);
}

/// The console compiler's waterfall over the table entry each lane's
/// offset names, entry 0 for an even lane and 1 for an odd one: a pass
/// reads the first lane's offset, narrows `EXEC` to the lanes holding it,
/// loads that entry's descriptor and reads the texel through it, and keeps
/// the other lanes for the next pass. Every lane must read its own entry's
/// texture, 1.0 or 2.0.
#[test]
fn waterfall_over_first_lane_offsets() {
    let pass = [
        vec![
            vop1("v_readfirstlane_b32", PICKED, vgpr(OFFSET)),
            sop1("s_mov_b32", REMAINING, EXEC_LO),
            vopc("v_cmpx_eq_u32", PICKED, OFFSET),
        ],
        smem_offset("s_load_dwordx8", DESCRIPTOR, ADDRESS, 0, PICKED).to_vec(),
        texel_load(DESCRIPTOR),
        vec![sop1("s_andn2_wrexec_b32", REMAINING, REMAINING)],
    ]
    .concat();
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
            vop2("v_and_b32", OFFSET, int(1), LOADED),
            vop2("v_lshlrev_b32", OFFSET, int(5), OFFSET),
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
            sop1("s_mov_b32", SAVED, EXEC_LO),
        ],
        looped(&pass),
        vec![sop1("s_mov_b32", EXEC_LO, SAVED)],
        (STORED + 1..STORED + 4)
            .map(|register| vop1("v_mov_b32", register, int(0)))
            .collect(),
    ]
    .concat();
    check(&body);
}

/// The threads of a group of console waves of 64: two waves.
const THREADS: u32 = 128;

/// The VGPR each lane's pick among four registers is made in.
const CHOICE: u32 = 10;

/// The first of the four VGPRs a lane picks from.
const CHOICES: u32 = 20;

/// The VGPR the picked register is moved into.
const MOVED: u32 = 30;

/// A compute program in console waves of 64 moving `v[20 + (thread & 3)]`
/// with `v_movrels_b32` through the console compiler's loop: a pass reads
/// the first lane's pick into M0, narrows `EXEC` to the lanes holding it by
/// a compare and `s_and_saveexec_b64`, moves the register M0 names and
/// leaves the other lanes for the next pass by an XOR. Every thread must
/// store its own pick, `thread << 2 | thread & 3`.
#[test]
fn waterfall_over_relative_moves() {
    let pass = [
        vop1("v_readfirstlane_b32", PICKED, vgpr(CHOICE)),
        vopc("v_cmp_eq_u32", PICKED, CHOICE),
        sop1("s_and_saveexec_b64", AROUND, VCC_LO),
        sop1("s_mov_b32", u32::from(M0), PICKED),
        vop1("v_movrels_b32", MOVED, vgpr(CHOICES)),
        sop2("s_xor_b64", EXEC_LO, EXEC_LO, AROUND),
    ];
    let words = [
        descriptor(Around::Plain),
        vec![vop2("v_and_b32", CHOICE, int(3), 0)],
        (0..4)
            .flat_map(|pick| {
                [
                    vop2("v_lshlrev_b32", CHOICES + pick, int(2), 0),
                    vop2("v_or_b32", CHOICES + pick, int(pick), CHOICES + pick),
                ]
            })
            .collect(),
        vec![sop1("s_mov_b64", SAVED, EXEC_LO)],
        looped(&pass),
        vec![
            sop1("s_mov_b64", EXEC_LO, SAVED),
            vop2("v_lshlrev_b32", STORED, int(2), 0),
        ],
        mubuf("buffer_store_dword", MOVED, STORED, VIEWED, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut native = viewing(&words, UAV_VIEW, THREADS);
    native.wave64 = true;
    native.vgprs = 32;
    let output = validated(&native);
    let start = vec![0; THREADS as usize];
    for mut gpu in gpus() {
        let dwords = ran(&mut gpu, &output, &[0; 8], &start);
        for (thread, got) in (0..THREADS).zip(dwords) {
            assert_eq!(got, thread << 2 | thread & 3, "thread {thread}");
        }
    }
}

/// The SGPR `EXEC` is saved in around the outer arm.
const OUTER: u32 = 36;

/// The dwords of each structured buffer the nested arms choose between.
const ELEMENTS: u32 = 32;

/// Spec 12 case 8.14.22: structured buffers of dwords, stride 4, holding
/// 100 + i and 200 + i, chosen by nested arms: lanes below 24 enter the
/// outer arm, where every lane takes the second buffer's descriptor and
/// those below 16 the first's over it, and the waterfall over the joined
/// descriptors loads each lane's element at its lane; the others store 0.
/// Lanes 0 to 15 read 100 + lane, 16 to 23 read 200 + lane, 24 to 31 0.
#[test]
fn waterfall_over_structured_buffers_chosen_by_nested_arms() {
    let first: Vec<u32> = (0..ELEMENTS).map(|element| 100 + element).collect();
    let second: Vec<u32> = (0..ELEMENTS).map(|element| 200 + element).collect();
    let views = [(TABLE, &first), (TABLE + 1, &second)].map(|(slot, dwords)| HeapView {
        slot,
        writable: false,
        held: Held::Buffer(BufferView::Structured(4), dwords),
    });
    let entries = [(ResourceKind::Srv, 0, 4), (ResourceKind::Srv, 8, 4)];
    let mut pass: Vec<u32> = (0..4)
        .map(|dword| vop1("v_readfirstlane_b32", PICKED + dword, vgpr(PICKS + dword)))
        .collect();
    pass.push(vopc("v_cmp_eq_u64", PICKED, PICKS));
    pass.extend(vop3("v_cmp_eq_u64", REMAINING, PICKED + 2, vgpr(PICKS + 2)));
    pass.push(sop2("s_and_b32", REMAINING, VCC_LO, REMAINING));
    pass.push(sop1("s_and_saveexec_b32", REMAINING + 2, REMAINING));
    let [head, tail] = mubuf("buffer_load_dword", STORED, LOADED, PICKED, int(0), 0);
    pass.extend([(head & !(1 << 12)) | (1 << 13), tail]);
    pass.push(sop2("s_xor_b32", EXEC_LO, EXEC_LO, REMAINING + 2));
    let mut inner: Vec<u32> = (0..4)
        .map(|dword| vop1("v_mov_b32", PICKS + dword, DESCRIPTOR + 4 + dword))
        .collect();
    inner.extend([
        vopc("v_cmp_gt_u32", int(16), LOADED),
        sop1("s_and_saveexec_b32", AROUND, VCC_LO),
        sopp("s_cbranch_execz", 4),
    ]);
    inner.extend((0..4).map(|dword| vop1("v_mov_b32", PICKS + dword, DESCRIPTOR + dword)));
    inner.extend([
        sop2("s_or_b32", EXEC_LO, EXEC_LO, AROUND),
        sop1("s_mov_b32", SAVED, EXEC_LO),
    ]);
    inner.extend(looped(&pass));
    inner.push(sop1("s_mov_b32", EXEC_LO, SAVED));
    let mut body = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    body.extend(smem("s_load_dwordx4", DESCRIPTOR, ADDRESS, 0));
    body.extend(smem("s_load_dwordx4", DESCRIPTOR + 4, ADDRESS, 32));
    body.extend([
        vop1("v_mov_b32", STORED, int(0)),
        vopc("v_cmp_gt_u32", int(24), LOADED),
        sop1("s_and_saveexec_b32", OUTER, VCC_LO),
        sopp("s_cbranch_execz", i16::try_from(inner.len()).unwrap()),
    ]);
    body.extend(inner);
    body.push(sop2("s_or_b32", EXEC_LO, EXEC_LO, OUTER));
    let words = lane_program(&body, &[STORED], None);
    let mut native = table_program(&words, &entries, false);
    native.vgprs = 48;
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        for (got, lane) in ran.iter().zip(0_u32..) {
            let value = match lane {
                0..16 => 100 + lane,
                16..24 => 200 + lane,
                _ => 0,
            };
            assert_eq!(got.as_slice(), [value, 0, 0, 0].as_slice(), "lane {lane}");
        }
    }
}

/// The SGPRs a second load of the table's first entry fills.
const AGAIN: u32 = 70;

/// The first VGPR the second load's dwords are copied into.
const COPIED: u32 = 40;

/// The SGPRs a pass's compares are combined in.
const COMBINED: u32 = 30;

/// A compute program of two console waves of 64 loading the table's
/// first entry twice from one address, each lane picking by a lane mask the
/// first load's dwords or its copy of the second's, then the console
/// compiler's loop over the picked descriptor: eight first-lane reads,
/// 64-bit compares combined by AND, `s_and_saveexec_b64`, the texel loaded
/// and the others left by an XOR. Every lane holds the same descriptor, so
/// every thread must read the first entry's texture, 1.0.
#[test]
fn waterfall_over_descriptors_every_lane_copied() {
    let mut pass: Vec<u32> = (0..8)
        .map(|dword| vop1("v_readfirstlane_b32", PICKED + dword, vgpr(PICKS + dword)))
        .collect();
    pass.push(vopc("v_cmp_eq_u64", PICKED, PICKS));
    for pair in [2, 4, 6] {
        pass.extend(vop3(
            "v_cmp_eq_u64",
            COMBINED + 2,
            PICKED + pair,
            vgpr(PICKS + pair),
        ));
        let earlier = if pair == 2 { VCC_LO } else { COMBINED };
        pass.push(sop2("s_and_b64", COMBINED, earlier, COMBINED + 2));
    }
    pass.push(sop1("s_and_saveexec_b64", AROUND, COMBINED));
    pass.extend(texel_load(PICKED));
    pass.push(sop2("s_xor_b64", EXEC_LO, EXEC_LO, AROUND));
    let mut words = descriptor(Around::Plain);
    words.extend([
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ]);
    words.extend(smem("s_load_dwordx8", DESCRIPTOR, ADDRESS, 0));
    words.extend(smem("s_load_dwordx8", AGAIN, ADDRESS, 0));
    words.push(vopc("v_cmp_gt_u32", int(16), 0));
    for dword in 0..8 {
        words.push(vop1("v_mov_b32", COPIED + dword, AGAIN + dword));
        words.push(vop2(
            "v_cndmask_b32",
            PICKS + dword,
            DESCRIPTOR + dword,
            COPIED + dword,
        ));
    }
    words.extend([
        vop1("v_mov_b32", AT, int(0)),
        vop1("v_mov_b32", AT + 1, int(0)),
        sop1("s_mov_b64", SAVED, EXEC_LO),
    ]);
    words.extend(looped(&pass));
    words.extend([
        sop1("s_mov_b64", EXEC_LO, SAVED),
        vop2("v_lshlrev_b32", OFFSET, int(2), 0),
    ]);
    words.extend(mubuf(
        "buffer_store_dword",
        STORED,
        OFFSET,
        VIEWED,
        int(0),
        0,
    ));
    words.push(sopp("s_endpgm", 0));
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let mut native = table_program(&words, &entries, false);
    native.wave64 = true;
    native.vgprs = 48;
    native.io = StageIo::Compute(Dispatch {
        rsrc2: 7 << 1,
        threads: [THREADS, 1, 1],
    });
    let output = validated(&native);
    let one = 1.0_f32.to_le_bytes();
    let two = 2.0_f32.to_le_bytes();
    let views = [texel(TABLE, &one), texel(TABLE + 1, &two)];
    let start = vec![0; THREADS as usize];
    for mut gpu in gpus() {
        let dwords = group_ran_in_heap(&mut gpu, &output, &USER_DATA, &start, &views);
        for (thread, got) in (0..THREADS).zip(dwords) {
            assert_eq!(got, 1.0_f32.to_bits(), "thread {thread}");
        }
    }
}
