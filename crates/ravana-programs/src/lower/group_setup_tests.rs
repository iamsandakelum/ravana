//! LDS set up by a group's first thread, on WARP and the card. Every
//! thread marks its dword of LDS, the lanes whose flag is 0 leave, the
//! first thread stores four constants by a pair of dwords and a 64-bit
//! write, and after a barrier every thread reads the four back. Where the
//! first thread left, the constants are there with the switch on, and the
//! marks with it off, as on the console; where it stays, the constants are
//! there either way. Programs whose stores are not the first thread's alone
//! lower the same with the switch on and off.

use super::card::{
    Around, DESCRIPTOR, UAV_VIEW, descriptor, gpus, gpus_of_wave, lowered_with, ran,
    validated_with, viewing,
};
use super::options::{HostFacts, LowerSwitches};
use crate::encode::{LITERAL, ds, int, mubuf, sop1, sopp, vgpr, vop1, vop2, vopc};
use crate::native::{self, Dispatch, StageIo};

/// The mark every thread stores at its dword of LDS first.
const MARK: u32 = 0x5E5E_5E5E;

/// The constants the first thread stores at dwords 4, 9, 10 and 11.
const CONSTANTS: [u32; 4] = [0x7F7F_FFFF, 0xFF7F_FFFF, 0x0000_0040, 0x1234_5678];

/// The SGPR code of EXEC.
const EXEC: u32 = 126;

/// The SGPRs EXEC is kept in while lanes leave.
const KEPT: u32 = 20;

/// The VGPR of the thread's place in its group.
const FLAT: u32 = 2;

/// The VGPR of the thread's byte in the buffer.
const OFFSET: u32 = 3;

/// The VGPR of the thread's flag, 0 for a lane that leaves.
const FLAG: u32 = 4;

/// The VGPR of the thread's byte in LDS.
const BYTE: u32 = 5;

/// The VGPR the mark is moved into.
const MARKED: u32 = 6;

/// The VGPR of the place the set-up tests, in a group of two axes.
const PLACE: u32 = 7;

/// The VGPR of the set-up's address.
const ADDRESS: u32 = 8;

/// The first of the four VGPRs the set-up stores.
const DATA: u32 = 9;

/// The VGPR of the address read back.
const READ: u32 = 13;

/// The first of the four VGPRs read back and stored.
const RESULTS: u32 = 16;

/// The byte of the buffer the threads' dwords read back start at, past
/// their flags.
const RESULTS_AT: u32 = 1024;

/// How a test program's first thread sets up its group's LDS.
#[derive(Debug, Clone, Copy)]
struct Setup {
    /// The group's threads along X and Y.
    threads: [u32; 2],
    /// Whether it runs in console waves of 64 lanes.
    wave64: bool,
    /// Whether the place tested is X alone, in a group of two axes.
    x_alone: bool,
    /// Whether the dwords stored are constants, rather than the flag.
    constant: bool,
    /// The source the place is tested against.
    against: u32,
    /// The address the dwords are stored at.
    base: u32,
}

impl Setup {
    /// The set-up by the first thread alone in a group of `threads`, in
    /// console waves of 64 lanes where `wave64`.
    const fn first_thread(threads: [u32; 2], wave64: bool) -> Self {
        Self {
            threads,
            wave64,
            x_alone: false,
            constant: true,
            against: int(0),
            base: 0,
        }
    }

    /// The threads of its group.
    const fn count(self) -> u32 {
        self.threads[0] * self.threads[1]
    }
}

/// The DS instruction `name` into `destination` where it returns, at
/// address VGPR `address`, of data VGPRs `data`, at `offset`, a second
/// offset in its high byte.
fn data_share(
    name: &str,
    [destination, address]: [u32; 2],
    data: [u32; 2],
    offset: u32,
) -> Vec<u32> {
    let [head, tail] = ds(name, destination, address, offset);
    vec![head, tail | (data[0] << 8) | (data[1] << 16)]
}

