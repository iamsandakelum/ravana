//! The game's stores beside the guards. A protection change costs about
//! 5 µs and runs one at a time for the whole process; most of the game's
//! faulting writes are single stores into objects (a flag, a reference
//! count, a free-list link) and its `memcpy`. A store that faults on a
//! guarded block is decoded and done through Ravana's own view of the same
//! page instead, the block staying read-only and clean, within the
//! block's share; a store that would leave memory as it was is skipped.

use std::sync::atomic::{AtomicU64, Ordering};

use ravana_sys::fault::Fault;

use crate::decode::{self, Kind, Operation, Register, Store, Thread};
use crate::guards::{self, Put};
use crate::quiet::{READ_ONLY, block_of};
use crate::{os, settings, sites};

/// Units a store weighs against its block's share.
const STORE_WEIGHT: u32 = 8;

/// Units a part of a copy weighs.
const COPY_WEIGHT: u32 = 1;

/// Slots of the site table.
const SITES: usize = 1_024;

/// Overruns past which a site is given another chance.
const OVERRUNS_FORGIVEN: u64 = 4_096;

/// Per faulting instruction (by its address hashed): low 32 bits the
/// stores done through own views, high 32 the times a block ran out of
/// share there.
static SITE_TABLE: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];

/// Stores done through own views.
static DONE: AtomicU64 = AtomicU64::new(0);

/// Faulting stores not understood.
static NOT_UNDERSTOOD: AtomicU64 = AtomicU64::new(0);

/// Stores that would have left memory as it was, skipped.
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Blocks opened because their share ran out.
static OPENED: AtomicU64 = AtomicU64::new(0);

/// Parts of copies that left memory as it was, skipped.
static PARTS_SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Parts of copies put through own views.
static PARTS_PUT: AtomicU64 = AtomicU64::new(0);

/// The carry flag.
const CF: u32 = 0x1;

/// The parity flag.
const PF: u32 = 0x4;

/// The adjust flag.
const AF: u32 = 0x10;

/// The zero flag.
const ZF: u32 = 0x40;

/// The sign flag.
const SF: u32 = 0x80;

/// The overflow flag.
const OF: u32 = 0x800;

/// The faulting thread, as the decoder reads it.
struct Faulting<'a, 'b>(&'a Fault<'b>);

impl Thread for Faulting<'_, '_> {
    /// General register `number`.
    fn register(&self, number: u8) -> u64 {
        self.0.register(number)
    }

    /// The low half of vector register `number`.
    fn vector(&self, number: u8) -> u128 {
        self.0.vector(number)
    }

    /// The high half of 256-bit vector register `number`.
    fn vector_high(&self, number: u8) -> u128 {
        self.0.vector_high(number)
    }
}

/// The site table's slot of the instruction at `at`.
fn site(at: usize) -> &'static AtomicU64 {
    let hash = (at as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 54;
    &SITE_TABLE[usize::try_from(hash).unwrap_or(0) % SITES]
}

/// Adds one overrun to a site; past [`OVERRUNS_FORGIVEN`] the site starts
/// again.
fn overrun(slot: &AtomicU64) {
    let next = slot.fetch_add(1 << 32, Ordering::Relaxed) + (1 << 32);
    if next >> 32 > OVERRUNS_FORGIVEN {
        slot.store(0, Ordering::Relaxed);
    }
}

/// Up to 15 bytes of code at `at`; when they cannot all be read, those up
/// to the end of the 4 KiB page.
pub(crate) fn code_at(at: usize) -> Vec<u8> {
    let mut code = vec![0_u8; decode::LONGEST];
    if ravana_sys::safe::read(at, &mut code) {
        return code;
    }
    code.truncate((at | 0xFFF) + 1 - at);
    if ravana_sys::safe::read(at, &mut code) {
        code
    } else {
        Vec::new()
    }
}

