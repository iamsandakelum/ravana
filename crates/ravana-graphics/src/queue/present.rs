//! What a present gives the output, spec 08 3.9 and spec 04 3.11.1: the
//! frame counted and the title's planes, read from its plane entries, and
//! the output every present goes to once it is set.

use std::sync::OnceLock;

/// Bytes of a plane entry in the retail call; older callers pass only the
/// first 24 for a single plane.
pub const PLANE_BYTES: usize = 72;

/// A present as the output is given it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Present {
    /// The frame: the presents so far, this one counted.
    pub frame: u64,
    /// The first plane's first resource, when the title gave one.
    pub base: Option<usize>,
    /// The second plane's first resource, when it is one of Ravana's
    /// resources and not the base.
    pub overlay: Option<usize>,
    /// The title's present parameters as given; 0 for none.
    pub parameters: usize,
}

/// The output every present goes to, once set.
static OUTPUT: OnceLock<fn(&Present) -> bool> = OnceLock::new();

/// Sets `show` as the output every present goes to: it is called on the
/// title's thread once held work is released and the frame counted, and
/// says whether it showed the picture. The first set stands; false when an
/// output was set already.
pub fn set_output(show: fn(&Present) -> bool) -> bool {
    OUTPUT.set(show).is_ok()
}

/// Gives `present` to the output: whether it showed the picture; false
/// while no output is set.
pub fn show(present: &Present) -> bool {
    OUTPUT.get().is_some_and(|show| show(present))
}

/// The present of frame `frame` with `planes` plane entries at `entries`
/// and its parameters at `parameters`: the base is the first entry's first
/// resource; the overlay the second entry's, read from the 24-byte prefix
/// at `entries + 72`, when it is one of Ravana's resources and differs
/// from the base. No entries give no planes, and nothing is read where it
/// could fault.
pub fn read(frame: u64, planes: u32, entries: usize, parameters: usize) -> Present {
    let shown = if entries == 0 { 0 } else { planes };
    let base = if shown > 0 {
        first_resource(entries)
    } else {
        None
    };
    let overlay = if shown > 1 {
        entries.checked_add(PLANE_BYTES).and_then(first_resource)
    } else {
        None
    }
    .filter(|&overlay| Some(overlay) != base && crate::resource::objects::is_resource(overlay));
    Present {
        frame,
        base,
        overlay,
        parameters,
    }
}

/// The first resource of the plane entry at `entry`, from its prefix: the
/// frame token (8 bytes), the resource count (4, then 4 unused) and the
/// pointer to the resource pointers; none for no entry, a count of 0, no
/// pointer, a null first resource or anything that cannot be read.
fn first_resource(entry: usize) -> Option<usize> {
    let mut prefix = [0_u8; 24];
    if entry == 0 || !ravana_sys::safe::read(entry, &mut prefix) {
        return None;
    }
    let count = u32::from_le_bytes([prefix[8], prefix[9], prefix[10], prefix[11]]);
    let resources = usize::try_from(u64::from_le_bytes(prefix[16..24].try_into().ok()?)).ok()?;
    if count == 0 || resources == 0 {
        return None;
    }
    let mut first = [0_u8; 8];
    if !ravana_sys::safe::read(resources, &mut first) {
        return None;
    }
    usize::try_from(u64::from_le_bytes(first))
        .ok()
        .filter(|&first| first != 0)
}
