//! The events a program reports where the host takes them, on the card
//! and on WARP: a loop the limit cuts off counts every lane it cut off at
//! the program's place in the events' raw view and leaves the program's
//! key beside it, the rest of the view untouched, the lanes' stores after
//! the loop never made; told nothing of events, the same program leaves
//! the view as it was. On the card, a console wave whose second half the
//! group does not hold gives up each meeting of its halves, and its host
//! wave counts each.

use ravana_d3d::BufferView;

use super::card::{
    HeapView, Held, LANES, STORED, gpus, gpus_of_wave, lane_program, lanes_ran_keeping,
    table_program, validated_as, validated_in,
};
use super::halves_tests::{RESULTS, VALUE, shared, words};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use crate::emit::binding::{CUT_OFF, EVENT_BYTES, EVENT_KEY, EVENTS, GIVEN_UP, events_slot};
use crate::emit::switches::LoopLimit;
use crate::encode::{LITERAL, int, sopc, sopp, vop1, vop2};
use crate::native;

/// The host's null slot in these tests.
const NULL: u32 = 47;

/// The rounds the tests let a loop make.
const LIMIT: u32 = 16;

/// The program's key in these tests.
const KEY: u64 = 0x0123_4567_89AB_CDEF;

/// The SGPR a loop's never-met test reads: root constant 0, which the
/// tests give as 0.
const NEVER: u32 = 0;

/// The host told of events or not, as `events` says.
fn facts(events: bool) -> HostFacts {
    HostFacts {
        null_slot: NULL,
        events,
        ..HostFacts::default()
    }
}

/// The switches of these tests: loops cut off at [`LIMIT`] rounds.
fn switches() -> LowerSwitches {
    LowerSwitches {
        loop_limit: LoopLimit::parse(Some(&LIMIT.to_string())),
        ..LowerSwitches::default()
    }
}

/// The dwords of a program's place among the events, key `key`.
fn place_of(key: u64) -> usize {
    usize::try_from(key % u64::from(EVENTS) * u64::from(EVENT_BYTES / 4)).unwrap()
}

/// A lane program counting rounds into [`STORED`] in a loop that leaves
/// only when SGPR [`NEVER`], given as 0, is 1, its way back an
/// unconditional branch: a loop the limit cuts off.
fn endless() -> native::Program {
    let body = [
        vop1("v_mov_b32", STORED, int(0)),
        vop2("v_add_nc_u32", STORED, int(1), STORED),
        sopc("s_cmp_eq_u32", NEVER, int(1)),
        sopp("s_cbranch_scc1", 1),
        sopp("s_branch", -4),
    ];
    table_program(&lane_program(&body, &[STORED], None), &[], true)
}

/// The events' raw view on the heap of these tests, holding `view`.
fn events_view(view: &[u32]) -> Vec<HeapView<'_>> {
    vec![HeapView {
        slot: events_slot(NULL),
        writable: true,
        held: Held::Buffer(BufferView::Raw, view),
    }]
}

/// Told of events, a loop the limit cuts off counts every lane at the
/// program's place with its key beside them, the rest of the view
/// untouched, and no lane stores what follows the loop; told nothing, the
/// view stays as it was.
#[test]
fn lanes_cut_off_at_the_limit_are_counted() {
    let view = vec![0; usize::try_from(EVENTS * EVENT_BYTES / 4).unwrap()];
    let place = place_of(KEY);
    let key = [KEY & u64::from(u32::MAX), KEY >> 32].map(|half| u32::try_from(half).unwrap());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    let strides = vec![0; 64];
    let native = endless();
    for events in [true, false] {
        let output = validated_as(&native, (facts(events), switches()), KEY);
        for mut gpu in gpus() {
            let views = events_view(&view);
            let (ran, held) =
                lanes_ran_keeping(&mut gpu, &output, &[0, 0], &lanes, (&views, &strides));
            assert!(
                ran.iter().all(|stored| stored == &[0; 4]),
                "events {events}"
            );
            let reported = held.last().unwrap();
            let cut_off = usize::try_from(CUT_OFF / 4).unwrap();
            let key_at = usize::try_from(EVENT_KEY / 4).unwrap();
            let wanted = if events {
                let mut wanted = [0; 4];
                wanted[cut_off] = LANES;
                wanted[key_at] = key[0];
                wanted[key_at + 1] = key[1];
                wanted
            } else {
                [0; 4]
            };
            assert_eq!(&reported[place..place + 4], &wanted, "events {events}");
            let untouched = reported[..place]
                .iter()
                .chain(&reported[place + 4..])
                .all(|&dword| dword == 0);
            assert!(untouched, "events {events}");
        }
    }
}

/// A group of 96 threads in console waves of 64 lanes, its halves meeting
/// on their own: each thread writes its value at its dword and reads the
/// dword 32 lanes away, a meeting before each access. The second console
/// wave has one half alone, which waits for the other at each meeting
/// until it gives up.
fn lone_half() -> native::Program {
    let body = [
        vec![vop2("v_lshlrev_b32", 9, int(2), 0)],
        shared("ds_write_b32", 0, 9, VALUE).to_vec(),
        vec![
            vop2("v_xor_b32", 12, LITERAL, 0),
            32,
            vop2("v_lshlrev_b32", 12, int(2), 12),
        ],
        shared("ds_read_b32", RESULTS, 12, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let mut native = table_program(&words(&body), &[], true);
    native.wave64 = true;
    native.lds_bytes = 4 * 128;
    if let native::StageIo::Compute(dispatch) = &mut native.io {
        dispatch.threads = [96, 1, 1];
    }
    native
}

/// On the card, told of events, the host wave of a console wave whose
/// other half the group does not hold gives up its meetings and counts
/// them at the program's place, key 0 beside them; the console wave whose
/// halves both run gives none up.
#[test]
fn meetings_given_up_are_counted() {
    let host = HostFacts {
        widest_wave: 32,
        ..facts(true)
    };
    let modes = LowerModes {
        pairs: true,
        ..LowerModes::default()
    };
    let output = validated_in(&lone_half(), (host, LowerSwitches::default()), modes);
    let view = vec![0; usize::try_from(EVENTS * EVENT_BYTES / 4).unwrap()];
    let place = place_of(0);
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    let strides = vec![0; 64];
    for mut gpu in gpus_of_wave(32) {
        let views = events_view(&view);
        let (_, held) = lanes_ran_keeping(&mut gpu, &output, &[0, 0], &lanes, (&views, &strides));
        let reported = held.last().unwrap();
        let given_up = reported[place + usize::try_from(GIVEN_UP / 4).unwrap()];
        assert!(given_up >= 1, "{given_up}");
        assert_eq!(reported[place + usize::try_from(CUT_OFF / 4).unwrap()], 0);
    }
}
