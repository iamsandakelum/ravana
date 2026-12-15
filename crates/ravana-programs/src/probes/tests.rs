//! The probes and the self-test's checks: the probes' programs pass the
//! validator; the checks' words are the console code their docblocks give;
//! they translate for every kind of card, the lanes check asking for waves
//! of 64 on an AMD card whose waves have 64; on WARP and the card each
//! check stores what the console's code would, and a float form the card
//! does not keep is found; the words each part of a check reads.

use ravana_d3d::Gpu;
use ravana_d3d::probe::{Vendor, device_capabilities};
use ravana_d3d::waves::run_words;

use super::{Check, FLOATS_WORDS, LANES_WORDS, STORED, compute, mesh, pixel, quiet_pixel, vertex};
use crate::dxil::tests::signed;
use crate::emit::switches::{host_float, host_wave, ladder_switches, lower_switches, rdna_float};
use crate::emit::translate::Options;
use crate::encode::{
    LITERAL, ds, int, mubuf, sop1, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};
use crate::lower::options::HostFacts;
use crate::lower::options::float_forms::FRACT;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The inline constant 1.0.
const ONE: u32 = 242;

/// The inline constant 2.0.
const TWO: u32 = 244;

/// The inline constant -2.0.
const MINUS_TWO: u32 = 245;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The first of the SGPRs the checks build their descriptor in.
const DESCRIPTOR: u32 = 8;

/// The VGPR a thread's byte offset into the results is made in.
const PLACE: u32 = 7;

/// The first of the eight VGPRs a thread stores.
const RESULTS: u32 = 10;

/// The words building the descriptor in `s8` to `s11` around the root
/// view's address in `s4` and `s5`, then `body`, then the stores of the
/// eight VGPRs from [`RESULTS`] at the thread's place.
fn framed(body: &[u32]) -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", DESCRIPTOR, 4),
            sop1("s_mov_b32", DESCRIPTOR + 1, 5),
            sop1("s_mov_b32", DESCRIPTOR + 2, MINUS_ONE),
            sop1("s_mov_b32", DESCRIPTOR + 3, LITERAL),
            0x1101_4FAC,
        ],
        body.to_vec(),
        mubuf(
            "buffer_store_dwordx4",
            RESULTS,
            PLACE,
            DESCRIPTOR,
            int(0),
            0,
        )
        .to_vec(),
        mubuf(
            "buffer_store_dwordx4",
            RESULTS + 4,
            PLACE,
            DESCRIPTOR,
            int(0),
            16,
        )
        .to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The lanes check's words, as its docblock gives them.
fn lanes_words() -> Vec<u32> {
    let [value, lane, address] = [6, 8, 20];
    let [head, tail] = ds("ds_bpermute_b32", RESULTS + 4, address, 0);
    framed(
        &[
            vec![
                vop2("v_mul_u32_u24", value, int(3), 0),
                vop2("v_add_nc_u32", value, int(1), value),
                vop2("v_lshlrev_b32", PLACE, int(5), 0),
            ],
            vop3("v_mbcnt_lo_u32_b32", lane, MINUS_ONE, int(0)).to_vec(),
            vop3("v_mbcnt_hi_u32_b32", lane, MINUS_ONE, vgpr(lane)).to_vec(),
            vec![vop1("v_readfirstlane_b32", 21, vgpr(value))],
            vop3("v_readlane_b32", 22, vgpr(value), int(37)).to_vec(),
            vec![
                sop1("s_bcnt1_i32_b64", 23, EXEC_LOW),
                vop2("v_add_nc_u32", address, int(40), lane),
                vop2("v_lshlrev_b32", address, int(2), address),
                head,
                tail | (value << 8),
                vopc("v_cmp_gt_u32", 0, lane),
                sop1("s_mov_b64", 24, VCC_LOW),
                vopc("v_cmp_le_u32", 0, lane),
                sop1("s_and_saveexec_b64", 26, VCC_LOW),
                vop1("v_readfirstlane_b32", 28, vgpr(value)),
                sop1("s_mov_b64", EXEC_LOW, 26),
                vop1("v_mov_b32", RESULTS, 21),
                vop1("v_mov_b32", RESULTS + 1, 22),
                vop1("v_mov_b32", RESULTS + 2, vgpr(lane)),
                vop1("v_mov_b32", RESULTS + 3, 23),
                vop1("v_mov_b32", RESULTS + 5, 24),
                vop1("v_mov_b32", RESULTS + 6, 25),
                vop1("v_mov_b32", RESULTS + 7, 28),
            ],
        ]
        .concat(),
    )
}

