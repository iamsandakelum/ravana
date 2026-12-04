//! Which picture each prompt shows. While the keyboard and mouse are in
//! use and the game holds the icon movie with keys added, an icon number
//! the game draws is swapped for the number of the picture of the keys
//! bound to it in the situation in effect; otherwise it is kept, and the
//! game draws its own. Reading is lock-free and allocates nothing; a new
//! binding table is answered with a new remap, built once by whichever
//! game thread first sees it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use ravana_input::bindings;
use ravana_input::context;
use ravana_input::device::{self, Device};

use crate::catalogue::{Catalogue, NUMBERS, Row};

/// A remap built from one binding table.
struct Remap {
    /// The table's generation.
    generation: u64,
    /// One row for each situation.
    rows: Vec<Row>,
}

/// The pictures the movie the game holds was spliced with.
static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();

/// The remap in effect; remaps are kept for as long as the game runs, as
/// a game thread may still read one.
static ACTIVE: AtomicPtr<Remap> = AtomicPtr::new(std::ptr::null_mut());

/// Held while a remap is built.
static BUILDING: AtomicBool = AtomicBool::new(false);

/// Whether every load of the icon movie so far was answered with keys
/// added.
static SERVED: AtomicBool = AtomicBool::new(false);

/// Keeps `catalogue` as the pictures icons are swapped for; the first one
/// kept stays.
pub fn keep(catalogue: Catalogue) {
    let _ = CATALOGUE.set(catalogue);
}

/// Says whether the game holds the icon movie with keys added in every
/// place it loaded it.
pub fn served(all: bool) {
    SERVED.store(all, Ordering::Release);
}

/// Builds and publishes the remap for the binding table in effect, unless
/// another thread is building one.
fn rebuild(generation: u64) {
    let Some(catalogue) = CATALOGUE.get() else {
        return;
    };
    if BUILDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let remap = Remap {
        generation,
        rows: catalogue.remap(bindings::current()),
    };
    ACTIVE.store(Box::into_raw(Box::new(remap)), Ordering::Release);
    BUILDING.store(false, Ordering::Release);
}

/// The icon number to draw for the game's icon `number`.
#[must_use]
pub(crate) fn remap(number: i32) -> i32 {
    if !SERVED.load(Ordering::Acquire) || device::current() != Device::Keyboard {
        return number;
    }
    let Some(slot) = usize::try_from(number).ok().filter(|&at| at < NUMBERS) else {
        return number;
    };
    let generation = bindings::current().generation();
    let mut active = ACTIVE.load(Ordering::Acquire);
    if active.is_null() || unsafe { (*active).generation } != generation {
        rebuild(generation);
        active = ACTIVE.load(Ordering::Acquire);
        if active.is_null() || unsafe { (*active).generation } != generation {
            return number;
        }
    }
    let rows = unsafe { &(*active).rows };
    rows.get(context::stack_index())
        .and_then(|row| row.get(slot))
        .copied()
        .filter(|&picture| picture != 0)
        .unwrap_or(number)
}
