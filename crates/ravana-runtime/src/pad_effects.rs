//! The game's pad effects reaching Sony's pads, unless
//! `RAVANA_SONY_PADS=0`: Ravana's code takes the place of the function the
//! game calls through a table to apply a pad's effects, notes each effect
//! for the DualSense's adaptive triggers and the light bar, and hands the
//! list on to the game's own function. Build 1.0.2.1 only; the table's
//! slot is checked to hold the function first.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_sys::patch;
use ravana_sys::probe;

/// The function that applies a pad's effects, from the image's base.
const APPLY: usize = 0x0C1_6250;

/// The table's slot that holds it.
const SLOT: usize = 0x65F_1CF0;

/// How far the game's image reaches from its base.
const IMAGE: usize = 0xB0A_8000;

/// The most effects of one list that are read.
const MOST: u32 = 64;

/// The image's base, once the slot is taken.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The game's function, as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The game's function: a pad and its list of effects.
type Apply = extern "system" fn(u64, u64) -> u64;

/// An effect's kind, as the second function of its table gives it.
type Kind = extern "system" fn(u64) -> i32;

/// The pointer at `at`, when it can be one.
fn pointer(at: usize) -> Option<usize> {
    let value = usize::try_from(probe::read_u64(at)?).ok()?;
    (value >= 0x1_0000 && value >> 47 == 0).then_some(value)
}

/// Notes each effect of the list at `list`, the game's image at `base`:
/// the objects' pointers at 0, their count at 8; each object's table in
/// the image, its kind from the table's second function, its target at 8
/// and its values from 0x10.
fn note_effects(base: usize, list: usize) {
    let Some(objects) = pointer(list) else {
        return;
    };
    let count = probe::read_u32(list + 8).unwrap_or(0).min(MOST);
    for index in 0..usize::try_from(count).unwrap_or(0) {
        let Some(object) = pointer(objects + 8 * index) else {
            continue;
        };
        let in_image = |at: usize| (base..base + IMAGE).contains(&at);
        let Some(getter) = pointer(object)
            .filter(|table| in_image(*table))
            .and_then(|table| pointer(table + 8))
            .filter(|getter| in_image(*getter))
        else {
            continue;
        };
        let kind = unsafe { std::mem::transmute::<usize, Kind>(getter) };
        let kind = kind(u64::try_from(object).unwrap_or(0));
        let Some(target) = probe::read_u32(object + 8) else {
            continue;
        };
        let mut values = [0_u8; 16];
        if ravana_sys::safe::read(object + 0x10, &mut values) {
            ravana_input::triggers::take(target, kind, &values);
        }
    }
}

/// In place of the game's function: the effects noted, then the function
/// as it was.
extern "system" fn apply(pad: u64, list: u64) -> u64 {
    let base = BASE.load(Ordering::Acquire);
    if base != 0
        && let Ok(at) = usize::try_from(list)
    {
        note_effects(base, at);
    }
    let original = unsafe { std::mem::transmute::<usize, Apply>(ORIGINAL.load(Ordering::Acquire)) };
    original(pad, list)
}

/// Takes the slot of the game's pad-effects function in the image at
/// `base` whose executable hashes to `build`, unless `RAVANA_SONY_PADS=0`
/// or the build or slot is not the one known. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if std::env::var_os("RAVANA_SONY_PADS").is_some_and(|value| value == "0") {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    ORIGINAL.store(base + APPLY, Ordering::Release);
    BASE.store(base, Ordering::Release);
    match unsafe { patch::swap_pointer(base + SLOT, base + APPLY, apply as *const () as usize) } {
        Ok(()) => {
            tracing::info!(target: "host", "the game's pad effects reach Sony's pads: adaptive triggers and the light bar (RAVANA_SONY_PADS)");
        }
        Err(error) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(target: "host", %error, "the game's pad effects could not be taken; Sony's pads get rumble only (RAVANA_SONY_PADS)");
        }
    }
}