/// The floats check's words, as its docblock gives them.
fn floats_words() -> Vec<u32> {
    let [plus, minus, two, minus_two] = [20, 21, 22, 23];
    framed(
        &[
            vec![
                vop2("v_lshlrev_b32", PLACE, int(5), 0),
                vop1("v_mov_b32", plus, 0),
                vop1("v_mov_b32", minus, 1),
                vop2("v_max_f32", RESULTS, 1, plus),
                vop2("v_max_f32", RESULTS + 1, 0, minus),
                vop2("v_min_f32", RESULTS + 2, 0, minus),
                vop2("v_min_f32", RESULTS + 3, 1, plus),
                vop1("v_fract_f32", RESULTS + 4, 2),
            ],
            vop3_three("v_med3_f32", RESULTS + 5, 3, int(0), ONE).to_vec(),
            vec![vop2("v_add_f32", two, TWO, plus)],
            vop3_three("v_med3_f32", RESULTS + 6, vgpr(two), int(0), ONE).to_vec(),
            vec![vop2("v_add_f32", minus_two, MINUS_TWO, plus)],
            vop3_three("v_med3_f32", RESULTS + 7, vgpr(minus_two), int(0), ONE).to_vec(),
        ]
        .concat(),
    )
}

/// The checks' words are the console code their docblocks give.
#[test]
fn the_words_are_as_encoded() {
    assert_eq!(
        (LANES_WORDS.to_vec(), FLOATS_WORDS.to_vec()),
        (lanes_words(), floats_words()),
        "{:#010x?}",
        (lanes_words(), floats_words())
    );
}

/// Every probe's program, and the pixel program that finishes a vertex or
/// mesh probe's pipeline, pass the validator where one loads.
#[test]
fn the_probes_validate() {
    let programs = [
        compute(64, None, 0),
        compute(32, None, 1),
        compute(64, Some(64), 2),
        compute(64, Some(32), 3),
        vertex(false, Some(4)),
        vertex(true, None),
        pixel(5),
        mesh(6),
        quiet_pixel(),
    ];
    for (index, program) in programs.iter().enumerate() {
        if let Some(validated) = ravana_d3d::validate_dxil(program) {
            assert_eq!(validated, Ok(()), "program {index}");
        }
    }
}

/// What a check is told of the card it runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Card {
    /// Whether it is an AMD card.
    amd: bool,
    /// Whether it is an NVIDIA card.
    nvidia: bool,
    /// The least and most lanes its waves have.
    lanes: (u32, u32),
    /// Whether it runs under the compatibility layer.
    layered: bool,
}

impl Card {
    /// The options a run's translator takes for it, as far as the checks'
    /// programs read them, with the switches `read` gives: its maker, its
    /// widest wave, its maker's float forms, RDNA's for an AMD card of 32
    /// to 64 lanes, and whether it runs under the layer.
    fn options(self, read: impl Fn(&str) -> Option<String>) -> Options {
        let float_forms = if self.amd && self.lanes == (32, 64) {
            rdna_float(read("RAVANA_RDNA_FLOAT").as_deref())
        } else if self.nvidia {
            host_float(read("RAVANA_HOST_FLOAT").as_deref())
        } else {
            0
        };
        Options {
            host: HostFacts {
                float_forms,
                widest_wave: host_wave(self.lanes, read("RAVANA_HOST_WAVE").as_deref()),
                amd: self.amd,
                nvidia: self.nvidia,
                layered: self.layered,
                ..HostFacts::default()
            },
            switches: lower_switches(&read),
            ladder: ladder_switches(&read),
        }
    }
}

/// An AMD card whose waves have 32 to 64 lanes, run by AMD's own driver.
const AMD: Card = Card {
    amd: true,
    nvidia: false,
    lanes: (32, 64),
    layered: false,
};

/// An NVIDIA card whose waves have 32 lanes.
const NVIDIA: Card = Card {
    amd: false,
    nvidia: true,
    lanes: (32, 32),
    layered: false,
};

/// No switch set.
fn unset(_: &str) -> Option<String> {
    None
}

/// `RAVANA_HOST_WAVE` set to 32, no other switch.
fn host_wave_32(name: &str) -> Option<String> {
    (name == "RAVANA_HOST_WAVE").then(|| String::from("32"))
}

