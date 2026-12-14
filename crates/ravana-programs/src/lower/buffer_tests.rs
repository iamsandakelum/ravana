//! The buffer path's tests: raw loads and stores of one to four dwords
//! through a root UAV move the dwords they name on WARP and on the card,
//! at the byte the immediate, the address VGPR, the scalar offset, the
//! descriptor's own offset and the root view's skew add up to; loads and
//! stores of bytes and halves read and write only their bytes, at every
//! place in a dword; what the path does not take refuses a store and
//! leaves a load's registers missing, by name. The mesh records patch
//! makes the tessellation pass's record X by one by one.

use ravana_d3d::Gpu;

use super::LowerOutput;
use super::card::{
    Around, DESCRIPTOR, Reading, SLOT, descriptor, gpus, lowered, validated, validated_for, viewing,
};
use super::options::{HostFacts, LowerSwitches};
use super::slots_tests::calls;
use crate::dxil::op::Operation;
use crate::emit::binding::{HostWord, UserWord, WordKind};
use crate::emit::named::whole_mesh_records;
use crate::encode::{LITERAL, int, mubuf, sop1, sopp, vop1, vop2};
use crate::native::ResourceKind;

/// The dwords of the buffer a card case runs on.
const DWORDS: u32 = 64;

/// What each dword of that buffer starts as, besides its index.
const FILL: u32 = 0xA5A5_0000;

/// The user-data index the root view's skew is given, past the layout's
/// six dwords.
const SKEW_WORD: u32 = 6;

/// Why a root view an access cannot use is refused.
const TYPED_ROOT: &str = "a typed root view";

/// Why a buffer access to the local data share or with tfe is refused.
const LDS_OR_TFE: &str = "a buffer access to LDS or with tfe";

/// Why an index of a stride that is not a whole number of dwords is
/// refused.
const UNKNOWN_STRIDE: &str = "a structured buffer of unknown stride";

/// A copy the card makes: dwords loaded and stored through a descriptor
/// built around the root view.
#[derive(Debug, Clone, Copy)]
struct Transfer {
    /// How the descriptor is built.
    around: Around,
    /// The dwords moved.
    count: u8,
    /// The load's immediate offset and scalar offset.
    load: (u32, u32),
    /// The store's immediate offset and scalar offset.
    store: (u32, u32),
    /// Root constant 2.
    computed: u32,
    /// The bytes the root view's skew word says.
    skew: u32,
}

impl Transfer {
    /// The bytes the descriptor adds.
    const fn around(self) -> u32 {
        match self.around {
            Around::Plain | Around::Mesh => 0,
            Around::Constant(offset) => offset,
            Around::Computed => self.computed,
        }
    }

    /// The byte of the buffer an access at `(immediate, scalar)` reaches.
    const fn byte(self, (immediate, scalar): (u32, u32)) -> u32 {
        immediate + scalar + self.around() + self.skew
    }

