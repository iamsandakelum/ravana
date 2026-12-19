//! The game's heap of per-instance shader constants given an overflow,
//! unless `RAVANA_CONSTANT_HEAP_OVERFLOW=0`. Every shader of a drawable
//! takes its constant buffers from one 18 MiB heap of 16-byte units in the
//! game's first graphics arena, through a lock-free bitmap allocator
//! (`+0xF9F00`). A far camera with a narrow field of view empties the heap,
//! and the allocator then fails silently: it marks the whole heap used and
//! hands out the 16 bytes before it, which no caller checks, and the run
//! ends in freezes of seconds, the game's trap at `+0x3E42D40` or a lost
//! device.
//!
//! The overflow lies where the card reads the heap. The game hands the card
//! a block as a 32-bit offset into the one buffer it makes over its
//! graphics regions, as wide as their reservation, and Ravana keeps that
//! whole reservation on the card as one buffer, filled at its making and
//! fed as the game states ranges written (`ravana_graphics::memory::feed`).
//! So the call reserving the regions is asked a last arena [`TAIL`] bytes
//! larger than the game's configuration makes it, while the game keeps its
//! own record of the arena's size: the game reserves, maps and pages the
//! tail with the arena, the card's buffer and the fed heap span it, nothing
//! the game lays out moves, and the game's layout of the arena never
//! reaches it. The tail costs its bytes of memory and of the card's from
//! the start.
//!
//! Where the allocator finds no run, and where it finds every unit used,
//! from which it read past its bitmap, a call goes to a stub that asks
//! Ravana for the block: given from the tail, opened 4 MiB at a time, it
//! goes out through the allocator's end; with the tail spent, the allocator
//! goes on as the game wrote it. In the game's free, a block outside the
//! heap comes to Ravana: the overflow takes its own back, and any other,
//! such as the 16 bytes before the heap, is left alone, where the game's
//! free set bits far past its bitmap. Build 1.0.2.1 only: every site is
//! checked before anything is written.

mod overflow;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, Frame, PatchError, detour};

use self::overflow::{Overflow, STEP, UNIT};

/// Whether the game's constant heap is given an overflow:
/// `RAVANA_CONSTANT_HEAP_OVERFLOW`, on unless 0.
static CONSTANT_HEAP_OVERFLOW: Flag =
    Flag::new("RAVANA_CONSTANT_HEAP_OVERFLOW", Rule::OnUnlessZero);

/// The bytes the last graphics arena is asked larger than the game makes
/// it, the overflow's tail: 32 MiB, near twice the heap.
const TAIL: usize = 32 << 20;

/// The game's page, on which its arenas lie.
const PAGE: usize = 64 << 10;

/// Where the game passes its arenas' sizes to the call reserving its
/// graphics regions: `vmovq r9, xmm6`, the first's in `r9`, then from
/// [`LAST_SIZE_FROM`] `vpextrq [rsp+0x20], xmm6, 1`, the last's on the
/// stack, `mov rbx, r15`, `imul rbx, r14`, `mov r8, rbx` and the call.
const ARGUMENT: usize = 0x5C5_FFAA;

/// The bytes at [`ARGUMENT`].
const ARGUMENT_CODE: [u8; 28] = [
    0xC4, 0xC1, 0xF9, 0x7E, 0xF1, 0xC4, 0xE3, 0xF9, 0x16, 0x74, 0x24, 0x20, 0x01, 0x4C, 0x89, 0xFB,
    0x49, 0x0F, 0xAF, 0xDE, 0x49, 0x89, 0xD8, 0xE8, 0x7A, 0x64, 0x22, 0xFC,
];

/// Where in [`ARGUMENT_CODE`] the last arena's size is stored.
const LAST_SIZE_FROM: usize = 5;

/// The bytes of that store, which the stub's call covers.
const LAST_SIZE: usize = 8;

/// The game's record of its arenas' sizes after the call:
/// `vmovdqu [rip+...], xmm6`, from `xmm6`, which the stub leaves as it was,
/// into [`ARENA_SIZES`].
const RECORD: usize = 0x5C5_FFDF;

