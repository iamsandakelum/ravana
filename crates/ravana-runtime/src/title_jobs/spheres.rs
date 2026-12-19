//! The spheres around a point, in the place of the game's
//! `choose(numbers, distances, count, spheres, first, end, point) ->
//! count`. A record of spheres keeps their count and four arrays, the
//! centres' x, y and z and the squared radii, eight spheres to a block.
//! In each block from `first` to `end` a sphere is chosen where its
//! number, eight a block and one a lane, is below the count as signed
//! words, and its squared radius is at least the point's squared distance
//! from its centre: `dx * dx` rounded, then `dy * dy` and `dz * dz` each
//! added with one rounding, as the game's fused multiply-adds; a distance
//! or a radius that is not a number chooses nothing. A block's chosen
//! spheres are written packed at place `count` of `numbers` and
//! `distances`, their numbers and squared distances, and the count goes up
//! by them. The game writes all eight places of every block, those past
//! the chosen ones zeros; Ravana's writes nothing for a block of nothing
//! chosen, as both of the game's callers read only the places below the
//! count.

use std::arch::x86_64::{
    __m256, __m256i, _CMP_LE_OS, _mm_cvtsi64_si128, _mm256_add_epi32, _mm256_and_ps,
    _mm256_and_si256, _mm256_castps_si256, _mm256_castsi256_ps, _mm256_cmp_ps, _mm256_cmpgt_epi32,
    _mm256_cvtepu8_epi32, _mm256_fmadd_ps, _mm256_loadu_ps, _mm256_movemask_ps, _mm256_mul_ps,
    _mm256_or_si256, _mm256_permutevar8x32_epi32, _mm256_permutevar8x32_ps, _mm256_set1_epi32,
    _mm256_set1_ps, _mm256_setr_epi32, _mm256_storeu_ps, _mm256_storeu_si256, _mm256_sub_ps,
};

use super::{pointer, word};

/// Where a record counts its spheres, a signed word.
const COUNT_AT: usize = 0;

/// Where a record keeps the addresses of its arrays: the centres' x, y
/// and z, then the squared radii.
const ARRAYS_AT: [usize; 4] = [0x8, 0x10, 0x18, 0x20];

/// The spheres of a block, one a lane.
const LANES: u32 = 8;

/// The bytes of a block of one array.
const BLOCK_BYTES: usize = 32;

/// The bytes of a float of the point and of a place of an output array.
const PLACE_BYTES: usize = 4;

/// For each mask of a block's lanes chosen, the lanes it sets in order,
/// then its lowest clear lane in every place left: the order the game's
/// own table packs a block in, so the places past the chosen ones take a
/// lane chosen in none and hold zeros.
#[derive(Debug)]
#[repr(align(64))]
struct Order([[u8; 8]; 256]);

/// The packing order of every mask.
static ORDER: Order = Order(order());

/// The rows of [`ORDER`].
const fn order() -> [[u8; 8]; 256] {
    let mut rows = [[0_u8; 8]; 256];
    let mut mask = 0_usize;
    while mask < 256 {
        let mut clear = 0_u8;
        while clear < 8 && (mask >> clear) & 1 == 1 {
            clear += 1;
        }
        let mut row = [clear; 8];
        let mut lane = 0_u8;
        let mut filled = 0_usize;
        while lane < 8 {
            if (mask >> lane) & 1 == 1 {
                row[filled] = lane;
                filled += 1;
            }
            lane += 1;
        }
        rows[mask] = row;
        mask += 1;
    }
    rows
}

/// The two arrays chosen spheres are written to.
#[derive(Debug, Clone, Copy)]
struct Out {
    /// The spheres' numbers, four bytes each.
    numbers: usize,
    /// Their squared distances, four bytes each.
    distances: usize,
}

/// A record's arrays and count and the point, read once a call.
#[derive(Debug, Clone, Copy)]
struct Pass {
    /// The addresses of the centres' x, y and z and of the squared radii.
    arrays: [usize; 4],
    /// The count, in every lane.
    count: __m256i,
    /// The point's x, y and z, each in every lane.
    point: [__m256; 3],
}

