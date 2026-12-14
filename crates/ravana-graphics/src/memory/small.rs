//! Committed buffers under 256 KiB, counted while they live: AMD's driver
//! gives each committed buffer 256 KiB of memory at the least, so many
//! small ones can take far more memory than their bytes. The line on the
//! card's memory (`super::spill`) tells how many live and their bytes, so a
//! run on an AMD card shows whether packing them would pay.

use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Object;
use windows::core::GUID;

/// The size below which a committed buffer counts as small.
pub(crate) const SMALL: u64 = 256 << 10;

/// The private data under which a counted buffer holds the tag that takes
/// it off.
const KEY: GUID = GUID::from_u128(0x7b2b_a9cd_3330_8a30_2455_ff52_6232_c0d7);

/// A count of buffers alive, and their bytes.
type Tally = [AtomicU64; 2];

/// The small committed buffers alive, and their bytes.
static HELD: Tally = [const { AtomicU64::new(0) }; 2];

/// Adds a buffer of `size` bytes to `tally`, or takes it off when
/// `taking`.
fn change(tally: &Tally, size: u64, taking: bool) {
    if taking {
        tally[0].fetch_sub(1, Ordering::Relaxed);
        tally[1].fetch_sub(size, Ordering::Relaxed);
    } else {
        tally[0].fetch_add(1, Ordering::Relaxed);
        tally[1].fetch_add(size, Ordering::Relaxed);
    }
}

/// Counts `object`, a committed buffer of `size` bytes, in `tally` until
/// its last reference goes, where it is under 256 KiB.
fn hold_in(tally: &'static Tally, object: &ID3D12Object, size: u64) {
    if size >= SMALL {
        return;
    }
    change(tally, size, false);
    if !super::tag::hold(object, &KEY, Box::new(move || change(tally, size, true))) {
        change(tally, size, true);
    }
}

/// Counts `object`, a committed buffer of `size` bytes, until its last
/// reference goes, where it is under 256 KiB.
pub(crate) fn hold(object: &ID3D12Object, size: u64) {
    hold_in(&HELD, object, size);
}

/// What `tally` holds now: the buffers and their bytes.
fn read(tally: &Tally) -> (u64, u64) {
    (
        tally[0].load(Ordering::Relaxed),
        tally[1].load(Ordering::Relaxed),
    )
}

/// The small committed buffers alive now, and the bytes they hold.
pub(crate) fn held() -> (u64, u64) {
    read(&HELD)
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use super::{SMALL, Tally, hold_in, read};
    use crate::memory::factory::{Kind, committed};

    /// A tally of the test's own.
    static TALLIED: Tally = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

    /// On the card: a committed buffer under 256 KiB is counted with its
    /// bytes until its last reference goes; one of 256 KiB is not.
    #[test]
    fn small_buffers_are_counted_while_they_live() {
        let _card = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let small = committed(host, Kind::Unordered, 1000, (false, false)).unwrap();
        let large = committed(host, Kind::Unordered, SMALL, (false, false)).unwrap();
        hold_in(&TALLIED, &small.resource, 1000);
        hold_in(&TALLIED, &large.resource, SMALL);
        let alive = read(&TALLIED);
        let copy = small.resource.clone();
        drop(small);
        let held = read(&TALLIED);
        drop(copy);
        let gone = read(&TALLIED);
        drop(large);
        assert_eq!(alive, (1, 1000));
        assert_eq!(held, (1, 1000));
        assert_eq!(gone, (0, 0));
        assert_eq!(read(&TALLIED), (0, 0));
    }
}
