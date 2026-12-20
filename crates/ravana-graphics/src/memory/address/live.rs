//! The lists that may read the address map, by epoch. A value the map
//! retires is given again only once every list live at its retirement has
//! run, as a list on the card may have read an entry naming it before the
//! entry changed. A list joins the standing epoch at its first bind of
//! the map and leaves once the card has run it, or when it is reset or
//! dropped: one atomic add each, no lock. The map's writer moves the
//! epoch on after it retires values, so lists that join later wait for
//! nothing retired before, and frees what was retired before the oldest
//! epoch a list is still live in. Epochs share a ring of 64 places; the
//! epoch moves on only into a place no list holds, so every live list's
//! epoch lies within the 64 up to the standing one. A list also notes
//! whether its programs read descriptor records by address, which its
//! submission keeps the map's places current for (`super::kept`).

use std::sync::atomic::{AtomicU64, Ordering};

/// Places in the ring of epochs.
pub(super) const RING: u64 = 64;

/// Places in the ring of epochs, as a count of places.
const PLACES: usize = 64;

/// The order lists live in: the standing epoch and the lists live in each
/// place of the ring.
#[derive(Debug)]
pub(super) struct Order {
    /// The standing epoch.
    epoch: AtomicU64,
    /// The lists live in each place.
    live: [AtomicU64; PLACES],
}

impl Order {
    /// None live, at epoch 0.
    pub(super) const fn new() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            live: [const { AtomicU64::new(0) }; PLACES],
        }
    }

    /// The count of the place `epoch` takes in the ring.
    fn place(&self, epoch: u64) -> &AtomicU64 {
        let index = usize::try_from(epoch % RING).unwrap_or(0);
        &self.live[index]
    }

    /// The standing epoch.
    pub(super) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Moves the standing epoch on by one where the next one's place is
    /// free; whether it moved. The map's writer alone calls it.
    pub(super) fn advance(&self) -> bool {
        let next = self.epoch() + 1;
        if self.place(next).load(Ordering::SeqCst) != 0 {
            return false;
        }
        self.epoch.store(next, Ordering::SeqCst);
        true
    }

    /// The oldest epoch a list may still be live in, every epoch before it
    /// holding none; one past the standing epoch when no list is live.
    pub(super) fn oldest_live(&self) -> u64 {
        let now = self.epoch();
        let first = now.saturating_sub(RING - 1);
        (first..=now)
            .find(|&epoch| self.place(epoch).load(Ordering::SeqCst) != 0)
            .unwrap_or(now + 1)
    }

    /// The lists live now, in every place.
    pub(super) fn lists(&self) -> u64 {
        self.live
            .iter()
            .map(|count| count.load(Ordering::Relaxed))
            .sum()
    }
}

impl Default for Order {
    /// [`Order::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// The order of the lists that read the map of the run.
pub(super) static ORDER: Order = Order::new();

/// A list's place among the lists that may read the address map: none
/// until its first bind of the map, then the epoch it joined, until the
/// card has run it or it is reset or dropped; and whether its programs
/// read descriptor records by address, for its submission to keep the
/// map's places current.
#[derive(Debug, Default)]
pub struct Live {
    /// The order and the epoch it joined, while it is live.
    joined: Option<(&'static Order, u64)>,
    /// Whether a program it bound reads descriptor records by address.
    records: bool,
}

impl Live {
    /// Notes that a program it bound reads descriptor records by address,
    /// the first such list of the run beginning the listing of buffer
    /// objects under open write locks.
    pub fn read_records(&mut self) {
        if !self.records {
            self.records = true;
            super::kept::records_bound();
        }
    }

    /// Whether a program it bound reads descriptor records by address.
    pub const fn reads_records(&self) -> bool {
        self.records
    }

    /// Joins the run's order, unless live already.
    pub fn begin(&mut self) {
        self.begin_in(&ORDER);
    }

    /// Joins `order` at its standing epoch, unless live already: the place
    /// is counted, then the epoch read again, and where it moved meanwhile
    /// the count goes back and the list joins the epoch now standing, so
    /// no list counts in an epoch the writer has left behind.
    pub(super) fn begin_in(&mut self, order: &'static Order) {
        if self.joined.is_some() {
            return;
        }
        loop {
            let epoch = order.epoch();
            order.place(epoch).fetch_add(1, Ordering::SeqCst);
            if order.epoch() == epoch {
                self.joined = Some((order, epoch));
                return;
            }
            order.place(epoch).fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Leaves its order, where it is live, its programs' reads of records
    /// forgotten.
    pub fn end(&mut self) {
        self.records = false;
        if let Some((order, epoch)) = self.joined.take() {
            order.place(epoch).fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Whether it is live.
    pub const fn is_live(&self) -> bool {
        self.joined.is_some()
    }
}

impl Drop for Live {
    /// Leaves its order.
    fn drop(&mut self) {
        self.end();
    }
}