/// The words of `setup`'s program: each thread's place and flag, the mark
/// at its dword, a barrier, the lanes whose flag is 0 leaving, the set-up
/// under the test of the place, the lanes back, a barrier, and the four
/// dwords read back and stored past the flags.
fn words(setup: Setup) -> Vec<u32> {
    let two_axes = setup.threads[1] > 1;
    let (keep, restore) = if setup.wave64 {
        (sop1("s_mov_b64", KEPT, EXEC), sop1("s_mov_b64", EXEC, KEPT))
    } else {
        (sop1("s_mov_b32", KEPT, EXEC), sop1("s_mov_b32", EXEC, KEPT))
    };
    let place = if two_axes && !setup.x_alone { PLACE } else { 0 };
    let mut words = descriptor(Around::Plain);
    if two_axes {
        words.extend([
            vop2(
                "v_lshlrev_b32",
                FLAT,
                int(setup.threads[0].trailing_zeros()),
                1,
            ),
            vop2("v_add_nc_u32", FLAT, vgpr(0), FLAT),
            vop2("v_or_b32", PLACE, vgpr(0), 1),
        ]);
    } else {
        words.push(vop1("v_mov_b32", FLAT, vgpr(0)));
    }
    words.push(vop2("v_lshlrev_b32", OFFSET, int(4), FLAT));
    words.extend(mubuf(
        "buffer_load_dword",
        FLAG,
        OFFSET,
        DESCRIPTOR,
        int(0),
        0,
    ));
    words.extend([
        vop2("v_lshlrev_b32", BYTE, int(2), FLAT),
        vop1("v_mov_b32", MARKED, LITERAL),
        MARK,
    ]);
    words.extend(data_share("ds_write_b32", [0, BYTE], [MARKED, 0], 0));
    words.extend([
        sopp("s_barrier", 0),
        keep,
        vopc("v_cmpx_ne_u32", int(0), FLAG),
        vopc("v_cmpx_eq_u32", setup.against, place),
        vop1("v_mov_b32", ADDRESS, LITERAL),
        setup.base,
    ]);
    for (register, constant) in (DATA..).zip(CONSTANTS) {
        if setup.constant {
            words.extend([vop1("v_mov_b32", register, LITERAL), constant]);
        } else {
            words.push(vop1("v_mov_b32", register, vgpr(FLAG)));
        }
    }
    words.extend(data_share(
        "ds_write2_b32",
        [0, ADDRESS],
        [DATA, DATA + 1],
        4 | (9 << 8),
    ));
    words.extend(data_share("ds_write_b64", [0, ADDRESS], [DATA + 2, 0], 40));
    words.extend([
        restore,
        sopp("s_barrier", 0),
        vop1("v_mov_b32", READ, int(0)),
    ]);
    words.extend(data_share(
        "ds_read2_b32",
        [RESULTS, READ],
        [0, 0],
        4 | (9 << 8),
    ));
    words.extend(data_share("ds_read_b64", [RESULTS + 2, READ], [0, 0], 40));
    words.extend(mubuf(
        "buffer_store_dwordx4",
        RESULTS,
        OFFSET,
        DESCRIPTOR,
        int(0),
        RESULTS_AT,
    ));
    words.push(sopp("s_endpgm", 0));
    words
}

/// `setup`'s program, a dword of LDS for each thread.
fn program(setup: Setup) -> native::Program {
    let mut native = viewing(&words(setup), UAV_VIEW, setup.count());
    let ids = if setup.threads[1] > 1 { 1 << 11 } else { 0 };
    native.io = StageIo::Compute(Dispatch {
        rsrc2: (6 << 1) | ids,
        threads: [setup.threads[0], setup.threads[1], 1],
    });
    native.wave64 = setup.wave64;
    native.lds_bytes = 4 * setup.count();
    native
}

/// The host the programs are lowered for: waves of 32 lanes.
fn host() -> HostFacts {
    HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    }
}

