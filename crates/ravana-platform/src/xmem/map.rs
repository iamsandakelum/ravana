//! Mapping physical pages, by the game and for the GPU. The game maps
//! pages at an address, all at once or one address a page; the GPU's
//! page-mapping copies show at one address the pages already shown at
//! another. Each call holds the write watch's mapping lock, then the view
//! book, for all it does, unmaps what was at the destination first, and
//! maps consecutive pages of one section through one view.

use std::ffi::c_void;

use ravana_core::switches::{Flag, Rule};
use ravana_watch::mapping;

use super::pages::{self, Slice};
use super::views::{self, Book};
use super::{PAGE, costs};

/// `RAVANA_MAP_RUNS`: `1` shows each run of consecutive pages of one
/// section a copy brings through one view, where each page had a view of
/// its own.
static MAP_RUNS: Flag = Flag::new("RAVANA_MAP_RUNS", Rule::OnlyIfOne);

/// Maps the slices of `numbers` at `base` in runs; `None` names a number
/// no page has, which ends the call with the runs before it mapped.
fn map_numbers(book: &mut Book, base: usize, numbers: &[u64]) -> bool {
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
        if !views::map_run(book, base + index * PAGE, run * PAGE, first, false) {
            return false;
        }
        index += run;
    }
    true
}

/// `XMemMapPhysicalPages(address, count, pages)`: unmaps `count` pages at
/// `address`, then, unless `pages` is null, maps the pages it names there.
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
    let numbers: Option<Vec<u64>> = (!pages.is_null()).then(|| {
        unsafe { std::slice::from_raw_parts(pages, count) }
            .iter()
            .map(|&number| u64::try_from(number).unwrap_or(0))
            .collect()
    });
    let Some(len) = count.checked_mul(PAGE) else {
        return std::ptr::null_mut();
    };
    let timing = costs::start();
    let _change = mapping::change_begins();
    let mut book = views::hold();
    let base = address.addr();
    views::unmap_range(&mut book, base, len);
    let mapped = numbers.is_none_or(|numbers| map_numbers(&mut book, base, &numbers));
    drop(book);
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

/// Shows `slices`, one view a page, from `to`; false at the first that
/// fails.
fn map_each(book: &mut Book, to: usize, slices: &[Slice]) -> bool {
    slices
        .iter()
        .enumerate()
        .all(|(page, slice)| views::map_run(book, to + page * PAGE, PAGE, slice.clone(), false))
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
        if !whole && !map_each(book, at, &slices[page..page + run]) {
            return false;
        }
        page += run;
    }
    true
}

/// One page-mapping copy with the lock and the book held: unmaps
/// `[to, to + len)`, then shows there what `[from, from + len)` shows. A
/// page of the source showing nothing makes it false, with the pages
/// before it copied and the rest left unmapped; from 0 only unmaps.
fn copy_held(book: &mut Book, to: usize, from: usize, len: usize, runs: bool) -> bool {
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
            if !views::map_run(book, to + page * PAGE, PAGE, slice, false) {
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
    let shown = if runs {
        map_runs(book, to, &slices)
    } else {
        map_each(book, to, &slices)
    };
    shown && found
}

/// One page-mapping copy, the GPU's `CopyPageMappingsBatchX` with one
/// entry: `[to, to + len)` shows what `[from, from + len)` shows; from 0
/// unmaps it. False when a source page shows nothing or Windows refused.
pub fn copy(to: u64, from: u64, len: u64) -> bool {
    let timing = costs::start();
    let copied = copy_locked(to, from, len, MAP_RUNS.on());
    costs::copy(timing);
    copied
}

/// One copy with its own hold of the mapping lock and the view book,
/// showing runs through one view each when `runs` says.
pub(crate) fn copy_locked(to: u64, from: u64, len: u64, runs: bool) -> bool {
    let (Ok(to), Ok(from), Ok(len)) = (
        usize::try_from(to),
        usize::try_from(from),
        usize::try_from(len),
    ) else {
        return false;
    };
    let _change = mapping::change_begins();
    let mut book = views::hold();
    copy_held(&mut book, to, from, len, runs)
}

/// Page-mapping copies in order, counted as one call: (to, from, len)
/// each. True only when every copy was.
pub fn copy_many(list: &[(u64, u64, u64)]) -> bool {
    let timing = costs::start();
    let all = list.iter().fold(true, |all, &(to, from, len)| {
        copy_locked(to, from, len, MAP_RUNS.on()) && all
    });
    costs::copy(timing);
    all
}
