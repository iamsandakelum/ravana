//! Writing pages by number: DirectStorage's side of physical pages. A
//! request whose destination is a list of page numbers writes through the
//! section window, one kept view of each page section, so no view is
//! mapped per request; then the game addresses showing those bytes are
//! told to the write watch, byte for byte, since the game packs several
//! small textures into one page and fills each with a request of its own.

use ravana_core::switches::{Flag, Rule};
use ravana_sys::section::View;

use super::pages::{self, PageSection, Slice};
use super::{PAGE, views};

/// `RAVANA_STREAM_NOTICE`: `0` reports a plain page write after
/// DirectStorage writes, and lets the write watch's own switch decide what
/// follows, instead of a kernel-write notice.
static STREAM_NOTICE: Flag = Flag::new("RAVANA_STREAM_NOTICE", Rule::OnUnlessZero);

/// The pages under `len` bytes from `offset` into a list of pages: their
/// indexes in the list, first and end; `None` when the end overflows.
fn page_span(offset: usize, len: usize) -> Option<(usize, usize)> {
    let end = offset.checked_add(len)?;
    Some((offset / PAGE, end.div_ceil(PAGE)))
}

/// The slices under `len` bytes from `offset` into `list`, from one read
/// of the page table; `None` when the end overflows, the list is too
/// short or a number names no page the game owns.
fn slices(list: &[u64], offset: usize, len: usize) -> Option<Vec<Slice>> {
    let (first, end) = page_span(offset, len)?;
    let numbers = list.get(first..end)?;
    let found = pages::lookup(numbers);
    let mut slices = Vec::with_capacity(found.len());
    for (number, slice) in numbers.iter().zip(found) {
        let Some(slice) = slice else {
            tracing::warn!(target: "xmem", number = format_args!("{number:#x}"), "a physical page the game does not own (any more)");
            return None;
        };
        slices.push(slice);
    }
    Some(slices)
}

/// The runs of consecutive slices of one section under `len` bytes from
/// `offset` into `list`: the first slice of each and its pages. Empty for
/// a length of 0; `None` when the end overflows, the list is too short or
/// a number names no page the game owns.
pub fn runs(list: &[u64], offset: usize, len: usize) -> Option<Vec<(Slice, usize)>> {
    if len == 0 {
        return Some(Vec::new());
    }
    let slices = slices(list, offset, len)?;
    let mut runs: Vec<(Slice, usize)> = Vec::new();
    for slice in slices {
        match runs.last_mut() {
            Some((first, count)) if first.continued_by(&slice, *count) => *count += 1,
            _ => runs.push((slice, 1)),
        }
    }
    Some(runs)
}

/// Whether every page under `len` bytes from `offset` into `list` is the
/// game's; a list too short is not.
pub fn known(list: &[u64], offset: usize, len: usize) -> bool {
    page_span(offset, len).is_some_and(|(first, end)| {
        list.get(first..end)
            .is_some_and(|numbers| pages::lookup(numbers).iter().all(Option::is_some))
    })
}

/// What keeps a window's bytes mapped.
#[derive(Debug)]
enum Keep {
    /// The section, whose window lives as long as it does.
    Section {
        /// The section.
        _section: std::sync::Arc<PageSection>,
    },
    /// A view of our own, unmapped when dropped.
    View {
        /// The view.
        _view: View,
    },
}

/// Writable bytes of pages, in place: `len` bytes at `at`.
#[derive(Debug)]
pub struct Window {
    /// The first byte.
    pub at: usize,
    /// The bytes.
    pub len: usize,
    /// What keeps them mapped.
    _keep: Keep,
}

/// A window on `len` bytes from `offset` into `list`, when they are pages
/// of one run: in the section window, or else on a view of our own;
/// `None` for pages of several sections, out of order or unknown, or when
/// Windows refuses, and the caller writes through a buffer.
pub fn window(list: &[u64], offset: usize, len: usize) -> Option<Window> {
    let runs = runs(list, offset, len)?;
    let [(first, count)] = runs.as_slice() else {
        return None;
    };
    let start = offset % PAGE;
    if let Some(base) = first.section.window(first.index, *count) {
        return Some(Window {
            at: base + start,
            len,
            _keep: Keep::Section {
                _section: std::sync::Arc::clone(&first.section),
            },
        });
    }
    let view = first.section.own_view(first.index, *count)?;
    Some(Window {
        at: view.as_ptr().addr() + start,
        len,
        _keep: Keep::View { _view: view },
    })
}

/// Copies `bytes` to `start` bytes into the run of `count` pages from
/// `first`: through the section window, or a view of our own.
fn write_run(first: &Slice, count: usize, start: usize, bytes: &[u8]) -> bool {
    if let Some(base) = first.section.window(first.index, count) {
        let target: *mut u8 = std::ptr::with_exposed_provenance_mut(base + start);
        unsafe { target.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
        return true;
    }
    first
        .section
        .own_view(first.index, count)
        .is_some_and(|view| view.write(start, bytes))
}

/// Writes `data` from `offset` into the pages of `list`, one view a run,
/// never one a page: each view costs a map, a commit and an unmap, and an
/// unmap flushes every core's translation buffers. False when a page is
/// unknown, the list too short or Windows refused.
pub fn write(list: &[u64], offset: usize, data: &[u8]) -> bool {
    let Some(runs) = runs(list, offset, data.len()) else {
        return false;
    };
    let mut written = 0;
    let mut start = offset % PAGE;
    for (first, count) in runs {
        let part = (count * PAGE - start).min(data.len() - written);
        if !write_run(&first, count, start, &data[written..written + part]) {
            return false;
        }
        written += part;
        start = 0;
    }
    true
}

/// Where the game sees `len` bytes from `offset` into `list`: for each
/// page the game owns, every address showing it, cut to the bytes in the
/// range, sorted and with touching pieces joined. Nothing when the list is
/// too short.
pub fn shown_at(list: &[u64], offset: usize, len: usize) -> Vec<(usize, usize)> {
    let Some((first, end)) = page_span(offset, len) else {
        return Vec::new();
    };
    let Some(numbers) = list.get(first..end) else {
        return Vec::new();
    };
    let range_end = offset + len;
    let mut pieces = Vec::new();
    for (place, slice) in pages::lookup(numbers).into_iter().enumerate() {
        let Some(slice) = slice else {
            continue;
        };
        let page_start = (first + place) * PAGE;
        let from = offset.max(page_start) - page_start;
        let to = range_end.min(page_start + PAGE) - page_start;
        for address in views::addresses_of(slice.section.id(), slice.index) {
            pieces.push((address + from, to - from));
        }
    }
    pieces.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::with_capacity(pieces.len());
    for (at, bytes) in pieces {
        match joined.last_mut() {
            Some((start, length)) if *start + *length == at => *length += bytes,
            _ => joined.push((at, bytes)),
        }
    }
    joined
}

/// Tells the write watch DirectStorage wrote `len` bytes from `offset`
/// into the pages of `list` through its own view: each game address
/// showing them is a kernel write, so copies made before the bytes came
/// are made again, or, with the notice off, a plain page write.
pub fn written(list: &[u64], offset: usize, len: usize) {
    if len == 0 {
        return;
    }
    for (at, bytes) in shown_at(list, offset, len) {
        if STREAM_NOTICE.on() {
            ravana_watch::kernel::our_write_coming(at, bytes);
        } else {
            ravana_watch::kernel::memory_written(at, bytes, true);
        }
    }
}
