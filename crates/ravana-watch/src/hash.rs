//! The piece hash: 16 bytes per 64 KiB piece of a copy, bit for bit what
//! the card's compare program computes, so the processor can tell whether
//! bytes that came down are the ones the card hashed. Sixty-four lanes of
//! four 32-bit words each take 16 bytes of every 1 KiB row, are mixed
//! together in lane order at the end, and fold to 31 bits for the torn-fetch
//! check.

/// Lanes, one per thread of the card's compare group.
const LANES: usize = 64;

/// Bytes of a row: every lane's 16 bytes.
const ROW: usize = LANES * 16;

/// What each lane's four words start from, before its lane number is added.
const SEEDS: [u32; 4] = [0x9E37_79B9, 0x85EB_CA6B, 0xC2B2_AE35, 0x27D4_EB2F];

/// What each word is multiplied by in a mix.
const MULTIPLIERS: [u32; 4] = [0x0100_0193, 0x9E37_79B1, 0x85EB_CA77, 0xC2B2_AE3D];

/// Mixes `value` into `state`: each word takes the value's word, is
/// multiplied, then takes the next word of the product beside its own
/// shifted right by 15.
fn mix(state: &mut [u32; 4], value: [u32; 4]) {
    let product: [u32; 4] =
        std::array::from_fn(|word| (state[word] ^ value[word]).wrapping_mul(MULTIPLIERS[word]));
    *state = std::array::from_fn(|word| product[(word + 1) % 4] ^ (product[word] >> 15));
}

/// The four little-endian words of 16 bytes.
fn words(bytes: &[u8; 16]) -> [u32; 4] {
    std::array::from_fn(|word| {
        u32::from_le_bytes([
            bytes[word * 4],
            bytes[word * 4 + 1],
            bytes[word * 4 + 2],
            bytes[word * 4 + 3],
        ])
    })
}

/// Lane `lane`'s starting state.
fn seeded(lane: usize) -> [u32; 4] {
    let lane = u32::try_from(lane).unwrap_or(0);
    SEEDS.map(|seed| seed.wrapping_add(lane))
}

/// Mixes the lanes together in order, from lane 0's state.
fn finish(lanes: &[[u32; 4]; LANES]) -> [u32; 4] {
    let mut hash = lanes[0];
    for lane in &lanes[1..] {
        mix(&mut hash, *lane);
    }
    hash
}

/// The hash of `bytes`, one piece or part of one, a multiple of 16 bytes
/// long (a shorter tail is left out, as the card leaves it): lane `t` takes
/// bytes `[16t, 16t + 16)` of every 1 KiB row; a short last row feeds only
/// the lanes it reaches.
pub fn piece(bytes: &[u8]) -> [u32; 4] {
    let mut lanes: [[u32; 4]; LANES] = std::array::from_fn(seeded);
    let (rows, rest) = bytes.as_chunks::<ROW>();
    for row in rows {
        let (chunks, _) = row.as_chunks::<16>();
        for (lane, chunk) in lanes.iter_mut().zip(chunks) {
            mix(lane, words(chunk));
        }
    }
    let (chunks, _) = rest.as_chunks::<16>();
    for (lane, chunk) in lanes.iter_mut().zip(chunks) {
        mix(lane, words(chunk));
    }
    finish(&lanes)
}

/// [`piece`] with the lanes kept word by word, so the processor mixes
/// eight lanes in one instruction: the same result for every length.
pub fn piece_wide(bytes: &[u8]) -> [u32; 4] {
    let mut state: [[u32; LANES]; 4] =
        std::array::from_fn(|word| std::array::from_fn(|lane| seeded(lane)[word]));
    let (rows, rest) = bytes.as_chunks::<ROW>();
    for row in rows {
        mix_row(&mut state, row, LANES);
    }
    if !rest.is_empty() {
        let mut row = [0_u8; ROW];
        row[..rest.len()].copy_from_slice(rest);
        mix_row(&mut state, &row, rest.len() / 16);
    }
    let lanes: [[u32; 4]; LANES] =
        std::array::from_fn(|lane| std::array::from_fn(|word| state[word][lane]));
    finish(&lanes)
}

