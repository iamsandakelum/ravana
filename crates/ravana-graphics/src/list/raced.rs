//! A diagnostic, `RAVANA_RACED_CONSTANTS=1`, off by default: whether the
//! constants a list reads through the fed heap hold from its submission
//! until the GPU has run it. A constant view bound in place in the fed heap
//! reads the heap's buffer on the GPU when the draw runs. The title's later
//! writes reach that buffer through copies the copy queue runs ahead of
//! later submissions, and the copy queue does not wait for lists sent
//! before them. So a list reads the bytes of its submission only if nothing
//! writes them before it has run.
//!
//! Each range a list's binds read in place in the fed heap is kept once.
//! Its title bytes are copied when the list's submission sends its copies,
//! and compared with title memory once the list has run. A range that
//! differs was written while the list was in flight, so the GPU may have
//! read the old bytes, the new ones or some of each. Constants filled into
//! a list's scratch are not kept, as the GPU reads them as they were at the
//! submission. A line a second tells the ranges compared and those that
//! differ, and the first ranges of each size that differ are told with
//! their bytes. Reads past a constant view's size are not counted: the
//! translations do not record how far each program reads into each
//! constant view.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

/// Whether the constants lists read through the fed heap are checked:
/// `RAVANA_RACED_CONSTANTS`, only with 1.
static RACED: Flag = Flag::new("RAVANA_RACED_CONSTANTS", Rule::OnlyIfOne);

/// Since the last line: the ranges compared, those whose title memory
/// could not be read, the ranges that differ, their bytes that differ, and
/// the lists with a range that differs.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Where [`COUNTS`] counts the ranges compared.
const COMPARED: usize = 0;

/// Where [`COUNTS`] counts the ranges whose title memory could not be read.
const UNREAD: usize = 1;

/// Where [`COUNTS`] counts the ranges that differ.
const DIFFERENT: usize = 2;

/// Where [`COUNTS`] counts the bytes that differ.
const BYTES: usize = 3;

/// Where [`COUNTS`] counts the lists with a range that differs.
const LISTS: usize = 4;

/// Since the start, the ranges that differ by their size: the size, how
/// many, and how many were told.
static SIZES: Mutex<Vec<(u32, u64, u32)>> = Mutex::new(Vec::new());

/// The most ranges told for one size.
const TOLD_PER_SIZE: u32 = 4;

/// The most ranges told in all.
const TOLD_IN_ALL: u32 = 64;

/// The dwords of a range told from its first difference on.
const TOLD_DWORDS: usize = 4;

/// Whether the constants lists read through the fed heap are checked.
pub fn on() -> bool {
    RACED.on()
}

/// The ranges of constants a list reads in place in the fed heap since its
/// reset, and their title bytes at its submission.
#[derive(Debug, Default)]
pub struct Held {
    /// Each range's title address and bytes, in the order first read.
    ranges: Vec<(u64, u32)>,
    /// The ranges kept, so each is kept once.
    seen: HashSet<(u64, u32)>,
    /// The ranges' bytes at the submission, one after another in the order
    /// of `ranges`; empty when they could not all be read.
    bytes: Vec<u8>,
    /// The frame and the time of the submission, once taken.
    taken: Option<(u64, Instant)>,
}

impl Held {
    /// Notes that a bind reads `size` bytes of constants at title `address`
    /// in place in the fed heap. A range is kept once, and none after the
    /// submission took the bytes.
    pub fn note(&mut self, address: u64, size: u32) {
        static SPEAKER: Once = Once::new();
        if size == 0 || self.taken.is_some() || !self.seen.insert((address, size)) {
            return;
        }
        SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
        self.ranges.push((address, size));
    }

    /// At the list's submission: the ranges' title bytes as they are now.
    pub fn take(&mut self) {
        if self.ranges.is_empty() || self.taken.is_some() {
            return;
        }
        self.taken = Some((crate::frames_begun(), Instant::now()));
        self.bytes.clear();
        if !read_into(&self.ranges, &mut self.bytes) {
            self.bytes.clear();
        }
    }

    /// Once the list has run: each range's title bytes now against those of
    /// the submission, the ranges that differ counted and the first told.
    /// The ranges are let go. How many ranges differ; none when nothing was
    /// taken or the bytes could not be read.
    pub fn compare(&mut self) -> Option<usize> {
        let (frame, when) = self.taken.take()?;
        let count = u64::try_from(self.ranges.len()).unwrap_or(u64::MAX);
        let mut now = Vec::with_capacity(self.bytes.len());
        let differing = if self.bytes.is_empty() || !read_into(&self.ranges, &mut now) {
            COUNTS[UNREAD].fetch_add(count, Ordering::Relaxed);
            None
        } else {
            COUNTS[COMPARED].fetch_add(count, Ordering::Relaxed);
            let mut offset = 0;
            let mut differing = 0;
            for &(address, size) in &self.ranges {
                let end = offset + usize::try_from(size).unwrap_or(0);
                let (then, later) = (&self.bytes[offset..end], &now[offset..end]);
                offset = end;
                if then != later {
                    differing += 1;
                    differs((address, size), (then, later), (frame, when));
                }
            }
            if differing > 0 {
                COUNTS[LISTS].fetch_add(1, Ordering::Relaxed);
            }
            Some(differing)
        };
        self.clear();
        differing
    }

    /// Lets every range go, as the list's reset does.
    pub fn clear(&mut self) {
        self.ranges.clear();
        self.seen.clear();
        self.bytes.clear();
        self.taken = None;
    }

