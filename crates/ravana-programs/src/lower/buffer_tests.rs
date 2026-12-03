//! The buffer path's tests: raw loads and stores of one to four dwords
//! through a root UAV move the dwords they name on WARP and on the card,
//! at the byte the immediate, the address VGPR, the scalar offset, the
//! descriptor's own offset and the root view's skew add up to; what the
//! path does not take refuses a store and leaves a load's registers
//! missing, by name.

use ravana_d3d::Gpu;

use super::LowerOutput;
use super::card::{
    Around, DESCRIPTOR, Reading, SLOT, descriptor, gpus, lowered, validated, viewing,
};
use crate::emit::binding::{HostWord, UserWord, WordKind};
use crate::encode::{int, mubuf, sop1, sopp};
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
            Around::Plain => 0,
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
    let cases: [(&str, u32, u32, Reading, &str); 9] = [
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
            "buffer_store_dword",
            0,
            0,
            Some((ResourceKind::Cbv, 1)),
            "buffer_store_dword",
        ),
        ("buffer_store_byte", 0, 0, uav, "buffer_store_byte"),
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
