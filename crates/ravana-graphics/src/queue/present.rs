//! What a present gives the output, spec 08 3.9 and spec 04 3.11.1: the
//! frame counted and the title's planes, read from its plane entries, with
//! where each is shown as its entry says, the last present's kept for the
//! game's shape readout, and the output every present goes to once it is
//! set.

use std::sync::{Mutex, OnceLock, PoisonError};

/// Bytes of a plane entry in the retail call; older callers pass only the
/// first 24 for a single plane.
pub const PLANE_BYTES: usize = 72;

/// Where in a retail plane entry the pointer to its source rectangles
/// lies: one a resource, its left, top, right and bottom, four `i32`.
const SOURCES_AT: usize = 24;

/// Where in a retail plane entry the pointer to its place on the screen
/// lies: its left, top, right and bottom in fractions of the screen, four
/// floats.
const PLACE_AT: usize = 32;

/// The longest side a texture of the card may have.
const LONGEST_SIDE: i32 = 16_384;

/// Where a plane of a present is shown, as its entry gives it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Placement {
    /// Its first resource's source rectangle, in that texture's pixels:
    /// left, top, right and bottom; none where the entry gives none, or one
    /// with no area or past a texture's longest side.
    pub source: Option<[i32; 4]>,
    /// Its place on the screen, in fractions of it: left, top, right and
    /// bottom; none where the entry gives none, or one with no area or
    /// outside the screen.
    pub place: Option<[f32; 4]>,
}

impl Placement {
    /// Neither a source rectangle nor a place given.
    pub const NONE: Self = Self {
        source: None,
        place: None,
    };
}

/// A present as the output is given it.
#[derive(Debug, Clone, Copy, PartialEq)]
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
    /// Where the first plane and the second are shown, as their entries
    /// give it; none given for a plane not presented.
    pub placements: [Placement; 2],
}

/// The output every present goes to, once set.
static OUTPUT: OnceLock<fn(&Present) -> bool> = OnceLock::new();

/// Where the last present's planes are shown, the first plane's first.
static PLACED: Mutex<[Placement; 2]> = Mutex::new([Placement::NONE; 2]);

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

/// Keeps where `present`'s planes are shown, as the last present's.
pub fn keep_placements(present: &Present) {
    *PLACED.lock().unwrap_or_else(PoisonError::into_inner) = present.placements;
}

/// Where the last present's planes are shown, the first plane's first;
/// none given before any present.
pub fn placements() -> [Placement; 2] {
    *PLACED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The present of frame `frame` with `planes` plane entries at `entries`
/// and its parameters at `parameters`: the base is the first entry's first
/// resource; the overlay the second entry's, read from the 24-byte prefix
/// at `entries + 72`, when it is one of Ravana's resources and differs
/// from the base; and where the first two planes are shown, as their
/// entries give it. No entries give no planes, and nothing is read where
/// it could fault.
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
    let placed = |index: u32| {
        if index >= shown {
            return Placement::NONE;
        }
        usize::try_from(index)
            .ok()
            .and_then(|index| entries.checked_add(PLANE_BYTES * index))
            .map_or(Placement::NONE, placement)
    };
    Present {
        frame,
        base,
        overlay,
        parameters,
        placements: [placed(0), placed(1)],
    }
}

/// Where the plane of the retail entry at `entry` is shown, from the
/// pointers after its prefix: its first source rectangle and its place,
/// each kept only where it has an area within a texture's longest side or
/// within the screen; none given for a null pointer or anything that
/// cannot be read.
fn placement(entry: usize) -> Placement {
    let mut pointers = [0_u8; 16];
    let Some(at) = entry.checked_add(SOURCES_AT) else {
        return Placement::NONE;
    };
    if !ravana_sys::safe::read(at, &mut pointers) {
        return Placement::NONE;
    }
    let pointer =
        |from: usize| u64::from_le_bytes(pointers[from..from + 8].try_into().unwrap_or_default());
    let words = |at: u64| {
        let mut bytes = [0_u8; 16];
        let at = usize::try_from(at).ok().filter(|&at| at != 0)?;
        ravana_sys::safe::read(at, &mut bytes).then(|| {
            std::array::from_fn(|index: usize| {
                u32::from_le_bytes([
                    bytes[4 * index],
                    bytes[4 * index + 1],
                    bytes[4 * index + 2],
                    bytes[4 * index + 3],
                ])
            })
        })
    };
    let place_from = PLACE_AT - SOURCES_AT;
    Placement {
        source: words(pointer(0)).and_then(source_rectangle),
        place: words(pointer(place_from)).and_then(screen_place),
    }
}

/// The source rectangle the words `words` hold, left, top, right and
/// bottom as `i32`: none without an area or past a texture's longest side.
fn source_rectangle(words: [u32; 4]) -> Option<[i32; 4]> {
    let [left, top, right, bottom] = words.map(u32::cast_signed);
    let side = |from: i32, to: i32| 0 <= from && from < to && to <= LONGEST_SIDE;
    (side(left, right) && side(top, bottom)).then_some([left, top, right, bottom])
}

/// The place on the screen the words `words` hold, left, top, right and
/// bottom as floats in fractions of the screen: none without an area or
/// outside the screen.
fn screen_place(words: [u32; 4]) -> Option<[f32; 4]> {
    let [left, top, right, bottom] = words.map(f32::from_bits);
    let side = |from: f32, to: f32| (0.0..=1.0).contains(&from) && from < to && to <= 1.0;
    (side(left, right) && side(top, bottom)).then_some([left, top, right, bottom])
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
