//! The user data a draw or dispatch gives a stage, spec 06 3.6 step 8.7
//! and 3.6.1: the dwords the translated program reads as its root
//! constants, filled word by word from what the list binds. A constants
//! word is the dword of the title's root constants (0 past their end); a
//! table word is the byte offset of the table's first descriptor from the
//! start of the bound heap holding it, in the console's descriptor sizes,
//! or of the slots a table made afresh for this draw took; a host word is
//! worked out: the memory copies' base slot, a buffer view's or a root
//! view's title address, the bytes a raw view begins before its address,
//! the threads of a dispatch counted in threads, a table's title address,
//! the groups along X a dispatch folded into rows asked for, the pixels
//! of each quad a draw under the quad sample mask keeps; the zero an
//! NVIDIA card's graphics stages add to the rows they read, always 0; and
//! for a program reading buffers through their records, a table's byte in
//! the image of the view heap bound, the image's end for a table that heap
//! does not hold, the fed heap's start and bytes, and the image's slots.
//! What the title did not bind gives 0, said once a kind.

use std::sync::atomic::{AtomicBool, Ordering};

use ravana_programs::emit::binding::{HostWord, UserWord, WordKind};

use crate::list::state::Root;

/// Whether a table no bound heap holds was said.
static UNHELD_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a root argument the title did not set was said.
static UNSET_SAID: AtomicBool = AtomicBool::new(false);

/// A heap the list binds: its title start, the bytes of one descriptor
/// and how many it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundHeap {
    /// The title's card address of its first descriptor.
    pub start: u64,
    /// The bytes of a descriptor: 32 for views, 16 for samplers.
    pub descriptor: u64,
    /// How many descriptors it holds.
    pub count: u64,
}

impl BoundHeap {
    /// The byte offset of `handle` in it, when it holds it.
    pub fn offset(&self, handle: u64) -> Option<u32> {
        let offset = handle.checked_sub(self.start)?;
        (offset < self.descriptor.saturating_mul(self.count))
            .then(|| u32::try_from(offset).ok())
            .flatten()
    }
}

/// The words a draw works out itself.
pub trait HostWords {
    /// The view heap slot of the memory copies' base, 0 without one.
    fn copies_base(&self) -> u32;

    /// The title address of the buffer view at dword `dword` of the table
    /// starting at `table`, none where there is none.
    fn view_address(&self, table: u64, dword: u32) -> Option<u64>;

    /// The bytes, 0 to 15, by which the raw view bound for the root view
    /// at title address `address` begins before it.
    fn root_skew(&self, address: u64) -> u32;

    /// The threads along X a dispatch counted in threads runs, 0 for all.
    fn dispatch_threads(&self) -> u32;

    /// The groups along X a dispatch folded into rows asked for, 0 for one
    /// not folded.
    fn dispatch_fold(&self) -> u32 {
        0
    }

    /// The pixels of each 2 by 2 quad a draw under the console's quad
    /// sample mask keeps, a bit each, every one for any other call.
    fn quad_mask(&self) -> u32 {
        crate::draw::quad_mask::WHOLE
    }

    /// The slots of the image of the view heap bound that records are read
    /// from, 0 without one.
    fn image_slots(&self) -> u32 {
        0
    }

    /// The fed heap's first byte in units of 256 bytes and its bytes as
    /// the copies run's value 1 reads it, both 0 where none is.
    fn fed(&self) -> (u32, u32) {
        (0, 0)
    }
}

/// What a stage's user data is filled from.
#[derive(Debug)]
pub struct Bound<'a> {
    /// The root arguments of the stage's kind, by root slot.
    pub roots: &'a [Root],
    /// The view heap and the sampler heap bound.
    pub heaps: [Option<BoundHeap>; 2],
    /// The tables made afresh for this draw: root slot and byte offset.
    pub fresh: &'a [(u32, u32)],
    /// The tables read through lists for this draw: root slot and the place
    /// of the table's list among the draw's, in steps of 32.
    pub lists: &'a [(u32, u32)],
}

/// The low and high halves of `value`.
fn halves(value: u64) -> [u32; 2] {
    [
        u32::try_from(value & u64::from(u32::MAX)).unwrap_or(0),
        u32::try_from(value >> 32).unwrap_or(0),
    ]
}

/// The root argument at `slot`.
fn root<'a>(bound: &Bound<'a>, slot: u32) -> &'a Root {
    usize::try_from(slot)
        .ok()
        .and_then(|slot| bound.roots.get(slot))
        .unwrap_or(&Root::None)
}

