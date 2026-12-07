//! The instruction patterns of an int8 network's compute programs on the
//! card, in console waves of 64 lanes run as two host waves of 32 and in
//! waves of 32: VCC's two dwords loaded with data, after a compare wrote
//! VCC as a mask, feed packed byte dot products as any SGPR does, by
//! moves and by a scalar load of sixteen dwords that ends in them; a
//! wave's OR of a value its lanes hold, through row shuffles, a swap of
//! rows and lane reads of the first and last lanes, gives the OR over its
//! whole console wave; a layer's sum on a magic float, its bias and its
//! packed byte come out as the console's; and so do the sub-dword forms
//! the network unpacks its bytes with, constants among their sources.

use super::card::{
    Around, DESCRIPTOR, MINUS_ONE, UAV_VIEW, descriptor, gpus_of_wave, ran as group_ran,
    validated_for, viewing,
};
use super::options::HostFacts;
use crate::encode::{
    LITERAL, int, mubuf, smem, sop1, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};

/// The threads of a group: two console waves of 64, or four of 32.
const THREADS: u32 = 128;

/// The VGPR a thread's byte offset is made in.
const PLACE: u32 = 6;

/// The VGPR a thread's value is loaded into.
const VALUE: u32 = 7;

/// The first of the four VGPRs a thread stores.
const OUT: u32 = 10;

/// VCC's low dword.
const VCC_LO: u32 = 106;

/// VCC's high dword.
const VCC_HI: u32 = 107;

/// The data VCC's low dword is given: the bytes -128, 127, -1 and 1.
const LOW_DATA: u32 = 0x01FF_7F80;

/// The data VCC's high dword is given: the bytes 4, 3, -2 and 2.
const HIGH_DATA: u32 = 0x02FE_0304;

/// What a thread's first sum starts from.
const FIRST_START: u32 = 7;

/// What a thread's second sum starts from: -5.
const SECOND_START: u32 = 0xFFFF_FFFB;

/// The dot product of the signed bytes of `a` and `b` added to `sum`.
fn dot(a: u32, b: u32, sum: u32) -> u32 {
    a.to_le_bytes()
        .into_iter()
        .zip(b.to_le_bytes())
        .fold(sum.cast_signed(), |total, (x, y)| {
            total.wrapping_add(i32::from(x.cast_signed()) * i32::from(y.cast_signed()))
        })
        .cast_unsigned()
}

/// Thread `thread`'s value: bytes that differ from thread to thread.
fn value(thread: u32) -> u32 {
    thread.wrapping_mul(0x0105_0B13).rotate_left(thread & 7) ^ 0x8040_2010
}

/// The buffer's starting dwords: each thread's value at its offset, and
/// sixteen dwords in front whose last two are [`LOW_DATA`] and
/// [`HIGH_DATA`], for the scalar load.
fn start() -> Vec<u32> {
    let mut dwords = vec![0; 4 * THREADS as usize];
    for thread in 0..THREADS {
        dwords[4 * thread as usize] = value(thread);
    }
    dwords
}

