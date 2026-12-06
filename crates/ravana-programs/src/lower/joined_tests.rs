//! The tests of descriptors chosen by control flow, on WARP and on the
//! card, lowered tidied and untidied, the host's heap holding two raw
//! buffers at the slots a descriptor table names. Every lane must store
//! what it reads through the entry a uniform branch loaded, on each side
//! of the branch, and the sum of what it reads in two rounds of a loop
//! that loads the second entry for its next round. A check on made-up
//! views is told both entries a branch may choose.

use ravana_d3d::BufferView;

use super::card::{
    HeapView, Held, LANES, LOADED, STORED, TABLE_SLOT, gpus, lane_program, lanes_ran_in_heap,
    lowered, table_program, validated_with,
};
use super::options::{HostFacts, LowerSwitches};
use super::reads::collected;
use crate::encode::{int, mubuf, smem, sop1, sop2, sopc, sopp, vgpr, vop1, vop2};
use crate::native::ResourceKind;

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The SGPRs the chosen descriptor is loaded into.
const CHOSEN: u32 = 16;

/// The SGPR counting a loop's rounds.
const ROUNDS: u32 = 30;

/// The VGPR a lane's byte is made in.
const BYTE: u32 = 14;

/// The user data a program is given: the choice at user dword 0, the
/// table's start in the heap, in bytes of console descriptors, at user
/// dword 6.
fn user_data(choice: u32) -> [u32; 8] {
    [choice, 0, 0, 0, 0, 0, TABLE * 32, 0]
}

/// The dwords of the two buffers.
fn buffers() -> [Vec<u32>; 2] {
    [0xA000_0000_u32, 0xB000_0000].map(|base| (0..LANES).map(|dword| base | dword).collect())
}

/// The words building the table's address and a lane's byte, its lane
/// times 4.
fn prologue() -> Vec<u32> {
    vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
        vop2("v_lshlrev_b32", BYTE, int(2), LOADED + 1),
    ]
}

/// The words loading the descriptor of entry `entry` into s16 to s19.
fn chosen(entry: u32) -> [u32; 2] {
    smem("s_load_dwordx4", CHOSEN, ADDRESS, 32 * entry)
}

/// The words loading the dword at the lane's byte through the chosen
/// descriptor into VGPR `data`.
fn read(data: u32) -> [u32; 2] {
    mubuf("buffer_load_dword", data, BYTE, CHOSEN, int(0), 0)
}

/// Checks that every lane of `body` stores what `expected` gives of the
/// buffers and its lane, under the user data of each choice.
fn check(body: &[u32], expected: impl Fn(&[Vec<u32>; 2], u32, usize) -> [u32; 4]) {
    let buffers = buffers();
    let views = [0, 1].map(|entry| HeapView {
        slot: TABLE + entry,
        writable: false,
        held: Held::Buffer(BufferView::Raw, &buffers[entry as usize]),
    });
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let words = lane_program(body, &[STORED], None);
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for mut gpu in gpus() {
        for choice in [0, 1] {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &user_data(choice), (&lanes, 1), &views);
            for (got, lane) in ran.iter().zip(0..) {
                let want = expected(&buffers, choice, lane);
                assert_eq!(
                    got.as_slice(),
                    want.as_slice(),
                    "choice {choice}, lane {lane}"
                );
            }
        }
    }
}

/// The words of a uniform branch loading entry 0 where the choice is 0,
/// else entry 1, and each lane reading through what it loaded.
fn branch_body() -> Vec<u32> {
    [
        prologue(),
        vec![sopc("s_cmp_eq_u32", 0, int(0)), sopp("s_cbranch_scc0", 3)],
        chosen(0).to_vec(),
        vec![sopp("s_branch", 2)],
        chosen(1).to_vec(),
        read(STORED).to_vec(),
    ]
    .concat()
}

/// A uniform branch loads entry 0 where the choice is 0, else entry 1,
/// and each lane reads through what it loaded.
#[test]
fn reads_through_a_descriptor_a_branch_chose() {
    let body = branch_body();
    check(&body, |buffers, choice, lane| {
        let read = buffers[usize::try_from(choice).unwrap()][lane];
        [read, 0, 0, 0]
    });
}

/// A loop of two rounds reads through entry 0, loaded before it, then
/// through entry 1, which its first round loads for the next; each lane
/// adds what it read.
#[test]
fn reads_through_a_descriptor_a_loop_reloads() {
    let body = [
        prologue(),
        chosen(0).to_vec(),
        vec![
            sop1("s_mov_b32", ROUNDS, int(0)),
            vop1("v_mov_b32", STORED, int(0)),
        ],
        read(STORED + 1).to_vec(),
        vec![vop2("v_add_nc_u32", STORED, vgpr(STORED), STORED + 1)],
        chosen(1).to_vec(),
        vec![
            sop2("s_add_u32", ROUNDS, ROUNDS, int(1)),
            sopc("s_cmp_lt_u32", ROUNDS, int(2)),
            sopp("s_cbranch_scc1", -8),
            vop1("v_mov_b32", STORED + 1, int(0)),
        ],
    ]
    .concat();
    check(&body, |buffers, _, lane| {
        [buffers[0][lane].wrapping_add(buffers[1][lane]), 0, 0, 0]
    });
}

/// A check on made-up views is told both entries a branch may choose, each
/// by the table's root parameter and its byte, read the same way, and
/// nothing it cannot give.
#[test]
fn notes_both_entries_a_branch_may_choose() {
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let words = lane_program(&branch_body(), &[STORED], None);
    let native = table_program(&words, &entries, false);
    let (made, reads) = collected(|| lowered(&native, false));
    assert!(made.is_ok());
    assert_eq!(reads.unseen, None);
    let places: Vec<(Option<u32>, u32)> = reads
        .tables
        .iter()
        .map(|read| (read.table, read.byte))
        .collect();
    let table = Some(u32::from(TABLE_SLOT));
    assert_eq!(places, [(table, 0), (table, 32)]);
    let needs: Vec<_> = reads.tables.iter().map(|read| read.need).collect();
    assert_eq!(needs[0], needs[1]);
}
