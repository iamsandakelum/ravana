//! Tests of detours on executable pages of the test's own: a detoured
//! function runs its hook, which calls the function as it was; a moved
//! RIP-relative operand still reads what it read; other code is refused
//! untouched; a replaced function runs only its replacement; a rewrite
//! and a call to a stub change what the code does.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{call_stub, detour, replace, rewrite};
use crate::patch::{PatchError, holds};
use crate::vm::{self, Placement};

/// `lea rax, [rcx + 1]; nop; ret`: its argument plus one, its first five
/// bytes two whole instructions.
const PLUS_ONE: [u8; 6] = [0x48, 0x8D, 0x41, 0x01, 0x90, 0xC3];

/// `mov rax, [rip + 9]; ret`, then padding and the word it reads, at 16.
const READS_WORD: [u8; 8] = [0x48, 0x8B, 0x05, 0x09, 0x00, 0x00, 0x00, 0xC3];

/// The word [`READS_WORD`] reads.
const WORD: u64 = 0x0123_4567_89AB_CDEF;

/// What runs the detoured function as it was.
static PLUS_ONE_AS_IT_WAS: AtomicUsize = AtomicUsize::new(0);

/// What runs the detoured word reader as it was.
static READS_WORD_AS_IT_WAS: AtomicUsize = AtomicUsize::new(0);

/// An executable page of the test's own with `code` at its start, never
/// freed: relays may point into it.
fn page_with(code: &[u8]) -> usize {
    let base = vm::allocate(None, 0x1000, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), base as *mut u8, code.len()) };
    base
}

/// Calls the function at `at` with `value`.
fn call(at: usize, value: u64) -> u64 {
    let function: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(at) };
    function(value)
}

/// The detoured function's hook: the function as it was, plus one hundred.
extern "system" fn plus_hundred(value: u64) -> u64 {
    call(PLUS_ONE_AS_IT_WAS.load(Ordering::Acquire), value) + 100
}

/// The word reader's hook: what the reader as it was reads, its bits
/// turned over.
extern "system" fn turned(value: u64) -> u64 {
    !call(READS_WORD_AS_IT_WAS.load(Ordering::Acquire), value)
}

/// Ten times its argument, in place of a function.
extern "system" fn times_ten(value: u64) -> u64 {
    value * 10
}

#[test]
fn detoured_functions_run_their_hooks_and_stay_callable() {
    let base = page_with(&PLUS_ONE);
    assert_eq!(call(base, 1), 2);
    unsafe {
        detour(
            base,
            &PLUS_ONE[..5],
            &[],
            plus_hundred as *const () as usize,
            &PLUS_ONE_AS_IT_WAS,
        )
    }
    .unwrap();
    assert_eq!(call(base, 1), 102);
    assert_eq!(call(PLUS_ONE_AS_IT_WAS.load(Ordering::Acquire), 1), 2);
    assert!(holds(base, &[0xE9]));
}

#[test]
fn moved_operands_read_what_they_read() {
    let base = page_with(&READS_WORD);
    unsafe { std::ptr::write_unaligned((base + 16) as *mut u64, WORD) };
    assert_eq!(call(base, 0), WORD);
    unsafe {
        detour(
            base,
            &READS_WORD[..7],
            &[3],
            turned as *const () as usize,
            &READS_WORD_AS_IT_WAS,
        )
    }
    .unwrap();
    assert_eq!(call(base, 0), !WORD);
}

#[test]
fn other_code_is_refused_untouched() {
    let base = page_with(&PLUS_ONE);
    let other = [0x48, 0x8D, 0x41, 0x02, 0x90];
    let original = AtomicUsize::new(0);
    let refused = unsafe {
        detour(
            base,
            &other,
            &[],
            plus_hundred as *const () as usize,
            &original,
        )
    };
    assert_eq!(refused, Err(PatchError::Mismatch));
    assert_eq!(original.load(Ordering::Acquire), 0);
    assert!(holds(base, &PLUS_ONE));
    let short = unsafe {
        detour(
            base,
            &PLUS_ONE[..4],
            &[],
            plus_hundred as *const () as usize,
            &original,
        )
    };
    assert_eq!(short, Err(PatchError::Unplaced));
    let stray = unsafe {
        detour(
            base,
            &PLUS_ONE[..5],
            &[3],
            plus_hundred as *const () as usize,
            &original,
        )
    };
    assert_eq!(stray, Err(PatchError::Unplaced));
    assert_eq!(call(base, 3), 4);
}

#[test]
fn replaced_functions_run_only_the_replacement() {
    let base = page_with(&PLUS_ONE);
    unsafe { replace(base, &PLUS_ONE[..5], times_ten as *const () as usize) }.unwrap();
    assert_eq!(call(base, 7), 70);
    assert!(holds(base + 5, &[0xC3]));
}

#[test]
fn rewrites_and_stub_calls_change_the_code() {
    let base = page_with(&PLUS_ONE);
    unsafe { rewrite(base, &[0x48, 0x8D, 0x41, 0x01], &[0x48, 0x8D, 0x41, 0x05]) }.unwrap();
    assert_eq!(call(base, 1), 6);
    assert_eq!(
        unsafe { rewrite(base, &[0x48, 0x8D, 0x41, 0x01], &[0x90; 4]) },
        Err(PatchError::Mismatch)
    );
    let other = page_with(&PLUS_ONE);
    let doubles = [0x48, 0x8D, 0x04, 0x09, 0xC3];
    unsafe { call_stub(other, &PLUS_ONE[..5], &doubles) }.unwrap();
    assert_eq!(call(other, 21), 42);
}
