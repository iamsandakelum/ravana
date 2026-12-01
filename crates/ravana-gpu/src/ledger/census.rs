//! A census of the game's memory the GPU reads, by memory window: whether
//! buffers, buffer views or fixed-function work name memory in a window,
//! or only textures do, which are copied to the card before shaders read
//! them, or nothing does. It tells which windows the GPU needs open, and is
//! logged every 30 s when it changed and when the device is lost, with the
//! pages the game remapped.

use std::ops::Range;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::directory::{self, PAGE_BITS};
use crate::views::{FIRST_WINDOW, WINDOWS};

/// Milliseconds between census lines.
const EVERY_MS: u64 = 30_000;

/// The most pages of a range looked at past its first.
const LOOKS: u64 = 64;

/// What names memory in a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Evidence {
    /// A buffer resource.
    Buffer,
    /// A buffer view or constant buffer view.
    View,
    /// Fixed-function work: indices, vertices, copies, queries.
    Fixed,
    /// A texture with a PC copy.
    Texture,
}

impl Evidence {
    /// Its bit in a window's evidence.
    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// The bits of buffer evidence.
const BUFFERS: u8 = Evidence::Buffer.bit() | Evidence::View.bit() | Evidence::Fixed.bit();

/// Evidence of each window, by window slot from [`FIRST_WINDOW`].
static FOUND: [AtomicU8; WINDOWS as usize] = [const { AtomicU8::new(0) }; WINDOWS as usize];

/// Pages the game remapped so far.
static REMAPPED: AtomicU64 = AtomicU64::new(0);

/// When the census was last taken, in milliseconds, what it found and the
/// pages remapped by then.
static TAKEN: Mutex<Option<(u64, Summary, u64)>> = Mutex::new(None);

/// Notes `evidence` of the windows `[va, va + bytes)` lies in, looking at
/// its first page, its last and at most [`LOOKS`] between.
pub(crate) fn note(va: u64, bytes: u64, evidence: Evidence) {
    let pages = crate::title::title().directory();
    let first = va >> PAGE_BITS;
    let last = va.saturating_add(bytes.max(1) - 1) >> PAGE_BITS;
    let step = ((last - first) / LOOKS).max(1);
    let mut page = first;
    loop {
        if let Ok(at) = usize::try_from(page) {
            mark(directory::view_of(pages.entry(at)), evidence);
        }
        if page >= last {
            break;
        }
        page = page.saturating_add(step).min(last);
    }
}

/// Notes `evidence` of the windows of views `views`.
pub(crate) fn note_views(views: Range<u32>, evidence: Evidence) {
    for view in views {
        mark(view, evidence);
    }
}

/// Sets `evidence` of the window of view `view`, when it is a window.
fn mark(view: u32, evidence: Evidence) {
    let Some(found) = view
        .checked_sub(FIRST_WINDOW)
        .and_then(|slot| FOUND.get(usize::try_from(slot).ok()?))
    else {
        return;
    };
    let bit = evidence.bit();
    if found.load(Ordering::Relaxed) & bit == 0 {
        found.fetch_or(bit, Ordering::Relaxed);
    }
}

/// Forgets what was found of windows `views`, given to a new arena.
pub(crate) fn fresh(views: Range<u32>) {
    for view in views {
        if let Some(found) = view
            .checked_sub(FIRST_WINDOW)
            .and_then(|slot| FOUND.get(usize::try_from(slot).ok()?))
        {
            found.store(0, Ordering::Relaxed);
        }
    }
}

/// Counts `pages` the game remapped.
pub(crate) fn remapped(pages: usize) {
    REMAPPED.fetch_add(pages as u64, Ordering::Relaxed);
}

/// What the census found of the open windows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Summary {
    /// Windows open.
    windows: u64,
    /// Those buffers, views or fixed-function work name.
    buffers: u64,
    /// Those only textures name.
    texture_only: u64,
    /// Their bytes.
    texture_only_bytes: u64,
    /// Those nothing names.
    untouched: u64,
    /// Their bytes.
    untouched_bytes: u64,
}

/// The census of windows given as their evidence and bytes, those of no
/// bytes being closed.
fn summarize(windows: impl Iterator<Item = (u8, u64)>) -> Summary {
    let mut summary = Summary::default();
    for (found, bytes) in windows.filter(|&(_, bytes)| bytes > 0) {
        summary.windows += 1;
        if found & BUFFERS != 0 {
            summary.buffers += 1;
        } else if found & Evidence::Texture.bit() != 0 {
            summary.texture_only += 1;
            summary.texture_only_bytes += bytes;
        } else {
            summary.untouched += 1;
            summary.untouched_bytes += bytes;
        }
    }
    summary
}

/// Takes the census at `now`, in milliseconds, every [`EVERY_MS`], and
/// logs it when it changed.
pub(crate) fn sample(now: u64) {
    take(now, false);
}

/// Takes the census at `now`, in milliseconds, and logs it.
pub(crate) fn log(now: u64) {
    take(now, true);
}

/// Takes the census at `now`, in milliseconds, unless `always`, only when
/// [`EVERY_MS`] passed since the last, and logs it when `always` or when it
/// changed; never while no window is open.
fn take(now: u64, always: bool) {
    let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
    if !always && taken.is_some_and(|(when, ..)| now < when + EVERY_MS) {
        return;
    }
    let title = crate::title::title();
    let summary = summarize((0..WINDOWS).filter_map(|slot| {
        let found = FOUND.get(usize::try_from(slot).ok()?)?;
        Some((
            found.load(Ordering::Relaxed),
            title.window_bytes(FIRST_WINDOW + slot),
        ))
    }));
    let remapped = REMAPPED.load(Ordering::Relaxed);
    let changed = taken.is_none_or(|(_, last, pages)| last != summary || pages != remapped);
    *taken = Some((now, summary, remapped));
    drop(taken);
    if !(always || changed) || summary.windows == 0 {
        return;
    }
    tracing::info!(
        target: "d3d12",
        windows = summary.windows,
        buffers = summary.buffers,
        texture_only = summary.texture_only,
        texture_only_mib = summary.texture_only_bytes >> 20,
        untouched = summary.untouched,
        untouched_mib = summary.untouched_bytes >> 20,
        remapped_pages = remapped,
        "title memory the GPU reads"
    );
}

#[cfg(test)]
mod tests {
    use super::{Evidence, Summary, summarize};

    /// Windows any buffer evidence names count as buffers, those only
    /// textures name as texture-only, the rest as untouched; closed
    /// windows not at all.
    #[test]
    fn census_classifies_windows() {
        let view = Evidence::View.bit();
        let texture = Evidence::Texture.bit();
        let windows = [
            (view | texture, 100),
            (Evidence::Fixed.bit(), 100),
            (texture, 30),
            (texture, 20),
            (0, 7),
            (texture, 0),
        ];
        assert_eq!(
            summarize(windows.into_iter()),
            Summary {
                windows: 5,
                buffers: 2,
                texture_only: 2,
                texture_only_bytes: 50,
                untouched: 1,
                untouched_bytes: 7,
            }
        );
    }
}
