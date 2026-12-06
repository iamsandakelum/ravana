//! `CityHash64`, version 1.1: the hash the title names the compact
//! descriptions of its pipelines' fixed-function states by, which its
//! shader pack keeps in place of the descriptions.

/// The first of the hash's constants.
const K0: u64 = 0xC3A5_C85C_97CB_3127;

/// The second.
const K1: u64 = 0xB492_B66F_BE98_F273;

/// The third.
const K2: u64 = 0x9AE1_6A3B_2F90_404F;

/// The multiplier that folds 128 bits into 64.
const FOLD: u64 = 0x9DDF_EA08_EB38_2D69;

/// The eight bytes of `bytes` from `at`, little-endian.
fn word(bytes: &[u8], at: usize) -> u64 {
    let mut eight = [0_u8; 8];
    eight.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(eight)
}

/// The four bytes of `bytes` from `at`, little-endian, widened.
fn half(bytes: &[u8], at: usize) -> u64 {
    let mut four = [0_u8; 4];
    four.copy_from_slice(&bytes[at..at + 4]);
    u64::from(u32::from_le_bytes(four))
}

/// `value` with its top 17 bits folded into the rest.
const fn shift_mix(value: u64) -> u64 {
    value ^ (value >> 47)
}

/// Two words mixed by `mul`.
const fn mix(u: u64, v: u64, mul: u64) -> u64 {
    let a = shift_mix((u ^ v).wrapping_mul(mul));
    let b = shift_mix((v ^ a).wrapping_mul(mul));
    b.wrapping_mul(mul)
}

/// The length as a word.
fn length(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

/// The hash of up to 16 bytes.
fn up_to_16(bytes: &[u8]) -> u64 {
    let len = bytes.len();
    let mul = K2.wrapping_add(length(bytes).wrapping_mul(2));
    if len >= 8 {
        let a = word(bytes, 0).wrapping_add(K2);
        let b = word(bytes, len - 8);
        let c = b.rotate_right(37).wrapping_mul(mul).wrapping_add(a);
        let d = a.rotate_right(25).wrapping_add(b).wrapping_mul(mul);
        return mix(c, d, mul);
    }
    if len >= 4 {
        let a = half(bytes, 0);
        return mix(
            length(bytes).wrapping_add(a << 3),
            half(bytes, len - 4),
            mul,
        );
    }
    if len > 0 {
        let y = u64::from(bytes[0]) + (u64::from(bytes[len >> 1]) << 8);
        let z = length(bytes) + (u64::from(bytes[len - 1]) << 2);
        return shift_mix(y.wrapping_mul(K2) ^ z.wrapping_mul(K0)).wrapping_mul(K2);
    }
    K2
}

/// The hash of 17 to 32 bytes.
fn up_to_32(bytes: &[u8]) -> u64 {
    let len = bytes.len();
    let mul = K2.wrapping_add(length(bytes).wrapping_mul(2));
    let a = word(bytes, 0).wrapping_mul(K1);
    let b = word(bytes, 8);
    let c = word(bytes, len - 8).wrapping_mul(mul);
    let d = word(bytes, len - 16).wrapping_mul(K2);
    mix(
        a.wrapping_add(b)
            .rotate_right(43)
            .wrapping_add(c.rotate_right(30))
            .wrapping_add(d),
        a.wrapping_add(b.wrapping_add(K2).rotate_right(18))
            .wrapping_add(c),
        mul,
    )
}

/// The hash of 33 to 64 bytes.
#[expect(
    clippy::many_single_char_names,
    reason = "the hash is written in its own letters"
)]
fn up_to_64(bytes: &[u8]) -> u64 {
    let len = bytes.len();
    let mul = K2.wrapping_add(length(bytes).wrapping_mul(2));
    let a = word(bytes, 0).wrapping_mul(K2);
    let b = word(bytes, 8);
    let c = word(bytes, len - 24);
    let d = word(bytes, len - 32);
    let e = word(bytes, 16).wrapping_mul(K2);
    let f = word(bytes, 24).wrapping_mul(9);
    let g = word(bytes, len - 8);
    let h = word(bytes, len - 16).wrapping_mul(mul);
    let u = a
        .wrapping_add(g)
        .rotate_right(43)
        .wrapping_add(b.rotate_right(30).wrapping_add(c).wrapping_mul(9));
    let v = (a.wrapping_add(g) ^ d).wrapping_add(f).wrapping_add(1);
    let w = u
        .wrapping_add(v)
        .wrapping_mul(mul)
        .swap_bytes()
        .wrapping_add(h);
    let x = e.wrapping_add(f).rotate_right(42).wrapping_add(c);
    let y = v
        .wrapping_add(w)
        .wrapping_mul(mul)
        .swap_bytes()
        .wrapping_add(g)
        .wrapping_mul(mul);
    let z = e.wrapping_add(f).wrapping_add(c);
    let a = x
        .wrapping_add(z)
        .wrapping_mul(mul)
        .wrapping_add(y)
        .swap_bytes()
        .wrapping_add(b);
    let b = shift_mix(
        z.wrapping_add(a)
            .wrapping_mul(mul)
            .wrapping_add(d)
            .wrapping_add(h),
    )
    .wrapping_mul(mul);
    b.wrapping_add(x)
}

