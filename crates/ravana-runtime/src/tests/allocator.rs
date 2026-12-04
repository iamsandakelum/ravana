//! Spec 02 3.10: the allocator Ravana's own Rust code uses.

use std::alloc::{GlobalAlloc, Layout};

use crate::allocator::{Chosen, names_process_heap};

/// The first bytes of a 16-byte text buffer holding `words`.
fn text(words: &[u8]) -> [u8; 16] {
    let mut buffer = [0_u8; 16];
    buffer[..words.len()].copy_from_slice(words);
    buffer
}

/// `system` in any case names the process heap; longer text, other text,
/// nothing, or a value too long for the buffer does not.
#[test]
fn the_process_heap_is_asked_by_name() {
    assert!(names_process_heap(&text(b"system"), 6));
    assert!(names_process_heap(&text(b"SyStEm"), 6));
    assert!(!names_process_heap(&text(b"systems"), 7));
    assert!(!names_process_heap(&text(b"mimalloc"), 8));
    assert!(!names_process_heap(&text(b""), 0));
    assert!(!names_process_heap(&text(b"system"), 21));
}

/// The chosen allocator gives blocks at the alignment asked, keeps their
/// bytes when they grow, zeroes what is asked zeroed, and takes them back.
#[test]
fn the_chosen_allocator_keeps_its_blocks() {
    for alignment in [8_usize, 64, 4096] {
        let Ok(layout) = Layout::from_size_align(100, alignment) else {
            panic!("a layout of 100 bytes at {alignment}");
        };
        let block = unsafe { Chosen.alloc(layout) };
        assert!(!block.is_null());
        assert_eq!(block.addr() % alignment, 0);
        unsafe { block.write_bytes(0x3C, 100) };
        let grown = unsafe { Chosen.realloc(block, layout, 5000) };
        assert!(!grown.is_null());
        let kept = unsafe { std::slice::from_raw_parts(grown, 100) };
        assert!(kept.iter().all(|&byte| byte == 0x3C));
        let Ok(bigger) = Layout::from_size_align(5000, alignment) else {
            panic!("a layout of 5000 bytes at {alignment}");
        };
        unsafe { Chosen.dealloc(grown, bigger) };
    }
    let Ok(layout) = Layout::from_size_align(256, 16) else {
        panic!("a layout of 256 bytes");
    };
    let zeroed = unsafe { Chosen.alloc_zeroed(layout) };
    let zeros = unsafe { std::slice::from_raw_parts(zeroed, 256) };
    assert!(zeros.iter().all(|&byte| byte == 0));
    unsafe { Chosen.dealloc(zeroed, layout) };
}