impl Pass {
    /// The pass over the record at `spheres` around the three floats at
    /// `point`.
    ///
    /// # Safety
    ///
    /// `spheres` is a record of the game's and `point` three floats.
    #[target_feature(enable = "avx2")]
    unsafe fn new(spheres: usize, point: usize) -> Self {
        let mut arrays = [0; 4];
        for (array, at) in arrays.iter_mut().zip(ARRAYS_AT) {
            *array = unsafe { pointer(spheres + at) };
        }
        let mut axes = [_mm256_set1_ps(0.0); 3];
        for (axis, lanes) in axes.iter_mut().enumerate() {
            let value = f32::from_bits(unsafe { word(point + axis * PLACE_BYTES) });
            *lanes = _mm256_set1_ps(value);
        }
        let count = unsafe { word(spheres + COUNT_AT) };
        Self {
            arrays,
            count: _mm256_set1_epi32(count.cast_signed()),
            point: axes,
        }
    }

    /// The lanes of block `block` chosen, all ones in each, and the
    /// squared distances of its eight spheres from the point, `numbers`
    /// holding the spheres' numbers.
    ///
    /// # Safety
    ///
    /// The record's arrays hold block `block`.
    #[target_feature(enable = "avx2,fma")]
    unsafe fn block(&self, block: u32, numbers: __m256i) -> (__m256, __m256) {
        let at = block as usize * BLOCK_BYTES;
        let [x, y, z, radii] = self.arrays;
        let dx = _mm256_sub_ps(unsafe { floats(x + at) }, self.point[0]);
        let dy = _mm256_sub_ps(unsafe { floats(y + at) }, self.point[1]);
        let dz = _mm256_sub_ps(unsafe { floats(z + at) }, self.point[2]);
        let squared = _mm256_fmadd_ps(dz, dz, _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx)));
        let inside = _mm256_cmp_ps::<_CMP_LE_OS>(squared, unsafe { floats(radii + at) });
        let counted = _mm256_castsi256_ps(_mm256_cmpgt_epi32(self.count, numbers));
        (_mm256_and_ps(inside, counted), squared)
    }
}

/// The eight floats at `at`.
///
/// # Safety
///
/// The 32 bytes at `at` can be read.
#[target_feature(enable = "avx2")]
unsafe fn floats(at: usize) -> __m256 {
    unsafe { _mm256_loadu_ps(std::ptr::with_exposed_provenance(at)) }
}

/// Writes the eight words `value` at `at`.
///
/// # Safety
///
/// The 32 bytes at `at` can be written.
#[target_feature(enable = "avx2")]
unsafe fn put_words(at: usize, value: __m256i) {
    unsafe { _mm256_storeu_si256(std::ptr::with_exposed_provenance_mut(at), value) };
}

/// Writes the eight floats `value` at `at`.
///
/// # Safety
///
/// The 32 bytes at `at` can be written.
#[target_feature(enable = "avx2")]
unsafe fn put_floats(at: usize, value: __m256) {
    unsafe { _mm256_storeu_ps(std::ptr::with_exposed_provenance_mut(at), value) };
}

/// The numbers of block `block`'s spheres, one a lane, wrapping as the
/// game's words do.
#[target_feature(enable = "avx2")]
fn numbers_of(block: u32) -> __m256i {
    let first = _mm256_set1_epi32(block.wrapping_mul(LANES).cast_signed());
    _mm256_or_si256(first, _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7))
}