/// The pair of words 32 bytes at `at` of `bytes` give with seeds `a` and
/// `b`.
#[expect(
    clippy::many_single_char_names,
    reason = "the hash is written in its own letters"
)]
fn seeded(bytes: &[u8], at: usize, a: u64, b: u64) -> (u64, u64) {
    let [w, x, y, z] = [0, 8, 16, 24].map(|offset| word(bytes, at + offset));
    let a = a.wrapping_add(w);
    let b = b.wrapping_add(a).wrapping_add(z).rotate_right(21);
    let c = a;
    let a = a.wrapping_add(x).wrapping_add(y);
    let b = b.wrapping_add(a.rotate_right(44));
    (a.wrapping_add(z), b.wrapping_add(c))
}

/// The hash of `bytes`.
#[expect(
    clippy::many_single_char_names,
    reason = "the hash is written in its own letters"
)]
pub fn city64(bytes: &[u8]) -> u64 {
    let len = bytes.len();
    if len <= 16 {
        return up_to_16(bytes);
    }
    if len <= 32 {
        return up_to_32(bytes);
    }
    if len <= 64 {
        return up_to_64(bytes);
    }
    let mut x = word(bytes, len - 40);
    let mut y = word(bytes, len - 16).wrapping_add(word(bytes, len - 56));
    let mut z = mix(
        word(bytes, len - 48).wrapping_add(length(bytes)),
        word(bytes, len - 24),
        FOLD,
    );
    let mut v = seeded(bytes, len - 64, length(bytes), z);
    let mut w = seeded(bytes, len - 32, y.wrapping_add(K1), x);
    x = x.wrapping_mul(K1).wrapping_add(word(bytes, 0));
    let mut at = 0;
    let mut left = (len - 1) & !63;
    while left != 0 {
        x = x
            .wrapping_add(y)
            .wrapping_add(v.0)
            .wrapping_add(word(bytes, at + 8))
            .rotate_right(37)
            .wrapping_mul(K1);
        y = y
            .wrapping_add(v.1)
            .wrapping_add(word(bytes, at + 48))
            .rotate_right(42)
            .wrapping_mul(K1);
        x ^= w.1;
        y = y.wrapping_add(v.0).wrapping_add(word(bytes, at + 40));
        z = z.wrapping_add(w.0).rotate_right(33).wrapping_mul(K1);
        v = seeded(bytes, at, v.1.wrapping_mul(K1), x.wrapping_add(w.0));
        w = seeded(
            bytes,
            at + 32,
            z.wrapping_add(w.1),
            y.wrapping_add(word(bytes, at + 16)),
        );
        std::mem::swap(&mut z, &mut x);
        at += 64;
        left -= 64;
    }
    mix(
        mix(v.0, w.0, FOLD)
            .wrapping_add(shift_mix(y).wrapping_mul(K1))
            .wrapping_add(z),
        mix(v.1, w.1, FOLD).wrapping_add(x),
        FOLD,
    )
}

#[cfg(test)]
mod tests {
    use super::city64;

    /// The hash of nothing is the third constant, and every length's path
    /// gives a hash of its own.
    #[test]
    fn lengths_take_their_paths() {
        assert_eq!(city64(b""), 0x9AE1_6A3B_2F90_404F);
        let bytes: Vec<u8> = (0..=200_u8).collect();
        let hashes: Vec<u64> = [1, 3, 4, 8, 16, 17, 24, 32, 33, 64, 65, 68, 128, 129, 200]
            .iter()
            .map(|&len| city64(&bytes[..len]))
            .collect();
        for (place, hash) in hashes.iter().enumerate() {
            assert!(!hashes[..place].contains(hash));
        }
    }
}
