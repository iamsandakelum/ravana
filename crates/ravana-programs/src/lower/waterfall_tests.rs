//! The waterfall tests, on WARP and on the card, lowered tidied and
//! untidied: the console's compiler loops over descriptors that differ by
//! lane, each pass reading the first lane's and running the access for the
//! lanes that hold the same. Run once with every lane's own descriptor,
//! each lane must read the texture of its own table entry, whether the
//! loop loads the entry at the first lane's offset or each lane fetches its
//! descriptor with global loads and the loop narrows `EXEC` by compares.

use ravana_d3d::{TexelFormat, TextureView};

use super::card::{
    HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, table_program,
    validated_with,
};
use super::options::{HostFacts, LowerSwitches};
use crate::encode::{global, int, mimg, smem_offset, sop1, sop2, sopp, vgpr, vop1, vop2, vopc};
use crate::native::ResourceKind;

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
    let one = 1.0_f32.to_le_bytes();
    let two = 2.0_f32.to_le_bytes();
    let views = [texel(TABLE, &one), texel(TABLE + 1, &two)];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let words = lane_program(body, &[STORED], None);
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        for (got, lane) in ran.iter().zip(0_u32..) {
            let value = if lane & 1 == 0 { 1.0_f32 } else { 2.0 };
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