/// The words of a program whose threads load their value, write VCC as a
/// mask by a compare, give its dwords data as `fill` does, add the dot
/// products of each with the value to two sums, and store the sums and
/// VCC's two dwords as data.
fn vcc_words(fill: &[u32]) -> Vec<u32> {
    [
        descriptor(Around::Plain),
        vec![vop2("v_lshlrev_b32", PLACE, int(4), 0)],
        mubuf("buffer_load_dword", VALUE, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![vopc("v_cmp_gt_u32", int(37), 0), sopp("s_waitcnt", 0)],
        fill.to_vec(),
        vec![
            vop1("v_mov_b32", OUT, int(FIRST_START)),
            vop1("v_mov_b32", OUT + 1, LITERAL),
            SECOND_START,
            vop2("v_dot4c_i32_i8", OUT, VCC_LO, VALUE),
            vop2("v_dot4c_i32_i8", OUT + 1, VCC_HI, VALUE),
            vop1("v_mov_b32", OUT + 2, VCC_LO),
            vop1("v_mov_b32", OUT + 3, VCC_HI),
        ],
        mubuf("buffer_store_dwordx4", OUT, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// VCC given data by two moves.
fn moved() -> Vec<u32> {
    vec![
        sop1("s_mov_b32", VCC_LO, LITERAL),
        LOW_DATA,
        sop1("s_mov_b32", VCC_HI, LITERAL),
        HIGH_DATA,
    ]
}

/// VCC given data by a scalar load of sixteen dwords from the buffer's
/// dwords 64 to 79, through its descriptor, into s92 to s107.
fn loaded() -> Vec<u32> {
    [
        smem("s_buffer_load_dwordx16", 92, DESCRIPTOR, 256).to_vec(),
        vec![sopp("s_waitcnt", 0)],
    ]
    .concat()
}

/// The dwords every thread must store from [`vcc_words`].
fn vcc_expected(thread: u32, low: u32, high: u32) -> [u32; 4] {
    let value = value(thread);
    [
        dot(low, value, FIRST_START),
        dot(high, value, SECOND_START),
        low,
        high,
    ]
}

/// Runs `words` in waves of 64 lanes when `wide`, else 32, on every GPU
/// whose waves have 32 lanes, with `start` as the buffer, and checks each
/// thread's four dwords against `expected`.
fn check(words: &[u32], wide: bool, start: &[u32], expected: impl Fn(u32) -> [u32; 4]) {
    let mut native = viewing(words, UAV_VIEW, THREADS);
    native.wave64 = wide;
    let host = HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    };
    let output = validated_for(&native, host);
    for (gpu, mut card) in gpus_of_wave(32).into_iter().enumerate() {
        let dwords = group_ran(&mut card, &output, &[0; 8], start);
        let wrong: Vec<(u32, Vec<u32>, [u32; 4])> = (0..THREADS)
            .zip(dwords.chunks(4))
            .filter(|&(thread, got)| got != expected(thread))
            .map(|(thread, got)| (thread, got.to_vec(), expected(thread)))
            .collect();
        assert!(
            wrong.is_empty(),
            "GPU {gpu}, waves of {}: {} threads wrong, (thread, got, expected) {:x?}",
            if wide { 64 } else { 32 },
            wrong.len(),
            &wrong[..wrong.len().min(8)]
        );
    }
}

/// VCC given data by moves after a compare wrote it as a mask feeds the
/// dot products of every lane as that data, in console waves of 64 and
/// of 32.
#[test]
fn vcc_moved_data_feeds_dot_products() {
    let words = vcc_words(&moved());
    let start = start();
    for wide in [true, false] {
        check(&words, wide, &start, |thread| {
            vcc_expected(thread, LOW_DATA, HIGH_DATA)
        });
    }
}

/// VCC given data by a scalar load of sixteen dwords ending in it, after a
/// compare wrote it as a mask, feeds the dot products of every lane as
/// that data, in console waves of 64 and of 32.
#[test]
fn vcc_loaded_data_feeds_dot_products() {
    let words = vcc_words(&loaded());
    let mut start = start();
    start[78] = LOW_DATA;
    start[79] = HIGH_DATA;
    for wide in [true, false] {
        check(&words, wide, &start, |thread| {
            vcc_expected(thread, LOW_DATA, HIGH_DATA)
        });
    }
}

/// The bits thread `thread` contributes to its console wave's OR: three
/// lanes of each 64 hold one bit each, lane 3, lane 40 and the wave's last.
const fn or_bits(thread: u32) -> u32 {
    match thread & 63 {
        3 => 0x8,
        40 => 0x400,
        63 => 0x1_0000,
        _ => 0,
    }
}

/// The words of the wave OR the network's programs end with, the console
/// compiler's: `EXEC` saved and every lane set, the value taken where the
/// lane ran, ORs with the lanes a quad swap, a quad rotation, a half-row
/// mirror and a row mirror give, the other row of 16 added by a swap of
/// rows, lane 0's OR added to every lane, `EXEC` restored and the last
/// lane, 63 in waves of 64 and 31 in waves of 32, read: each thread stores
/// it, the only use the network makes of the section.
fn or_words(wide: bool) -> Vec<u32> {
    let saved = 40;
    let reduced = 61;
    let swapped = 62;
    let read = 60;
    let last = if wide { 63 } else { 31 };
    let dpp = |control: u32| 0xFF04_0000 | (control << 8) | reduced;
    [
        descriptor(Around::Plain),
        vec![vop2("v_lshlrev_b32", PLACE, int(4), 0)],
        mubuf("buffer_load_dword", VALUE, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_waitcnt", 0)],
        vec![sop1(
            if wide {
                "s_or_saveexec_b64"
            } else {
                "s_or_saveexec_b32"
            },
            saved,
            MINUS_ONE,
        )],
        vop3_three("v_cndmask_b32", reduced, int(0), vgpr(VALUE), saved).to_vec(),
        vec![
            vop2("v_or_b32", reduced, 250, reduced),
            dpp(0xB1),
            vop2("v_or_b32", reduced, 250, reduced),
            dpp(0x4E),
            vop2("v_or_b32", reduced, 250, reduced),
            dpp(0x141),
            vop2("v_or_b32", reduced, 250, reduced),
            dpp(0x140),
        ],
        vop3_three("v_permlanex16_b32", swapped, vgpr(reduced), int(0), int(0)).to_vec(),
        vec![vop2("v_or_b32", reduced, vgpr(reduced), swapped)],
        vop3("v_readlane_b32", read, vgpr(reduced), int(0)).to_vec(),
        vec![
            vop2("v_or_b32", reduced, read, reduced),
            sop1(if wide { "s_mov_b64" } else { "s_mov_b32" }, 126, saved),
        ],
        vop3("v_readlane_b32", read, vgpr(reduced), int(last)).to_vec(),
        vec![
            vop1("v_mov_b32", OUT, read),
            vop1("v_mov_b32", OUT + 1, int(0)),
            vop1("v_mov_b32", OUT + 2, int(0)),
            vop1("v_mov_b32", OUT + 3, int(0)),
        ],
        mubuf("buffer_store_dwordx4", OUT, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The wave OR the network's programs end with gives every lane the OR
/// over its whole console wave: in waves of 64, lane 63's after lane 0's
/// OR of the lower half joined the upper; in waves of 32, lane 31's.
#[test]
fn wave_or_covers_the_console_wave() {
    let mut start = vec![0; 4 * THREADS as usize];
    for thread in 0..THREADS {
        start[4 * thread as usize] = or_bits(thread);
    }
    for wide in [true, false] {
        let lanes = if wide { 64 } else { 32 };
        let expected = |thread: u32| {
            let first = thread / lanes * lanes;
            let all = (first..first + lanes).fold(0, |bits, lane| bits | or_bits(lane));
            [all, 0, 0, 0]
        };
        check(&or_words(wide), wide, &start, expected);
    }
}

/// The first of the four VGPRs a thread's activations are loaded into.
const ACTIVATIONS: u32 = 16;

/// The VGPR a layer's sum is made in.
const SUM: u32 = 20;

/// The VGPR a layer's output dword starts from.
const HELD: u32 = 21;

/// The SGPRs of the weights of the first two activation dwords.
const WEIGHTS: u32 = 24;

/// The SGPR of the float the sum's integers count in, in halves: 1.5 times
/// 2^22, whose last bit is a half.
const MAGIC_SGPR: u32 = 26;

/// The SGPR of the bias added once the sum is a float again.
const BIAS_SGPR: u32 = 27;

/// The weights of the four activation dwords, as signed bytes.
const LAYER_WEIGHTS: [u32; 4] = [0x01FF_0201, 0xFE01_0102, 0x0100_FF01, 0x02FE_0101];

/// The float 1.5 times 2^22.
const MAGIC: u32 = 0x4AC0_0000;

/// The bias: 128 less the magic float, so the sum's halves sit around 128.
fn bias() -> u32 {
    (128.0 - f32::from_bits(MAGIC)).to_bits()
}

/// The dword the output byte is packed into.
const OUTPUT_HELD: u32 = 0x1122_3344;

/// Thread `thread`'s activation dwords.
fn activations(thread: u32) -> [u32; 4] {
    std::array::from_fn(|at| {
        let at = u32::try_from(at).unwrap_or(0);
        value(thread.wrapping_mul(4).wrapping_add(at)).rotate_left(at * 5)
    })
}

/// The words of a layer as the network's programs run one: the sum started
/// by the packed dot product of the first activation dword with an SGPR on
/// top of the magic float held in an SGPR, the second's dot product with
/// an SGPR, the third's with a literal and the fourth's with VCC's low
/// dword added in; the bias added as a float; the float packed as a byte
/// into byte 1 of a dword, whose bytes an XOR makes signed. Each thread
/// stores the packed dword, the float sum and the integer one.
fn layer_words() -> Vec<u32> {
    [
        descriptor(Around::Plain),
        vec![vop2("v_lshlrev_b32", PLACE, int(4), 0)],
        mubuf(
            "buffer_load_dwordx4",
            ACTIVATIONS,
            PLACE,
            DESCRIPTOR,
            int(0),
            0,
        )
        .to_vec(),
        vec![
            sop1("s_mov_b32", WEIGHTS, LITERAL),
            LAYER_WEIGHTS[0],
            sop1("s_mov_b32", WEIGHTS + 1, LITERAL),
            LAYER_WEIGHTS[1],
            sop1("s_mov_b32", MAGIC_SGPR, LITERAL),
            MAGIC,
            sop1("s_mov_b32", BIAS_SGPR, LITERAL),
            bias(),
            vopc("v_cmp_gt_u32", int(37), 0),
            sop1("s_mov_b32", VCC_LO, LITERAL),
            LAYER_WEIGHTS[3],
            vop1("v_mov_b32", HELD, LITERAL),
            OUTPUT_HELD,
            sopp("s_waitcnt", 0),
        ],
        crate::encode::vop3p(
            "v_dot4_i32_i8",
            SUM,
            [vgpr(ACTIVATIONS), WEIGHTS, MAGIC_SGPR],
            [0, 7, 0],
        )
        .to_vec(),
        vec![
            vop2("v_dot4c_i32_i8", SUM, WEIGHTS + 1, ACTIVATIONS + 1),
            vop2("v_dot4c_i32_i8", SUM, LITERAL, ACTIVATIONS + 2),
            LAYER_WEIGHTS[2],
            vop2("v_dot4c_i32_i8", SUM, VCC_LO, ACTIVATIONS + 3),
            vop1("v_mov_b32", OUT + 2, vgpr(SUM)),
            vop2("v_add_f32", SUM, BIAS_SGPR, SUM),
        ],
        vop3_three("v_cvt_pk_u8_f32", OUT, vgpr(SUM), int(1), vgpr(HELD)).to_vec(),
        vec![
            vop2("v_xor_b32", OUT, LITERAL, OUT),
            0x8080_8080,
            vop1("v_mov_b32", OUT + 1, vgpr(SUM)),
            vop1("v_mov_b32", OUT + 3, int(0)),
        ],
        mubuf("buffer_store_dwordx4", OUT, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// What a thread of [`layer_words`] stores, as the console computes it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the byte is clamped to 0 to 255 before it is cast"
)]
fn layer_expected(thread: u32) -> [u32; 4] {
    let acts = activations(thread);
    let integer = (0..4).fold(MAGIC, |sum, at| dot(LAYER_WEIGHTS[at], acts[at], sum));
    let float = f32::from_bits(integer) + f32::from_bits(bias());
    let byte = if float.is_nan() {
        0
    } else {
        float.round_ties_even().clamp(0.0, 255.0) as u32
    };
    let packed = (OUTPUT_HELD & !0xFF00) | (byte << 8);
    [packed ^ 0x8080_8080, float.to_bits(), integer, 0]
}

/// A layer as the network's programs run one gives every lane the console's
/// integer sum, float sum and packed byte, in console waves of 64 and of 32.
#[test]
fn layers_sum_and_pack_as_the_console() {
    let mut start = vec![0; 4 * THREADS as usize];
    for thread in 0..THREADS {
        let at = 4 * thread as usize;
        start[at..at + 4].copy_from_slice(&activations(thread));
    }
    for wide in [true, false] {
        check(&layer_words(), wide, &start, layer_expected);
    }
}

/// The words of the sub-dword forms of the network's programs, their
/// second dwords as the console's compiler wrote them: the sign-extended
/// high half of the first dword added to the second; the second's bits 8
/// to 15 moved into the top byte of a zeroed dword; the sign-extended top
/// byte of the third shifted up by 8; and the fourth's high half cleared,
/// its low half kept. Each thread stores the four.
fn sub_dword_words() -> Vec<u32> {
    let [a, b, c, d] = [
        ACTIVATIONS,
        ACTIVATIONS + 1,
        ACTIVATIONS + 2,
        ACTIVATIONS + 3,
    ];
    [
        descriptor(Around::Plain),
        vec![vop2("v_lshlrev_b32", PLACE, int(4), 0)],
        mubuf("buffer_load_dwordx4", a, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_add_nc_u32", OUT, 0xF9, b),
            0x060D_0600 | a,
            vop2("v_lshrrev_b32", OUT + 1, 0xF9, b),
            0x0686_0388,
            vop2("v_lshlrev_b32", OUT + 2, 0xF9, c),
            0x0B86_0688,
            vop1("v_mov_b32", OUT + 3, vgpr(d)),
            vop1("v_mov_b32", OUT + 3, 0xF9),
            0x0086_1580,
        ],
        mubuf("buffer_store_dwordx4", OUT, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// What a thread of [`sub_dword_words`] stores.
fn sub_dword_expected(thread: u32) -> [u32; 4] {
    let [a, b, c, d] = activations(thread);
    let high = i32::from(((a >> 16) as u16).cast_signed()).cast_unsigned();
    let top = i32::from(((c >> 24) as u8).cast_signed()).cast_unsigned();
    [
        high.wrapping_add(b),
        ((b >> 8) & 0xFF) << 24,
        top << 8,
        d & 0xFFFF,
    ]
}

/// The sub-dword forms of the network's programs give every lane what the
/// console gives, in console waves of 64 and of 32.
#[test]
fn sub_dword_forms_as_the_console() {
    let mut start = vec![0; 4 * THREADS as usize];
    for thread in 0..THREADS {
        let at = 4 * thread as usize;
        start[at..at + 4].copy_from_slice(&activations(thread));
    }
    for wide in [true, false] {
        check(&sub_dword_words(), wide, &start, sub_dword_expected);
    }
}
