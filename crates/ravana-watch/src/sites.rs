//! Learning the game's write sites. A store that keeps leaving memory as
//! it was (a flag raised again at every use) is a fault, a copy of its
//! block and a guard again each time, for nothing. Such a site, once its
//! stores passed 256 unchanged with at most a quarter as many changed, is
//! appended to the file `RAVANA_WRITE_SITES` names, as the image's file
//! name and the site's offset in it; the loader rewrites those sites at
//! the next start to look before they write.

use std::io::Write as _;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::Text;

use crate::decode::{Kind, Operation, Store};

/// Slots of the learning table.
const SLOTS: usize = 512;

/// Unchanged stores a site must pass.
const UNCHANGED: u64 = 256;

/// The file sites are written to.
static FILE: Text = Text::new("RAVANA_WRITE_SITES");

/// The instruction address that claimed each slot first.
static ADDRESSES: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];

/// Per slot: low 32 bits the stores that left memory as it was, high 32
/// those that changed it.
static COUNTS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

/// The slot of the instruction at `at`.
fn slot(at: usize) -> usize {
    usize::try_from((at as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 55).unwrap_or(0) % SLOTS
}

/// Counts a predicted store at `at` whose bytes are `code`: whether it
/// changed memory. The moment the site passes 256 unchanged stores with at
/// most a quarter as many changed, and it can be rewritten, it is
/// appended to the sites file, when one is named.
pub(crate) fn learn(at: usize, changed: bool, code: &[u8], store: &Store) {
    let index = slot(at);
    let claimed = &ADDRESSES[index];
    let _ = claimed.compare_exchange(0, at, Ordering::AcqRel, Ordering::Acquire);
    if claimed.load(Ordering::Acquire) != at {
        return;
    }
    let step = if changed { 1 << 32 } else { 1 };
    let counts = COUNTS[index].fetch_add(step, Ordering::AcqRel) + step;
    let (unchanged, changed_count) = (counts & 0xFFFF_FFFF, counts >> 32);
    if changed || unchanged != UNCHANGED + 1 || changed_count * 4 > unchanged {
        return;
    }
    if !can_rewrite(code, store) {
        return;
    }
    let Some(file) = FILE.get().map(str::to_owned) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name(String::from("ravana-sites"))
        .spawn(move || record(&file, at));
}

/// Whether the loader can rewrite the store to look first: at least 5
/// bytes (room for a jump), and a byte `or` with an immediate, a move of 4
/// bytes or more from a register or of a constant, or a VEX store of 16
/// bytes or more.
pub(crate) fn can_rewrite(code: &[u8], store: &Store) -> bool {
    if store.length < 5 {
        return false;
    }
    let opcode = match code.first() {
        Some(&rex) if (0x40..=0x4F).contains(&rex) => code.get(1).copied(),
        other => other.copied(),
    };
    match (opcode, store.operation) {
        (Some(0x80), Operation::Arithmetic { kind: Kind::Or, .. }) => store.size == 1,
        (Some(0x89 | 0xC7), Operation::Put(_)) => store.size >= 4,
        (Some(0xC4 | 0xC5), Operation::Put(_)) => store.size >= 16,
        _ => false,
    }
}

/// Appends the site at `at` to `file` as `<image> <hex offset>`, unless
/// a line with it is there.
fn record(file: &str, at: usize) {
    let Some((image, base)) = ravana_sys::process::module_at(at) else {
        return;
    };
    let line = format!("{image} {:x}", at - base);
    let known = std::fs::read_to_string(file).unwrap_or_default();
    if known
        .lines()
        .any(|existing| existing.trim().eq_ignore_ascii_case(&line))
    {
        return;
    }
    let appended = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut out| writeln!(out, "{line}"));
    match appended {
        Ok(()) => tracing::info!(site = %line, "a write site that keeps leaving memory as it was"),
        Err(error) => tracing::warn!(%error, file, "the write site could not be noted"),
    }
}

#[cfg(test)]
mod tests {
    use super::can_rewrite;
    use crate::decode::{Kind, Operation, Store};

    /// A store of the given shape.
    fn store(length: usize, size: usize, operation: Operation) -> Store {
        Store {
            target: 0,
            size,
            length,
            operation,
            locked: false,
        }
    }

    /// Byte `or`s, moves of 4 bytes or more and VEX stores of 16 bytes or
    /// more, 5 bytes long at least, can be rewritten; nothing else.
    #[test]
    fn rewritable_sites() {
        let or = Operation::Arithmetic {
            kind: Kind::Or,
            value: 1,
            keep_carry: false,
        };
        let put = Operation::Put([0; 32]);
        assert!(!can_rewrite(
            &[0x80, 0x4B, 0x10, 0x01, 0x90],
            &store(4, 1, or)
        ));
        assert!(can_rewrite(&[0x80, 0x8B, 0, 1, 0, 0, 1], &store(7, 1, or)));
        assert!(can_rewrite(
            &[0x48, 0x89, 0x84, 0x24, 0, 1, 0, 0],
            &store(8, 8, put)
        ));
        assert!(!can_rewrite(
            &[0x66, 0x89, 0x84, 0x24, 0, 1, 0, 0],
            &store(8, 2, put)
        ));
        assert!(can_rewrite(
            &[0xC5, 0xFC, 0x11, 0x84, 0x24, 0, 1, 0, 0],
            &store(9, 32, put)
        ));
        assert!(!can_rewrite(
            &[0x0F, 0x11, 0x84, 0x24, 0, 1, 0, 0],
            &store(8, 16, put)
        ));
    }
}
