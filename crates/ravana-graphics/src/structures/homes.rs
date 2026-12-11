//! Where the top levels built whole at each title address lie while top
//! levels are built in place: the range and the instance array the last
//! one recorded there was placed in, whether or not its list was sent yet,
//! which the next one there takes when they take it. So the builds at an
//! address lie in one range from the first: placed over the top level the
//! list finds in the book, which is as the submission line has sent it,
//! the builds recorded before the one before them was sent would take one
//! range and those recorded after it the other, in turn, and a dispatch
//! bound to the one standing would trace the build before. Held weakly, so
//! an address whose range nothing else holds has none.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::positions::Piece;
use super::slabs::Range;

/// The homes kept past which those whose range is gone are let go.
const KEPT: usize = 1024;

/// The homes, by title address.
static HOMES: Mutex<BTreeMap<u64, Home>> = Mutex::new(BTreeMap::new());

/// Where the top level built whole last recorded at a title address lies.
#[derive(Debug)]
struct Home {
    /// Its range.
    range: Weak<Range>,
    /// Its instance array; none where it has none.
    array: Option<Weak<Piece>>,
}

/// The range and the instance array the top level built whole last
/// recorded at title address `at` lies in, while something holds the
/// range; the array none where it has none or nothing holds it.
pub(super) fn at(at: u64) -> Option<(Arc<Range>, Option<Arc<Piece>>)> {
    let homes = HOMES.lock().unwrap_or_else(PoisonError::into_inner);
    let home = homes.get(&at)?;
    let range = home.range.upgrade()?;
    Some((range, home.array.as_ref().and_then(Weak::upgrade)))
}

/// Notes that the top level built whole recorded last at title address
/// `at` lies in `range` with the instance array `array`; the homes whose
/// range is gone let go past [`KEPT`].
pub(super) fn set(at: u64, range: &Arc<Range>, array: Option<&Arc<Piece>>) {
    let mut homes = HOMES.lock().unwrap_or_else(PoisonError::into_inner);
    homes.insert(
        at,
        Home {
            range: Arc::downgrade(range),
            array: array.map(Arc::downgrade),
        },
    );
    if homes.len() > KEPT {
        homes.retain(|_, home| home.range.strong_count() > 0);
    }
}
