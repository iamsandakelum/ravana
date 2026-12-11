//! The staged slots a list readied, a bit each, `RAVANA_STAGED_SEEN`. A
//! slot a list names shows the same view while the list is live, so a
//! buffer view readied there from the view made into it stays ready until
//! the list writes the game's memory, which begins its asks of copies
//! anew, and one of a copy fed on the card, which no ask brings up, or a
//! constant view, which its table fills, while the list lasts. Each
//! region's bits stand under the list's serial there, so the slots of two
//! regions never meet, and a slot's bits are looked at before anything
//! else, a load or two for a slot readied before. The buffer objects the
//! processor writes whose copies such views read are kept: once a write
//! lock opened on such an object since they were last looked at, the open
//! ones are noted on the list again, as readying their views again would
//! note them. With `RAVANA_STAGED_SEEN_CHECK=1`, a slot found readied is
//! readied again and what that asked compared.

use std::sync::Arc;

use ravana_core::switches::{Flag, Rule};

use crate::memory::uploaded::Object;

/// Whether a list readies each staged slot it names once, from the view
/// made into it: `RAVANA_STAGED_SEEN`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests ready staged slots once only as each test says"
    )
)]
static SEEN: Flag = Flag::new("RAVANA_STAGED_SEEN", Rule::OnUnlessZero);

/// Whether a staged slot found readied is readied again and what that
/// asked compared: `RAVANA_STAGED_SEEN_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests check staged slots found readied only as each test says"
    )
)]
static CHECK: Flag = Flag::new("RAVANA_STAGED_SEEN_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What [`on`] and [`check_on`] return on this test thread.
    pub(crate) static TESTED: std::cell::Cell<(bool, bool)> =
        const { std::cell::Cell::new((false, false)) };
    /// The staged slots readied from the views made into them, found
    /// readied and checked, and found by the check to ask something new, on
    /// this test thread.
    pub(crate) static COUNTED_TESTED: std::cell::Cell<[u64; 3]> =
        const { std::cell::Cell::new([0; 3]) };
}

/// Where the tests' counts hold the slots readied.
#[cfg(test)]
pub(crate) const READIED: usize = 0;

/// Where the tests' counts hold the slots found readied and checked.
#[cfg(test)]
pub(crate) const CHECKED: usize = 1;

/// Where the tests' counts hold the slots a check found to ask something
/// new.
#[cfg(test)]
pub(crate) const DIFFERED: usize = 2;

/// Counts one at `which` of the tests' counts on this test thread.
#[cfg(test)]
fn count_tested(which: usize) {
    let mut counted = COUNTED_TESTED.get();
    if let Some(count) = counted.get_mut(which) {
        *count += 1;
    }
    COUNTED_TESTED.set(counted);
}

/// Whether a list readies each staged slot it names once, from the view
/// made into it: `RAVANA_STAGED_SEEN`, on unless 0. In tests, the test
/// thread decides.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get().0
    }
    #[cfg(not(test))]
    {
        SEEN.on()
    }
}

/// Whether a staged slot found readied is readied again and what that
/// asked compared: `RAVANA_STAGED_SEEN_CHECK`, only with 1. In tests, the
/// test thread decides.
pub fn check_on() -> bool {
    #[cfg(test)]
    {
        TESTED.get().1
    }
    #[cfg(not(test))]
    {
        CHECK.on()
    }
}

/// Counts a staged slot readied from the view made into it, on the staged
/// views' line and, in tests, on the thread.
pub fn note_readied() {
    crate::descriptor::staged::readied_from_slot();
    #[cfg(test)]
    count_tested(READIED);
}

/// Counts a staged slot found readied and readied again for the check, in
/// tests, on the thread.
pub fn note_checked() {
    #[cfg(test)]
    count_tested(CHECKED);
}

/// Counts a staged slot found readied whose readying again asked something
/// new, on the staged views' line and, in tests, on the thread.
pub fn note_differed() {
    crate::descriptor::staged::slot_differed();
    #[cfg(test)]
    count_tested(DIFFERED);
}