    /// The program making the copy.
    fn words(self) -> Vec<u32> {
        let width = ["dword", "dwordx2", "dwordx3", "dwordx4"][usize::from(self.count) - 1];
        let mut words = descriptor(self.around);
        words.extend(mubuf(
            &format!("buffer_load_{width}"),
            1,
            0,
            DESCRIPTOR,
            0,
            self.load.0,
        ));
        words.extend(mubuf(
            &format!("buffer_store_{width}"),
            1,
            0,
            DESCRIPTOR,
            1,
            self.store.0,
        ));
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// The user data the copy runs with: the scalar offsets in s0 and s1,
    /// root constant 2, and the skew at its word.
    const fn user_data(self) -> [u32; 8] {
        [
            self.load.1,
            self.store.1,
            self.computed,
            0,
            0,
            0,
            self.skew,
            0,
        ]
    }

    /// The buffer's dwords after the copy.
    fn expected(self) -> Vec<u32> {
        let mut dwords = filled();
        let (from, to) = (self.byte(self.load) / 4, self.byte(self.store) / 4);
        for dword in 0..u32::from(self.count) {
            dwords[(to + dword) as usize] = FILL | (from + dword);
        }
        dwords
    }
}

/// The copies the card cases make: every width, every way of building
/// the descriptor, immediate and scalar offsets, and skews.
const COPIES: [Transfer; 4] = [
    Transfer {
        around: Around::Plain,
        count: 1,
        load: (0, 0),
        store: (0, 64),
        computed: 0,
        skew: 0,
    },
    Transfer {
        around: Around::Plain,
        count: 2,
        load: (4, 8),
        store: (16, 128),
        computed: 0,
        skew: 0,
    },
    Transfer {
        around: Around::Constant(32),
        count: 3,
        load: (0, 0),
        store: (0, 160),
        computed: 0,
        skew: 4,
    },
    Transfer {
        around: Around::Computed,
        count: 4,
        load: (8, 0),
        store: (12, 128),
        computed: 48,
        skew: 12,
    },
];

/// The buffer's dwords before a case: each its index with [`FILL`].
fn filled() -> Vec<u32> {
    (0..DWORDS).map(|index| FILL | index).collect()
}

/// The buffer's dwords after `output`'s program runs once on `gpu` with
/// `user_data` as its root constants.
fn ran(gpu: &mut Gpu, output: &LowerOutput, user_data: &[u32; 8]) -> Vec<u32> {
    super::card::ran(gpu, output, user_data, &filled())
}

/// Every copy validates tidied and untidied, reads the scalar offsets it
/// uses and the root view's skew as user words, and moves the dwords it
/// names on WARP and on the card alike.
#[test]
fn copies_through_a_root_view() {
    let mut gpus = gpus();
    for copy in COPIES {
        let native = viewing(&copy.words(), Some((ResourceKind::Uav, 1)), 1);
        let output = validated(&native);
        let constant = |index| UserWord {
            index,
            slot: 0,
            kind: WordKind::Constants,
            dword: index,
        };
        let mut words = vec![constant(0), constant(1)];
        if matches!(copy.around, Around::Computed) {
            words.push(constant(2));
        }
        words.push(UserWord {
            index: SKEW_WORD,
            slot: u32::from(SLOT),
            kind: WordKind::Host(HostWord::RootViewSkew),
            dword: 0,
        });
        assert_eq!(output.user_data, words, "{copy:?}");
        for gpu in &mut gpus {
            assert_eq!(
                ran(gpu, &output, &copy.user_data()),
                copy.expected(),
                "{copy:?}"
            );
        }
    }
}

/// Where the host asks for bounded offsets, as under the compatibility
/// layer on an NVIDIA card, the raw load and store of every copy each hold
/// their byte below 2 GiB, one unsigned least more apiece, and the program
/// validates and moves the same dwords on WARP and on the card; for any
/// other host neither holds its byte.
#[test]
fn raw_bytes_are_held_below_2_gib_where_the_host_asks() {
    let bounded = HostFacts {
        bounded_offsets: true,
        ..HostFacts::default()
    };
    let mut gpus = gpus();
    for copy in COPIES {
        let native = viewing(&copy.words(), Some((ResourceKind::Uav, 1)), 1);
        let plain = (HostFacts::default(), LowerSwitches::default());
        let held = (bounded, LowerSwitches::default());
        assert_eq!(
            calls(&native, held, Operation::UMin),
            calls(&native, plain, Operation::UMin) + 2,
            "{copy:?}"
        );
        let output = validated_for(&native, bounded);
        for gpu in &mut gpus {
            assert_eq!(
                ran(gpu, &output, &copy.user_data()),
                copy.expected(),
                "{copy:?}"
            );
        }
    }
}

/// An index adds to the offset through a view of one-byte elements, here
/// thread 0's id and an unfilled VGPR's 0 beside it, and the cache
/// invalidations emit nothing.
#[test]
fn indexes_bytes() {
    let mut gpus = gpus();
    let indexed = |words: [u32; 2]| [words[0] | 1 << 13, words[1]];
    let mut words = descriptor(Around::Plain);
    words.push(sop1("s_mov_b32", 1, int(20)));
    words.extend(mubuf("buffer_gl0_inv", 0, 0, 0, 0, 0));
    words.extend(indexed(mubuf("buffer_load_dword", 2, 0, DESCRIPTOR, 1, 8)));
    words.extend(mubuf("buffer_gl1_inv", 0, 0, 0, 0, 0));
    words.extend(indexed(mubuf(
        "buffer_store_dword",
        2,
        0,
        DESCRIPTOR,
        1,
        100,
    )));
    words.push(sopp("s_endpgm", 0));
    let native = viewing(&words, Some((ResourceKind::Uav, 1)), 1);
    let output = validated(&native);
    let mut expected = filled();
    expected[30] = FILL | 7;
    for gpu in &mut gpus {
        assert_eq!(ran(gpu, &output, &[0; 8]), expected);
    }
}

/// A store refuses the program where the path cannot take it; a load
/// leaves its registers missing for the same reason, which refuses a
/// store of them; a load through a root SRV is taken.
#[test]
fn refuses_what_it_does_not_take() {
    let access = |name: &str, flags: u32, extra: u32| {
        let [first, second] = mubuf(name, 1, 0, DESCRIPTOR, int(0), 0);
        [first | flags, second | extra]
    };
    let lds = 1 << 16;
    let tfe = 1 << 23;
    let indexed = 1 << 13;
    let uav = Some((ResourceKind::Uav, 1));
    let cases: [(&str, u32, u32, Reading, &str); 8] = [
        ("buffer_store_dword", lds, 0, uav, LDS_OR_TFE),
        ("buffer_store_dword", 0, tfe, uav, LDS_OR_TFE),
        (
            "buffer_store_dword",
            indexed,
            0,
            Some((ResourceKind::Uav, 0)),
            UNKNOWN_STRIDE,
        ),
        (
            "buffer_store_dword",
            indexed,
            0,
            Some((ResourceKind::Uav, 6)),
            UNKNOWN_STRIDE,
        ),
        (
            "buffer_store_dword",
            indexed,
            0,
            Some((ResourceKind::Uav, 16)),
            TYPED_ROOT,
        ),
        (
            "buffer_store_dword",
            0,
            0,
            Some((ResourceKind::Srv, 1)),
            "a write through a root SRV",
        ),
        ("buffer_store_dword", 0, 0, None, TYPED_ROOT),
        (
            "buffer_store_byte_d16_hi",
            0,
            0,
            uav,
            "buffer_store_byte_d16_hi",
        ),
    ];
    for (name, flags, extra, binding, reason) in cases {
        let mut words = descriptor(Around::Plain);
        words.extend(access(name, flags, extra));
        words.push(sopp("s_endpgm", 0));
        let refusal = lowered(&viewing(&words, binding, 1), false).unwrap_err();
        assert_eq!(refusal.reason, reason, "{name} {flags:x} {extra:x}");
    }
    let mut words = descriptor(Around::Plain);
    words.extend(access("buffer_load_dword", 0, tfe));
    words.extend(mubuf("buffer_store_dword", 1, 0, DESCRIPTOR, int(0), 0));
    words.push(sopp("s_endpgm", 0));
    let refusal = lowered(&viewing(&words, uav, 1), false).unwrap_err();
    assert_eq!(refusal.reason, LDS_OR_TFE);
    let mut words = descriptor(Around::Plain);
    words.extend(access("buffer_load_dwordx4", 0, 0));
    words.push(sopp("s_endpgm", 0));
    validated(&viewing(&words, Some((ResourceKind::Srv, 1)), 1));
}

/// The bytes of a byte and half case's buffer.
const NARROW_BYTES: usize = 1024;

/// The bytes at the start of that buffer the loads read: a pattern with
/// both halves of the byte range.
const PATTERNED: usize = 256;

/// The byte the loads' dwords are stored from, 16 a thread.
const LOADED_AT: u32 = 256;

/// The byte the byte stores start at, one a thread.
const BYTES_AT: u32 = 768;

/// The byte the half stores start at, three a thread.
const HALVES_AT: u32 = 832;

/// What the buffer's other bytes hold before a case.
const UNTOUCHED: u8 = 0xEE;

/// The threads of a byte and half case's group.
const NARROW_THREADS: u32 = 32;

/// The bit of a buffer instruction's first dword saying its address VGPR
/// holds an index.
const IDXEN: u32 = 1 << 13;

/// The bit of a buffer instruction's first dword saying its address VGPR
/// holds an offset.
const OFFEN: u32 = 1 << 12;

/// Why a byte or 16-bit access by an index that does not count bytes is
/// refused.
const NARROW_INDEX: &str = "a byte or 16-bit buffer access by index";

/// A byte and half case's buffer before it runs: the patterned bytes, the
/// rest untouched.
fn narrow_start() -> Vec<u8> {
    (0..NARROW_BYTES)
        .map(|byte| {
            if byte < PATTERNED {
                u8::try_from((byte * 0x3B + 0x95) % 256).unwrap()
            } else {
                UNTOUCHED
            }
        })
        .collect()
}

/// `bytes` as dwords.
fn dwords(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|dword| u32::from_le_bytes(*dword))
        .collect()
}

