//! The tests of buffer formats decoded in the program. The quotient of a
//! normalized code must be the float nearest it for every code of every
//! width the formats have but 11 bits, which is refused. On WARP and on
//! the card, every lane must store what a `tbuffer` load of each family
//! gives of its element of a raw buffer in the host's heap, at an offset
//! within a dword for the narrow ones: normalized, scaled, integer and
//! float channels, channels the format lacks, and halves.

use ravana_d3d::BufferView;

use super::card::{
    HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, lowered,
    table_program, validated_with,
};
use super::options::{HostFacts, LowerSwitches};
use crate::encode::{int, mtbuf, sop1, vop2};
use crate::native::ResourceKind;

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The user data: the table's start in the heap, in bytes of console
/// descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The SGPRs the buffer's descriptor is loaded into.
const DESCRIPTOR: u32 = 16;

/// The VGPR a lane's byte is made in.
const BYTE: u32 = 14;

/// The code of the null scalar offset.
const NULL: u32 = 125;

/// What a model of a channel is: unorm, snorm, uscaled, sscaled, uint,
/// sint or float.
const KINDS: [&str; 7] = [
    "unorm", "snorm", "uscaled", "sscaled", "uint", "sint", "float",
];

/// The families: first number, channel widths from the low bits, and how
/// many kinds, which start at unorm, or at uint for 32-bit channels.
const FAMILIES: [(u8, &[u32], usize); 14] = [
    (1, &[8], 6),
    (7, &[16], 7),
    (14, &[8, 8], 6),
    (20, &[32], 3),
    (23, &[16, 16], 7),
    (30, &[11, 11, 10], 7),
    (37, &[10, 11, 11], 7),
    (44, &[2, 10, 10, 10], 6),
    (50, &[10, 10, 10, 2], 6),
    (56, &[8, 8, 8, 8], 6),
    (62, &[32, 32], 3),
    (65, &[16, 16, 16, 16], 7),
    (72, &[32, 32, 32], 3),
    (75, &[32, 32, 32, 32], 3),
];

/// The widths and kind of format `number`.
fn format(number: u8) -> (&'static [u32], &'static str) {
    FAMILIES
        .iter()
        .find_map(|&(first, widths, kinds)| {
            let at = usize::from(number.checked_sub(first)?);
            (at < kinds).then(|| {
                let kind = if kinds == 3 { KINDS[4 + at] } else { KINDS[at] };
                (widths, kind)
            })
        })
        .unwrap()
}

/// The float nearest `code / (2^bits - 1)`, the quotient's binary
/// expansion repeating every `bits` bits and so never a tie.
#[expect(clippy::cast_possible_truncation, reason = "the nearest float")]
fn nearest(code: u32, bits: u32) -> f32 {
    (f64::from(code) / f64::from((1_u32 << bits) - 1)) as f32
}

/// The lowering's quotient: 32 fraction bits, rounded up to 24
/// significant bits where the highest dropped is set, then scaled.
fn quotient(code: u32, bits: u32) -> f32 {
    let divisor = (1_u64 << bits) - 1;
    let whole = (1_u64 << 32) / divisor;
    let rest = (1_u64 << 32) % divisor;
    let fraction = u64::from(code) * whole + u64::from(code) * rest / divisor;
    let fraction = u32::try_from(fraction).unwrap();
    let leading = fraction.leading_zeros();
    let shift = 8_u32.saturating_sub(leading);
    let round = if shift > 0 {
        (fraction >> (shift - 1)) & 1
    } else {
        0
    };
    let rounded = (fraction >> shift) + round;
    exact(rounded) * f32::from_bits((95 + shift) << 23)
}

/// The float of `value`, at most 2^24 and so exactly.
#[expect(clippy::cast_precision_loss, reason = "at most 2^24, exact")]
fn exact(value: u32) -> f32 {
    assert!(value <= 1 << 24);
    value as f32
}

/// The float of the half `bits`, exactly, denormals, infinities and NaNs
/// included.
fn widened(bits: u32) -> u32 {
    let sign = (bits & 0x8000) << 16;
    let exponent = (bits >> 10) & 0x1F;
    let mantissa = bits & 0x3FF;
    match (exponent, mantissa) {
        (0, 0) => sign,
        (0, _) => {
            let value = f32::from(u16::try_from(mantissa).unwrap()) * f32::from_bits(103 << 23);
            sign | value.to_bits()
        }
        (31, _) => sign | 0x7F80_0000 | (mantissa << 13),
        _ => sign | ((exponent + 112) << 23) | (mantissa << 13),
    }
}