/// Bits by number, grown as set, emptied by the words set since.
#[derive(Debug, Default)]
struct Bits {
    /// The bits, 64 a word.
    words: Vec<u64>,
    /// The words with a bit set, each once.
    set: Vec<u32>,
}

impl Bits {
    /// Whether bit `n` is set.
    fn test(&self, n: u32) -> bool {
        let at = usize::try_from(n / 64).unwrap_or(usize::MAX);
        self.words
            .get(at)
            .is_some_and(|word| word & 1 << (n % 64) != 0)
    }

    /// Sets bit `n`.
    fn set(&mut self, n: u32) {
        let Ok(at) = usize::try_from(n / 64) else {
            return;
        };
        if at >= self.words.len() {
            self.words.resize(at + 1, 0);
        }
        if let Some(word) = self.words.get_mut(at) {
            if *word == 0 {
                self.set.push(n / 64);
            }
            *word |= 1 << (n % 64);
        }
    }

    /// Empties every bit.
    fn clear(&mut self) {
        for at in self.set.drain(..) {
            if let Some(word) = self
                .words
                .get_mut(usize::try_from(at).unwrap_or(usize::MAX))
            {
                *word = 0;
            }
        }
    }
}

/// How long a staged slot a list readied stays ready within the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lasts {
    /// Until the list writes the game's memory: a view of a copy the
    /// list's asks bring up to date.
    Written,
    /// While the list lasts: a view of a copy fed on the card, which no
    /// ask brings up, or a constant view, which its table fills.
    List,
}

/// Where the bits for reads alone lie in a pair.
const READS: usize = 0;

/// Where the bits for any use lie in a pair.
const ANY: usize = 1;

/// The bits of the slots of one region a list readied, for reads alone
/// and for any use, by how long they last.
#[derive(Debug, Default)]
struct Slots {
    /// The region's number, and the list's serial there, the bits stand
    /// under.
    under: (u64, u64),
    /// The list's writes of the game's memory the bits lasting until one
    /// stand at.
    written: u64,
    /// The bits lasting until the list writes the game's memory, for reads
    /// and for any use.
    till_written: [Bits; 2],
    /// The bits lasting while the list lasts, for reads and for any use.
    lasting: [Bits; 2],
    /// Whether a list asked for them since the last reset.
    used: bool,
}

impl Slots {
    /// Every bit emptied.
    fn empty(&mut self) {
        for bits in self.till_written.iter_mut().chain(&mut self.lasting) {
            bits.clear();
        }
    }

    /// The bits brought to the list's serial `serial` and its writes of the
    /// game's memory `written`: every bit emptied at another serial, those
    /// lasting until a write at another count of writes.
    fn at(&mut self, serial: u64, written: u64) {
        self.used = true;
        if self.under.1 != serial {
            self.under.1 = serial;
            self.written = written;
            self.empty();
        }
        if self.written != written {
            self.written = written;
            for bits in &mut self.till_written {
                bits.clear();
            }
        }
    }
}

/// The staged slots a list readied, by region, and the buffer objects the
/// processor writes whose copies the views readied there read.
#[derive(Debug, Default)]
pub struct Seen {
    /// Each region's bits.
    regions: Vec<Slots>,
    /// The buffer objects, each once.
    objects: Vec<Arc<Object>>,
    /// The write locks opened on such objects when they were last looked
    /// at.
    opened: u64,
}

impl Seen {
    /// The bits of the region numbered `region`, where the list's serial is
    /// `serial`, made when there are none, brought to that serial and to
    /// the list's writes of the game's memory `written`.
    fn slots(&mut self, (region, serial): (u64, u64), written: u64) -> &mut Slots {
        let at = if let Some(at) = self
            .regions
            .iter()
            .position(|slots| slots.under.0 == region)
        {
            at
        } else {
            self.regions.push(Slots {
                under: (region, serial),
                written,
                ..Slots::default()
            });
            self.regions.len() - 1
        };
        let slots = &mut self.regions[at];
        slots.at(serial, written);
        slots
    }