/// Mixes one row into the first `reached` lanes of `state`, word by word.
fn mix_row(state: &mut [[u32; LANES]; 4], row: &[u8; ROW], reached: usize) {
    let mut values = [[0_u32; LANES]; 4];
    for (lane, chunk) in row.as_chunks::<16>().0.iter().enumerate() {
        let value = words(chunk);
        for word in 0..4 {
            values[word][lane] = value[word];
        }
    }
    let mut product = [[0_u32; LANES]; 4];
    for word in 0..4 {
        for lane in 0..LANES {
            product[word][lane] =
                (state[word][lane] ^ values[word][lane]).wrapping_mul(MULTIPLIERS[word]);
        }
    }
    for word in 0..4 {
        for lane in 0..reached {
            state[word][lane] = product[(word + 1) % 4][lane] ^ (product[word][lane] >> 15);
        }
    }
}

/// The 31 bits of a hash the card's compare stores beside its flag:
/// `h0 xor 3·h1 xor 5·h2 xor 7·h3`, wrapping.
pub fn fold(hash: [u32; 4]) -> u32 {
    (hash[0] ^ hash[1].wrapping_mul(3) ^ hash[2].wrapping_mul(5) ^ hash[3].wrapping_mul(7))
        & 0x7FFF_FFFF
}

#[cfg(test)]
mod tests {
    use super::{fold, piece, piece_wide};

    /// Bytes `len` long, of a pattern that repeats rarely.
    fn pattern(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state.to_le_bytes()[0]
            })
            .collect()
    }

    /// The word-by-word form gives the plain form's hash for every length
    /// a multiple of 16 up to a whole piece, and short tails are left out.
    #[test]
    fn both_forms_agree() {
        let bytes = pattern(65_536, 7);
        for len in (0..=65_536).step_by(16) {
            assert_eq!(piece(&bytes[..len]), piece_wide(&bytes[..len]), "{len}");
        }
        assert_eq!(piece(&bytes[..1_040]), piece(&bytes[..1_047]));
        assert_eq!(piece_wide(&bytes[..1_040]), piece_wide(&bytes[..1_047]));
    }

    /// Fixed vectors, which the card's compare program must give too: no
    /// bytes leave the seeded lanes mixed in order; zeros, a counting
    /// pattern and one changed byte give the hashes pinned here.
    #[test]
    fn vectors() {
        let mut fresh = [0x9E37_79B9_u32, 0x85EB_CA6B, 0xC2B2_AE35, 0x27D4_EB2F];
        for lane in 1..64_u32 {
            super::mix(
                &mut fresh,
                [
                    0x9E37_79B9_u32.wrapping_add(lane),
                    0x85EB_CA6B_u32.wrapping_add(lane),
                    0xC2B2_AE35_u32.wrapping_add(lane),
                    0x27D4_EB2F_u32.wrapping_add(lane),
                ],
            );
        }
        assert_eq!(piece(&[]), fresh);
        let zeros = vec![0_u8; 65_536];
        let counting: Vec<u8> = (0..65_536_u32)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        let mut one = zeros.clone();
        one[40_000] = 1;
        let pinned: [(&[u8], [u32; 4], u32); 4] = [
            (
                &zeros,
                [0x4BF7_1437, 0x40D9_861B, 0x38B2_2B11, 0xCF68_DB9C],
                0x39DF_5077,
            ),
            (
                &counting[..1_024],
                [0x62AE_CDB3, 0xE816_D906, 0x6D1B_4693, 0x5624_1085],
                0x219E_55DD,
            ),
            (
                &counting,
                [0x076F_5066, 0x418F_A1AD, 0xD29E_2081, 0x9A3F_224B],
                0x696E_E7E9,
            ),
            (
                &one,
                [0x9036_5D26, 0x104C_76D7, 0xD1BC_CACD, 0x5139_DD88],
                0x00E9_C11A,
            ),
        ];
        for (bytes, hash, folded) in pinned {
            assert_eq!(piece(bytes), hash);
            assert_eq!(piece_wide(bytes), hash);
            assert_eq!(fold(hash), folded);
        }
        assert_ne!(piece(&one), piece(&zeros));
    }
}
