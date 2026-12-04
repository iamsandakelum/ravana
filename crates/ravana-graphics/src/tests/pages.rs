//! Spec 08 cases 8.36 and 8.44: page mappings planned from the title's
//! batches and handed to the page mappers, with values of their own.

use std::sync::{Mutex, PoisonError};

use crate::object::{E_INVALIDARG, S_OK};
use crate::queue::pages::{Batch, Mappers, PAGE, Range, copy_with, plan};

/// The copies the tests' mappers were given, in order.
static GIVEN: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());

/// The tests' one-copy mapper: notes the copy.
fn one(to: u64, from: u64, bytes: u64) -> bool {
    GIVEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((to, from, bytes));
    true
}

/// The tests' many-copy mapper: notes the copies.
fn many(copies: &[(u64, u64, u64)]) -> bool {
    GIVEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend_from_slice(copies);
    true
}

/// The tests' mappers.
const MAPPERS: Mappers = Mappers { one, many };

/// The pool the tests map from, and its pages.
const POOL: (u64, u32) = (0x0002_0000_0000, 6);

/// Case 8.36's planning: a run of pool pages maps in one copy, a repeated
/// page at each page, an unmapping from address 0, kept pages not at all;
/// a range past the pool or of an unknown kind is left out and makes the
/// plan not whole, the ranges after it still going on from their place.
#[test]
fn ranges_become_copies() {
    let at = 0x0007_0000_0000;
    let ranges = [
        Range {
            kind: 0,
            start: 2,
            count: 3,
        },
        Range {
            kind: 1,
            start: 5,
            count: 2,
        },
        Range {
            kind: 3,
            start: 0,
            count: 4,
        },
        Range {
            kind: 2,
            start: 0,
            count: 1,
        },
    ];
    let mut copies = Vec::new();
    assert!(plan(at, &ranges, POOL.0, POOL.1, &mut copies));
    let pool_page = |page: u64| POOL.0 + page * PAGE;
    let expected = vec![
        (at, pool_page(2), 3 * PAGE),
        (at + 3 * PAGE, pool_page(5), PAGE),
        (at + 4 * PAGE, pool_page(5), PAGE),
        (at + 9 * PAGE, 0, PAGE),
    ];
    assert_eq!(copies, expected);
    let past = [
        Range {
            kind: 0,
            start: 4,
            count: 3,
        },
        Range {
            kind: 9,
            start: 0,
            count: 1,
        },
        Range {
            kind: 1,
            start: 6,
            count: 1,
        },
        Range {
            kind: 2,
            start: 0,
            count: 2,
        },
    ];
    copies.clear();
    assert!(!plan(at, &past, POOL.0, POOL.1, &mut copies));
    assert_eq!(copies, vec![(at + 5 * PAGE, 0, 2 * PAGE)]);
}

/// Case 8.44 and case 8.36's call: without mappers the call is invalid
/// whatever it asks; with them no batches map nothing and succeed, counted
/// batches without a pointer are invalid, a batch without ranges is passed
/// by, and a call with a bad range still maps the rest and succeeds.
#[test]
fn the_call_through_the_mappers() {
    let ranges = [
        Range {
            kind: 0,
            start: 1,
            count: 2,
        },
        Range {
            kind: 7,
            start: 0,
            count: 1,
        },
    ];
    let batches = [
        Batch {
            destination: 0x0009_0000_0000,
            count: 2,
            ranges: ranges.as_ptr(),
        },
        Batch {
            destination: 0x000A_0000_0000,
            count: 5,
            ranges: std::ptr::null(),
        },
    ];
    let none = unsafe { copy_with(None, 0, std::ptr::null(), POOL.0, POOL.1) };
    assert_eq!(none, E_INVALIDARG);
    assert_eq!(
        unsafe { copy_with(Some(&MAPPERS), 0, std::ptr::null(), POOL.0, POOL.1) },
        S_OK
    );
    assert_eq!(
        unsafe { copy_with(Some(&MAPPERS), 2, std::ptr::null(), POOL.0, POOL.1) },
        E_INVALIDARG
    );
    let result = unsafe { copy_with(Some(&MAPPERS), 2, batches.as_ptr(), POOL.0, POOL.1) };
    assert_eq!(result, S_OK);
    let given = GIVEN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert!(given.contains(&(0x0009_0000_0000, POOL.0 + PAGE, 2 * PAGE)));
}