    /// The ranges kept so far.
    #[cfg(test)]
    pub fn ranges(&self) -> &[(u64, u32)] {
        &self.ranges
    }
}

/// Appends the title bytes of each of `ranges` to `bytes`, in order.
/// Whether every byte could be read.
fn read_into(ranges: &[(u64, u32)], bytes: &mut Vec<u8>) -> bool {
    for &(address, size) in ranges {
        let start = bytes.len();
        bytes.resize(start + usize::try_from(size).unwrap_or(0), 0);
        let read = usize::try_from(address)
            .is_ok_and(|address| ravana_sys::safe::read(address, &mut bytes[start..]));
        if !read {
            return false;
        }
    }
    true
}

/// The range `size` bytes at title `address` held `then` at its list's
/// submission in `frame`, at `when`, and holds `now`, which differs:
/// counted, and told for the first of each size.
fn differs(
    (address, size): (u64, u32),
    (then, now): (&[u8], &[u8]),
    (frame, when): (u64, Instant),
) {
    let differ = then.iter().zip(now).filter(|(old, new)| old != new).count();
    COUNTS[DIFFERENT].fetch_add(1, Ordering::Relaxed);
    COUNTS[BYTES].fetch_add(u64::try_from(differ).unwrap_or(u64::MAX), Ordering::Relaxed);
    if !told(size) {
        return;
    }
    let first = then
        .iter()
        .zip(now)
        .position(|(old, new)| old != new)
        .unwrap_or(0)
        & !3;
    let dwords = |bytes: &[u8]| {
        bytes[first..]
            .as_chunks::<4>()
            .0
            .iter()
            .take(TOLD_DWORDS)
            .map(|dword| format!("{:08x}", u32::from_le_bytes(*dword)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    tracing::info!(
        target: "d3d12",
        range = format_args!("{address:#x}+{size:#x}"),
        differ,
        from = format_args!("+{first:#x}"),
        then = %dwords(then),
        now = %dwords(now),
        frame,
        ms = format_args!("{:.1}", when.elapsed().as_secs_f64() * 1000.0),
        now_frame = crate::frames_begun(),
        "constants a list read through the fed heap changed between its submission and its run (RAVANA_RACED_CONSTANTS)"
    );
}

/// Counts a range of `size` bytes that differs: whether it is told.
fn told(size: u32) -> bool {
    let mut sizes = SIZES.lock().unwrap_or_else(PoisonError::into_inner);
    let all: u32 = sizes.iter().map(|&(.., told)| told).sum();
    let at = sizes
        .iter()
        .position(|&(known, ..)| known == size)
        .unwrap_or_else(|| {
            sizes.push((size, 0, 0));
            sizes.len() - 1
        });
    let entry = &mut sizes[at];
    entry.1 += 1;
    let tell = entry.2 < TOLD_PER_SIZE && all < TOLD_IN_ALL;
    entry.2 += u32::from(tell);
    tell
}

/// Says after the frame line, for a second of `frames` frames, the ranges
/// a frame compared, those not read, those that differ and their bytes,
/// and the lists with one, with the sizes of the ranges that differ since
/// the start; nothing for a second with nothing compared or unread.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's ranges and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; 5] = std::array::from_fn(|index| COUNTS[index].swap(0, Ordering::Relaxed));
    if frames == 0 || counts[COMPARED] + counts[UNREAD] == 0 {
        return;
    }
    let rate = |count: u64| format!("{:.2}", count as f64 / frames as f64);
    let mut sizes = SIZES.lock().unwrap_or_else(PoisonError::into_inner).clone();
    sizes.sort_unstable_by_key(|&(_, count, _)| std::cmp::Reverse(count));
    let by_size = sizes
        .iter()
        .take(8)
        .map(|&(size, count, _)| format!("{count} of {size} bytes"))
        .collect::<Vec<_>>()
        .join(", ");
    tracing::info!(
        target: "d3d12",
        compared = %rate(counts[COMPARED]),
        unread = %rate(counts[UNREAD]),
        differ = %rate(counts[DIFFERENT]),
        bytes = %rate(counts[BYTES]),
        lists = %rate(counts[LISTS]),
        by_size = if by_size.is_empty() { "none" } else { by_size.as_str() },
        "constants lists read through the fed heap, their bytes at submission against those once run, a frame (RAVANA_RACED_CONSTANTS)"
    );
}

#[cfg(test)]
mod tests {
    use super::Held;

    /// A range is kept once and only before the submission; at the
    /// submission its bytes are taken, and once the list has run a range
    /// written meanwhile differs while one left alone does not; the ranges
    /// are let go after the compare, and a list never taken compares
    /// nothing.
    #[test]
    fn counts_constants_written_while_their_list_flies() {
        let mut memory = vec![7_u8; 512];
        let base = u64::try_from(memory.as_ptr().addr()).unwrap();
        let mut held = Held::default();
        held.note(base, 64);
        held.note(base, 64);
        held.note(base + 256, 32);
        held.note(base + 128, 0);
        assert_eq!(held.ranges(), [(base, 64), (base + 256, 32)]);
        held.take();
        held.note(base + 384, 16);
        assert_eq!(held.ranges().len(), 2);
        memory[260] = 9;
        assert_eq!(held.compare(), Some(1));
        assert_eq!(held.ranges(), []);
        held.note(base, 64);
        assert_eq!(held.compare(), None);
        held.take();
        assert_eq!(held.compare(), Some(0));
    }
}
