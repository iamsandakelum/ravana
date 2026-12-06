//! Drawn panels handed from the overlay's thread to the presenter without
//! a lock: three places, one the drawing side fills, one the presenting
//! side reads, and between them the newest drawn. A finished drawing is
//! swapped with the middle in one atomic step; a present that finds a
//! newer one there swaps its own place with it in one step too, and
//! otherwise keeps reading the one it has. Neither side ever waits for the
//! other, and a place is only ever reached by the side that holds it.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// The middle's bit set while it holds a drawing the reader has not taken.
const FRESH: u8 = 0b100;

/// The middle's bits naming its place.
const PLACE: u8 = 0b011;

/// The three places and the middle's word.
struct Places<T> {
    /// The places.
    cells: [UnsafeCell<T>; 3],
    /// The middle's place, with [`FRESH`].
    middle: AtomicU8,
}

/// # Safety
///
/// A place is reached only through the index its side holds: the writer's,
/// the reader's and the middle's are three different places at all times,
/// as each swap trades the swapping side's index for the middle's. The
/// swaps acquire and release, so whatever a side did to a place before
/// giving it up happens before the other side takes it.
unsafe impl<T: Send> Sync for Places<T> {}

/// The drawing side: it fills its place and hands it over.
pub(crate) struct Writer<T> {
    /// The places.
    places: Arc<Places<T>>,
    /// The place it fills.
    own: u8,
}

/// The presenting side: it reads its place, swapping it for a newer one.
pub(crate) struct Reader<T> {
    /// The places.
    places: Arc<Places<T>>,
    /// The place it reads.
    own: u8,
}

impl<T> std::fmt::Debug for Writer<T> {
    /// The place it fills.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Writer")
            .field("own", &self.own)
            .finish_non_exhaustive()
    }
}

impl<T> std::fmt::Debug for Reader<T> {
    /// The place it reads.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Reader")
            .field("own", &self.own)
            .finish_non_exhaustive()
    }
}

/// A handoff over the three places `cells`: the writer holds the first,
/// the middle the second, the reader the third, none of them fresh.
pub(crate) fn handoff<T>(cells: [T; 3]) -> (Writer<T>, Reader<T>) {
    let places = Arc::new(Places {
        cells: cells.map(UnsafeCell::new),
        middle: AtomicU8::new(1),
    });
    (
        Writer {
            places: Arc::clone(&places),
            own: 0,
        },
        Reader { places, own: 2 },
    )
}

impl<T> Writer<T> {
    /// The place it fills.
    pub(crate) fn place(&mut self) -> &mut T {
        let cell = &self.places.cells[usize::from(self.own)];
        unsafe { &mut *cell.get() }
    }

    /// Hands its place over as the newest drawing, taking the middle's
    /// place in its stead: a drawing the reader never took comes back.
    pub(crate) fn publish(&mut self) {
        let before = self.places.middle.swap(self.own | FRESH, Ordering::AcqRel);
        self.own = before & PLACE;
    }
}

impl<T> Reader<T> {
    /// Its place, after swapping it for the newest drawing when one was
    /// handed over since; and whether it did.
    pub(crate) fn take(&mut self) -> (&mut T, bool) {
        let fresh = self.places.middle.load(Ordering::Relaxed) & FRESH != 0;
        if fresh {
            let before = self.places.middle.swap(self.own, Ordering::AcqRel);
            self.own = before & PLACE;
        }
        (self.place(), fresh)
    }

    /// Its place as it is, nothing swapped.
    pub(crate) fn place(&mut self) -> &mut T {
        let cell = &self.places.cells[usize::from(self.own)];
        unsafe { &mut *cell.get() }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};

    use super::handoff;

    /// The reader takes the newest drawing once, keeps it while none is
    /// newer, skips drawings it never took for the newest, and gives back
    /// what it held to the writer; the writer never holds the reader's
    /// place.
    #[test]
    fn hands_over_the_newest() {
        let (mut writer, mut reader) = handoff([0_u32; 3]);
        assert_eq!(reader.take(), (&mut 0, false));
        *writer.place() = 1;
        writer.publish();
        assert_eq!(reader.take(), (&mut 1, true));
        assert_eq!(reader.take(), (&mut 1, false));
        *writer.place() = 2;
        writer.publish();
        *writer.place() = 3;
        writer.publish();
        assert_eq!(reader.take(), (&mut 3, true));
        assert_eq!(*writer.place(), 2);
        *writer.place() = 4;
        writer.publish();
        assert_eq!(*writer.place(), 1, "the reader gave back what it held");
        assert_eq!(reader.take(), (&mut 4, true));
        assert_eq!(reader.place(), &mut 4);
    }

    /// Spec of the overlay's rule 2: drawings handed over while a reader
    /// takes them on another thread are never torn and never go back in
    /// time, and the last one handed over is the one the reader ends on.
    #[test]
    fn hands_over_across_threads_untorn() {
        let (mut writer, mut reader) = handoff([[0_u64; 64]; 3]);
        let done = Arc::new(AtomicBool::new(false));
        let start = Arc::new(Barrier::new(2));
        let reading = {
            let done = Arc::clone(&done);
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                let mut last = 0_u64;
                let mut taken = 0_u64;
                loop {
                    let finished = done.load(Ordering::Acquire);
                    let (drawing, fresh) = reader.take();
                    let first = drawing[0];
                    assert!(drawing.iter().all(|&value| value == first), "torn");
                    assert!(first >= last, "{first} after {last}");
                    taken += u64::from(fresh);
                    last = first;
                    if finished {
                        let (drawing, _) = reader.take();
                        return (drawing[0], taken);
                    }
                }
            })
        };
        start.wait();
        let drawings = 200_000_u64;
        for number in 1..=drawings {
            writer.place().fill(number);
            writer.publish();
        }
        done.store(true, Ordering::Release);
        let (last, taken) = reading.join().unwrap();
        assert_eq!(last, drawings);
        assert!(taken > 0 && taken <= drawings);
    }
}
