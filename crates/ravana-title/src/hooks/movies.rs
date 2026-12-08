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

/// The timeline clips that show movies, and the movie system's calls by a
/// movie's handle that they and Ravana use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieClips {
    /// `update(clip)`: a movie clip's update each frame its timeline shows
    /// it: it finds its movie by its hash, plays it, and tells the clip's
    /// owner when the movie has ended; its window runs on its timeline's
    /// clock meanwhile, whatever the movie does.
    pub update: Function,
    /// `end(clip)`: what the timeline calls when the clip's window is over:
    /// the movie is stopped and let go.
    pub end: Function,
    /// `make(handle_out, request)`: makes a movie of a request's hash and
    /// type, with the time source the request names, if any; the timeline
    /// clips' movies and those the movie system plays itself come through
    /// it with none.
    pub make: Function,
    /// The call of [`MovieClips::make`] that makes the movies the game's
    /// scenes show, the opening's cards among them, as an offset from the
    /// image's base; the movies the movie system plays by itself in free
    /// play come through its other calls.
    pub scene_call: usize,
    /// The bytes of that call, checked.
    pub scene_call_bytes: &'static [u8],
    /// `slot_of(handle) -> slot`: the movie slot a handle names, 0 for none,
    /// as an offset from the image's base.
    pub slot_of: usize,
    /// The first bytes of [`MovieClips::slot_of`], checked.
    pub slot_of_bytes: &'static [u8],
    /// `set_time_source(handle, source, off)`: gives the movie a handle names
    /// a time source, `source` pointing at a pair of an object and a function
    /// the movie system calls each frame for the time in milliseconds the
    /// movie should be at, then turns its player's sync on; with no source it
    /// turns sync off. As an offset from the image's base.
    pub set_time_source: usize,
    /// The first bytes of [`MovieClips::set_time_source`], checked.
    pub set_time_source_bytes: &'static [u8],
    /// `enable_sync(player)`: the player follows the time its target says
    /// rather than its own clock, as an offset from the image's base.
    pub enable_sync: usize,
    /// The first bytes of [`MovieClips::enable_sync`], checked.
    pub enable_sync_bytes: &'static [u8],
    /// `sync_to_time(player, ms)`: sets the player's target to the frame its
    /// movie shows `ms` milliseconds in, as an offset from the image's base.
    pub sync_to_time: usize,
    /// The first bytes of [`MovieClips::sync_to_time`], checked.
    pub sync_to_time_bytes: &'static [u8],
}

/// Where a movie request keeps its movie's name hash, four bytes.
pub const MAKE_HASH: usize = 0x0;

/// Where it keeps its movie's type, two bytes.
pub const MAKE_KIND: usize = 0x4;

/// Where it keeps the address of its time source's object and function
/// pair, eight bytes; 0 for none.
pub const MAKE_SOURCE: usize = 0x8;

/// Where a movie clip keeps its movie's name hash, four bytes.
pub const CLIP_HASH: usize = 0x60;

/// Where it keeps the player it took from the movie cache and steps itself,
/// eight bytes, when it found no slot for its movie.
pub const CLIP_PLAYER: usize = 0x68;

/// Where it keeps its movie's handle once it has found it, four bytes.
pub const CLIP_HANDLE: usize = 0x70;

/// Where a slot keeps its time source's object, then its function, eight
/// bytes each.
pub const SLOT_SOURCE: usize = 0x4D8;

/// Where it keeps its flags, four bytes: bit 1 while it plays.
pub const SLOT_FLAGS: usize = 0x4F8;

/// Where it keeps how many users hold it, four bytes; the movie system
/// turns a movie's sync off while none does.
pub const SLOT_USERS: usize = 0x4FC;

/// Where a player keeps its movie's frames a second, a float.
pub const PLAYER_RATE: usize = 0x204;

/// Where it keeps whether it follows a time source, a byte.
pub const PLAYER_SYNC: usize = 0x1D4;

/// Build 1.0.2.1's: the clip update's three pushes and frame, the clip
/// end's two pushes and frame, the scenes' call of the movie create, the
/// handle lookup's frame and the time source setter's pushes.
pub(super) const MOVIE_CLIPS_1_0_2_1: MovieClips = MovieClips {
    update: Function {
        offset: 0x234_8ED0,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30],
        moved: &[],
    },
    end: Function {
        offset: 0x234_90F0,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28],
        moved: &[],
    },
    make: Function {
        offset: 0x185_01E0,
        start: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x48],
        moved: &[],
    },
    scene_call: 0x184_FDCB,
    scene_call_bytes: &[0xE8, 0x10, 0x04, 0x00, 0x00],
    slot_of: 0x5_1B60,
    slot_of_bytes: &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D, 0x54, 0x24, 0x24],
    set_time_source: 0x3A1_B5F0,
    set_time_source_bytes: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x44, 0x89, 0xC3],
    enable_sync: 0x442_F620,
    enable_sync_bytes: &[0xB0, 0x01, 0x88, 0x81, 0xD4, 0x01, 0x00, 0x00],
    sync_to_time: 0x442_F630,
    sync_to_time_bytes: &[
        0x56, 0x48, 0x83, 0xEC, 0x20, 0x89, 0x91, 0xD8, 0x01, 0x00, 0x00,
    ],
};