/// The switches with the first thread's set-up `on` or off.
fn switches(on: bool) -> LowerSwitches {
    LowerSwitches {
        first_thread_setup: on,
        ..LowerSwitches::default()
    }
}

/// The four dwords each thread of one group of `setup`'s program, lowered
/// with the switch `on` or off, reads back, every thread's flag 1 but the
/// first thread's, `first`, on WARP and the card, or on the card alone for
/// console waves of 64 lanes.
fn read_back(setup: Setup, on: bool, first: u32) -> Vec<Vec<[u32; 4]>> {
    let output = validated_with(&program(setup), host(), switches(on));
    let threads = usize::try_from(setup.count()).unwrap();
    let at = usize::try_from(RESULTS_AT / 4).unwrap();
    let mut start = vec![0; at + 4 * threads];
    for thread in 0..threads {
        start[4 * thread] = u32::from(thread != 0) | first;
    }
    let gpus = if setup.wave64 {
        gpus_of_wave(32)
    } else {
        gpus()
    };
    gpus.into_iter()
        .map(|mut gpu| {
            let dwords = ran(&mut gpu, &output, &[0; 8], &start);
            dwords[at..at + 4 * threads]
                .chunks(4)
                .map(|dwords| [dwords[0], dwords[1], dwords[2], dwords[3]])
                .collect()
        })
        .collect()
}

/// The groups the first thread's set-up is tested in: 32 threads along X,
/// 8 by 4, and 64 along X in console waves of 64 lanes.
fn groups() -> [Setup; 3] {
    [
        Setup::first_thread([32, 1], false),
        Setup::first_thread([8, 4], false),
        Setup::first_thread([64, 1], true),
    ]
}

/// Where the first thread left before the set-up, every thread of its
/// group reads the constants with the switch on and the marks with it off,
/// as on the console.
#[test]
fn a_first_thread_that_left_still_sets_up() {
    for setup in groups() {
        for (on, expected) in [(true, CONSTANTS), (false, [MARK; 4])] {
            for threads in read_back(setup, on, 0) {
                assert_eq!(threads.len(), usize::try_from(setup.count()).unwrap());
                for (thread, read) in threads.iter().enumerate() {
                    assert_eq!(read, &expected, "{setup:?} on {on}, thread {thread}");
                }
            }
        }
    }
}

/// Where the first thread stays, every thread reads the constants with the
/// switch on or off.
#[test]
fn a_first_thread_that_stays_sets_up_either_way() {
    for setup in groups() {
        for on in [true, false] {
            for threads in read_back(setup, on, 1) {
                for (thread, read) in threads.iter().enumerate() {
                    assert_eq!(read, &CONSTANTS, "{setup:?} on {on}, thread {thread}");
                }
            }
        }
    }
}

/// The container `setup`'s program lowers to with the switch `on` or off.
fn container(setup: Setup, on: bool) -> Vec<u8> {
    lowered_with(&program(setup), false, host(), switches(on))
        .unwrap()
        .finished
        .container
}

/// The switch changes the set-up by the first thread alone, and nothing
/// where the place tested leaves out an axis of more than one thread, the
/// dwords stored are no constants, the place is tested against 1 or the
/// dwords lie past the LDS the console allocates the program.
#[test]
fn only_the_first_threads_own_set_up_changes() {
    for setup in groups() {
        assert_ne!(container(setup, true), container(setup, false), "{setup:?}");
    }
    let two_axes = Setup::first_thread([8, 4], false);
    let others = [
        Setup {
            x_alone: true,
            ..two_axes
        },
        Setup {
            constant: false,
            ..two_axes
        },
        Setup {
            against: int(1),
            ..two_axes
        },
        Setup {
            base: program(two_axes).lds_allocated(),
            ..two_axes
        },
    ];
    for setup in others {
        assert_eq!(container(setup, true), container(setup, false), "{setup:?}");
    }
}