/// The word `word` holds as `bound` and `host` give it.
fn value(word: &UserWord, bound: &Bound<'_>, host: &dyn HostWords) -> u32 {
    match (word.kind, root(bound, word.slot)) {
        (WordKind::Host(kind), argument) => host_word(kind, word, argument, bound, host),
        (WordKind::Table, Root::Table(handle)) => {
            if let Some(&(_, offset)) = bound.fresh.iter().find(|&&(slot, _)| slot == word.slot) {
                return offset;
            }
            let held = bound
                .heaps
                .iter()
                .flatten()
                .find_map(|heap| heap.offset(*handle));
            held.unwrap_or_else(|| {
                if !UNHELD_SAID.swap(true, Ordering::Relaxed) {
                    tracing::warn!(target: "d3d12", handle = format_args!("{handle:#x}"), "a table no bound heap holds is read as offset 0");
                }
                0
            })
        }
        (WordKind::Constants, Root::Constants(words)) => usize::try_from(word.dword)
            .ok()
            .and_then(|dword| words.get(dword))
            .copied()
            .unwrap_or(0),
        (_, Root::None) => {
            if !UNSET_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", slot = word.slot, "a root argument the title did not set is read as 0");
            }
            0
        }
        _ => 0,
    }
}

/// The host word `kind` of `word`, whose root argument is `argument`: 0
/// for the zero ([`HostWord::Zero`]) and for a word whose argument is not
/// the kind it reads.
fn host_word(
    kind: HostWord,
    word: &UserWord,
    argument: &Root,
    bound: &Bound<'_>,
    host: &dyn HostWords,
) -> u32 {
    match (kind, argument) {
        (HostWord::CopiesBase, _) => host.copies_base(),
        (HostWord::ViewAddressLow | HostWord::ViewAddressHigh, Root::Table(table)) => {
            let address = host.view_address(*table, word.dword).unwrap_or(0);
            halves(address)[usize::from(kind == HostWord::ViewAddressHigh)]
        }
        (HostWord::RootViewSkew, Root::View(address)) => host.root_skew(*address),
        (HostWord::RootAddressLow | HostWord::RootAddressHigh, Root::View(address)) => {
            halves(*address)[usize::from(kind == HostWord::RootAddressHigh)]
        }
        (HostWord::DispatchThreads, _) => host.dispatch_threads(),
        (HostWord::DispatchFold, _) => host.dispatch_fold(),
        (HostWord::QuadMask, _) => host.quad_mask(),
        (HostWord::TableList, _) => bound
            .lists
            .iter()
            .find(|&&(slot, _)| slot == word.slot)
            .map_or(0, |&(_, place)| place),
        (HostWord::TableAddressLow | HostWord::TableAddressHigh, Root::Table(table)) => {
            let start = bound
                .heaps
                .iter()
                .flatten()
                .find(|heap| heap.offset(*table).is_some());
            let address = start.map_or(*table, |heap| {
                heap.start + u64::from(heap.offset(*table).unwrap_or(0))
            });
            halves(address)[usize::from(kind == HostWord::TableAddressHigh)]
        }
        (HostWord::TableRecords, argument) => table_records(argument, bound, host),
        (HostWord::FedStart, _) => host.fed().0,
        (HostWord::FedLength, _) => host.fed().1,
        (HostWord::ImageSlots, _) => host.image_slots(),
        _ => 0,
    }
}

/// The byte of the image of the view heap bound where the records of the
/// table `argument` names lie: its byte in that heap; the image's end for
/// any other argument and a table the heap does not hold, so none of its
/// records reads by address.
fn table_records(argument: &Root, bound: &Bound<'_>, host: &dyn HostWords) -> u32 {
    let held = match argument {
        Root::Table(table) => bound.heaps[0].and_then(|heap| heap.offset(*table)),
        _ => None,
    };
    held.unwrap_or_else(|| host.image_slots().saturating_mul(32))
}

