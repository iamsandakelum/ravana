//! Mapping physical pages, by the game and for the GPU. The game maps
//! pages at an address, all at once or one address a page; the GPU's
//! page-mapping copies show at one address the pages already shown at
//! another. Each call holds the write watch's mapping lock, then the view
//! book, for all it does, unmaps what was at the destination first, and
//! maps consecutive pages of one section through one view.

use std::ffi::c_void;

use ravana_core::switches::{Flag, Rule};
use ravana_watch::mapping;

use super::books::{self, Owner};
use super::pages::{self, Slice};
use super::views::{self, Book};
use super::{PAGE, arrange, costs, groups};

/// `RAVANA_MAP_RUNS`: `1` shows each run of consecutive pages of one
/// section a copy brings through one view, where each page had a view of
/// its own.
static MAP_RUNS: Flag = Flag::new("RAVANA_MAP_RUNS", Rule::OnlyIfOne);

/// Maps the slices of `numbers` at `base` in runs, kept in the books when
/// `lazy`; a number no page has ends the call with the runs before it
/// mapped.
fn map_numbers(book: &mut Book, base: usize, numbers: &[u64], lazy: bool) -> bool {
    let slices = pages::lookup(numbers);
    let mut index = 0;
    while index < slices.len() {
        let Some(first) = slices[index].clone() else {
            tracing::warn!(target: "xmem", number = format_args!("{:#x}", numbers[index]), "the game mapped a page number it does not own");
            return false;
        };
        let mut run = 1;
        while slices
            .get(index + run)
            .and_then(Option::as_ref)
            .is_some_and(|next| first.continued_by(next, run))
        {
            run += 1;
        }
        let at = base + index * PAGE;
        let mapped = if lazy {
            books::note(book, at, run * PAGE, first, Some(Owner::Pool))
        } else {
            views::map_run(book, at, run * PAGE, first, false)
        };
        if !mapped {
            return false;
        }
        index += run;
    }
    true
}

/// `XMemMapPhysicalPages(address, count, pages)`: unmaps `count` pages at
/// `address`, then, unless `pages` is null, maps the pages it names there,
/// in the books when the game's own mapping calls keep their views there.
/// Returns `address`, or null when a number names no page or Windows
/// refused, the runs before mapped and the rest left unmapped.
///
/// # Safety
///
/// `pages` must be null or hold `count` numbers; `address` must be the
/// game's placeholder memory.
pub unsafe extern "system" fn map_physical_pages(
    address: *mut c_void,
    count: usize,
    pages: *const usize,
) -> *mut c_void {
    unsafe { map_pages(address, count, pages, books::pool_in_books()) }
}

/// [`map_physical_pages`], the views kept in the books when `lazy`.
///
/// # Safety
///
/// As [`map_physical_pages`].
pub(crate) unsafe fn map_pages(
    address: *mut c_void,
    count: usize,
    pages: *const usize,
    lazy: bool,
) -> *mut c_void {
    let numbers: Option<Vec<u64>> = (!pages.is_null()).then(|| {
        unsafe { std::slice::from_raw_parts(pages, count) }
            .iter()
            .map(|&number| u64::try_from(number).unwrap_or(0))
            .collect()
    });
    let Some(len) = count.checked_mul(PAGE) else {
        return std::ptr::null_mut();
    };
    let base = address.addr();
    if let Some(numbers) = numbers.as_deref()
        && !numbers.is_empty()
        && arrange::on()
    {
        arrange::arrange(base, numbers);
    }
    let timing = costs::start();
    let pressure = groups::pressure();
    let change = mapping::change_begins();
    let mut book = views::hold();
    views::unmap_range(&mut book, base, len);
    let mapped = numbers.is_none_or(|numbers| map_numbers(&mut book, base, &numbers, lazy));
    drop(book);
    drop(change);
    drop(pressure);
    costs::call(timing, count);
    if mapped {
        address
    } else {
        std::ptr::null_mut()
    }
}

/// `XMemMapPhysicalPagesScatter(addresses, count, pages)`: page `i` at
/// `addresses[i]`, or an unmap there for a null list or a number 0, in
/// order; 0 at the first failure, the entries after it left as they were.
///
/// # Safety
///
/// `addresses` must be null or hold `count` addresses; `pages` null or
/// `count` numbers.
pub unsafe extern "system" fn map_physical_pages_scatter(
    addresses: *const usize,
    count: usize,
    pages: *const usize,
) -> i32 {
    if addresses.is_null() {
        return 0;
    }
    let _lifted = groups::lift();
    let list = unsafe { std::slice::from_raw_parts(addresses, count) };
    if groups::wanted() > 1 && count > 1 && list.iter().all(|&address| address % PAGE == 0) {
        let numbers: Vec<u64> = if pages.is_null() {
            vec![0; count]
        } else {
            unsafe { std::slice::from_raw_parts(pages, count) }
                .iter()
                .map(|&number| u64::try_from(number).unwrap_or(0))
                .collect()
        };
        return i32::from(groups::scatter(list, &numbers));
    }
    for index in 0..count {
        let slot = addresses.wrapping_add(index);
        let address = unsafe { slot.read() };
        let number = if pages.is_null() {
            0
        } else {
            let slot = pages.wrapping_add(index);
            unsafe { slot.read() }
        };
        let page: *const usize = if number == 0 {
            std::ptr::null()
        } else {
            &raw const number
        };
        let target = std::ptr::with_exposed_provenance_mut(address);
        if unsafe { map_physical_pages(target, 1, page) }.is_null() {
            return 0;
        }
    }
    1
}