/// The bytes at [`RECORD`].
const RECORD_CODE: [u8; 8] = [0xC5, 0xFA, 0x7F, 0x35, 0x89, 0xF1, 0x97, 0x01];

/// The reservation's sum of its five sizes: `lea rdi, [rdx+rcx]`,
/// `lea rsi, [r8+r9]`, `mov r13, r9` and on to `add rsi, [rbp+0x80]`, the
/// last arena's size from the stack.
const RESERVE: usize = 0x1E8_645B;

/// The bytes at [`RESERVE`].
const RESERVE_CODE: [u8; 31] = [
    0x48, 0x8D, 0x3C, 0x0A, 0x4B, 0x8D, 0x34, 0x08, 0x4D, 0x89, 0xCD, 0x4D, 0x89, 0xC4, 0x49, 0x89,
    0xCE, 0x48, 0x89, 0x55, 0x10, 0x48, 0x01, 0xFE, 0x48, 0x03, 0xB5, 0x80, 0x00, 0x00, 0x00,
];

/// The reservation's part for the last arena: `mov rbx, [rbp+0x80]`, its
/// size from the stack, its first byte, flags, kind and protection, and the
/// call of `XMemVirtualAlloc`; its pages are counted from `rbx` after.
const LAST_PART: usize = 0x1E8_664A;

/// The bytes at [`LAST_PART`].
const LAST_PART_CODE: [u8; 39] = [
    0x48, 0x8B, 0x9D, 0x80, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x4D, 0x08, 0x41, 0xB9, 0x27, 0x00, 0x00,
    0x00, 0x41, 0xB8, 0x00, 0x60, 0x40, 0x20, 0xC7, 0x44, 0x24, 0x20, 0x04, 0x20, 0x00, 0x00, 0x48,
    0x89, 0xDA, 0xE8, 0x4F, 0x96, 0x0B, 0x04,
];

/// `vpextrq [rsp+0x28], xmm6, 1`: the last arena's size stored where the
/// call's argument lies past the stub's return address.
const STORE_LAST: [u8; 8] = [0xC4, 0xE3, 0xF9, 0x16, 0x74, 0x24, 0x28, 0x01];

/// `add qword [rsp+0x28], imm32`, the tail's bytes following, then `ret`.
const ADD_TAIL: [u8; 5] = [0x48, 0x81, 0x44, 0x24, 0x28];

/// The allocator where its second pass found no run: `mov r8d, -1` and
/// `mov r14d, r15d`, which claim the whole heap and hand out the 16 bytes
/// before it. `rcx` holds where the block goes, `rdx` the units asked.
const NO_RUN: usize = 0xF_A018;

/// The bytes at [`NO_RUN`].
const NO_RUN_CODE: [u8; 9] = [0x41, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0x45, 0x89, 0xFE];

/// The allocator finding every unit used: `mov r14d, -1` and a `jmp` on,
/// which reads past the bitmap.
const ALL_USED: usize = 0xF_9FE9;

/// The bytes at [`ALL_USED`].
const ALL_USED_CODE: [u8; 8] = [0x41, 0xBE, 0xFF, 0xFF, 0xFF, 0xFF, 0xEB, 0x14];

/// `jmp` to [`NO_RUN`] in [`ALL_USED`]'s place, `int3` over the rest.
const TO_NO_RUN: [u8; 8] = [0xEB, 0x2D, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC];

/// The allocator's end: `mov [rcx], rax`, `mov qword [rcx+8], 0`, its
/// seven pops and `ret`, the block in `rax`.
const GIVEN: usize = 0xF_A09A;

/// The bytes at [`GIVEN`].
const GIVEN_CODE: [u8; 22] = [
    0x48, 0x89, 0x01, 0x48, 0xC7, 0x41, 0x08, 0x00, 0x00, 0x00, 0x00, 0x5B, 0x5D, 0x5F, 0x5E, 0x41,
    0x5C, 0x41, 0x5E, 0x41, 0x5F, 0xC3,
];