/// Each check translates for an AMD card whose waves have 32 to 64 lanes,
/// under the compatibility layer too, for an NVIDIA card's of 32 and for
/// another maker's of 32, the validator taking each; the lanes check asks
/// for waves of 64 on the AMD card alone, and not with `RAVANA_HOST_WAVE`
/// at 32.
#[test]
fn the_checks_translate() {
    let layered = Card {
        layered: true,
        ..AMD
    };
    let other = Card {
        nvidia: false,
        ..NVIDIA
    };
    for card in [AMD, layered, NVIDIA, other] {
        for check in Check::ALL {
            let made = check.translated(&card.options(unset)).unwrap();
            let container = made.finished.container;
            assert_eq!(signed(&container), container, "{check:?} for {card:?}");
        }
    }
    let wave = |options: &Options| Check::Lanes.translated(options).unwrap().finished.wave_size;
    assert_eq!(wave(&AMD.options(unset)), Some(64));
    assert_ne!(wave(&AMD.options(host_wave_32)), Some(64));
    assert_ne!(wave(&NVIDIA.options(unset)), Some(64));
}

/// What the self-test is told of `gpu`'s card: its maker and its waves'
/// lanes.
fn card_of(gpu: &Gpu) -> Card {
    let vendor = gpu.vendor().unwrap();
    let capabilities = device_capabilities(gpu.device());
    Card {
        amd: vendor == Vendor::Amd,
        nvidia: vendor == Vendor::Nvidia,
        lanes: (capabilities.wave_lanes_min, capabilities.wave_lanes_max),
        layered: false,
    }
}

/// The words `check`'s program leaves on `gpu`, translated with
/// `options`.
fn ran(gpu: &mut Gpu, check: Check, options: &Options) -> Vec<u32> {
    let made = check.translated(options).unwrap();
    run_words(
        gpu,
        &made.finished.container,
        (&check.constants(), 1),
        Check::view(),
        check.stored_words(),
    )
    .unwrap()
}

/// On WARP and the card each check, translated for the card as a run's
/// translator is told of it, stores what the console's code would; the
/// lanes check where the card's waves have 32 lanes or more.
#[test]
fn the_checks_hold_on_the_card() {
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let card = card_of(&gpu);
        for check in Check::ALL {
            if check == Check::Lanes && card.lanes.1 < 32 {
                continue;
            }
            let got = ran(&mut gpu, check, &card.options(unset));
            assert_eq!(
                check.differing(&got),
                Vec::<&str>::new(),
                "{check:?} on {card:?}"
            );
        }
    }
}

/// A float form a card does not keep is found: on an NVIDIA card, whose
/// fraction of a tiny negative value reaches 1, the floats check
/// translated as though the card kept the console's rule differs in its
/// fractions alone.
#[test]
fn a_form_the_card_does_not_keep_is_found() {
    if let Ok(mut gpu) = Gpu::new() {
        let card = card_of(&gpu);
        if card.nvidia {
            let mut options = card.options(unset);
            options.host.float_forms |= FRACT;
            let got = ran(&mut gpu, Check::Floats, &options);
            assert_eq!(Check::Floats.differing(&got), ["fractions"]);
        }
    }
}

/// Each part of a check is named once where a thread's word of it differs,
/// in order, and none where every word is the console's; words missing
/// differ. The lanes a console wave's upper half reads as its first where
/// the halves do not meet differ in the first lane alone.
#[test]
fn the_parts_that_differ_are_named() {
    for check in Check::ALL {
        assert_eq!(check.differing(&check.wanted()), Vec::<&str>::new());
        assert_ne!(check.differing(&[]), Vec::<&str>::new());
    }
    assert_eq!(
        Check::Lanes.differing(&[]),
        [
            "first lane",
            "lane by number",
            "lane numbers",
            "lane counts",
            "back-permutes",
            "ballots",
            "first lane of a mask"
        ]
    );
    let mut got = Check::Lanes.wanted();
    got[STORED * 70 + 6] ^= 1;
    got[STORED * 3] ^= 1;
    assert_eq!(Check::Lanes.differing(&got), ["first lane", "ballots"]);
    let mut halves = Check::Lanes.wanted();
    for thread in 0..128_u32 {
        let upper = thread & 32;
        halves[STORED * thread as usize] = 3 * ((thread & !63) + upper) + 1;
    }
    assert_eq!(Check::Lanes.differing(&halves), ["first lane"]);
    let mut floats = Check::Floats.wanted();
    floats[STORED * 31 + 4] = 0x3F80_0000;
    assert_eq!(Check::Floats.differing(&floats), ["fractions"]);
}