impl MovieClips {
    /// The return address of the scenes' call of the movie create, as an
    /// offset from the image's base: the call's end.
    #[must_use]
    pub const fn scene_return(&self) -> usize {
        self.scene_call + self.scene_call_bytes.len()
    }

    /// Checks the clip update, the clip end, the movie create and the
    /// scenes' call of it, the handle lookup, the time source setter and the
    /// player's sync calls in the image at `base` with `holds`: the first
    /// that differs, as its offset from the base, or `None` when all are as
    /// expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        [
            (self.update.offset, self.update.start),
            (self.end.offset, self.end.start),
            (self.make.offset, self.make.start),
            (self.scene_call, self.scene_call_bytes),
            (self.slot_of, self.slot_of_bytes),
            (self.set_time_source, self.set_time_source_bytes),
            (self.enable_sync, self.enable_sync_bytes),
            (self.sync_to_time, self.sync_to_time_bytes),
        ]
        .into_iter()
        .find(|&(offset, bytes)| !holds(base + offset, bytes))
        .map(|(offset, _)| offset)
    }
}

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
    use super::{
        CLIP_HANDLE, CLIP_HASH, CLIP_PLAYER, MAKE_HASH, MAKE_KIND, MAKE_SOURCE,
        MOVIE_CARDS_1_0_2_1, MOVIE_CLIPS_1_0_2_1, PLAYER_FRAME, PLAYER_FRAMES, PLAYER_RATE,
        PLAYER_STATE, PLAYER_SYNC, SLOT_FLAGS, SLOT_HASH, SLOT_SOURCE, SLOT_TYPE, SLOT_USERS,
    };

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

    /// The clip update and end lie in the code with starts a jump fits in
    /// and nothing moved, the handle lookup and the time source setter lie
    /// in the code, the fields a clip, a slot and a player keep stand apart,
    /// and the check names the first part that differs.
    #[test]
    fn the_movie_clips_lie_where_they_belong() {
        let clips = MOVIE_CLIPS_1_0_2_1;
        const { assert!(MAKE_HASH + 4 <= MAKE_KIND && MAKE_KIND + 2 <= MAKE_SOURCE) };
        for function in [clips.update, clips.end, clips.make] {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        assert!(clips.slot_of < CODE_END && clips.set_time_source < CODE_END);
        assert!(clips.enable_sync < CODE_END && clips.sync_to_time == clips.enable_sync + 0x10);
        const { assert!(CLIP_HASH + 4 <= CLIP_PLAYER && CLIP_PLAYER + 8 == CLIP_HANDLE) };
        const { assert!(SLOT_SOURCE + 16 <= SLOT_FLAGS && SLOT_FLAGS + 4 == SLOT_USERS) };
        const { assert!(SLOT_HASH + 4 <= SLOT_SOURCE && SLOT_USERS < SLOT_TYPE) };
        const { assert!(PLAYER_STATE < PLAYER_FRAME && PLAYER_FRAME + 4 == PLAYER_SYNC) };
        const { assert!(PLAYER_SYNC < PLAYER_RATE && PLAYER_RATE + 4 == PLAYER_FRAMES) };
        let base = 0x1_4000_0000;
        assert_eq!(clips.verify(base, |_, _| true), None);
        assert_eq!(clips.verify(base, |_, _| false), Some(clips.update.offset));
        let setter = base + clips.set_time_source;
        assert_eq!(
            clips.verify(base, |at, _| at != setter),
            Some(clips.set_time_source)
        );
    }

    /// The scenes' call lies in the code, goes to the movie create, returns
    /// at its own end, and the check names it when it differs.
    #[test]
    fn the_scenes_call_the_movie_create() {
        let clips = MOVIE_CLIPS_1_0_2_1;
        let call = clips.scene_call_bytes;
        assert!(clips.scene_call < CODE_END);
        assert_eq!(call.len(), 5);
        assert_eq!(call[0], 0xE8);
        let rel = i32::from_le_bytes([call[1], call[2], call[3], call[4]]);
        assert_eq!(clips.scene_return(), clips.scene_call + 5);
        let target = clips
            .scene_return()
            .wrapping_add_signed(isize::try_from(rel).unwrap());
        assert_eq!(target, clips.make.offset);
        let base = 0x1_4000_0000;
        let at = base + clips.scene_call;
        assert_eq!(
            clips.verify(base, |address, _| address != at),
            Some(clips.scene_call)
        );
    }
}