/// The free, `rcx` the block, `rdx` its bytes and `r8` the unit they are
/// rounded to: `lea rax, [rdx+r8-1]` and on to `sub ecx, [rip+...]`, the
/// block's offset in the heap, unchecked.
const FREE: usize = 0x4FB_0330;

/// The bytes at [`FREE`].
const FREE_CODE: [u8; 30] = [
    0x4A, 0x8D, 0x44, 0x02, 0xFF, 0x49, 0xF7, 0xD8, 0x49, 0x21, 0xC0, 0x49, 0x83, 0xC0, 0x0F, 0x49,
    0xC1, 0xE8, 0x04, 0x45, 0x85, 0xC0, 0x7E, 0x37, 0x2B, 0x0D, 0x0A, 0xDE, 0x65, 0x02,
];

/// The bytes of [`FREE_CODE`] the detour covers: the `lea`.
const FREE_COVERED: usize = 5;

/// The heap's first byte, then its bytes, set once by the game.
const HEAP_START: usize = 0x760_E158;

/// See [`HEAP_START`].
const HEAP_BYTES: usize = 0x760_E160;

/// The game's record of its last arena's first byte.
const LAST_ARENA: usize = 0x75D_F150;

/// The game's record of its arenas' sizes, the first's, then the last's.
const ARENA_SIZES: usize = 0x75D_F170;

/// The game's record of its last arena's size.
const LAST_ARENA_BYTES: usize = ARENA_SIZES + 8;

/// The opcode of `call rel32`.
const CALL: u8 = 0xE8;

/// `nop`, over the rest of [`NO_RUN`] after the call.
const NOP: u8 = 0x90;

/// `sub rsp, 0x58`: the stub's frame, its prolog.
const FRAME_OPEN: [u8; 4] = [0x48, 0x83, 0xEC, FRAME];

/// The bytes the stub's frame takes.
const FRAME: u8 = 0x58;

/// `mov [rsp+0x20], rax` to `mov [rsp+0x50], r11`: the registers the
/// allocator's own path needs, `rax` its compare, kept above the call's
/// shadow room.
const KEEP: [u8; 35] = [
    0x48, 0x89, 0x44, 0x24, 0x20, 0x48, 0x89, 0x4C, 0x24, 0x28, 0x48, 0x89, 0x54, 0x24, 0x30, 0x4C,
    0x89, 0x44, 0x24, 0x38, 0x4C, 0x89, 0x4C, 0x24, 0x40, 0x4C, 0x89, 0x54, 0x24, 0x48, 0x4C, 0x89,
    0x5C, 0x24, 0x50,
];

/// `mov rcx, rdx` and `mov rax, imm64`: the units asked as the argument,
/// the address of [`give`] following.
const UNITS_TO_GIVE: [u8; 5] = [0x48, 0x89, 0xD1, 0x48, 0xB8];

/// `call rax`, `test rax, rax` and `je rel8`: no block, to the game's path.
const CALL_GIVE: [u8; 6] = [0xFF, 0xD0, 0x48, 0x85, 0xC0, 0x74];

/// `mov rcx, [rsp+0x28]` and `mov r8, imm64`: where the block goes back in
/// `rcx`, the allocator's end following.
const BLOCK_GIVEN: [u8; 7] = [0x48, 0x8B, 0x4C, 0x24, 0x28, 0x49, 0xB8];

/// `mov [rsp+0x58], r8`, `add rsp, 0x58` and `ret`: the return goes to
/// the allocator's end.
const TO_THE_END: [u8; 10] = [0x4C, 0x89, 0x44, 0x24, FRAME, 0x48, 0x83, 0xC4, FRAME, 0xC3];

/// `mov rax, [rsp+0x20]` to `mov r11, [rsp+0x50]`, `r8` left out as the
/// allocator's own code sets it next: the registers kept, back.
const RESTORE: [u8; 30] = [
    0x48, 0x8B, 0x44, 0x24, 0x20, 0x48, 0x8B, 0x4C, 0x24, 0x28, 0x48, 0x8B, 0x54, 0x24, 0x30, 0x4C,
    0x8B, 0x4C, 0x24, 0x40, 0x4C, 0x8B, 0x54, 0x24, 0x48, 0x4C, 0x8B, 0x5C, 0x24, 0x50,
];

