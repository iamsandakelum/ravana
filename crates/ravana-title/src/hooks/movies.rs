//! The game's movie cards and the timelines that show them: the movie
//! thread's update of each movie slot, which tells what plays and how far,
//! and the timeline system's clock picker, whose step moves every timeline
//! clip, the clips that show the opening's cards among them. A silent
//! movie moves one frame a game frame, but its clip's window moves by the
//! wall clock, so below 30 frames a second a card's clip ends before its
//! movie does.

use std::ops::RangeInclusive;

use super::Function;

/// The movie slots' update and the timelines' clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieCards {
    /// `slot_update(slot)`: the movie thread's update of one slot, each
    /// frame; the slot's player steps its movie a frame.
    pub slot_update: Function,
    /// `clock_step(kind, custom) -> seconds`: the step a timeline of clock
    /// `kind` moves this frame; kind 2 takes `custom` when above 0 and the
    /// wall clock's step otherwise, kind 4 a scaled clock's. Its one caller
    /// is the timeline update, which moves every clip by the step.
    pub clock_step: Function,
    /// The clock picker's one call, in the timeline update, as an offset
    /// from the image's base.
    pub clock_call: usize,
    /// The bytes of that call, checked with the picker.
    pub clock_call_bytes: &'static [u8],
    /// The game's frame count, four bytes, as an offset from the image's
    /// base.
    pub frame_count: usize,
}

/// Where a slot keeps its player, eight bytes.
pub const SLOT_PLAYER: usize = 0x8;

/// Where it keeps its movie's name hash, four bytes.
pub const SLOT_HASH: usize = 0x4CC;

/// Where it keeps its movie's type, two bytes.
pub const SLOT_TYPE: usize = 0x520;

/// Where a player keeps its state, a byte.
pub const PLAYER_STATE: usize = 0x1C4;

/// Where it keeps the frame it shows, four bytes.
pub const PLAYER_FRAME: usize = 0x1D0;

/// Where it keeps its movie's frames, four bytes.
pub const PLAYER_FRAMES: usize = 0x208;

/// A player's states from asked for through playing.
pub const PLAYING: RangeInclusive<u8> = 1..=9;

/// The movie types that are not cards: screens in the world and textures
/// kept in time by a clock of their own.
pub const NOT_CARDS: [u16; 2] = [14, 37];

/// Build 1.0.2.1's: the slot update's push and frame, the picker's frame
/// and its first compare.
pub(super) const MOVIE_CARDS_1_0_2_1: MovieCards = MovieCards {
    slot_update: Function {
        offset: 0x51B_45B0,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    clock_step: Function {
        offset: 0x59_1F80,
        start: &[0x48, 0x83, 0xEC, 0x28, 0x83, 0xF9, 0x02],
        moved: &[],
    },
    clock_call: 0x59_1C21,
    clock_call_bytes: &[0xE8, 0x5A, 0x03, 0x00, 0x00],
    frame_count: 0xABB_EF44,
};

impl MovieCards {
    /// Checks both functions and the picker's call in the image at `base`
    /// with `holds`, which says whether the bytes at an address are the
    /// ones given: the first that differs, as its offset from the base, or
    /// `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        [
            (self.slot_update.offset, self.slot_update.start),
            (self.clock_step.offset, self.clock_step.start),
            (self.clock_call, self.clock_call_bytes),
        ]
        .into_iter()
        .find(|&(offset, bytes)| !holds(base + offset, bytes))
        .map(|(offset, _)| offset)
    }
}

#[cfg(test)]
mod tests {
    use super::MOVIE_CARDS_1_0_2_1;

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// The slot update, the picker and its call lie in the code with starts
    /// a jump fits in and nothing moved, the call goes to the picker, the
    /// frame count lies in the data, and the check names the first part
    /// that differs.
    #[test]
    fn the_movie_cards_lie_where_they_belong() {
        let cards = MOVIE_CARDS_1_0_2_1;
        for function in [cards.slot_update, cards.clock_step] {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let call = cards.clock_call_bytes;
        let rel = i32::from_le_bytes([call[1], call[2], call[3], call[4]]);
        let target = (cards.clock_call + 5).wrapping_add_signed(isize::try_from(rel).unwrap());
        assert_eq!(target, cards.clock_step.offset);
        assert!(cards.frame_count >= DATA_START);
        let base = 0x1_4000_0000;
        assert_eq!(cards.verify(base, |_, _| true), None);
        assert_eq!(
            cards.verify(base, |_, _| false),
            Some(cards.slot_update.offset)
        );
        let call_at = base + cards.clock_call;
        assert_eq!(
            cards.verify(base, |at, _| at != call_at),
            Some(cards.clock_call)
        );
    }
}