    /// Whether slot `n` of the region numbered `under.0`, where the list's
    /// serial is `under.1`, was readied for a reader that stores or not as
    /// `stores` says, the list's writes of the game's memory at `written`.
    pub fn ready(&mut self, under: (u64, u64), n: u32, (stores, written): (bool, u64)) -> bool {
        let slots = self.slots(under, written);
        slots.till_written[ANY].test(n)
            || slots.lasting[ANY].test(n)
            || (!stores && (slots.till_written[READS].test(n) || slots.lasting[READS].test(n)))
    }

    /// Notes slot `n` of the region numbered `under.0`, where the list's
    /// serial is `under.1`, readied, lasting as `lasts` says, for any use
    /// when `any` and else for reads alone, the list's writes of the game's
    /// memory at `written`.
    pub fn readied(
        &mut self,
        under: (u64, u64),
        n: u32,
        (lasts, any): (Lasts, bool),
        written: u64,
    ) {
        let slots = self.slots(under, written);
        let pair = match lasts {
            Lasts::Written => &mut slots.till_written,
            Lasts::List => &mut slots.lasting,
        };
        pair[if any { ANY } else { READS }].set(n);
    }

    /// Notes `object`, a buffer object the processor writes whose copy a
    /// view readied reads, once.
    pub fn read_object(&mut self, object: Arc<Object>) {
        if !self.objects.iter().any(|known| Arc::ptr_eq(known, &object)) {
            self.objects.push(object);
        }
    }

    /// The buffer objects to look at again, when the write locks opened on
    /// such objects, `opened` now, moved since they were last looked at;
    /// none otherwise.
    pub fn opened_since(&mut self, opened: u64) -> Option<&[Arc<Object>]> {
        if self.opened == opened {
            return None;
        }
        self.opened = opened;
        Some(&self.objects)
    }

    /// Forgets every slot and object, as the list is reset: the bits of the
    /// regions no list asked for since the last reset let go.
    pub fn clear(&mut self) {
        self.regions.retain(|slots| slots.used);
        for slots in &mut self.regions {
            slots.empty();
            slots.under.1 = 0;
            slots.used = false;
        }
        self.objects.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{Lasts, Seen};

    /// A slot readied for any use is ready for every reader, one readied
    /// for reads alone only for readers that do not store; those lasting
    /// until the list writes the game's memory go at a write, those lasting
    /// while the list lasts stay; another serial in the region empties
    /// them all, and a slot of the same number in another region is apart.
    #[test]
    fn slots_stand_as_they_last() {
        let first = (1, 7);
        let other = (2, 7);
        let mut seen = Seen::default();
        assert!(!seen.ready(first, 5, (false, 0)));
        seen.readied(first, 5, (Lasts::Written, true), 0);
        seen.readied(first, 6, (Lasts::Written, false), 0);
        seen.readied(first, 70, (Lasts::List, false), 0);
        seen.readied(first, 71, (Lasts::List, true), 0);
        assert!(seen.ready(first, 5, (true, 0)));
        assert!(seen.ready(first, 6, (false, 0)));
        assert!(!seen.ready(first, 6, (true, 0)));
        assert!(seen.ready(first, 70, (false, 0)));
        assert!(!seen.ready(first, 70, (true, 0)));
        assert!(seen.ready(first, 71, (true, 0)));
        assert!(!seen.ready(other, 5, (false, 0)));
        assert!(!seen.ready(first, 5, (false, 1)));
        assert!(!seen.ready(first, 6, (false, 1)));
        assert!(seen.ready(first, 70, (false, 1)));
        assert!(seen.ready(first, 71, (true, 1)));
        assert!(!seen.ready((1, 8), 71, (false, 1)));
        assert!(!seen.ready((1, 8), 70, (false, 1)));
    }

    /// The objects are looked at again once the locks opened moved, each
    /// object kept once, and none after a reset; a reset forgets every
    /// slot.
    #[test]
    fn objects_are_looked_at_once_locks_open() {
        let mut seen = Seen::default();
        assert_eq!(seen.opened_since(3).map(<[_]>::len), Some(0));
        assert_eq!(seen.opened_since(3).map(<[_]>::len), None);
        seen.readied((1, 7), 9, (Lasts::List, true), 0);
        seen.clear();
        assert!(!seen.ready((1, 7), 9, (false, 0)));
        assert_eq!(seen.opened_since(4).map(<[_]>::len), Some(0));
    }
}
