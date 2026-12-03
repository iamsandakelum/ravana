//! The synthetic frame of write tracking (`ravana-bench memory frame`): the
//! game writes 7,000 pages of 4 KiB into memory that 3,900 copies cover,
//! some of it watched by the kernel and some of it views of a section under
//! guards; then 28 submissions each query what their 350 copies refresh
//! (the kernel's memory in one submission query, the views in one guard
//! batch, as the copies' tracking modes say), decide for each copy whether
//! anything is new, and ask again for those where something is. Reported per frame: the time the tracking took on
//! the submitting thread, and the time of the decisions alone.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ravana_sys::section::Section;
use ravana_sys::vm::{self, Placement};
use ravana_watch::{ask, guards, mapping, notices, views};

/// Bytes of a block, the unit of the write log.
const BLOCK: usize = ravana_watch::BLOCK;

/// Blocks of write-watched memory (256 MiB).
const WATCHED_BLOCKS: usize = 4_096;

/// Blocks of the section shown as view memory (64 MiB).
const VIEW_BLOCKS: usize = 1_024;

/// Copies over the game's memory.
const COPIES: usize = 3_900;

/// Copies over view memory, of [`COPIES`].
const VIEW_COPIES: usize = 900;

/// Pages of 4 KiB the game writes a frame.
const WRITTEN_PAGES: usize = 7_000;

/// Copies the game writes into a frame.
const HOT_COPIES: usize = 900;

/// Submissions a frame.
const SUBMISSIONS: usize = 28;

/// Copies each submission refreshes.
const REFRESHED: usize = 350;

/// Frames measured, after two that warm up.
const FRAMES: usize = 20;

/// Where the game's memory is placed: above 4 GiB.
const HIGH: Placement = Placement {
    lowest: 1 << 32,
    highest: (1 << 40) - 1,
    alignment: 0,
    top_down: false,
};

/// One copy: its range, and per page the stamp it last took the page at.
struct Copy {
    /// Its first byte.
    start: usize,
    /// One past its last byte.
    end: usize,
    /// The stamp of each page when the copy last took it.
    notes: Vec<u64>,
}

/// What one frame cost.
#[derive(Debug, Default, Clone, Copy)]
struct Frame {
    /// Time the game spent writing, faults included.
    writes: Duration,
    /// Time of queries, guard batches and asks on the submitting thread.
    tracking: Duration,
    /// Of that, the submission queries.
    queries: Duration,
    /// Of that, the guard batches.
    batches: Duration,
    /// Of that, the asks of copies with something new.
    asks: Duration,
    /// Time of the nothing-new decisions alone.
    decisions: Duration,
    /// Decisions made.
    decided: usize,
    /// Decisions that found nothing new.
    nothing: usize,
}

/// A small, repeatable source of noise.
struct Noise(u64);

impl Noise {
    /// A number below `bound`.
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).unwrap_or(1)).unwrap_or(0)
    }
}

/// Runs the frame and prints its costs.
///
/// # Errors
///
/// Returns an error when the memory cannot be made.
pub(crate) fn run() -> Result<()> {
    let kind = 0x3000 | vm::WRITE_WATCH;
    let watched = vm::allocate(None, WATCHED_BLOCKS * BLOCK, kind, 0x04, HIGH)
        .context("write-watched memory")?;
    let section = Arc::new(Section::new(VIEW_BLOCKS * BLOCK).context("the section")?);
    views::section_made(1, Arc::clone(&section), true);
    let shown = vm::reserve_placeholder(VIEW_BLOCKS * BLOCK, HIGH).context("a placeholder")?;
    {
        let _change = mapping::change_begins();
        vm::map_view(section.raw_handle(), shown, 0, VIEW_BLOCKS * BLOCK).context("the view")?;
        notices::remapped(shown, VIEW_BLOCKS * BLOCK);
        notices::view_mapped(shown, VIEW_BLOCKS * BLOCK, 1, 0);
    }
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    let mut copies: Vec<Copy> = (0..COPIES)
        .map(|index| {
            let start = if index < VIEW_COPIES {
                shown + index * BLOCK
            } else {
                watched + (index - VIEW_COPIES) * BLOCK
            };
            Copy {
                start,
                end: start + BLOCK,
                notes: vec![0],
            }
        })
        .collect();
    for early in [false, true] {
        let mut frames = Vec::new();
        for frame in 0..FRAMES + 2 {
            let cost = one_frame(&mut copies, &mut noise, early);
            if frame >= 2 {
                frames.push(cost);
            }
        }
        report(&frames, early);
    }
    kernel_cost(watched, &mut noise);
    Ok(())
}

/// Measures what the kernel's write-watch reset costs per page found here:
/// one query over all the watched memory after 5,000 pages were written.
fn kernel_cost(watched: usize, noise: &mut Noise) {
    let pages = WATCHED_BLOCKS * BLOCK / 0x1000;
    let mut answer = vec![0_usize; pages];
    let _ = vm::written_pages(watched, WATCHED_BLOCKS * BLOCK, &mut answer);
    let empty = Instant::now();
    let _ = vm::written_pages(watched, WATCHED_BLOCKS * BLOCK, &mut answer);
    let empty = empty.elapsed();
    let mut written = std::collections::BTreeSet::new();
    while written.len() < 5_000 {
        let page = noise.below(pages);
        written.insert(page);
        ravana_sys::safe::write(watched + page * 0x1000, &[1]);
    }
    let began = Instant::now();
    let found = vm::written_pages(watched, WATCHED_BLOCKS * BLOCK, &mut answer).unwrap_or(0);
    let full = began.elapsed();
    let each = full.saturating_sub(empty).as_secs_f64() * 1e6
        / f64::from(u32::try_from(found.max(1)).unwrap_or(u32::MAX));
    println!(
        "  the kernel's reset over {} MiB: {:.0} µs with nothing written, {:.2} ms for {found} pages ({each:.2} µs a page)",
        (WATCHED_BLOCKS * BLOCK) >> 20,
        empty.as_secs_f64() * 1e6,
        millis(full),
    );
}

