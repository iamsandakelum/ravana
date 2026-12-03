use std::sync::atomic::Ordering;

use super::{compute, copy_beside, flags};
use crate::decode::Kind;
use crate::quiet::{BLOCK, block_of};
use crate::settings;
use crate::tests::{Changed, Shown, peek, reported, serial};

/// The flags an instruction may differ in: carry, parity, adjust, zero,
/// sign and overflow.
const ARITHMETIC_FLAGS: u32 = 0x8D5;

/// Runs `instruction` on the processor with `rax` = `a`, `rcx` = `b` and
/// the carry flag first set to `carry`; the result in `rax` and the flags.
macro_rules! on_cpu {
    ($instruction:literal, $a:expr, $b:expr, $carry:expr) => {{
        let mut value: u64 = $a;
        let flags: u64;
        unsafe {
            std::arch::asm!(
                "bt {carry}, 0",
                $instruction,
                "pushfq",
                "pop {flags}",
                carry = in(reg) u64::from($carry),
                flags = lateout(reg) flags,
                inout("rax") value,
                in("rcx") $b,
            );
        }
        (value, u32::try_from(flags & 0xFFFF_FFFF).unwrap())
    }};
}

/// What the processor leaves for `kind` at `size` bytes, or for `inc` and
/// `dec` with `step`.
fn processor(kind: Kind, size: usize, step: bool, a: u64, b: u64, carry: bool) -> (u64, u32) {
    match (kind, size, step) {
        (Kind::Add, 1, false) => on_cpu!("add al, cl", a, b, carry),
        (Kind::Add, 2, false) => on_cpu!("add ax, cx", a, b, carry),
        (Kind::Add, 4, false) => on_cpu!("add eax, ecx", a, b, carry),
        (Kind::Add, _, false) => on_cpu!("add rax, rcx", a, b, carry),
        (Kind::Sub, 1, false) => on_cpu!("sub al, cl", a, b, carry),
        (Kind::Sub, 2, false) => on_cpu!("sub ax, cx", a, b, carry),
        (Kind::Sub, 4, false) => on_cpu!("sub eax, ecx", a, b, carry),
        (Kind::Sub, _, false) => on_cpu!("sub rax, rcx", a, b, carry),
        (Kind::Or, 1, _) => on_cpu!("or al, cl", a, b, carry),
        (Kind::Or, 2, _) => on_cpu!("or ax, cx", a, b, carry),
        (Kind::Or, 4, _) => on_cpu!("or eax, ecx", a, b, carry),
        (Kind::Or, _, _) => on_cpu!("or rax, rcx", a, b, carry),
        (Kind::And, 1, _) => on_cpu!("and al, cl", a, b, carry),
        (Kind::And, 2, _) => on_cpu!("and ax, cx", a, b, carry),
        (Kind::And, 4, _) => on_cpu!("and eax, ecx", a, b, carry),
        (Kind::And, _, _) => on_cpu!("and rax, rcx", a, b, carry),
        (Kind::Xor, 1, _) => on_cpu!("xor al, cl", a, b, carry),
        (Kind::Xor, 2, _) => on_cpu!("xor ax, cx", a, b, carry),
        (Kind::Xor, 4, _) => on_cpu!("xor eax, ecx", a, b, carry),
        (Kind::Xor, _, _) => on_cpu!("xor rax, rcx", a, b, carry),
        (Kind::Add, 1, true) => on_cpu!("inc al", a, b, carry),
        (Kind::Add, 2, true) => on_cpu!("inc ax", a, b, carry),
        (Kind::Add, 4, true) => on_cpu!("inc eax", a, b, carry),
        (Kind::Add, _, true) => on_cpu!("inc rax", a, b, carry),
        (Kind::Sub, 1, true) => on_cpu!("dec al", a, b, carry),
        (Kind::Sub, 2, true) => on_cpu!("dec ax", a, b, carry),
        (Kind::Sub, 4, true) => on_cpu!("dec eax", a, b, carry),
        (Kind::Sub, _, true) => on_cpu!("dec rax", a, b, carry),
    }
}

/// The flags of arithmetic match the processor's on random operands at
/// every size, the adjust flag compared only where it is defined, and the
/// carry kept by increments and decrements.
#[test]
fn flags_match_the_processor() {
    let mut noise: u64 = 0xDEAD_BEEF_1234_5678;
    let mut next = || {
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        noise
    };
    for _ in 0..20_000 {
        let raw = next();
        let a = if raw.trailing_zeros() >= 2 {
            raw >> 60
        } else {
            next()
        };
        let b = if raw & 0b1100 == 0 { a } else { next() };
        let size = [1, 2, 4, 8][usize::try_from(raw >> 4 & 3).unwrap()];
        let kind = [Kind::Add, Kind::Sub, Kind::Or, Kind::And, Kind::Xor]
            [usize::try_from((raw >> 6) % 5).unwrap()];
        let step = matches!(kind, Kind::Add | Kind::Sub) && (raw >> 9).trailing_zeros() >= 2;
        let carry = raw >> 11 & 1 == 1;
        let b = if step { 1 } else { b };
        let (expected, cpu) = processor(kind, size, step, a, b, carry);
        let mask = crate::decode::mask(size);
        let result = compute(kind, a & mask, b & mask, size);
        assert_eq!(result, expected & mask, "{kind:?} {size} {a:#x} {b:#x}");
        let before = u32::from(carry);
        let ours = flags(kind, a, b, result, size, before, step);
        let compared = if matches!(kind, Kind::Add | Kind::Sub) {
            ARITHMETIC_FLAGS
        } else {
            ARITHMETIC_FLAGS & !0x10
        };
        assert_eq!(
            ours & compared,
            cpu & compared,
            "{kind:?} {size} step {step} {a:#x} {b:#x} carry {carry}"
        );
    }
}