/// What the model gives channel `channel` of the element of format
/// `number` whose bits from its first byte are `words`.
fn channel(words: &[u32], number: u8, channel: usize) -> u32 {
    let (widths, kind) = format(number);
    let Some(&width) = widths.get(channel) else {
        return match (channel, kind) {
            (3, "uint" | "sint") => 1,
            (3, _) => 1.0_f32.to_bits(),
            _ => 0,
        };
    };
    let low: u32 = widths[..channel].iter().sum();
    let word = words[usize::try_from(low / 32).unwrap()] >> (low % 32);
    let field = if width == 32 {
        word
    } else {
        word & ((1 << width) - 1)
    };
    let signed = if width == 32 {
        field.cast_signed()
    } else {
        (field.cast_signed() << (32 - width)) >> (32 - width)
    };
    match kind {
        "uint" => field,
        "sint" => signed.cast_unsigned(),
        "uscaled" => exact(field).to_bits(),
        "sscaled" => {
            let magnitude = exact(signed.unsigned_abs());
            (if signed < 0 { -magnitude } else { magnitude }).to_bits()
        }
        "unorm" => nearest(field, width).to_bits(),
        "snorm" => {
            let largest = (1_i32 << (width - 1)) - 1;
            if signed >= largest {
                1.0_f32.to_bits()
            } else if signed <= -largest {
                (-1.0_f32).to_bits()
            } else {
                let magnitude = nearest(signed.unsigned_abs(), width - 1);
                let value = if signed < 0 { -magnitude } else { magnitude };
                value.to_bits()
            }
        }
        _ => match width {
            32 => field,
            16 => widened(field),
            _ => widened(field << (16 - width - 1)),
        },
    }
}

/// The lanes' elements, four dwords each: zeros, ones, the edges of
/// 16-bit and 8-bit codes, halves of every class, then a scramble.
fn elements() -> Vec<[u32; 4]> {
    let mut state = 0x9E37_79B9_u32;
    (0..LANES)
        .map(|lane| match lane {
            0 => [0; 4],
            1 => [u32::MAX; 4],
            2 => [0x7FFF_8000, 0x8001_7FFE, 0x0001_FFFF, 0x4000_C000],
            3 => [0x7F80_817F, 0xFF01_00FE, 0x8180_7F7E, 0x0102_FDFE],
            4 => [0x3C00_BC00, 0x7C00_FC00, 0x0001_8001, 0x03FF_7BFF],
            _ => [0; 4].map(|_: u32| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state
            }),
        })
        .collect()
}

/// The words loading the buffer's descriptor and making a lane's byte, 16
/// a lane.
fn prologue() -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        crate::encode::smem("s_load_dwordx4", DESCRIPTOR, ADDRESS, 0).to_vec(),
        vec![vop2("v_lshlrev_b32", BYTE, int(4), LOADED + 1)],
    ]
    .concat()
}

/// The `tbuffer` load of `count` channels, halves where `d16`, of format
/// `number` at the lane's byte plus `offset`, into the stored VGPRs.
fn load(number: u8, count: u8, offset: u32, d16: bool) -> [u32; 2] {
    let width = ["x", "xy", "xyz", "xyzw"][usize::from(count - 1)];
    let name = format!(
        "tbuffer_load_format_{}{width}",
        if d16 { "d16_" } else { "" }
    );
    mtbuf(
        &name,
        [STORED, BYTE, DESCRIPTOR, NULL],
        u32::from(number),
        offset,
    )
}

/// Checks that every lane's load of `count` channels of format `number`
/// at `offset` bytes into its element, halves where `d16`, stores what the
/// model gives.
fn check(number: u8, count: u8, offset: u32, d16: bool) {
    let elements = elements();
    let dwords: Vec<u32> = elements.iter().flatten().copied().collect();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Buffer(BufferView::Raw, &dwords),
    }];
    let body = [prologue(), load(number, count, offset, d16).to_vec()].concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        for (lane, got) in ran.iter().enumerate() {
            let element = elements[lane];
            let bytes: Vec<u8> = element.iter().flat_map(|word| word.to_le_bytes()).collect();
            let start = usize::try_from(offset).unwrap();
            let mut shifted = [0_u8; 16];
            shifted[..16 - start].copy_from_slice(&bytes[start..]);
            let words: Vec<u32> = shifted
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| u32::from_le_bytes(*chunk))
                .collect();
            let channels: Vec<u32> = (0..usize::from(count))
                .map(|index| channel(&words, number, index))
                .collect();
            let mut want: Vec<u32> = if d16 {
                let halves: Vec<u32> = (0..usize::from(count))
                    .map(|index| half_channel(&words, number, index))
                    .collect();
                halves
                    .chunks(2)
                    .map(|pair| pair[0] | pair.get(1).map_or(0, |&high| high << 16))
                    .collect()
            } else {
                channels
            };
            want.resize(4, 0);
            let agree = got
                .iter()
                .zip(&want)
                .all(|(&got, &want)| if d16 { got == want } else { agrees(got, want) });
            assert!(
                agree,
                "format {number}, lane {lane}: {got:x?} against {want:x?}"
            );
        }
    }
}