/// What the four loads of bytes and halves give at `byte` of `bytes`:
/// the byte, the byte signed, the half and the half signed.
fn narrow_loads(bytes: &[u8], byte: usize) -> [u32; 4] {
    let half = u16::from_le_bytes([bytes[byte], bytes[byte + 1]]);
    [
        u32::from(bytes[byte]),
        i32::from(bytes[byte].cast_signed()).cast_unsigned(),
        u32::from(half),
        i32::from(half.cast_signed()).cast_unsigned(),
    ]
}

/// Puts `dwords` at `byte` of `bytes`.
fn put_dwords(bytes: &mut [u8], byte: usize, dwords: &[u32]) {
    for (place, dword) in bytes[byte..].chunks_mut(4).zip(dwords) {
        place.copy_from_slice(&dword.to_le_bytes());
    }
}

/// The buffer instruction `words` addressed by an index in its address
/// VGPR instead of an offset.
const fn by_index([head, tail]: [u32; 2]) -> [u32; 2] {
    [(head & !OFFEN) | IDXEN, tail]
}

/// The value thread `thread` stores as a byte.
const fn stored_byte(thread: u32) -> u32 {
    thread * 0x15 + 0x81
}

/// The value thread `thread` stores as a half.
const fn stored_half(thread: u32) -> u32 {
    0x9000 + thread * 0x123
}