/// One frame: the game's writes, then every submission's tracking, its
/// submission query begun early on the asking thread when `early`, beside
/// the guard batch.
fn one_frame(copies: &mut [Copy], noise: &mut Noise, early: bool) -> Frame {
    let mut frame = Frame::default();
    let began = Instant::now();
    for written in 0..WRITTEN_PAGES {
        let copy = &copies[noise.below(HOT_COPIES) * COPIES / HOT_COPIES];
        let pages = (copy.end - copy.start) / 0x1000;
        let at = copy.start + noise.below(pages) * 0x1000 + noise.below(0x1000);
        ravana_sys::safe::write(at, &[u8::try_from(written % 251).unwrap_or(0)]);
    }
    frame.writes = began.elapsed();
    let mut found = Vec::new();
    for _ in 0..SUBMISSIONS {
        let chosen: Vec<usize> = (0..REFRESHED).map(|_| noise.below(COPIES)).collect();
        let range = |index: &usize| (copies[*index].start, copies[*index].end);
        let watched: Vec<(usize, usize)> = chosen
            .iter()
            .filter(|&&index| index >= VIEW_COPIES)
            .map(range)
            .collect();
        let guarded: Vec<(usize, usize)> = chosen
            .iter()
            .filter(|&&index| index < VIEW_COPIES)
            .map(range)
            .collect();
        let began = Instant::now();
        if early {
            let asked = ask::begin_submission(watched);
            guards::guard_batch(&guarded);
            frame.batches += began.elapsed();
            asked.wait();
            frame.queries += began.elapsed();
        } else {
            ask::submission(&watched);
            let queried = began.elapsed();
            guards::guard_batch(&guarded);
            frame.queries += queried;
            frame.batches += began.elapsed().saturating_sub(queried);
        }
        frame.tracking += began.elapsed();
        let mut stale = Vec::new();
        let began = Instant::now();
        {
            let reading = ravana_watch::reading();
            for &index in &chosen {
                let copy = &copies[index];
                let first = (copy.start / BLOCK) as u64;
                let last = (copy.end / BLOCK) as u64;
                frame.decided += 1;
                if reading.nothing_new(first, last, &copy.notes, 0) {
                    frame.nothing += 1;
                } else {
                    stale.push(index);
                }
            }
        }
        frame.decisions += began.elapsed();
        let began = Instant::now();
        for index in stale {
            let copy = &mut copies[index];
            if let Some(stamp) = ask::query(copy.start, copy.end, true, &mut found) {
                copy.notes.fill(stamp);
            }
        }
        ask::end_standing();
        frame.asks += began.elapsed();
        frame.tracking += began.elapsed();
    }
    frame
}

/// Prints the median frame and the worst, for submission queries begun
/// early or made in line.
fn report(frames: &[Frame], early: bool) {
    let mut tracking: Vec<Duration> = frames.iter().map(|frame| frame.tracking).collect();
    let mut decisions: Vec<Duration> = frames.iter().map(|frame| frame.decisions).collect();
    let mut writes: Vec<Duration> = frames.iter().map(|frame| frame.writes).collect();
    tracking.sort_unstable();
    decisions.sort_unstable();
    writes.sort_unstable();
    let middle = frames.len() / 2;
    let decided: usize = frames.iter().map(|frame| frame.decided).sum::<usize>() / frames.len();
    let nothing: usize = frames.iter().map(|frame| frame.nothing).sum::<usize>() / frames.len();
    let how = if early {
        "begun early on the asking thread"
    } else {
        "made in line"
    };
    println!("write tracking, synthetic frame, submission queries {how} ({FRAMES} frames):");
    println!(
        "  tracking on the submitting thread: {:.2} ms, worst {:.2} ms (aim: at most 7 ms)",
        millis(tracking[middle]),
        millis(tracking[frames.len() - 1])
    );
    println!(
        "  nothing-new decisions: {:.2} ms, worst {:.2} ms (aim: at most 2 ms); {decided} a frame, {nothing} found nothing new",
        millis(decisions[middle]),
        millis(decisions[frames.len() - 1])
    );
    println!(
        "  the game's writes of {WRITTEN_PAGES} pages, faults included: {:.2} ms",
        millis(writes[middle])
    );
    let average = |part: fn(&Frame) -> Duration| {
        frames.iter().map(part).sum::<Duration>() / u32::try_from(frames.len()).unwrap_or(1)
    };
    println!(
        "  of the tracking: submission queries {:.2} ms (with the batch when early), guard batches {:.2} ms, asks {:.2} ms",
        millis(average(|frame| frame.queries)),
        millis(average(|frame| frame.batches)),
        millis(average(|frame| frame.asks))
    );
}

/// `duration` in milliseconds.
fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}
