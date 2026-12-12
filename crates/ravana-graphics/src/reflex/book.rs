//! The numbers of the game's frames as its threads hand them on, for the
//! driver's latency markers: a number is given where a frame's simulation
//! starts, on the update thread, and must stand on that frame's present,
//! which the presenter makes a frame or two later. It goes with the frame
//! through the places the game hands a frame on:
//!
//! - the in-game tick numbers its frame and starts its simulation, and its
//!   return ends it;
//! - the frame heaps' flip in the tick says the tick's frame is built: its
//!   number waits there for the render thread, one still waiting being of a
//!   frame the render thread never began;
//! - the render thread's post of a new frame's token item takes it into a
//!   queue in the items' order, or with none waiting (the loading screen,
//!   which no tick makes) a number of the frame's own;
//! - the submit thread's origin event takes the queue's oldest and starts
//!   the frame's render submission;
//! - the game's present call leaves the frame for the present of its
//!   number, which ends the render submission and starts the present.
//!
//! Until a flip is heard, as with the heap's statements not taken over,
//! the tick's own number waits for the render thread. Numbers come from one
//! counter, so a tick's frame and a frame of its own never share one.

use std::collections::VecDeque;

/// A stage of a frame a marker sets, numbered as NVIDIA's latency markers
/// and Streamline's are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Stage {
    /// The simulation starts, after the driver's sleep.
    SimulationStart = 0,
    /// The simulation ends.
    SimulationEnd = 1,
    /// The render submission starts.
    SubmitStart = 2,
    /// The render submission ends.
    SubmitEnd = 3,
    /// The present call starts.
    PresentStart = 4,
    /// The present call returned.
    PresentEnd = 5,
}

/// A frame's number and whether a tick gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Frame {
    /// The number, from 1.
    pub number: u64,
    /// Whether an in-game tick gave it.
    pub ticked: bool,
}

/// The posted frames the submit thread may hold before the oldest are let
/// go: the render thread ends a frame only once the present before last is
/// made, so more are of items that never came to the origin event.
const POSTED: usize = 4;

/// The game's presents kept waiting for their present, by their number.
const WAITING: usize = 8;

/// What the book counted since it was last asked.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Presents that carried a tick's number.
    pub ticked: u64,
    /// Presents that carried a number of their own.
    pub own: u64,
    /// Frames built that the render thread never began.
    pub not_begun: u64,
    /// Frames posted that the submit thread never began.
    pub not_run: u64,
    /// Presents of the game's frames that found no present call of theirs
    /// waiting.
    pub unmatched: u64,
}

/// The frames' numbers in each place they are handed on to.
#[derive(Debug)]
pub(crate) struct Book {
    /// The last number given.
    last: u64,
    /// The frame of the tick being run; 0 outside a tick.
    tick: u64,
    /// The last frame whose heaps flipped.
    flipped: u64,
    /// The frame built and waiting for the render thread; 0 for none.
    built: u64,
    /// Whether a flip was heard.
    flips: bool,
    /// The frames posted, oldest first, that the submit thread has not
    /// begun.
    posted: VecDeque<Frame>,
    /// The frame the submit thread is in.
    current: Option<Frame>,
    /// The game's presents waiting for their present, each with its frame,
    /// at their number's place.
    waiting: [Option<(u64, Frame)>; WAITING],
    /// What was counted since last asked.
    counts: Counts,
}

impl Book {
    /// A book with no frame numbered.
    pub(crate) const fn new() -> Self {
        Self {
            last: 0,
            tick: 0,
            flipped: 0,
            built: 0,
            flips: false,
            posted: VecDeque::new(),
            current: None,
            waiting: [None; WAITING],
            counts: Counts {
                ticked: 0,
                own: 0,
                not_begun: 0,
                not_run: 0,
                unmatched: 0,
            },
        }
    }

    /// The next number.
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// A frame of its own, with the next number.
    fn own(&mut self) -> Frame {
        Frame {
            number: self.number(),
            ticked: false,
        }
    }