/// Spec 11 3.17.5, bytes and shorts: thread t loads a byte, a signed byte,
/// a half and a signed half at byte 5t, every place in a dword and a half
/// across two dwords among them, and stores them as dwords; it stores a
/// byte at its own byte, four threads to a dword, and a half at byte 3t,
/// across two dwords where it starts at a dword's last byte. Every byte the
/// stores do not name keeps its value, on WARP and on the card.
#[test]
fn bytes_and_halves_at_every_place() {
    let mut words = descriptor(Around::Plain);
    words.push(vop2("v_mul_u32_u24", 1, int(5), 0));
    for (name, register) in [
        ("buffer_load_ubyte", 2),
        ("buffer_load_sbyte", 3),
        ("buffer_load_ushort", 4),
        ("buffer_load_sshort", 5),
    ] {
        words.extend(mubuf(name, register, 1, DESCRIPTOR, int(0), 0));
    }
    words.push(vop2("v_lshlrev_b32", 6, int(4), 0));
    words.extend(mubuf(
        "buffer_store_dwordx4",
        2,
        6,
        DESCRIPTOR,
        int(0),
        LOADED_AT,
    ));
    words.extend([
        vop2("v_mul_u32_u24", 7, LITERAL, 0),
        0x15,
        vop2("v_add_nc_u32", 7, LITERAL, 7),
        0x81,
    ]);
    words.extend(mubuf(
        "buffer_store_byte",
        7,
        0,
        DESCRIPTOR,
        int(0),
        BYTES_AT,
    ));
    words.extend([
        vop2("v_mul_u32_u24", 8, int(3), 0),
        vop2("v_mul_u32_u24", 9, LITERAL, 0),
        0x123,
        vop2("v_add_nc_u32", 9, LITERAL, 9),
        0x9000,
    ]);
    words.extend(mubuf(
        "buffer_store_short",
        9,
        8,
        DESCRIPTOR,
        int(0),
        HALVES_AT,
    ));
    words.push(sopp("s_endpgm", 0));
    let native = viewing(&words, Some((ResourceKind::Uav, 1)), NARROW_THREADS);
    let output = validated(&native);
    let start = narrow_start();
    let mut expected = start.clone();
    for thread in 0..NARROW_THREADS {
        let at = thread as usize;
        let loads = narrow_loads(&start, 5 * at);
        put_dwords(&mut expected, LOADED_AT as usize + 16 * at, &loads);
        expected[BYTES_AT as usize + at] = stored_byte(thread).to_le_bytes()[0];
        let [low, high, ..] = stored_half(thread).to_le_bytes();
        expected[HALVES_AT as usize + 3 * at] = low;
        expected[HALVES_AT as usize + 3 * at + 1] = high;
    }
    for mut gpu in gpus() {
        let after = super::card::ran(&mut gpu, &output, &[0; 8], &dwords(&start));
        assert_eq!(after, dwords(&expected));
    }
}

