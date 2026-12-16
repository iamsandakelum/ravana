//! The memory model's card half: copies of the title's memory that
//! shaders read and write in its place, cut into 64 KiB pieces of title
//! addresses, the PC buffers they are made of, the tables they are found
//! in, and the first-show meter of what waits for the card, told with the
//! card's memory every five seconds of submissions.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

pub mod address;
pub mod allotted;
pub mod arena;
pub mod back;
pub mod card;
pub mod census;
pub mod compare;
pub mod copy;
pub mod copy_queue;
pub mod exact;
pub mod factory;
pub mod feed;
pub mod fetch;
pub mod finals;
pub mod heaps;
pub mod keeper;
pub mod late;
pub mod ledger;
pub mod mapped;
pub mod meter;
pub mod own;
pub mod owned;
pub mod pieces;
pub mod readbacks;
pub mod relief;
pub mod sender;
pub mod shelf;
mod small;
pub mod span;
pub mod spill;
pub mod streamed;
pub mod table;
pub mod tag;
pub mod taken;
pub mod uploaded;
pub mod way;
pub mod wide;

/// The seconds between card-memory lines.
const LINE_EVERY: u64 = 5;

/// When the last card-memory line was told, in seconds since 1970.
static LAST_LINE: AtomicU64 = AtomicU64::new(0);

/// Tells the card's memory, the copies' tables and the first-show meter
/// on one line, at most every five seconds.
pub fn tell(host: &crate::host::Host) {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let last = LAST_LINE.load(Ordering::Relaxed);
    if now < last + LINE_EVERY
        || LAST_LINE
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let memory = host
        .adapter()
        .and_then(crate::video::video_memory)
        .unwrap_or_default();
    let (buffers, windows) = table::sizes();
    let reading = meter::read().line();
    tracing::info!(target: "d3d12", used_mib = memory.used >> 20, budget_mib = memory.budget >> 20, buffers, windows, "card memory: {reading}");
}
