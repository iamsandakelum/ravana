//! The notes the game's table fills leave for the binds on their thread.

use std::sync::atomic::Ordering;

use super::{COUNTS, Counted, filled, noted};

/// The count of `what` now.
fn counted(what: Counted) -> u64 {
    COUNTS[what as usize].load(Ordering::Relaxed)
}

/// A bind of the table its thread last filled takes the fill's layout, once;
/// a bind of another address, or of the same one again, finds none; a fill
/// no bind took is replaced by the next and counted; a note is the filling
/// thread's alone.
#[test]
fn binds_take_their_threads_fill() {
    let (noted_before, replaced_before) = (counted(Counted::Noted), counted(Counted::Replaced));
    filled(0x1000, 0xA0);
    assert_eq!(noted(0x1000), Some(0xA0));
    assert_eq!(noted(0x1000), None);
    filled(0x2000, 0xB0);
    assert_eq!(noted(0x3000), None);
    filled(0x3000, 0xC0);
    assert!(counted(Counted::Replaced) > replaced_before);
    assert_eq!(std::thread::spawn(|| noted(0x3000)).join().unwrap(), None);
    assert_eq!(noted(0x3000), Some(0xC0));
    assert!(counted(Counted::Noted) >= noted_before + 2);
}
