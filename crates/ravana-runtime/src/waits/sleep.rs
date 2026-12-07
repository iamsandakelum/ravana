//! The game's waits on its card fences, slept, with `RAVANA_FENCE_SLEEP=1`:
//! code put in the place of the fence wait every card wait goes through
//! finds the fence value's address as the game does, through the fence's
//! own method, and sleeps on that address until the value reaches the
//! wait's target, every setting of a value waking it. The game's own loop
//! watches the value's line with the console's monitor and wait
//! instructions, each a fault on this processor that `crate::cpu`
//! answers, and sleeps no time between looks, so it holds a core for the
//! whole wait. A sleep ends after [`LOOK_MS`] at most to look again. A
//! value of all ones, a lost device, and a fence whose method cannot be
//! read go on to the game's own wait, which reports a lost device.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{DEVICE_LOST, FENCE_VALUE_METHOD, ID_VALUE_MASK, REACHED_BIT, Waits};
use windows::Win32::System::Threading::WaitOnAddress;

/// `RAVANA_FENCE_SLEEP`, on unless 0: the card waits sleep on the fence
/// value's address.
static FENCE_SLEEP: Flag = Flag::new("RAVANA_FENCE_SLEEP", Rule::OnUnlessZero);

/// The longest one sleep lasts before the value is looked at again, in
/// milliseconds.
const LOOK_MS: u32 = 2;

/// The fence wait as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Whether the slept wait was asked for.
pub(super) fn asked() -> bool {
    FENCE_SLEEP.on()
}

/// Whether the fence value `value` has reached `target`, as the game
/// compares them: their difference's bit [`REACHED_BIT`] clear.
const fn reached(value: u64, target: u64) -> bool {
    value.wrapping_sub(target) & REACHED_BIT == 0
}

/// The eight bytes at `address`, read through the guarded copy; `None` at
/// no address or when they cannot be read.
fn word_at(address: usize) -> Option<u64> {
    if address == 0 {
        return None;
    }
    let mut bytes = [0_u8; 8];
    ravana_sys::safe::read(address, &mut bytes).then(|| u64::from_le_bytes(bytes))
}

/// The address of the value of the fence at `fence`, given by the fence's
/// own method as the game asks it; `None` when its table or method cannot
/// be read or it gives none.
fn value_address(fence: u64) -> Option<usize> {
    let fence = usize::try_from(fence).ok()?;
    let table = usize::try_from(word_at(fence)?).ok()?;
    let method = usize::try_from(word_at(table.checked_add(FENCE_VALUE_METHOD)?)?).ok()?;
    if method == 0 {
        return None;
    }
    let method =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(method) };
    Some(method(fence)).filter(|&address| address != 0)
}

/// Sleeps on `address` until the fence value there reaches `target`:
/// true once it has, false at a lost device's value or when the value
/// cannot be read.
fn slept_until(address: usize, target: u64) -> bool {
    loop {
        let Some(seen) = word_at(address) else {
            return false;
        };
        if seen == DEVICE_LOST {
            return false;
        }
        if reached(seen, target) {
            return true;
        }
        let watched = std::ptr::with_exposed_provenance::<c_void>(address);
        let compared = (&raw const seen).cast::<c_void>();
        let _ = unsafe { WaitOnAddress(watched, compared, size_of::<u64>(), Some(LOOK_MS)) };
    }
}

/// In place of the fence wait: the wait slept on the fence value's address
/// until it reaches the id's value, giving that address back as the game's
/// wait does; else the game's own wait.
extern "system" fn fence_wait(fence: u64, id: u64, blocking: u64, r9: u64) -> u64 {
    if let Some(address) = value_address(fence)
        && slept_until(address, id & ID_VALUE_MASK)
    {
        return address as u64;
    }
    let at = ORIGINAL.load(Ordering::Acquire);
    let original =
        unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64, u64, u64) -> u64>(at) };
    original(fence, id, blocking, r9)
}

/// Puts the slept wait in the place of the game's fence wait of `waits`,
/// in the image at `base`, its start checked first. Called with
/// `RAVANA_FENCE_SLEEP=1`, before the game runs.
pub(super) fn install(base: usize, waits: &Waits) {
    let site = waits.fence_wait;
    if !patch::holds(base + site.offset, site.start) {
        tracing::warn!(target: "host", offset = format_args!("{:#x}", site.offset), "the game's fence wait differs from the known build's; it spins as it does");
        return;
    }
    let hook = fence_wait as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &ORIGINAL) } {
        Ok(()) => {
            tracing::info!(target: "host", "the game's card waits sleep on their fence values (RAVANA_FENCE_SLEEP)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's fence wait could not be taken over; it spins as it does");
        }
    }
}

#[cfg(test)]
mod tests;
