//! The pool copies with flights go into: its sizes, and on the card its
//! buffers kept and taken again.

use super::{LEAST, MOST, SIZES, fitting, let_go_kept, take};

/// A plan's bytes find the smallest size that holds them, from 64 KiB up
/// to a mebibyte; past it none.
#[test]
fn bytes_find_the_smallest_size_holding_them() {
    let found: Vec<Option<usize>> = [1, LEAST, LEAST + 1, 3 * LEAST, MOST - 1, MOST, MOST + 1]
        .into_iter()
        .map(fitting)
        .collect();
    assert_eq!(
        found,
        [
            Some(0),
            Some(0),
            Some(1),
            Some(2),
            Some(SIZES - 1),
            Some(SIZES - 1),
            None
        ]
    );
    assert_eq!(LEAST << (SIZES - 1), MOST);
}

/// On the card, from a pool keeping nothing, whatever tests before left
/// in it: an ask of 192 KiB gets a buffer of the smallest size holding
/// it, and that buffer, given back, is kept and taken again by the next
/// such ask, the pool's bytes staying as they were; with only a mebibyte's
/// buffer kept, that one serves the ask; an ask past a mebibyte gets none.
#[test]
fn buffers_given_back_are_taken_again() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let_go_kept();
    let Some(first) = take(host, 3 * LEAST) else {
        panic!("no read-back buffer for 192 KiB");
    };
    let made = first.buffer.resource.clone();
    let size = first.size;
    drop(first);
    let alive = super::pool().alive;
    let Some(again) = take(host, 3 * LEAST) else {
        panic!("no read-back buffer for 192 KiB again");
    };
    let reused = again.buffer.resource == made;
    let size_again = again.size;
    drop(again);
    let alive_again = super::pool().alive;
    let_go_kept();
    let Some(largest) = take(host, MOST) else {
        panic!("no read-back buffer for a mebibyte");
    };
    drop(largest);
    let Some(served) = take(host, 3 * LEAST) else {
        panic!("no read-back buffer for 192 KiB with a mebibyte's kept");
    };
    let served_size = served.size;
    drop(served);
    assert!(reused, "the kept buffer was taken again");
    assert_eq!((size_again, size), (2, 2));
    assert_eq!(alive_again, alive);
    assert_eq!(served_size, SIZES - 1);
    assert!(take(host, MOST + 1).is_none());
}
