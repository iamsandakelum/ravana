//! The game's clearing of a large object, done natively: five loops of
//! its zero the object's 64-byte lines from +0x40 to +0x7440 with
//! `CLZERO`, which faults once a loop on a processor without it and is
//! answered by the console instructions' handler (`crate::cpu`), about
//! 2,000 faults a frame in the streets. With `RAVANA_NATIVE_CLEARING` (on
//! unless 0) the whole function is replaced by [`clear`], which makes the
//! same stores in the same order: each loop's lines, every line holding
//! an address the loop's pointer steps through, at least one, a loop left
//! out where its end would pass the top of the address space as the
//! game's checks leave it out; then the two 32-byte runs, a store fence
//! and the mask. The function is replaced only when its start, each
//! loop's `CLZERO` and the stores after them hold the known bytes.

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::Zeroing;

/// `RAVANA_NATIVE_CLEARING`: on unless `0`, the clearing done natively.
static NATIVE_CLEARING: Flag = Flag::new("RAVANA_NATIVE_CLEARING", Rule::OnUnlessZero);

/// The bytes of a line `CLZERO` zeroes.
const LINE: usize = 64;

/// The runs the five loops zero, from and to, as offsets from the object.
const RUNS: [(usize, usize); 5] = [
    (0x40, 0x39C0),
    (0x39C0, 0x5540),
    (0x5540, 0x6200),
    (0x6200, 0x70C0),
    (0x70C0, 0x7440),
];

/// The 32-byte runs zeroed after the loops, as offsets from the object.
const PAIRS: [usize; 2] = [0xDA40, 0xDAC0];

/// The bytes of each of them.
const PAIR_BYTES: usize = 32;

/// Where the mask goes, as an offset from the object.
const MASK_AT: usize = 0x20;

/// The mask.
const MASK: u64 = 0xFF_FFFF_FFFF;

/// `CLZERO`.
const CLZERO: [u8; 3] = [0x0F, 0x01, 0xFC];

/// The lines a loop from `object + from` to `object + to` zeroes, as the
/// game's does with `CLZERO` at each 64-byte step of its pointer from the
/// start while below the end, at least once: the first line's address and
/// the bytes; none where the end passes the top of the address space, as
/// the game's checks then leave the loop out.
pub(crate) fn lines(object: usize, (from, to): (usize, usize)) -> Option<(usize, usize)> {
    let start = object.wrapping_add(from);
    let end = start.checked_add(to - from)?;
    let steps = (end - start).div_ceil(LINE).max(1);
    Some((start & !(LINE - 1), steps * LINE))
}

/// Writes `bytes` zeros from `at`.
///
/// # Safety
///
/// `[at, at + bytes)` is memory the caller may write.
unsafe fn zero(at: usize, bytes: usize) {
    unsafe { std::ptr::write_bytes(std::ptr::with_exposed_provenance_mut::<u8>(at), 0, bytes) };
}

/// A store fence, then the mask at `at`.
///
/// # Safety
///
/// The eight bytes at `at` are memory the caller may write.
unsafe fn fenced_mask(at: usize) {
    unsafe { std::arch::x86_64::_mm_sfence() };
    unsafe { std::ptr::with_exposed_provenance_mut::<u64>(at).write_unaligned(MASK) };
}

/// In the place of the game's `clear(object)`: the lines of each of its
/// loops zeroed in their order ([`lines`]), the two 32-byte runs zeroed,
/// a store fence and the mask.
///
/// # Safety
///
/// `object` is the game's object, as the game's function writes it.
pub(crate) unsafe extern "system" fn clear(object: usize) {
    for run in RUNS {
        if let Some((first, bytes)) = lines(object, run) {
            unsafe { zero(first, bytes) };
        }
    }
    for at in PAIRS {
        unsafe { zero(object.wrapping_add(at), PAIR_BYTES) };
    }
    unsafe { fenced_mask(object.wrapping_add(MASK_AT)) };
}

/// Whether the clearing in the image at `base` is the one `site` knows:
/// its start, each loop's `CLZERO` and the stores after them.
fn known(base: usize, site: &Zeroing) -> bool {
    patch::holds(base + site.clear.offset, site.clear.start)
        && site
            .loops
            .iter()
            .all(|&at| patch::holds(base + at, &CLZERO))
        && patch::holds(base + site.tail, site.tail_bytes)
}

/// Puts [`clear`] in the place of the game's clearing in the image at
/// `base`, whose executable hashes to `build`, unless
/// `RAVANA_NATIVE_CLEARING=0`, the build is unknown or its bytes differ;
/// said either way.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !NATIVE_CLEARING.on() {
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        return;
    };
    let site = hooks.zeroing;
    if !known(base, &site) {
        tracing::warn!(target: "cpu", "the game's clearing differs from the known build's; its CLZERO loops stay with the handler");
        return;
    }
    let hook = clear as *const () as usize;
    match unsafe { detour::replace(base + site.clear.offset, site.clear.start, hook) } {
        Ok(()) => {
            tracing::info!(target: "cpu", "the game's clearing runs natively, its CLZERO loops out of the handler (RAVANA_NATIVE_CLEARING)");
        }
        Err(error) => {
            tracing::warn!(target: "cpu", %error, "the game's clearing could not be replaced; its CLZERO loops stay with the handler");
        }
    }
}

#[cfg(test)]
mod tests;
