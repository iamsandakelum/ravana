//! The waterfall tests, on WARP and on the card, lowered tidied and
//! untidied: the console's compiler loops over descriptors that differ by
//! lane, each pass reading the first lane's and running the access for the
//! lanes that hold the same. Run once with every lane's own descriptor,
//! each lane must read the texture of its own table entry.

use ravana_d3d::{TexelFormat, TextureView};

use super::card::{
    HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, table_program,
    validated_with,
};
use super::options::{HostFacts, LowerSwitches};
use crate::encode::{int, mimg, smem_offset, sop1, sopp, vgpr, vop1, vop2, vopc};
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

/// The console compiler's waterfall over the table entry each lane's
/// offset names, entry 0 for an even lane and 1 for an odd one: a pass
/// reads the first lane's offset, narrows `EXEC` to the lanes holding it,
/// loads that entry's descriptor and reads the texel through it, and keeps
/// the other lanes for the next pass. Every lane must read its own entry's
/// texture, 1.0 or 2.0.
#[test]
fn waterfall_over_first_lane_offsets() {
    let one = 1.0_f32.to_le_bytes();
    let two = 2.0_f32.to_le_bytes();
    let views = [texel(TABLE, &one), texel(TABLE + 1, &two)];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let [head, tail] = mimg("image_load", STORED, AT, DESCRIPTOR, 0);
    let load = [
        (head & !(0x7 << 3) & !(0xF << 8)) | (FLAT << 3) | (1 << 8),
        tail,
    ];
    let pass = [
        vec![
            vop1("v_readfirstlane_b32", PICKED, vgpr(OFFSET)),
            sop1("s_mov_b32", REMAINING, EXEC_LO),
            vopc("v_cmpx_eq_u32", PICKED, OFFSET),
        ],
        smem_offset("s_load_dwordx8", DESCRIPTOR, ADDRESS, 0, PICKED).to_vec(),
        load.to_vec(),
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
        vec![
            sop1("s_mov_b32", EXEC_LO, SAVED),
            vop1("v_mov_b32", STORED + 1, int(0)),
            vop1("v_mov_b32", STORED + 2, int(0)),
            vop1("v_mov_b32", STORED + 3, int(0)),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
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
