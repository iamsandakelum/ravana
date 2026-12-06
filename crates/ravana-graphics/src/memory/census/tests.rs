//! The census's classes and counts.

use std::sync::atomic::Ordering;

use super::{COUNTS, Class, Work, class_of, count, of};

/// Each reservation the title asks for falls in its class: the graphics
/// heap by its flags, the alias pool and the pager's pool by flags and
/// protection, the write-combined heap, a coherent heap by its label, and
/// anything else, or memory no one reservation holds, in the rest; a
/// window is a window whatever holds it, Ravana's arena apart.
#[test]
fn reservations_fall_in_their_class() {
    assert_eq!(class_of(Some((0x27, 0x404))), Class::Heap);
    assert_eq!(class_of(Some((0x23, 0x2404))), Class::Pool);
    assert_eq!(class_of(Some((0x23, 0x2004))), Class::Pager);
    assert_eq!(class_of(Some((0x283, 0x2404))), Class::WriteCombined);
    assert_eq!(class_of(Some((0x183, 0x2_2004))), Class::Coherent);
    assert_eq!(class_of(Some((0x3, 0x04))), Class::Other);
    assert_eq!(class_of(None), Class::Other);
    assert_eq!(of(0x7C_0000_0000, 64, true), Class::Window);
    assert_eq!(of(0x10, 64, false), Class::Other);
}

/// A window starting in Ravana's arena is told apart from other windows.
#[test]
fn windows_over_the_arena_are_their_own_class() {
    crate::memory::streamed::arena_span(0x7D_0000_0000, 0x1000_0000);
    assert_eq!(of(0x7D_0040_0000, 64, true), Class::ArenaWindow);
    assert_eq!(of(0x7D_1000_0000, 64, true), Class::Window);
    assert_eq!(of(0x7D_0040_0000, 64, false), Class::Other);
}

/// Work counted for a class adds to that class alone.
#[test]
fn work_is_counted_by_class() {
    let at =
        |class: Class, work: Work| COUNTS[class as usize][work as usize].load(Ordering::Relaxed);
    let before = (
        at(Class::Pool, Work::Declared),
        at(Class::Heap, Work::Declared),
    );
    count(Class::Pool, Work::Declared, 3);
    assert!(at(Class::Pool, Work::Declared) >= before.0 + 3);
    assert_eq!(at(Class::Heap, Work::Declared), before.1);
}