/// Whether `got` is `want`, or WARP's canonical NaN where `want` is a NaN:
/// WARP widens a NaN half to that NaN, where the card and the console keep
/// its sign and payload.
const fn agrees(got: u32, want: u32) -> bool {
    let nan = want & 0x7F80_0000 == 0x7F80_0000 && want & 0x7F_FFFF != 0;
    got == want || (nan && got == 0x7FFF_FFFF)
}

/// What the model gives channel `channel` of the element of format
/// `number` whose bits from its first byte are `words`, as a half: an
/// integer's low bits, a half or smaller float's own bits, any other
/// narrowed.
fn half_channel(words: &[u32], number: u8, channel: usize) -> u32 {
    let (widths, kind) = format(number);
    match (widths.get(channel), kind) {
        (None, "uint" | "sint") => self::channel(words, number, channel),
        (None, _) if channel == 3 => 0x3C00,
        (None, _) => 0,
        (Some(_), "uint" | "sint") => self::channel(words, number, channel) & 0xFFFF,
        (Some(&width), "float") if width <= 16 => {
            let low: u32 = widths[..channel].iter().sum();
            let field =
                (words[usize::try_from(low / 32).unwrap()] >> (low % 32)) & ((1 << width) - 1);
            if width == 16 {
                field
            } else {
                field << (16 - width - 1)
            }
        }
        _ => narrowed(self::channel(words, number, channel)),
    }
}

/// The half of the float `bits`, for floats a half holds exactly,
/// denormal halves included.
fn narrowed(bits: u32) -> u32 {
    let sign = (bits >> 16) & 0x8000;
    let exponent = (bits >> 23) & 0xFF;
    let mantissa = bits & 0x7F_FFFF;
    match exponent {
        0 => sign,
        255 => sign | 0x7C00 | (mantissa >> 13),
        103..=112 => sign | ((mantissa | 0x80_0000) >> (126 - exponent)),
        _ => sign | ((exponent - 112) << 10) | (mantissa >> 13),
    }
}

/// The quotient's float form gives the nearest float for every code of
/// every width the normalized channels divide by, but 11 bits.
#[test]
fn quotients_are_the_nearest_floats() {
    for bits in (2..=10).chain(13..=16) {
        for code in 1..(1_u32 << bits) - 1 {
            assert_eq!(
                quotient(code, bits).to_bits(),
                nearest(code, bits).to_bits(),
                "{code} over {bits} bits"
            );
        }
    }
}

/// Loads of the 16-bit pairs in every kind, their missing channels, and as
/// halves.
#[test]
fn decodes_pairs_of_sixteen_bits() {
    for number in 23..=29 {
        check(number, 2, 0, false);
    }
    check(24, 4, 0, false);
    check(29, 2, 0, true);
    check(27, 2, 0, true);
}

/// Loads of 8-bit channels, single at an odd byte, paired at a half dword
/// and four in a dword; of 16-bit singles at a half dword and fours.
#[test]
fn decodes_bytes_and_shorts() {
    for number in 1..=6 {
        check(number, 1, 3, false);
    }
    check(14, 2, 2, false);
    check(19, 2, 2, false);
    for number in 56..=61 {
        check(number, 4, 0, false);
    }
    check(7, 1, 2, false);
    check(13, 1, 2, false);
    check(65, 4, 0, false);
    check(71, 4, 0, false);
}

/// Loads of packed 11- and 10-bit floats, 10-bit and 2-bit channels, and
/// 32-bit channels of one to four dwords.
#[test]
fn decodes_packed_and_wide_formats() {
    check(36, 3, 0, false);
    check(43, 3, 0, false);
    for number in [44, 45, 48, 50, 51, 55] {
        check(number, 4, 0, false);
    }
    for (number, count) in [(20, 1), (21, 1), (22, 1), (64, 2), (74, 3), (77, 4)] {
        check(number, count, 0, false);
    }
}

/// What formatted loads refuse, by reason: a format field naming none, an
/// 11-bit normalized channel, and a load by index.
#[test]
fn refuses_formats_it_cannot_take() {
    let [head, tail] = load(24, 2, 0, false);
    let cases = [
        (
            [(head & !(0x7F << 19)) | (78 << 19), tail],
            "a buffer format",
        ),
        (load(30, 3, 0, false), "an 11-bit normalized channel"),
        ([head | (1 << 13), tail], "a typed-format load by index"),
    ];
    for (access, reason) in cases {
        let body = [prologue(), access.to_vec()].concat();
        let words = lane_program(&body, &[STORED], None);
        let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
        let refusal = lowered(&native, false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}