/// `add rsp, 0x58` and `ret`: back after the call, on the game's path.
const BACK: [u8; 5] = [0x48, 0x83, 0xC4, FRAME, 0xC3];

/// The image's base, once the sites are checked.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The free as it was.
static FREE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The overflow, made at the first block it is asked for.
static OVERFLOW: Mutex<Option<Overflow>> = Mutex::new(None);

/// Whether the tail was looked for and not found, said once.
static NO_TAIL: AtomicBool = AtomicBool::new(false);

/// Whether the tail was found spent, said once.
static SPENT: AtomicBool = AtomicBool::new(false);

/// The blocks freed that are neither the heap's nor the overflow's.
static STRANGERS: AtomicU64 = AtomicU64::new(0);

/// The game's free: the block, its bytes and the unit they are rounded to.
type Free = extern "system" fn(usize, usize, usize);

/// The overflow, held.
fn overflow() -> MutexGuard<'static, Option<Overflow>> {
    OVERFLOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the tail starts: the last arena's end by the game's record, where
/// the reservation holding it, `reservation`, ends [`TAIL`] bytes after it
/// and the tail lies on a page; none otherwise, as while the regions are
/// not made or were made without the tail.
fn tail_start(last: usize, bytes: usize, reservation: Option<(usize, usize)>) -> Option<usize> {
    let start = last.checked_add(bytes)?;
    let (first, length) = reservation?;
    let ends = first.checked_add(length)? == start.checked_add(TAIL)?;
    (last != 0 && start.is_multiple_of(PAGE) && ends).then_some(start)
}

/// The word at `address` of the game's memory, none where it cannot be
/// read.
fn word(address: usize) -> Option<usize> {
    let mut bytes = [0_u8; 8];
    ravana_sys::safe::read(address, &mut bytes)
        .then(|| u64::from_le_bytes(bytes))
        .and_then(|value| usize::try_from(value).ok())
}

/// Where the tail starts in the image at `base`, by the game's record of
/// its last arena and the platform's of the reservation holding the tail.
fn tail(base: usize) -> Option<usize> {
    let last = word(base + LAST_ARENA)?;
    let bytes = word(base + LAST_ARENA_BYTES)?;
    let reservation = ravana_platform::xmem::virt::reservation_32(last.checked_add(bytes)?, TAIL);
    tail_start(last, bytes, reservation)
}

/// Called by the stub where the allocator found no room, with the units
/// asked: the block's address in the overflow, or 0 for the allocator's
/// own path, the tail missing or spent.
extern "system" fn give(units: u64) -> u64 {
    let Some(units) = usize::try_from(units)
        .ok()
        .filter(|&units| units <= TAIL / UNIT)
    else {
        return 0;
    };
    let mut held = overflow();
    if held.is_none() {
        let Some(start) = tail(BASE.load(Ordering::Acquire)) else {
            if !NO_TAIL.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "host", "the game's constant heap had no room, and its graphics regions lack the overflow's tail; the game's allocator goes on as it was written (RAVANA_CONSTANT_HEAP_OVERFLOW)");
            }
            return 0;
        };
        *held = Some(Overflow::new(start, TAIL));
    }
    let Some(overflow) = held.as_mut() else {
        return 0;
    };
    let opened = overflow.bytes().0;
    let Some(at) = overflow.give(units) else {
        if !SPENT.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "host", units, tail_mib = TAIL >> 20, "the game's constant heap had no room, and its overflow is spent; the game's allocator goes on as it was written (RAVANA_CONSTANT_HEAP_OVERFLOW)");
        }
        return 0;
    };
    let (open, used, most) = overflow.bytes();
    if open != opened {
        tracing::info!(target: "host", open_mib = open >> 20, tail_mib = TAIL >> 20, used_kib = used >> 10, most_kib = most >> 10, "the game's constant heap had no room: its overflow is opened 4 MiB further (RAVANA_CONSTANT_HEAP_OVERFLOW)");
    }
    u64::try_from(at).unwrap_or(0)
}