/// The `dwords` dwords of user data `words` read, as `bound` and `host`
/// give them: each word at its index, the rest 0.
pub fn user_data(
    words: &[UserWord],
    dwords: u32,
    bound: &Bound<'_>,
    host: &dyn HostWords,
) -> Vec<u32> {
    let mut data = vec![0; usize::try_from(dwords).unwrap_or(0)];
    for word in words {
        if let Some(place) = usize::try_from(word.index)
            .ok()
            .and_then(|index| data.get_mut(index))
        {
            *place = value(word, bound, host);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use ravana_programs::emit::binding::{HostWord, UserWord, WordKind};

    use super::{Bound, BoundHeap, HostWords, user_data};
    use crate::list::state::Root;

    /// Host words of known values.
    struct Known;

    impl HostWords for Known {
        fn copies_base(&self) -> u32 {
            0x0020_0000
        }

        fn view_address(&self, table: u64, dword: u32) -> Option<u64> {
            Some(table + u64::from(dword) * 0x10_0000)
        }

        fn root_skew(&self, address: u64) -> u32 {
            u32::try_from(address % 16).unwrap_or(0)
        }

        fn dispatch_threads(&self) -> u32 {
            74
        }

        fn image_slots(&self) -> u32 {
            1000
        }

        fn fed(&self) -> (u32, u32) {
            (0x00E0_0000, 4096)
        }
    }

    /// A word of `kind` at `index` of root `slot` and `dword`.
    const fn word(index: u32, slot: u32, kind: WordKind, dword: u32) -> UserWord {
        UserWord {
            index,
            slot,
            kind,
            dword,
        }
    }

    /// Constants give their dword or 0 past the end; tables their offset
    /// in the heap holding them, a fresh table's own, 0 where no heap holds
    /// them; a table's list word the place of its list; host words as worked
    /// out, the zero 0 though its slot holds constants; unset arguments and
    /// unread places 0. A table's records lie at its byte in the view heap
    /// bound, made afresh or not, and at the image's end for a table it does
    /// not hold or an argument of no table; the fed heap's words and the
    /// image's slots as the draw gives them.
    #[test]
    fn fills_user_data() {
        let roots = [
            Root::Constants(vec![11, 12, 13]),
            Root::Table(0x5000_0000 + 7 * 32),
            Root::Table(0x9000_0000 + 3 * 16),
            Root::View(0x1_2345_6789),
            Root::Table(0x7000_0000),
            Root::None,
        ];
        let heaps = [
            Some(BoundHeap {
                start: 0x5000_0000,
                descriptor: 32,
                count: 1000,
            }),
            Some(BoundHeap {
                start: 0x9000_0000,
                descriptor: 16,
                count: 2048,
            }),
        ];
        let bound = Bound {
            roots: &roots,
            heaps,
            fresh: &[(4, 96)],
            lists: &[(2, 64)],
        };
        let words = [
            word(0, 0, WordKind::Constants, 1),
            word(1, 0, WordKind::Constants, 9),
            word(2, 1, WordKind::Table, 0),
            word(3, 2, WordKind::Table, 0),
            word(4, 4, WordKind::Table, 0),
            word(5, 3, WordKind::Host(HostWord::RootAddressLow), 0),
            word(6, 3, WordKind::Host(HostWord::RootAddressHigh), 0),
            word(7, 3, WordKind::Host(HostWord::RootViewSkew), 0),
            word(8, 1, WordKind::Host(HostWord::ViewAddressLow), 2),
            word(9, 0, WordKind::Host(HostWord::CopiesBase), 0),
            word(10, 0, WordKind::Host(HostWord::DispatchThreads), 64),
            word(11, 1, WordKind::Host(HostWord::TableAddressLow), 0),
            word(12, 5, WordKind::Constants, 0),
            word(13, 0, WordKind::Host(HostWord::QuadMask), 0),
            word(14, 2, WordKind::Host(HostWord::TableList), 0),
            word(15, 0, WordKind::Host(HostWord::Zero), 0),
            word(40, 0, WordKind::Constants, 0),
        ];
        let data = user_data(&words, 16, &bound, &Known);
        assert_eq!(data.len(), 16);
        assert_eq!(data[..5], [12, 0, 7 * 32, 3 * 16, 96]);
        assert_eq!(data[5..8], [0x2345_6789, 1, 9]);
        assert_eq!(data[8], 0x5000_0000 + 7 * 32 + 0x20_0000);
        assert_eq!(data[9..12], [0x0020_0000, 74, 0x5000_0000 + 7 * 32]);
        assert_eq!(data[12..], [0, 0b1111, 64, 0]);
        let zero = [word(0, 0, WordKind::Host(HostWord::Zero), 0)];
        let unset = Bound {
            roots: &[Root::None],
            ..bound
        };
        for bound in [&bound, &unset] {
            assert_eq!(user_data(&zero, 4, bound, &Known), [0; 4]);
        }
        let unheld = Bound {
            roots: &[Root::Table(0x4000)],
            heaps: [None, None],
            fresh: &[],
            lists: &[],
        };
        assert_eq!(
            user_data(&[word(0, 0, WordKind::Table, 0)], 4, &unheld, &Known),
            [0; 4]
        );
        let records = [
            word(0, 1, WordKind::Host(HostWord::TableRecords), 0),
            word(1, 4, WordKind::Host(HostWord::TableRecords), 0),
            word(2, 2, WordKind::Host(HostWord::TableRecords), 0),
            word(3, 0, WordKind::Host(HostWord::TableRecords), 0),
            word(4, 0, WordKind::Host(HostWord::FedStart), 0),
            word(5, 0, WordKind::Host(HostWord::FedLength), 0),
            word(6, 0, WordKind::Host(HostWord::ImageSlots), 0),
        ];
        assert_eq!(
            user_data(&records, 8, &bound, &Known),
            [7 * 32, 32_000, 32_000, 32_000, 0x00E0_0000, 4096, 1000, 0]
        );
    }
}