/// Stores `value` at `address` with `mov dword ptr [rcx], edx`, as the
/// game's code does. Only ever given memory a test made for the game.
fn write_dword(address: usize, value: u32) {
    unsafe {
        std::arch::asm!(
            "mov dword ptr [rcx], edx",
            in("rcx") address,
            in("edx") value,
            options(nostack)
        );
    }
}

/// Decrements the dword at `address` with `lock dec dword ptr [rcx]`.
/// Only ever given memory a test made for the game.
fn locked_decrement(address: usize) {
    unsafe {
        std::arch::asm!(
            "lock dec dword ptr [rcx]",
            in("rcx") address,
            options(nostack)
        );
    }
}

/// A plain copy, as the game's own `memcpy` would make it.
fn plain_copy(dst: usize, src: usize, len: usize) {
    ravana_sys::safe::copy(dst, src, len);
}

/// The dword at `address`.
fn dword(address: usize) -> u32 {
    let mut bytes = [0_u8; 4];
    assert!(ravana_sys::safe::read(address, &mut bytes));
    u32::from_le_bytes(bytes)
}

/// Case 8.9.68: the game's stores and copies leave the guard, with stores
/// and copies beside guards on: over 200 rounds of a store, a locked
/// decrement through the other view and a copy across a block line, the
/// bytes are right at both views, the guard stays, and every round each
/// view reports both pages once, then nothing; copies of identical bytes
/// leave both views read-only; twenty stores to one block open it.
fn stores_and_copies_leave_the_guard(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    let settings = settings::get();
    let copying = settings.copy_beside.swap(true, Ordering::Relaxed);
    let storing = settings.store_beside.swap(true, Ordering::Relaxed);
    let shown = Shown::new(2, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    for _ in 0..2 {
        reported(a.0, a.1).unwrap();
        reported(b.0, b.1).unwrap();
    }
    let both = |view: (usize, usize)| vec![block_of(view.0), block_of(view.0) + 1];
    let mut stayed = 0;
    let mut counter: u32 = 1_000_000;
    write_dword(b.0 + 0x100, counter);
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    for round in 0..200_u32 {
        write_dword(a.0 + 0x40, round);
        locked_decrement(b.0 + 0x100);
        counter -= 1;
        let source = (round.wrapping_mul(0x9E37_79B9) | 1)
            .to_le_bytes()
            .repeat(4);
        copy_beside(a.0 + BLOCK - 8, source.as_ptr().addr(), 16, plain_copy);
        assert_eq!(dword(a.0 + 0x40), round);
        assert_eq!(dword(b.0 + 0x40), round);
        assert_eq!(dword(a.0 + 0x100), counter);
        for (offset, &byte) in source.iter().enumerate() {
            assert_eq!(peek(b.0 + BLOCK - 8 + offset), byte);
        }
        if !ravana_sys::vm::writable(a.0, 1) && !ravana_sys::vm::writable(b.0, 1) {
            stayed += 1;
        }
        assert_eq!(reported(a.0, a.1).unwrap(), both(a), "round {round}");
        assert_eq!(reported(b.0, b.1).unwrap(), both(b), "round {round}");
        assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
        assert_eq!(reported(b.0, b.1).unwrap(), Vec::<u64>::new());
    }
    assert!(stayed > 10, "the guard stayed {stayed} times");
    let same = [0_u8; 32];
    copy_beside(a.0 + 0x800, same.as_ptr().addr(), 32, plain_copy);
    assert!(!ravana_sys::vm::writable(a.0, 1) && !ravana_sys::vm::writable(b.0, 1));
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
    for round in 0..20 {
        write_dword(a.0 + 0x200 + round * 4, 7 + u32::try_from(round).unwrap());
    }
    assert!(ravana_sys::vm::writable(a.0, 1));
    settings.copy_beside.store(copying, Ordering::Relaxed);
    settings.store_beside.store(storing, Ordering::Relaxed);
}

/// Case 8.9.68, locked and (case 8.9.78) unlocked.
#[test]
fn the_games_stores_and_copies_leave_the_guard() {
    let _serial = serial();
    stores_and_copies_leave_the_guard(false);
    stores_and_copies_leave_the_guard(true);
}