/// The units the game's free counts in `bytes` rounded up to `unit`, as
/// its own code works them out; none where it counts none.
fn units_freed(bytes: usize, unit: usize) -> Option<usize> {
    let rounded = bytes.wrapping_add(unit).wrapping_sub(1) & unit.wrapping_neg();
    i32::try_from(rounded.wrapping_add(UNIT - 1) / UNIT)
        .ok()
        .filter(|&units| units > 0)
        .and_then(|units| usize::try_from(units).ok())
}

/// The heap's first byte and its bytes, in the image at `base`.
///
/// # Safety
///
/// `base` is the image's base, whose globals stay mapped.
unsafe fn heap(base: usize) -> (usize, usize) {
    let start =
        unsafe { std::ptr::with_exposed_provenance::<usize>(base + HEAP_START).read_volatile() };
    let bytes =
        unsafe { std::ptr::with_exposed_provenance::<usize>(base + HEAP_BYTES).read_volatile() };
    (start, bytes)
}

/// In place of the game's free: a block of the heap goes on to the free as
/// it was; one of the overflow's is taken back; any other is left alone,
/// said once.
extern "system" fn freed(block: usize, bytes: usize, unit: usize) {
    let (start, length) = unsafe { heap(BASE.load(Ordering::Acquire)) };
    if block.wrapping_sub(start) < length {
        let original =
            unsafe { std::mem::transmute::<usize, Free>(FREE_ORIGINAL.load(Ordering::Acquire)) };
        original(block, bytes, unit);
        return;
    }
    let Some(units) = units_freed(bytes, unit) else {
        return;
    };
    if overflow()
        .as_mut()
        .is_some_and(|overflow| overflow.take_back(block, units))
    {
        return;
    }
    if STRANGERS.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!(target: "host", block = format_args!("{block:#x}"), bytes, "the game frees a block that is neither its constant heap's nor the overflow's; it is left alone (RAVANA_CONSTANT_HEAP_OVERFLOW)");
    }
}

/// The stub the call at [`NO_RUN`] reaches, with [`give`] at `give` and
/// the allocator's end at `given`: in a frame of its own, the registers
/// the game's path needs kept, it asks [`give`] for the units in `rdx`; a
/// block goes out through the allocator's end with `rcx` as it was, and no
/// block returns to the game's path with every register as it was, after
/// the instructions the call covers.
fn give_code(give: u64, given: u64) -> Vec<u8> {
    let mut path = RESTORE.to_vec();
    path.extend_from_slice(&NO_RUN_CODE);
    path.extend_from_slice(&BACK);
    let mut out = BLOCK_GIVEN.to_vec();
    out.extend_from_slice(&given.to_le_bytes());
    out.extend_from_slice(&TO_THE_END);
    let mut code = FRAME_OPEN.to_vec();
    code.extend_from_slice(&KEEP);
    code.extend_from_slice(&UNITS_TO_GIVE);
    code.extend_from_slice(&give.to_le_bytes());
    code.extend_from_slice(&CALL_GIVE);
    code.push(u8::try_from(out.len()).unwrap_or(0));
    code.extend_from_slice(&out);
    code.extend_from_slice(&path);
    code
}

/// The stub the call in the last arena's store reaches: the store it
/// covers, past the call's return address, then [`TAIL`] added to it.
fn argument_code() -> Vec<u8> {
    let mut code = STORE_LAST.to_vec();
    code.extend_from_slice(&ADD_TAIL);
    code.extend_from_slice(&u32::try_from(TAIL).unwrap_or(0).to_le_bytes());
    code.push(0xC3);
    code
}

/// The call written at [`NO_RUN`] to the stub at `stub`, `nop` over the
/// rest; none out of a call's reach.
fn no_run_call(site: u64, stub: u64) -> Option<[u8; 9]> {
    let mut code = [NOP; 9];
    code[0] = CALL;
    code[1..5].copy_from_slice(&patch::rel32(site + 5, stub)?);
    Some(code)
}