    /// `number` is built for the render thread, one still waiting counted
    /// as never begun.
    fn build(&mut self, number: u64) {
        if self.built != 0 {
            self.counts.not_begun += 1;
        }
        self.built = number;
    }

    /// An in-game tick begins, after the driver's sleep: its frame takes
    /// the next number and its simulation starts through `set`, the number
    /// waiting for the render thread at once while no flip was heard. The
    /// number.
    pub(crate) fn tick_begins(&mut self, set: &mut impl FnMut(Stage, u64)) -> u64 {
        let number = self.number();
        self.tick = number;
        if !self.flips {
            self.build(number);
        }
        set(Stage::SimulationStart, number);
        number
    }

    /// The tick returned: its frame's simulation ends through `set`.
    pub(crate) fn tick_ends(&mut self, set: &mut impl FnMut(Stage, u64)) {
        let number = std::mem::take(&mut self.tick);
        if number != 0 {
            set(Stage::SimulationEnd, number);
        }
    }

    /// The frame heaps flip: the tick's frame is built for the render
    /// thread; outside a tick, and at a tick's second flip, nothing.
    pub(crate) fn flipped(&mut self) {
        self.flips = true;
        if self.tick == 0 || self.flipped == self.tick {
            return;
        }
        self.flipped = self.tick;
        if self.built != self.tick {
            self.build(self.tick);
        }
    }

    /// The render thread posts a frame's token item with `token`: 0 for a
    /// new frame, which takes the frame built or a number of its own into
    /// the queue the submit thread begins frames from, the oldest let go
    /// past [`POSTED`]; a record shown again, with its token, posts none,
    /// and a frame built and waiting is never begun.
    pub(crate) fn posted(&mut self, token: u64) {
        let built = std::mem::take(&mut self.built);
        if token != 0 {
            if built != 0 {
                self.counts.not_begun += 1;
            }
            return;
        }
        let frame = if built == 0 {
            self.own()
        } else {
            Frame {
                number: built,
                ticked: true,
            }
        };
        self.posted.push_back(frame);
        while self.posted.len() > POSTED {
            self.posted.pop_front();
            self.counts.not_run += 1;
        }
    }

    /// The submit thread begins a frame at the origin event: the oldest
    /// posted, or with none a frame of its own, whose render submission
    /// starts through `set`.
    pub(crate) fn submit_begins(&mut self, set: &mut impl FnMut(Stage, u64)) {
        let frame = self.posted.pop_front().unwrap_or_else(|| self.own());
        self.current = Some(frame);
        set(Stage::SubmitStart, frame.number);
    }

    /// The game calls its present of `present`, its presents' count: the
    /// frame the submit thread is in, or with none one of its own, waits
    /// for that present.
    pub(crate) fn game_presents(&mut self, present: u64) {
        let frame = self.current.take().unwrap_or_else(|| self.own());
        self.waiting[place(present)] = Some((present, frame));
    }

    /// The present of the game's `present` begins: its frame's render
    /// submission ends and its present starts through `set`; the frame's
    /// number, for the present's end. None, counted, where that present
    /// call is no longer waiting.
    pub(crate) fn host_presents(
        &mut self,
        present: u64,
        set: &mut impl FnMut(Stage, u64),
    ) -> Option<u64> {
        let Some((_, frame)) = self.waiting[place(present)].take_if(|(at, _)| *at == present)
        else {
            self.counts.unmatched += 1;
            return None;
        };
        if frame.ticked {
            self.counts.ticked += 1;
        } else {
            self.counts.own += 1;
        }
        set(Stage::SubmitEnd, frame.number);
        set(Stage::PresentStart, frame.number);
        Some(frame.number)
    }

    /// What was counted since last asked, the counts cleared.
    pub(crate) fn counts_since(&mut self) -> Counts {
        std::mem::take(&mut self.counts)
    }
}

/// The place of the game's present `present` among the waiting.
fn place(present: u64) -> usize {
    usize::try_from(present % WAITING as u64).unwrap_or(0)
}
