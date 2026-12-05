use ravana_sys::vm::{self, Placement};

use super::install;
use crate::tests::{COMMIT, HIGH, release, serial};

/// `MEM_RESERVE`.
const RESERVE: u32 = 0x2000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `PAGE_GUARD`.
const GUARD: u32 = 0x100;

/// A page of 4 KiB.
const PAGE: usize = 0x1000;

/// The top of a thread's stack as Windows lays one out among the game's
/// memory: a page reserved only, a guard page, then two committed pages
/// with bytes of their own. The first byte, freed on drop.
struct Stack {
    /// The reserved page's first byte.
    base: usize,
}

impl Stack {
    /// Reserves four pages above 4 GiB and commits the last three, the
    /// first of those guarded, as Windows commits a stack's guard page.
    fn new() -> Self {
        let base = vm::allocate(None, 4 * PAGE, RESERVE, READ_WRITE, HIGH).unwrap();
        let commit = |at: usize, pages: usize, protect: u32| {
            vm::allocate(Some(at), pages * PAGE, COMMIT, protect, Placement::ANYWHERE).unwrap();
        };
        commit(base + PAGE, 1, READ_WRITE | GUARD);
        commit(base + 2 * PAGE, 2, READ_WRITE);
        assert!(ravana_sys::safe::write(base + 2 * PAGE, &[0x5A; 2 * PAGE]));
        Self { base }
    }

    /// Whether the guard page still has its guard.
    fn guarded(&self) -> bool {
        vm::query(self.base + PAGE).unwrap().protect & GUARD != 0
    }
}

impl Drop for Stack {
    /// Frees the reservation.
    fn drop(&mut self) {
        release(self.base);
    }
}

/// A read through the handler that sets off a thread's guard page, as a
/// window of title memory that holds a stack does when it is brought up,
/// fails the routine instead of ending the process, and the page is
/// guarded again each time, so the stack can still grow; a write fails
/// the same way, and the committed pages beyond read whole.
#[test]
fn guard_pages_fail_the_routines_and_keep_their_guards() {
    let _serial = serial();
    assert!(install());
    let stack = Stack::new();
    let mut out = vec![0_u8; 3 * PAGE];
    for _ in 0..3 {
        assert!(!ravana_sys::safe::read(stack.base + PAGE, &mut out));
        assert!(stack.guarded());
    }
    assert!(!ravana_sys::safe::read(stack.base, &mut out));
    assert!(stack.guarded());
    assert!(!ravana_sys::safe::write(stack.base + PAGE + 16, &[1; 16]));
    assert!(stack.guarded());
    assert!(ravana_sys::safe::read(
        stack.base + 2 * PAGE,
        &mut out[..2 * PAGE]
    ));
    assert!(out[..2 * PAGE].iter().all(|&byte| byte == 0x5A));
}