/// An index adds to the byte through a view of one-byte elements: thread
/// t loads the byte at 40 + t and the half at 101 + t, across two dwords
/// at every fourth thread; an index into elements of 16 or 6 bytes is
/// refused.
#[test]
fn bytes_and_halves_by_index() {
    let mut words = descriptor(Around::Plain);
    words.extend(by_index(mubuf(
        "buffer_load_ubyte",
        2,
        0,
        DESCRIPTOR,
        int(0),
        40,
    )));
    words.extend(by_index(mubuf(
        "buffer_load_ushort",
        3,
        0,
        DESCRIPTOR,
        int(0),
        101,
    )));
    words.push(vop2("v_lshlrev_b32", 6, int(3), 0));
    words.extend(mubuf(
        "buffer_store_dwordx2",
        2,
        6,
        DESCRIPTOR,
        int(0),
        LOADED_AT,
    ));
    words.push(sopp("s_endpgm", 0));
    let native = viewing(&words, Some((ResourceKind::Uav, 1)), NARROW_THREADS);
    let output = validated(&native);
    let start = narrow_start();
    let mut expected = start.clone();
    for thread in 0..NARROW_THREADS as usize {
        let byte = u32::from(start[40 + thread]);
        let half = u32::from(u16::from_le_bytes([
            start[101 + thread],
            start[102 + thread],
        ]));
        put_dwords(
            &mut expected,
            LOADED_AT as usize + 8 * thread,
            &[byte, half],
        );
    }
    for mut gpu in gpus() {
        let after = super::card::ran(&mut gpu, &output, &[0; 8], &dwords(&start));
        assert_eq!(after, dwords(&expected));
    }
    for stride in [16, 6] {
        let mut words = descriptor(Around::Plain);
        words.extend(by_index(mubuf(
            "buffer_store_byte",
            2,
            0,
            DESCRIPTOR,
            int(0),
            0,
        )));
        words.push(sopp("s_endpgm", 0));
        let native = viewing(&words, Some((ResourceKind::Uav, stride)), 1);
        let refusal = lowered(&native, false).unwrap_err();
        assert_eq!(refusal.reason, NARROW_INDEX, "stride {stride}");
    }
}

/// The short key of the tessellation pass the mesh records patch knows.
const TESSELLATION: u64 = 0x792A_F18F_4CA4_C474;

/// The words of a program shaped as the tessellation pass where the mesh
/// records patch looks: 768 bytes, the moves of 0 into a record's Y and Z
/// at bytes 0x1C4 and 0x1C8 and into its fourth word after them, and the
/// record, X 9, stored at byte 0 of the root view.
fn mesh_record_words() -> Vec<u32> {
    let mut words = vec![sopp("s_nop", 0); 192];
    let head = [
        descriptor(Around::Plain),
        vec![vop1("v_mov_b32", 4, int(9)), vop1("v_mov_b32", 20, int(0))],
    ]
    .concat();
    words[..head.len()].copy_from_slice(&head);
    words[0x1C4 / 4] = vop1("v_mov_b32", 5, int(0));
    words[0x1C8 / 4] = vop1("v_mov_b32", 6, int(0));
    words[0x22C / 4] = vop1("v_mov_b32", 7, int(0));
    let tail = [
        mubuf("buffer_store_dwordx4", 4, 20, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let at = words.len() - tail.len();
    words[at..].copy_from_slice(&tail);
    words
}

/// The mesh records patch makes the tessellation pass's record X by one by
/// one: a program shaped as it comes back, under its short key, with its
/// two moves of 0 made moves of 1, and stores 9, 1, 1, 0 on WARP and on
/// the card where it stored 9, 0, 0, 0, every other dword kept; under
/// another key, or patched already, it is left as it is.
#[test]
fn mesh_records_made_whole() {
    let native = viewing(&mesh_record_words(), Some((ResourceKind::Uav, 1)), 1);
    let mut patched = native.clone();
    assert!(!whole_mesh_records(TESSELLATION ^ 1, &mut patched));
    assert_eq!(patched.code, native.code);
    assert!(whole_mesh_records(TESSELLATION, &mut patched));
    assert!(!whole_mesh_records(TESSELLATION, &mut patched.clone()));
    let mut gpus = gpus();
    for (program, record) in [(native, [9, 0, 0, 0]), (patched, [9, 1, 1, 0])] {
        let output = validated(&program);
        for gpu in &mut gpus {
            let after = ran(gpu, &output, &[0; 8]);
            assert_eq!(after[..4], record);
            assert_eq!(after[4..], filled()[4..]);
        }
    }
}
