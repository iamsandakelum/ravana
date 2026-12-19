//! A finished job's dependants released in one of the game's job graphs,
//! in the place of its `release(graph, job)`. A graph counts, for each of
//! its 4,352 jobs, the jobs it still waits on, in seven planes of bits of
//! 0x220 bytes each from +0x310, a job's count the seven bits at its
//! place, the lowest in the first plane; an eighth plane after them marks
//! the jobs whose counts are not 0. Each job has a row of as many bytes,
//! from the address at +0x1AA0, marking the jobs that wait on it. The
//! game's function lowers by one the count of every job the finished
//! job's row marks, adding all ones to its seven bits with a full adder's
//! carries, 128 jobs at a time; writes the eighth plane anew from the
//! seven; and sets the byte at +0x1850. Ravana's takes one away with a
//! borrow, the same counts modulo 128, 256 jobs at a time, with 16-byte
//! halves at either end where the planes do not start on 32 bytes.

use std::arch::x86_64::{
    __m256i, _mm_loadu_si128, _mm_storeu_si128, _mm256_andnot_si256, _mm256_castsi256_si128,
    _mm256_loadu_si256, _mm256_or_si256, _mm256_setzero_si256, _mm256_storeu_si256,
    _mm256_xor_si256, _mm256_zextsi128_si256,
};

use super::{pointer, put_byte};

/// Where a graph keeps the address of its jobs' rows.
const ROWS_AT: usize = 0x1AA0;

/// Where a graph's first plane starts.
const PLANES_AT: usize = 0x310;

/// The bytes of a plane and of a row, a bit for each job.
const PLANE_BYTES: usize = 0x220;

/// The planes of the counts, the lowest bit first.
const COUNT_PLANES: usize = 7;

/// Where a graph keeps the byte a release sets.
const RELEASED_AT: usize = 0x1850;

/// The bytes lowered at once.
const WIDE: usize = 32;

/// The bytes of a half.
const HALF: usize = 16;

/// The 32 bytes at `at`, or with `HALVED` its 16 in the low half and
/// zeros above.
///
/// # Safety
///
/// The bytes at `at` can be read.
#[target_feature(enable = "avx2")]
unsafe fn load<const HALVED: bool>(at: usize) -> __m256i {
    if HALVED {
        let half = unsafe { _mm_loadu_si128(std::ptr::with_exposed_provenance(at)) };
        _mm256_zextsi128_si256(half)
    } else {
        unsafe { _mm256_loadu_si256(std::ptr::with_exposed_provenance(at)) }
    }
}

/// Writes `value` at `at`, or with `HALVED` its low 16 bytes.
///
/// # Safety
///
/// The bytes at `at` can be written.
#[target_feature(enable = "avx2")]
unsafe fn store<const HALVED: bool>(at: usize, value: __m256i) {
    if HALVED {
        let half = _mm256_castsi256_si128(value);
        unsafe { _mm_storeu_si128(std::ptr::with_exposed_provenance_mut(at), half) };
    } else {
        unsafe { _mm256_storeu_si256(std::ptr::with_exposed_provenance_mut(at), value) };
    }
}

/// The count planes `counts` with one taken from the count of each job
/// `released` marks, modulo 128, and the mark of the jobs whose counts
/// are then not 0.
#[target_feature(enable = "avx2")]
fn lowered(
    released: __m256i,
    counts: [__m256i; COUNT_PLANES],
) -> ([__m256i; COUNT_PLANES], __m256i) {
    let mut borrow = released;
    let mut waiting = _mm256_setzero_si256();
    let mut lowered = counts;
    for plane in &mut lowered {
        let bits = *plane;
        *plane = _mm256_xor_si256(bits, borrow);
        borrow = _mm256_andnot_si256(bits, borrow);
        waiting = _mm256_or_si256(waiting, *plane);
    }
    (lowered, waiting)
}

/// Lowers the counts of the jobs whose bits are the 32 bytes at `planes`
/// of each plane, or with `HALVED` the 16, by the bytes of the row at
/// `row`, and marks those still waiting in the eighth plane.
///
/// # Safety
///
/// `row` is bytes of a row that can be read, and `planes` the same bytes
/// of a graph's first plane, the planes' bytes at their places that can
/// be written.
#[target_feature(enable = "avx2")]
unsafe fn lower<const HALVED: bool>(row: usize, planes: usize) {
    let released = unsafe { load::<HALVED>(row) };
    let mut counts = [_mm256_setzero_si256(); COUNT_PLANES];
    for (bit, plane) in counts.iter_mut().enumerate() {
        *plane = unsafe { load::<HALVED>(planes + bit * PLANE_BYTES) };
    }
    let (counts, waiting) = lowered(released, counts);
    for (bit, plane) in counts.into_iter().enumerate() {
        unsafe { store::<HALVED>(planes + bit * PLANE_BYTES, plane) };
    }
    unsafe { store::<HALVED>(planes + COUNT_PLANES * PLANE_BYTES, waiting) };
}

/// The job the game's `job` argument names: its low 16 bits as a signed
/// number, widened as the game widens it, to a word and then without its
/// sign.
fn job_of(job: u32) -> usize {
    let [low, high, ..] = job.to_le_bytes();
    i32::from(i16::from_le_bytes([low, high])).cast_unsigned() as usize
}

/// In the place of the game's `release(graph, job)`: the counts of the
/// jobs waiting on `job` lowered by one, the jobs still waiting marked
/// anew, and the graph's byte at +0x1850 set.
///
/// # Safety
///
/// As the game's: `graph` is a job graph of the game's, `job` names a job
/// whose row it holds, and the graph's planes are no other thread's
/// while it runs.
#[target_feature(enable = "avx2")]
pub(super) unsafe extern "system" fn release(graph: usize, job: u32) {
    let rows = unsafe { pointer(graph + ROWS_AT) };
    let row = rows.wrapping_add(job_of(job) * PLANE_BYTES);
    let planes = graph + PLANES_AT;
    let head = planes & HALF;
    if head != 0 {
        unsafe { lower::<true>(row, planes) };
    }
    for at in (head..PLANE_BYTES - head).step_by(WIDE) {
        unsafe { lower::<false>(row.wrapping_add(at), planes + at) };
    }
    if head != 0 {
        let at = PLANE_BYTES - HALF;
        unsafe { lower::<true>(row.wrapping_add(at), planes + at) };
    }
    unsafe { put_byte(graph + RELEASED_AT, 1) };
}