/// Does the game's store that faulted on a guarded block through Ravana's
/// own view of the page, or skips it when it would leave memory as it
/// was; true when the thread may run on after it, false when the block
/// must be opened as before.
pub(crate) fn store(fault: &mut Fault<'_>) -> bool {
    let Some(address) = fault.address() else {
        return false;
    };
    let at = fault.instruction();
    let code = code_at(at);
    let Some(store) = decode::decode(&code, at, &Faulting(fault)) else {
        NOT_UNDERSTOOD.fetch_add(1, Ordering::Relaxed);
        return false;
    };
    let end = store.target.wrapping_add(store.size);
    if !(store.target..end).contains(&address) || block_of(store.target) != block_of(end - 1) {
        NOT_UNDERSTOOD.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let block = block_of(address);
    if let Some((changed, flags)) = predict(&store, fault) {
        sites::learn(at, changed, &code[..store.length], &store);
        if !changed && guards::nothing_put(block) {
            fault.set_flags(flags);
            fault.set_instruction(at + store.length);
            SKIPPED.fetch_add(1, Ordering::Relaxed);
            return true;
        }
    }
    let slot = site(at);
    let counts = slot.load(Ordering::Relaxed);
    let (done, overruns) = (counts & 0xFFFF_FFFF, counts >> 32);
    if overruns >= 4 && overruns * 12 >= done {
        overrun(slot);
        return false;
    }
    let mut performed = true;
    let put = guards::put_beside(block, STORE_WEIGHT, |distance| {
        performed = perform(&store, store.target.wrapping_add_signed(distance), fault);
        performed
    });
    match put {
        Put::Done => {
            fault.set_instruction(at + store.length);
            slot.fetch_add(1, Ordering::Relaxed);
            DONE.fetch_add(1, Ordering::Relaxed);
            true
        }
        Put::Full => {
            overrun(slot);
            OPENED.fetch_add(1, Ordering::Relaxed);
            false
        }
        Put::Cannot => {
            if !performed {
                NOT_UNDERSTOOD.fetch_add(1, Ordering::Relaxed);
            }
            false
        }
    }
}

/// Whether a store would change memory, and the flags it would leave,
/// worked out from what is there; not for locked stores or exchanges.
fn predict(store: &Store, fault: &Fault<'_>) -> Option<(bool, u32)> {
    if store.locked {
        return None;
    }
    let mut old = [0_u8; 32];
    if !ravana_sys::safe::read(store.target, &mut old[..store.size]) {
        return None;
    }
    match store.operation {
        Operation::Put(bytes) => Some((bytes[..store.size] != old[..store.size], fault.flags())),
        Operation::Arithmetic {
            kind,
            value,
            keep_carry,
        } if store.size <= 8 => {
            let mut word = [0_u8; 8];
            word[..store.size].copy_from_slice(&old[..store.size]);
            let old = u64::from_le_bytes(word);
            let result = compute(kind, old, value, store.size);
            let flags = flags(
                kind,
                old,
                value,
                result,
                store.size,
                fault.flags(),
                keep_carry,
            );
            Some((result != old, flags))
        }
        _ => None,
    }
}

/// `a` and `b` combined by `kind`, cut to `size` bytes.
pub(crate) fn compute(kind: Kind, a: u64, b: u64, size: usize) -> u64 {
    let result = match kind {
        Kind::Add => a.wrapping_add(b),
        Kind::Or => a | b,
        Kind::And => a & b,
        Kind::Sub => a.wrapping_sub(b),
        Kind::Xor => a ^ b,
    };
    result & decode::mask(size)
}

/// The flags arithmetic of `kind` on `size` bytes leaves when `a` and `b`
/// give `r`: zero, sign and parity always; carry, overflow and adjust for
/// adds and subtracts, cleared by logic; carry kept by `inc` and `dec`;
/// every other bit of `old` kept.
pub(crate) fn flags(
    kind: Kind,
    a: u64,
    b: u64,
    r: u64,
    size: usize,
    old: u32,
    keep_carry: bool,
) -> u32 {
    let mask = decode::mask(size);
    let top = 1_u64 << (size * 8 - 1);
    let (a, b, r) = (a & mask, b & mask, r & mask);
    let mut flags = old & !(CF | PF | AF | ZF | SF | OF);
    if r == 0 {
        flags |= ZF;
    }
    if r & top != 0 {
        flags |= SF;
    }
    if (r & 0xFF).count_ones().is_multiple_of(2) {
        flags |= PF;
    }
    let (carry, overflow) = match kind {
        Kind::Add => (r < a, (a ^ r) & (b ^ r) & top != 0),
        Kind::Sub => (a < b, (a ^ b) & (a ^ r) & top != 0),
        Kind::Or | Kind::And | Kind::Xor => (false, false),
    };
    if carry {
        flags |= CF;
    }
    if overflow {
        flags |= OF;
    }
    if matches!(kind, Kind::Add | Kind::Sub) && (a ^ b ^ r) & 0x10 != 0 {
        flags |= AF;
    }
    if keep_carry {
        flags = (flags & !CF) | (old & CF);
    }
    flags
}

/// Writes `value` to `register` as an instruction of `size` bytes does: 4
/// bytes clear the upper half, 1 and 2 keep the rest.
fn write_register(fault: &mut Fault<'_>, register: Register, size: usize, value: u64) {
    let full = fault.register(register.number);
    let new = match (size, register.high) {
        (1, true) => (full & !0xFF00) | ((value & 0xFF) << 8),
        (1, false) => (full & !0xFF) | (value & 0xFF),
        (2, _) => (full & !0xFFFF) | (value & 0xFFFF),
        (4, _) => value & 0xFFFF_FFFF,
        _ => value,
    };
    fault.set_register(register.number, new);
}

/// Reads, combines and writes `size` bytes at `own` with `combine`: in a
/// compare-and-swap loop when `locked`. The old value, or `None` when a
/// locked operation's address is not aligned.
fn read_modify_write(
    own: usize,
    size: usize,
    locked: bool,
    combine: impl Fn(u64) -> u64,
) -> Option<u64> {
    if !locked {
        let old = os::own_load(own, size);
        os::own_store(own, size, combine(old));
        return Some(old);
    }
    loop {
        let old = os::own_load(own, size);
        let found = os::own_compare_swap(own, size, old, combine(old))?;
        if found == old {
            return Some(old);
        }
    }
}

/// Performs `store` at `own`, Ravana's own address of its target, on the
/// faulting thread's registers; false when it cannot be (a locked operation
/// on an address not aligned to its size).
fn perform(store: &Store, own: usize, fault: &mut Fault<'_>) -> bool {
    let size = store.size;
    match store.operation {
        Operation::Put(bytes) => {
            if size <= 8 && ravana_sys::raw::aligned(own, size) {
                let mut word = [0_u8; 8];
                word[..size].copy_from_slice(&bytes[..size]);
                os::own_store(own, size, u64::from_le_bytes(word));
                true
            } else {
                ravana_sys::safe::write(own, &bytes[..size])
            }
        }
        Operation::Arithmetic {
            kind,
            value,
            keep_carry,
        } => size <= 8 && combine(store, own, fault, kind, value, keep_carry).is_some(),
        Operation::Exchange(register) => {
            let value = decode::value_of(register, size, &Faulting(fault));
            let Some(old) = os::own_swap(own, size, value) else {
                return false;
            };
            write_register(fault, register, size, old);
            true
        }
        Operation::ExchangeAdd(register) => {
            let value = decode::value_of(register, size, &Faulting(fault));
            let Some(old) = combine(store, own, fault, Kind::Add, value, false) else {
                return false;
            };
            write_register(fault, register, size, old);
            true
        }
        Operation::CompareExchange(register) => compare_exchange(store, own, fault, register),
    }
}

/// Combines `size` bytes at `own` with `value` by `kind`, atomically when
/// the store is locked, and leaves the flags the instruction leaves; the
/// old value, or `None` when a locked store's address is not aligned.
fn combine(
    store: &Store,
    own: usize,
    fault: &mut Fault<'_>,
    kind: Kind,
    value: u64,
    keep_carry: bool,
) -> Option<u64> {
    let size = store.size;
    let old = read_modify_write(own, size, store.locked, |old| {
        compute(kind, old, value, size)
    })?;
    let result = compute(kind, old, value, size);
    let before = fault.flags();
    fault.set_flags(flags(kind, old, value, result, size, before, keep_carry));
    Some(old)
}

/// A compare-exchange at `own`: where memory equals `rax` (cut to the
/// size) the register goes in, else `rax` takes memory; the flags are those
/// of `rax` minus memory. False when a locked store's address is not
/// aligned.
fn compare_exchange(store: &Store, own: usize, fault: &mut Fault<'_>, register: Register) -> bool {
    let size = store.size;
    let expected = fault.register(0) & decode::mask(size);
    let new = decode::value_of(register, size, &Faulting(fault));
    let found = if store.locked {
        let Some(found) = os::own_compare_swap(own, size, expected, new) else {
            return false;
        };
        found
    } else {
        let found = os::own_load(own, size);
        if found == expected {
            os::own_store(own, size, new);
        }
        found
    };
    let result = compute(Kind::Sub, expected, found, size);
    let before = fault.flags();
    fault.set_flags(flags(
        Kind::Sub,
        expected,
        found,
        result,
        size,
        before,
        false,
    ));
    if found != expected {
        let rax = Register {
            number: 0,
            high: false,
        };
        write_register(fault, rax, size, found);
    }
    true
}

/// The game's `memcpy` or `memmove` through the guards: guarded parts of
/// the destination go in beside their guards (skipped where they already
/// hold the bytes), the rest at the game's address. With nothing guarded,
/// with copies beside guards off, or where source and destination meet,
/// `original` does it all.
pub fn copy_beside(dst: usize, src: usize, len: usize, original: fn(usize, usize, usize)) {
    let meet = dst < src.saturating_add(len) && src < dst.saturating_add(len);
    let (first, last) = guards::blocks_of(dst, dst.saturating_add(len));
    if len == 0
        || meet
        || !settings::get().copy_beside.load(Ordering::Relaxed)
        || !READ_ONLY.any_set(first, last)
    {
        original(dst, src, len);
        return;
    }
    let mut done = 0;
    while done < len {
        let at = dst + done;
        let part = (len - done).min((at | 0xFFFF) + 1 - at);
        let from = src + done;
        let block = block_of(at);
        if READ_ONLY.test(block) {
            let mut there = vec![0_u8; part];
            let mut wanted = vec![0_u8; part];
            let same = ravana_sys::safe::read(at, &mut there)
                && ravana_sys::safe::read(from, &mut wanted)
                && there == wanted;
            if same {
                PARTS_SKIPPED.fetch_add(1, Ordering::Relaxed);
            } else if guards::put_beside(block, COPY_WEIGHT, |distance| {
                ravana_sys::safe::copy(at.wrapping_add_signed(distance), from, part)
            }) == Put::Done
            {
                PARTS_PUT.fetch_add(1, Ordering::Relaxed);
            } else {
                guards::opened_for_writing(at);
                original(at, from, part);
            }
        } else {
            original(at, from, part);
        }
        done += part;
    }
}

/// What has been done beside the guards: stores done, stores not
/// understood, stores skipped, blocks opened for want of share, copy parts
/// skipped and copy parts put.
pub fn counts() -> [u64; 6] {
    [
        DONE.load(Ordering::Relaxed),
        NOT_UNDERSTOOD.load(Ordering::Relaxed),
        SKIPPED.load(Ordering::Relaxed),
        OPENED.load(Ordering::Relaxed),
        PARTS_SKIPPED.load(Ordering::Relaxed),
        PARTS_PUT.load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests;