/// Writes the lanes `chosen` sets of a block's `numbers` and squared
/// `distances` at place `count` of `out`, packed in [`ORDER`], all eight
/// places, and gives the count with them; a block of nothing chosen
/// writes nothing.
///
/// # Safety
///
/// Each of `out`'s arrays has eight places from `count` that can be
/// written.
#[target_feature(enable = "avx2,popcnt")]
unsafe fn pack(out: Out, count: u32, numbers: __m256i, distances: __m256, chosen: __m256) -> u32 {
    let mask = _mm256_movemask_ps(chosen).cast_unsigned();
    if mask == 0 {
        return count;
    }
    let row = i64::from_le_bytes(ORDER.0[mask as usize & 0xFF]);
    let order = _mm256_cvtepu8_epi32(_mm_cvtsi64_si128(row));
    let numbers = _mm256_and_si256(numbers, _mm256_castps_si256(chosen));
    let numbers = _mm256_permutevar8x32_epi32(numbers, order);
    let distances = _mm256_permutevar8x32_ps(_mm256_and_ps(distances, chosen), order);
    let at = count as usize * PLACE_BYTES;
    unsafe { put_words(out.numbers + at, numbers) };
    unsafe { put_floats(out.distances + at, distances) };
    count.wrapping_add(mask.count_ones())
}

/// Packs blocks `first` to `end` of `pass`'s record into `out` from place
/// `count`, block by block, and gives the count with them.
///
/// # Safety
///
/// The record's arrays hold the blocks, and each of `out`'s arrays has
/// eight places that can be written from each count reached.
#[inline]
#[target_feature(enable = "avx2,fma,popcnt")]
unsafe fn run(pass: &Pass, out: Out, count: u32, first: u32, end: u32) -> u32 {
    let step = _mm256_set1_epi32(LANES.cast_signed());
    let mut numbers = numbers_of(first);
    let mut count = count;
    for block in first..end {
        let (chosen, distances) = unsafe { pass.block(block, numbers) };
        count = unsafe { pack(out, count, numbers, distances, chosen) };
        numbers = _mm256_add_epi32(numbers, step);
    }
    count
}

/// [`choose`] for the one block `block`.
///
/// # Safety
///
/// As [`choose`]'s.
#[inline]
#[target_feature(enable = "avx2,fma,popcnt")]
unsafe fn one(out: Out, count: u32, spheres: usize, block: u32, point: usize) -> u32 {
    let pass = unsafe { Pass::new(spheres, point) };
    unsafe { run(&pass, out, count, block, block + 1) }
}

/// [`choose`] for the two blocks from `first`, apart from it so that its
/// one-block calls keep a short prologue.
///
/// # Safety
///
/// As [`choose`]'s.
#[inline(never)]
#[target_feature(enable = "avx2,fma,popcnt")]
unsafe fn two(out: Out, count: u32, spheres: usize, first: u32, point: usize) -> u32 {
    let pass = unsafe { Pass::new(spheres, point) };
    unsafe { run(&pass, out, count, first, first + 2) }
}

/// [`choose`] for three blocks or more, from `first` to `end`, apart from
/// it as [`two`] is.
///
/// # Safety
///
/// As [`choose`]'s.
#[inline(never)]
#[target_feature(enable = "avx2,fma,popcnt")]
unsafe fn many(out: Out, count: u32, spheres: usize, first: u32, end: u32, point: usize) -> u32 {
    let pass = unsafe { Pass::new(spheres, point) };
    unsafe { run(&pass, out, count, first, end) }
}

/// In the place of the game's `choose(numbers, distances, count, spheres,
/// first, end, point)`: the spheres of blocks `first` to `end` of the
/// record at `spheres` that hold the point at `point`, their numbers and
/// squared distances packed from place `count` on, and the count with
/// them. A range of no blocks reads nothing and gives `count`.
///
/// # Safety
///
/// As the game's: `spheres` is a record of the game's whose arrays hold
/// the blocks, `point` three floats, and each of the arrays at `numbers`
/// and `distances` has eight places that can be written from each count
/// reached.
#[target_feature(enable = "avx2,fma,popcnt")]
pub(super) unsafe extern "system" fn choose(
    numbers: usize,
    distances: usize,
    count: u32,
    spheres: usize,
    first: u32,
    end: u32,
    point: usize,
) -> u32 {
    let out = Out { numbers, distances };
    match end.checked_sub(first) {
        None | Some(0) => count,
        Some(1) => unsafe { one(out, count, spheres, first, point) },
        Some(2) => unsafe { two(out, count, spheres, first, point) },
        Some(_) => unsafe { many(out, count, spheres, first, end, point) },
    }
}
