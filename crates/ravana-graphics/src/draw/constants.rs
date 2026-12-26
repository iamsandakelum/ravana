//! The constant views of the tables a draw makes afresh, behind
//! `RAVANA_CONSTANTS_ALIGNED=1`: the game's uploads of constant buffers ask
//! its transient pool for blocks on 256 bytes, where the console needs 16
//! (the runtime rewrites the six alignments before the game runs), and a
//! table's constant view whose copy puts it on 256 bytes of the buffer
//! shaders bind, the copy holding the whole view, is bound where it lies,
//! as a root constant view is: the draw reads the copy as the card leaves
//! it, behind what earlier work wrote there, and nothing fills it into the
//! list's scratch at submission or waits for flights to land before that
//! fill. A view is bound only where the copy the draw's list brings up to
//! date for all of it is that copy at that address, as another copy, a
//! buffer taken as the card's say, can hold it off 256 bytes, where the PC
//! refuses a constant view. Any other is filled as before. A line a frame
//! counts the views bound in place and those filled, by why, the tables
//! made afresh and found again, and how the table constants programs read
//! as root constant views were bound (`RAVANA_LISTS_BY_ADDRESS`): in place,
//! filled, as zeros for an entry naming none, or through a table of one
//! constant view where the signature had no room.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::buffers::{CONSTANT_ALIGNMENT, Held};

/// Whether constants are on 256 bytes and bound in place:
/// `RAVANA_CONSTANTS_ALIGNED`, on unless 0.
static CONSTANTS_ALIGNED: Flag = Flag::new("RAVANA_CONSTANTS_ALIGNED", Rule::OnUnlessZero);

/// Where a table's constant view reads its constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Where the copy holds them, at this card address: bound in place.
    InCopy(u64),
    /// Filled into the list's scratch: the copy puts them off 256 bytes.
    OffAlignment,
    /// Filled: the copy ends before the view does, so what lies past its
    /// end in its buffer is not the game's bytes there.
    NoRoom,
    /// Filled: the copy the list brings up to date for the whole view is
    /// not the one holding its first byte at that address.
    Moved,
    /// Filled: no copy holds them.
    NoCopy,
    /// Filled: constants are not bound in place.
    Off,
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Views bound in place.
    InPlace = 0,
    /// Views filled, their copy putting them off 256 bytes.
    OffAlignment = 1,
    /// Views filled, their copy too short.
    NoRoom = 2,
    /// Views filled, no copy holding them.
    NoCopy = 3,
    /// Views filled with constants not bound in place.
    Off = 4,
    /// Tables made afresh.
    TablesMade = 5,
    /// Tables found again in the list.
    TablesFound = 6,
    /// Views filled, the copy the list brings up to date for them another.
    Moved = 7,
    /// Table constants bound as root constant views where they lie.
    RootInPlace = 8,
    /// Table constants bound as root constant views in a fill.
    RootFilled = 9,
    /// Table entries read as root constant views naming no constants.
    RootNothing = 10,
    /// Table constants bound through their stage's table of constant views,
    /// as their signature had no room for a root one.
    RootTabled = 11,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 12;

/// How a table entry's constants a program reads as a root constant view
/// were bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rooted {
    /// As a root constant view where they lie.
    InPlace,
    /// As a root constant view in a fill.
    Filled,
    /// As 64 KiB of zeros, the entry naming no constants.
    Nothing,
    /// Through its stage's table of constant views, as the signature had no
    /// room for a root one.
    Tabled,
}

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<COUNTED> =
        const { crate::output::tally::Held::new() };
}

/// Counts one of `what`, held on this thread a while.
fn tally(what: Counted) {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    crate::output::tally::add(&HELD, &COUNTS, what as usize);
}

/// Whether constants are on 256 bytes and bound in place:
/// `RAVANA_CONSTANTS_ALIGNED`, unless the refresh trigger's `fills` holds
/// (`crate::output::refresh`), which fills every view.
pub fn aligned() -> bool {
    CONSTANTS_ALIGNED.on() && !crate::output::refresh::fills()
}

/// Where a table's constant view of `bytes` bytes, a multiple of 256, reads
/// its constants when the copy holding its first byte holds it as `held`
/// says: in place where constants are bound so, the copy puts them on 256
/// bytes and its buffer holds the whole view from there; else filled, by
/// why.
pub fn place(held: Option<Held>, bytes: u64, aligned: bool) -> Place {
    let Some(held) = held else {
        return Place::NoCopy;
    };
    if !aligned {
        Place::Off
    } else if !held.gpu.is_multiple_of(CONSTANT_ALIGNMENT) {
        Place::OffAlignment
    } else if held.rest < bytes {
        Place::NoRoom
    } else {
        Place::InCopy(held.gpu)
    }
}

/// Where a view `place` says was read once the list found the copy it
/// brings up to date for the whole view of `bytes` at `found`, with the
/// bytes it holds from there: in place only where that is the copy and
/// address `place` gave, holding the whole view, else moved and filled;
/// any other place as it was.
pub fn settled(place: Place, found: Option<(u64, u64)>, bytes: u64) -> Place {
    match (place, found) {
        (Place::InCopy(gpu), Some((at, rest))) if at == gpu && rest >= bytes => place,
        (Place::InCopy(_), _) => Place::Moved,
        (other, _) => other,
    }
}

/// Counts where a table's constant view read its constants.
pub fn counted(place: Place) {
    tally(match place {
        Place::InCopy(_) => Counted::InPlace,
        Place::OffAlignment => Counted::OffAlignment,
        Place::NoRoom => Counted::NoRoom,
        Place::Moved => Counted::Moved,
        Place::NoCopy => Counted::NoCopy,
        Place::Off => Counted::Off,
    });
}

/// Counts how a table entry's constants read as a root constant view were
/// bound.
pub fn rooted(how: Rooted) {
    tally(match how {
        Rooted::InPlace => Counted::RootInPlace,
        Rooted::Filled => Counted::RootFilled,
        Rooted::Nothing => Counted::RootNothing,
        Rooted::Tabled => Counted::RootTabled,
    });
}

/// Counts a table made afresh when `made`, else one found again.
pub fn table(made: bool) {
    tally(if made {
        Counted::TablesMade
    } else {
        Counted::TablesFound
    });
}

/// Tells, a frame over the second's `frames`, where tables' constant views
/// read their constants, how many tables were made afresh, and how the
/// table constants programs read as root constant views were bound, when
/// any were.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames);
    tracing::info!(
        target: "host",
        in_place = %per(Counted::InPlace),
        off_256 = %per(Counted::OffAlignment),
        no_room = %per(Counted::NoRoom),
        moved = %per(Counted::Moved),
        no_copy = %per(Counted::NoCopy),
        not_asked = %per(Counted::Off),
        tables_made = %per(Counted::TablesMade),
        tables_found = %per(Counted::TablesFound),
        root_in_place = %per(Counted::RootInPlace),
        root_filled = %per(Counted::RootFilled),
        root_nothing = %per(Counted::RootNothing),
        root_tabled = %per(Counted::RootTabled),
        aligned = aligned(),
        "tables' constant views per frame (RAVANA_CONSTANTS_ALIGNED, RAVANA_LISTS_BY_ADDRESS)"
    );
}

#[cfg(test)]
mod tests;
