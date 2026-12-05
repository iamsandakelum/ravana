//! The game's reservations of memory with the flags it asked them with,
//! the parts of a placeholder it split among them: what a range is for,
//! as the flags tell, for the card's side, which feeds the reservations
//! of the game's graphics heap to the card as one buffer. A range freed
//! forgets every reservation it overlaps, whole; a whole allocation freed
//! forgets those starting where it does.

use std::sync::{PoisonError, RwLock};

/// A reservation: its first byte, the byte past its end, its flags and
/// the protection the game asked for.
type Reservation = (usize, usize, u64, u32);

/// The reservations, in the order they were made.
static RESERVATIONS: RwLock<Vec<Reservation>> = RwLock::new(Vec::new());

/// Notes the reservation `[at, at + len)` made with `flags` and the
/// protection `protect`; an empty one is left out, and one already noted
/// takes them.
pub(crate) fn add(at: usize, len: usize, (flags, protect): (u64, u32)) {
    if len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    let mut reservations = RESERVATIONS.write().unwrap_or_else(PoisonError::into_inner);
    match reservations
        .iter_mut()
        .find(|&&mut (start, stop, ..)| start == at && stop == end)
    {
        Some(known) => (known.2, known.3) = (flags, protect),
        None => reservations.push((at, end, flags, protect)),
    }
}

/// Forgets the reservations the game freed: with a length, every one that
/// overlaps `[at, at + len)`, whole; without (a whole allocation), those
/// starting at `at`.
pub(crate) fn forget(at: usize, len: usize) {
    let end = at.saturating_add(len);
    RESERVATIONS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&(start, stop, ..)| {
            if len == 0 {
                start != at
            } else {
                stop <= at || start >= end
            }
        });
}

/// The reservations made with exactly `flags` as runs `[start, end)` in
/// address order, those that touch or overlap joined.
pub fn with_flags(flags: u64) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = RESERVATIONS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|&&(_, _, asked, _)| asked == flags)
        .map(|&(start, stop, ..)| (start, stop))
        .collect();
    found.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::with_capacity(found.len());
    for (start, stop) in found {
        match runs.last_mut() {
            Some(run) if start <= run.1 => run.1 = run.1.max(stop),
            _ => runs.push((start, stop)),
        }
    }
    runs
}

/// The flags and the protection of the smallest reservation holding all of
/// `[at, at + len)`, when one does.
pub fn holding(at: usize, len: usize) -> Option<(u64, u32)> {
    let end = at.saturating_add(len.max(1));
    RESERVATIONS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|&&(start, stop, ..)| start <= at && end <= stop)
        .min_by_key(|&&(start, stop, ..)| stop - start)
        .map(|&(_, _, flags, protect)| (flags, protect))
}

#[cfg(test)]
mod tests {
    use super::{holding, with_flags};
    use crate::notices::{freed, reserved};

    /// Reservations are found by their flags alone, those that touch
    /// joined into one run and others apart; a part freed forgets the
    /// reservation it lies in, whole, and a whole allocation freed those
    /// starting where it does.
    #[test]
    fn reservations_by_their_flags() {
        let flags = 0x5A0;
        let base = 0x7C_0000_0000;
        let size = 1 << 20;
        reserved(base, size, (flags, 4));
        reserved(base + size, size, (flags, 4));
        reserved(base + 4 * size, size, (flags, 4));
        reserved(base + 2 * size, size, (flags + 1, 0x2404));
        reserved(base + 6 * size, 0, (flags, 4));
        assert_eq!(holding(base + 2 * size + 8, 16), Some((flags + 1, 0x2404)));
        assert_eq!(holding(base + 2 * size - 8, 16), None);
        assert_eq!(
            with_flags(flags),
            [(base, base + 2 * size), (base + 4 * size, base + 5 * size)]
        );
        assert_eq!(with_flags(flags + 1), [(base + 2 * size, base + 3 * size)]);
        freed(base + 4096, 4096);
        assert_eq!(
            with_flags(flags),
            [
                (base + size, base + 2 * size),
                (base + 4 * size, base + 5 * size)
            ]
        );
        freed(base + 4 * size, 0);
        assert_eq!(with_flags(flags), [(base + size, base + 2 * size)]);
        freed(base + size, size);
        freed(base + 2 * size, size);
        assert!(with_flags(flags).is_empty() && with_flags(flags + 1).is_empty());
    }
}