/// What `error` stopped writing at `what`, for the log.
fn failed(what: &'static str) -> impl Fn(PatchError) -> String {
    move |error| format!("{what}: {error}")
}

/// Puts the overflow's code into the image at `base`: the free's detour
/// first, as no block of the overflow exists before the allocator can give
/// one, then the stub at [`NO_RUN`], the jump at [`ALL_USED`] and the tail
/// in the last arena's size passed to the reservation.
///
/// # Errors
///
/// What could not be written, and why; nothing is written after it.
///
/// # Safety
///
/// The image at `base` is the known build's, its sites checked, and none of
/// its code runs yet.
unsafe fn hook(base: usize) -> Result<(), String> {
    let free = freed as *const () as usize;
    let covered = &FREE_CODE[..FREE_COVERED];
    unsafe { detour::detour(base + FREE, covered, &[], free, &FREE_ORIGINAL) }
        .map_err(failed("the free"))?;
    let address = |at: usize| u64::try_from(at).map_err(|_| String::from("out of reach"));
    let site = address(base + NO_RUN)?;
    let code = give_code(address(give as *const () as usize)?, address(base + GIVEN)?);
    let length = address(code.len())?;
    let frame = Frame {
        prolog: 4,
        bytes: FRAME,
    };
    let stub = patch::place_function(site, length, frame, |_| Some(code))
        .map_err(failed("the stub where the allocator finds no run"))?;
    let call = no_run_call(site, stub).ok_or("the stub is out of reach")?;
    unsafe { detour::rewrite(base + NO_RUN, &NO_RUN_CODE, &call) }
        .map_err(failed("the allocator where it finds no run"))?;
    unsafe { detour::rewrite(base + ALL_USED, &ALL_USED_CODE, &TO_NO_RUN) }
        .map_err(failed("the allocator where it finds every unit used"))?;
    let store = &ARGUMENT_CODE[LAST_SIZE_FROM..LAST_SIZE_FROM + LAST_SIZE];
    let at = base + ARGUMENT + LAST_SIZE_FROM;
    unsafe { detour::call_stub(at, store, &argument_code()) }
        .map_err(failed("the last arena's size"))
}

/// Gives the game's constant heap its overflow in the image at `base`,
/// whose executable hashes to `build`, unless
/// `RAVANA_CONSTANT_HEAP_OVERFLOW=0`: every site checked first, the
/// game's code kept where one differs, said once. Called before the game
/// runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !CONSTANT_HEAP_OVERFLOW.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; the game's constant heap keeps no overflow (RAVANA_CONSTANT_HEAP_OVERFLOW)");
        return;
    }
    let sites: [(usize, &[u8]); 8] = [
        (ARGUMENT, &ARGUMENT_CODE),
        (RECORD, &RECORD_CODE),
        (RESERVE, &RESERVE_CODE),
        (LAST_PART, &LAST_PART_CODE),
        (NO_RUN, &NO_RUN_CODE),
        (ALL_USED, &ALL_USED_CODE),
        (GIVEN, &GIVEN_CODE),
        (FREE, &FREE_CODE),
    ];
    if let Some((offset, _)) = sites
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's constant heap differs from the known build's; it keeps no overflow (RAVANA_CONSTANT_HEAP_OVERFLOW)");
        return;
    }
    BASE.store(base, Ordering::Release);
    match unsafe { hook(base) } {
        Ok(()) => {
            tracing::info!(target: "host", tail_mib = TAIL >> 20, step_mib = STEP >> 20, "the game's constant heap has an overflow where its last graphics arena ends, which the card reads as it reads the heap (RAVANA_CONSTANT_HEAP_OVERFLOW)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's constant heap could not be given its overflow; what was written before stands, and the allocator keeps its own path where the overflow has no room (RAVANA_CONSTANT_HEAP_OVERFLOW)");
        }
    }
}
