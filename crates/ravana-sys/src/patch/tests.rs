//! Tests of changes to code on executable pages of the test's own: a call
//! and a tail jump sent elsewhere still return where they should, wrong
//! bytes are refused untouched, a pointer is swapped only when it is the
//! one expected, and Windows unwinds placed code with a frame to its
//! caller.

use std::ffi::c_void;

use windows::Win32::System::Diagnostics::Debug::{
    CONTEXT, RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};

use super::{
    Frame, PatchError, holds, place_function, rel32, retarget, room_top, stub, swap_pointer,
};
use crate::vm::{self, Placement};

/// `lea rax, [rcx + 1]; ret`: its argument plus one.
const PLUS_ONE: [u8; 5] = [0x48, 0x8D, 0x41, 0x01, 0xC3];

/// Where the test function lives on the page.
const ORIGINAL: usize = 0;

/// Where the function that calls it lives.
const CALLER: usize = 0x100;

/// Where the function that jumps to it lives.
const JUMPER: usize = 0x200;

/// An executable page of the test's own, never freed: stubs may point
/// into it.
struct Page {
    /// Its first byte.
    base: usize,
}

impl Page {
    /// A page with the function, a caller of it and a tail jump to it.
    fn new() -> Self {
        let base = vm::allocate(None, 0x1000, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
        let page = Self { base };
        page.write(ORIGINAL, &PLUS_ONE);
        let mut caller = vec![0x48, 0x83, 0xEC, 0x28, 0xE8];
        caller.extend(rel32((base + CALLER + 9) as u64, (base + ORIGINAL) as u64).unwrap());
        caller.extend([0x48, 0x83, 0xC4, 0x28, 0xC3]);
        page.write(CALLER, &caller);
        let mut jumper = vec![0xE9];
        jumper.extend(rel32((base + JUMPER + 5) as u64, (base + ORIGINAL) as u64).unwrap());
        page.write(JUMPER, &jumper);
        page
    }

    /// Writes `code` at `offset`.
    fn write(&self, offset: usize, code: &[u8]) {
        let target = (self.base + offset) as *mut u8;
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), target, code.len()) };
    }

    /// Calls the function at `offset` with `value`.
    fn call(&self, offset: usize, value: u64) -> u64 {
        let function: extern "system" fn(u64) -> u64 =
            unsafe { std::mem::transmute(self.base + offset) };
        function(value)
    }
}

/// Ten times its argument, in place of the page's function.
extern "system" fn times_ten(value: u64) -> u64 {
    value * 10
}

/// A call and a tail jump sent elsewhere return their new results to the
/// callers; the function they went to stays as it was.
#[test]
fn sends_calls_and_jumps_elsewhere() {
    let page = Page::new();
    assert_eq!(page.call(CALLER, 4), 5);
    assert_eq!(page.call(JUMPER, 6), 7);
    let replacement = times_ten as *const () as usize;
    unsafe { retarget(page.base + CALLER + 4, page.base + ORIGINAL, replacement) }.unwrap();
    unsafe { retarget(page.base + JUMPER, page.base + ORIGINAL, replacement) }.unwrap();
    assert_eq!(page.call(CALLER, 4), 40);
    assert_eq!(page.call(JUMPER, 6), 60);
    assert_eq!(page.call(ORIGINAL, 8), 9);
    assert!(holds(page.base + ORIGINAL, &PLUS_ONE));
}

/// A site that does not go where expected, or is no call or jump, is
/// refused and left as it was.
#[test]
fn refuses_other_code() {
    let page = Page::new();
    let before =
        unsafe { std::slice::from_raw_parts((page.base + CALLER) as *const u8, 14) }.to_vec();
    let replacement = times_ten as *const () as usize;
    assert_eq!(
        unsafe { retarget(page.base + CALLER + 4, page.base + 1, replacement) },
        Err(PatchError::Mismatch)
    );
    assert_eq!(
        unsafe { retarget(page.base + CALLER, page.base + ORIGINAL, replacement) },
        Err(PatchError::Mismatch)
    );
    assert!(holds(page.base + CALLER, &before));
    assert_eq!(page.call(CALLER, 1), 2);
}

/// A pointer is swapped only when it holds the one expected.
#[test]
fn swaps_pointers() {
    let slot = Box::leak(Box::new(0x1234_usize));
    let at = std::ptr::from_mut(slot).addr();
    assert_eq!(
        unsafe { swap_pointer(at, 0x9999, 0x5678) },
        Err(PatchError::Mismatch)
    );
    assert_eq!(unsafe { (at as *const usize).read_volatile() }, 0x1234);
    unsafe { swap_pointer(at, 0x1234, 0x5678) }.unwrap();
    assert_eq!(unsafe { (at as *const usize).read_volatile() }, 0x5678);
}

