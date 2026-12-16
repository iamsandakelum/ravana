//! The events a program reports where the host takes them, on the card
//! and on WARP: a loop the limit cuts off counts every lane it cut off at
//! the program's place in the events' raw view and leaves the program's
//! key beside it, the rest of the view untouched, the lanes' stores after
//! the loop never made; told nothing of events, the same program leaves
//! the view as it was. On the card, a console wave whose second half the
//! group does not hold gives up each meeting of its halves, and its host
//! wave counts each. A typed store of worked-out floats counts the lanes
//! holding a NaN or an infinity, a bright value and one at the top of
//! 16-bit floats, each lane once a kind whatever its channels hold, and
//! stores what it stored before.

use ravana_d3d::{BufferView, TexelFormat};

use super::card::{
    HeapView, Held, LANES, LOADED, STORED, gpus, gpus_of_wave, lane_program, lanes_ran_keeping,
    table_program, validated_as, validated_in,
};
use super::halves_tests::{RESULTS, VALUE, shared, words};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use crate::emit::binding::{
    AT_TOP, BRIGHT, CUT_OFF, EVENT_BYTES, EVENT_KEY, EVENTS, GIVEN_UP, NOT_FINITE, events_slot,
};
use crate::emit::switches::LoopLimit;
use crate::encode::{LITERAL, int, mubuf, smem, sop1, sopc, sopp, vop1, vop2};
use crate::native::{self, ResourceKind};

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
            let mut wanted = [0; (EVENT_BYTES / 4) as usize];
            if events {
                wanted[cut_off] = LANES;
                wanted[key_at] = key[0];
                wanted[key_at + 1] = key[1];
            }
            let end = place + wanted.len();
            assert_eq!(&reported[place..end], &wanted, "events {events}");
            let untouched = reported[..place]
                .iter()
                .chain(&reported[end..])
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

/// The heap slot the typed view of [`floats_stored`] lies at.
const TYPED_SLOT: u32 = 2;

/// The SGPRs the table's address is built in.
const TABLE_ADDRESS: u32 = 12;

/// The first SGPR the typed view's descriptor is loaded into.
const TYPED_DESCRIPTOR: u32 = 16;

/// The bit of a buffer instruction that takes an offset from an address
/// VGPR.
const OFFEN: u32 = 1 << 12;

/// The bit of a buffer instruction that takes an index from its first
/// address VGPR.
const IDXEN: u32 = 1 << 13;

/// The inline constant 1.0.
const INLINE_ONE: u32 = 242;

/// The bits of 1.0.
const ONE_BITS: u32 = 0x3F80_0000;

/// The VGPR holding a lane's thread id, which [`floats_stored`] indexes
/// its typed view by.
const THREAD: u32 = 0;

/// A lane program storing, at the element its thread id names of a typed
/// view of four floats, its four loaded dwords each multiplied by 1, so
/// float work makes every channel.
fn floats_stored() -> native::Program {
    let [head, tail] = mubuf(
        "buffer_store_format_xyzw",
        STORED,
        THREAD,
        TYPED_DESCRIPTOR,
        int(0),
        0,
    );
    let body = [
        vec![
            sop1("s_mov_b32", TABLE_ADDRESS, 6),
            sop1("s_mov_b32", TABLE_ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx4", TYPED_DESCRIPTOR, TABLE_ADDRESS, 0).to_vec(),
        (0..4)
            .map(|at| vop2("v_mul_f32", STORED + at, INLINE_ONE, LOADED + at))
            .collect(),
        vec![sopp("s_waitcnt", 0), (head & !OFFEN) | IDXEN, tail],
    ]
    .concat();
    let lane = lane_program(&body, &[STORED], None);
    table_program(&lane, &[(ResourceKind::Uav, 0, 0)], false)
}

/// The lanes of [`floats_stored`]: lane 0 a NaN, lane 1 2000, lane 2
/// 70000, lane 3 an infinity beside 3000 and 70000, lane 4 -65024, the
/// rest 1 in every channel. Two lanes hold no finite value, four a bright
/// one, three one at the top.
fn stored_lanes() -> Vec<[u32; 4]> {
    let one = ONE_BITS;
    (0..LANES)
        .map(|lane| match lane {
            0 => [0x7FC0_0000, one, one, one],
            1 => [one, 2000.0_f32.to_bits(), one, one],
            2 => [one, one, 70_000.0_f32.to_bits(), one],
            3 => [
                0x7F80_0000,
                3000.0_f32.to_bits(),
                70_000.0_f32.to_bits(),
                one,
            ],
            4 => [one, one, one, (-65_024.0_f32).to_bits()],
            _ => [one; 4],
        })
        .collect()
}

/// Told of events, a typed store of worked-out floats counts at the
/// program's place the lanes whose channels hold a NaN or an infinity, a
/// finite value of 1024 or more and one of 65024 or more, each lane once a
/// kind, the key beside them and the rest of the view untouched; the
/// channels land as the scrub makes them either way. Told nothing, the
/// view stays as it was.
#[test]
fn floats_stored_are_counted_by_kind() {
    let view = vec![0; usize::try_from(EVENTS * EVENT_BYTES / 4).unwrap()];
    let typed = vec![0; 4 * usize::try_from(LANES).unwrap()];
    let place = place_of(KEY);
    let key = [KEY & u64::from(u32::MAX), KEY >> 32].map(|half| u32::try_from(half).unwrap());
    let lanes = stored_lanes();
    let strides = vec![0; 64];
    let native = floats_stored();
    for events in [true, false] {
        let output = validated_as(&native, (facts(events), switches()), KEY);
        for mut gpu in gpus() {
            let mut views = vec![HeapView {
                slot: TYPED_SLOT,
                writable: true,
                held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), &typed),
            }];
            views.extend(events_view(&view));
            let user = [0, 0, 0, 0, 0, 0, TYPED_SLOT * 32, 0];
            let (_, held) = lanes_ran_keeping(&mut gpu, &output, &user, &lanes, (&views, &strides));
            let stored = &held[0];
            assert_eq!(&stored[..4], &[0, ONE_BITS, ONE_BITS, ONE_BITS]);
            assert_eq!(stored[12], 0, "an infinity is stored as 0");
            let reported = held.last().unwrap();
            let mut wanted = [0; (EVENT_BYTES / 4) as usize];
            if events {
                let at = |byte: u32| usize::try_from(byte / 4).unwrap();
                wanted[at(NOT_FINITE)] = 2;
                wanted[at(BRIGHT)] = 4;
                wanted[at(AT_TOP)] = 3;
                wanted[at(EVENT_KEY)] = key[0];
                wanted[at(EVENT_KEY) + 1] = key[1];
            }
            let end = place + wanted.len();
            assert_eq!(&reported[place..end], &wanted, "events {events}");
            let untouched = reported[..place]
                .iter()
                .chain(&reported[end..])
                .all(|&dword| dword == 0);
            assert!(untouched, "events {events}");
        }
    }
}