/// Shows `slices`, one view a page, from `to`, kept in the books when
/// `in_books`; false at the first that fails.
fn map_each(book: &mut Book, to: usize, slices: &[Slice], in_books: bool) -> bool {
    slices.iter().enumerate().all(|(page, slice)| {
        let at = to + page * PAGE;
        if in_books {
            books::note(book, at, PAGE, slice.clone(), Some(Owner::Copy))
        } else {
            views::map_run(book, at, PAGE, slice.clone(), false)
        }
    })
}

/// Shows `slices` from `to`, each run of consecutive pages of one section
/// through one view where its destination can be one placeholder: by
/// joining the holes recorded there, or, with no hole there, by mapping
/// the run whole; else one view a page.
fn map_runs(book: &mut Book, to: usize, slices: &[Slice]) -> bool {
    let mut page = 0;
    while page < slices.len() {
        let first = &slices[page];
        let mut run = 1;
        while slices
            .get(page + run)
            .is_some_and(|next| first.continued_by(next, run))
        {
            run += 1;
        }
        let at = to + page * PAGE;
        let len = run * PAGE;
        let mut whole = false;
        if run > 1 {
            if views::join_holes(book, at, len) {
                if !views::map_run(book, at, len, first.clone(), false) {
                    return false;
                }
                whole = true;
            } else if !views::any_hole(book, at, len) {
                whole = views::map_run(book, at, len, first.clone(), true);
            }
        }
        if !whole && !map_each(book, at, &slices[page..page + run], false) {
            return false;
        }
        page += run;
    }
    true
}

/// One page-mapping copy with the lock and the book held: unmaps
/// `[to, to + len)`, then shows there what `[from, from + len)` shows, in
/// the books when `in_books`, else a run through one view where `runs`
/// asks. A page of the source showing nothing makes it false, with the
/// pages before it copied and the rest left unmapped; from 0 only unmaps.
fn copy_held(
    book: &mut Book,
    to: usize,
    from: usize,
    len: usize,
    runs: bool,
    in_books: bool,
) -> bool {
    let pages = len.div_ceil(PAGE);
    views::unmap_range(book, to, pages * PAGE);
    if from == 0 {
        return true;
    }
    let overlapping = from < to + pages * PAGE && to < from + pages * PAGE;
    if overlapping {
        for page in 0..pages {
            let Some(slice) = views::shown_at(book, from + page * PAGE) else {
                return false;
            };
            if !map_each(book, to + page * PAGE, &[slice], in_books) {
                return false;
            }
        }
        return true;
    }
    let mut slices: Vec<Slice> = Vec::with_capacity(pages);
    for page in 0..pages {
        match views::shown_at(book, from + page * PAGE) {
            Some(slice) => slices.push(slice),
            None => break,
        }
    }
    let found = slices.len() == pages;
    let continuing = slices
        .windows(2)
        .filter(|pair| pair[0].continued_by(&pair[1], 1))
        .count();
    costs::copy_pages(slices.len(), continuing);
    let shown = if runs && !in_books {
        map_runs(book, to, &slices)
    } else {
        map_each(book, to, &slices, in_books)
    };
    shown && found
}

/// The pages a page-mapping copy from `[from, from + len)` would take now,
/// one word per page appended to `out`: its section's number in the high
/// half and its page in the low, 0 where no view shows one.
pub fn sources(from: u64, len: u64, out: &mut Vec<u64>) {
    let (Ok(from), Ok(len)) = (usize::try_from(from), usize::try_from(len)) else {
        return;
    };
    let book = views::hold();
    for page in 0..len.div_ceil(PAGE) {
        let shown = views::shown_at(&book, from + page * PAGE);
        out.push(shown.map_or(0, |slice| {
            slice.section.id() << 32 | u64::try_from(slice.index).unwrap_or(u64::MAX)
        }));
    }
}

/// One page-mapping copy, the GPU's `CopyPageMappingsBatchX` with one
/// entry: `[to, to + len)` shows what `[from, from + len)` shows; from 0
/// unmaps it. False when a source page shows nothing or Windows refused.
pub fn copy(to: u64, from: u64, len: u64) -> bool {
    let timing = costs::start();
    let copied = copy_locked(to, from, len, MAP_RUNS.on(), books::copies_in_books());
    costs::copy(timing);
    copied
}

/// One copy with its own hold of the mapping lock and the view book: runs
/// through one view each when `runs` says, kept in the books when
/// `in_books`.
pub(crate) fn copy_locked(to: u64, from: u64, len: u64, runs: bool, in_books: bool) -> bool {
    let (Ok(to), Ok(from), Ok(len)) = (
        usize::try_from(to),
        usize::try_from(from),
        usize::try_from(len),
    ) else {
        return false;
    };
    let _pressure = groups::pressure();
    let _change = mapping::change_begins();
    let mut book = views::hold();
    copy_held(&mut book, to, from, len, runs, in_books)
}

/// Page-mapping copies in order, counted as one call: (to, from, len)
/// each. True only when every copy was. With more than one mapping
/// thread, the copies go page by page in groups.
pub fn copy_many(list: &[(u64, u64, u64)]) -> bool {
    let timing = costs::start();
    let _lifted = groups::lift();
    let grouped = (groups::wanted() > 1)
        .then(|| {
            let pages: Option<Vec<(usize, usize, usize)>> = list
                .iter()
                .map(|&(to, from, len)| {
                    Some((
                        usize::try_from(to).ok()?,
                        usize::try_from(from).ok()?,
                        usize::try_from(len).ok()?,
                    ))
                })
                .collect();
            groups::copy_many(&pages?)
        })
        .flatten();
    let all = grouped.unwrap_or_else(|| {
        let (runs, in_books) = (MAP_RUNS.on(), books::copies_in_books());
        list.iter().fold(true, |all, &(to, from, len)| {
            copy_locked(to, from, len, runs, in_books) && all
        })
    });
    costs::copy(timing);
    all
}