/// `push rax; nop; pop rax; ret`: a function whose first byte puts eight
/// bytes below its return address.
const PUSHES: [u8; 4] = [0x50, 0x90, 0x58, 0xC3];

/// The frame of [`PUSHES`].
const PUSHED: Frame = Frame {
    prolog: 1,
    bytes: 8,
};

/// A thread's registers on sixteen bytes, as Windows unwinds them.
#[repr(C, align(16))]
struct Registers(CONTEXT);

/// The registers after Windows unwinds code placed at `at`, from `offset`
/// into it with the stack at `stack`: where it returns to and the stack
/// there.
fn unwound(at: u64, offset: u64, stack: &[u64]) -> (u64, u64) {
    let mut base = 0_u64;
    let entry = unsafe { RtlLookupFunctionEntry(at + offset, &raw mut base, None) };
    assert!(!entry.is_null());
    assert_eq!(base, at);
    let mut registers = Registers(CONTEXT::default());
    registers.0.Rip = at + offset;
    registers.0.Rsp = stack.as_ptr() as u64;
    let mut handler: *mut c_void = std::ptr::null_mut();
    let mut establisher = 0_u64;
    let _ = unsafe {
        RtlVirtualUnwind(
            UNW_FLAG_NHANDLER,
            base,
            at + offset,
            entry,
            &raw mut registers.0,
            &raw mut handler,
            &raw mut establisher,
            None,
        )
    };
    (registers.0.Rip, registers.0.Rsp - stack.as_ptr() as u64)
}

/// Code placed with a frame is found by Windows' lookup of unwind data,
/// over its code alone, and unwinds to its caller from anywhere in it:
/// before its push, inside its frame and in its epilogue. It runs.
#[test]
fn placed_functions_unwind_to_their_callers() {
    let site = placed_functions_unwind_to_their_callers as *const () as u64;
    let at = place_function(site, 16, PUSHED, |_| Some(PUSHES.to_vec())).unwrap();
    let mut base = 0_u64;
    let entry = unsafe { RtlLookupFunctionEntry(at, &raw mut base, None) };
    let found = unsafe { entry.read() };
    assert_eq!((found.BeginAddress, found.EndAddress), (0, 4));
    let past = unsafe { RtlLookupFunctionEntry(at + 4, &raw mut base, None) };
    assert!(past.is_null());
    let entered = [0x1111_2222, 0];
    assert_eq!(unwound(at, 0, &entered), (0x1111_2222, 8));
    let framed = [0x5555, 0x3333_4444, 0];
    assert_eq!(unwound(at, 1, &framed), (0x3333_4444, 16));
    assert_eq!(unwound(at, 2, &framed), (0x3333_4444, 16));
    assert_eq!(unwound(at, 3, &entered), (0x1111_2222, 8));
    let function: extern "system" fn() = unsafe { std::mem::transmute(at) };
    function();
}

/// A frame unwind data cannot give in one code, or code longer than its
/// room, is refused.
#[test]
fn refuses_frames_it_cannot_describe() {
    let site = refuses_frames_it_cannot_describe as *const () as u64;
    for bytes in [0, 4, 12, 136] {
        let frame = Frame { prolog: 1, bytes };
        assert_eq!(
            place_function(site, 16, frame, |_| Some(PUSHES.to_vec())),
            Err(PatchError::Unplaced)
        );
    }
    assert_eq!(
        place_function(site, 3, PUSHED, |_| Some(PUSHES.to_vec())),
        Err(PatchError::Unplaced)
    );
}

/// A stub is a jump through the address after it.
#[test]
fn stubs_jump_through_their_address() {
    let code = stub(0x0123_4567_89AB_CDEF);
    assert_eq!(code[..6], [0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(code[6..], 0x0123_4567_89AB_CDEF_u64.to_le_bytes());
    assert_eq!(rel32(100, 90), Some((-10_i32).to_le_bytes()));
    assert_eq!(rel32(0, 1 << 40), None);
}

/// Under the layer the room asked for a site is held to the last whole
/// granule below the top of a program's memory, which the layer refuses
/// to pass; elsewhere, and below the top, it is asked as wanted.
#[test]
fn room_stays_below_the_top_under_the_layer() {
    let top = 0x7FFF_FFFE_FFFF;
    assert_eq!(room_top(0x8000_0F26_FFFF, top, true), 0x7FFF_FFFE_FFFF);
    assert_eq!(room_top(0x8000_0F26_FFFF, top, false), 0x8000_0F26_FFFF);
    assert_eq!(room_top(0x1_C000_FFFF, top, true), 0x1_C000_FFFF);
    assert_eq!(room_top(u64::MAX, 0x7FFF_FFFF_FFFF, true), 0x7FFF_FFFF_FFFF);
}
