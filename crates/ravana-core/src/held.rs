//! What can hold a frame, timed where it happens: each kind of wait or
//! work that may keep a frame from its present adds its microseconds to a
//! running total, so the frame meter, reading every total at each present,
//! tells for each frame over 50 ms how much of each fell between its two
//! presents. The totals are relaxed atomics: no thread waits to add.

use std::sync::atomic::{AtomicU64, Ordering};

/// A kind of wait or work that can hold a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The submission line's thread with nothing in the line: the game had
    /// not submitted.
    LineEmpty,
    /// The line waiting for lists still being applied.
    LineGathering,
    /// The line working: preparing and sending what it holds, looking and
    /// woken.
    LineWorking,
    /// The line waiting for the card, a fence, a value's writer or a
    /// landing, or for several of them.
    LineWaiting,
    /// The card idle between flights.
    CardIdle,
    /// The line waiting for flights in the air to land.
    FlightWaits,
    /// The streamed levels' drains ahead of a submission's lists.
    TokenDrains,
    /// The streamed buffers' allotments sent ahead of a submission's
    /// lists.
    Allotments,
    /// The game's presents waiting for room in the line.
    PresentWaits,
    /// The game's recording threads waiting at a bake's bind for every
    /// list before it.
    BakeWaits,
    /// Draws and dispatches held for their pipelines.
    Pipelines,
    /// The handlers of the game's write faults on guarded memory.
    Faults,
    /// DirectStorage's workers busy, summed over them.
    Streaming,
    /// The game's calls into the streamed memory's allocator, with the
    /// waits for its locks.
    Pager,
    /// The game's threads inside its list calls, writing each down for the
    /// threads applying them or applying it at the call: one call in 16
    /// timed, its time counted 16 times, and every close's hand-over of its
    /// calls.
    ListCalls,
    /// The game's threads applying its list calls at the call, as a list
    /// is from a bind of a bake's pipeline on.
    AtCall,
    /// The game's threads making the views of its per-draw memory at its
    /// table binds and view writes (`RAVANA_VIEWS_AHEAD`): one bind or
    /// write in 16 timed, its time counted 16 times.
    ViewsAhead,
}

/// How many kinds there are.
pub const KINDS: usize = 17;

impl Held {
    /// Every kind, in the order the slow frames' line tells them.
    pub const ALL: [Self; KINDS] = [
        Self::LineEmpty,
        Self::LineGathering,
        Self::LineWorking,
        Self::LineWaiting,
        Self::CardIdle,
        Self::FlightWaits,
        Self::TokenDrains,
        Self::Allotments,
        Self::PresentWaits,
        Self::BakeWaits,
        Self::Pipelines,
        Self::Faults,
        Self::Streaming,
        Self::Pager,
        Self::ListCalls,
        Self::AtCall,
        Self::ViewsAhead,
    ];

    /// Its name in the slow frames' line.
    pub const fn word(self) -> &'static str {
        match self {
            Self::LineEmpty => "line_empty",
            Self::LineGathering => "line_gathering",
            Self::LineWorking => "line_working",
            Self::LineWaiting => "line_waiting",
            Self::CardIdle => "card_idle",
            Self::FlightWaits => "flight_waits",
            Self::TokenDrains => "token_drains",
            Self::Allotments => "allotments",
            Self::PresentWaits => "present_waits",
            Self::BakeWaits => "bake_waits",
            Self::Pipelines => "pipelines",
            Self::Faults => "faults",
            Self::Streaming => "streaming",
            Self::Pager => "pager",
            Self::ListCalls => "list_calls",
            Self::AtCall => "at_call",
            Self::ViewsAhead => "views_ahead",
        }
    }
}

/// The microseconds of each kind since the start.
static TOTALS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Adds `micros` microseconds of `kind`.
pub fn add(kind: Held, micros: u64) {
    TOTALS[kind as usize].fetch_add(micros, Ordering::Relaxed);
}

/// Adds the time since `began` as `kind`.
pub fn since(kind: Held, began: std::time::Instant) {
    add(
        kind,
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
    );
}

/// Every kind's microseconds since the start, by [`Held::ALL`].
pub fn read() -> [u64; KINDS] {
    std::array::from_fn(|index| TOTALS[index].load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::{Held, KINDS, add, read};

    /// Every kind has its own total and its own word, in the order of its
    /// place; adding moves its total alone.
    #[test]
    fn kinds_keep_their_totals() {
        for (index, kind) in Held::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, index);
        }
        let words: std::collections::HashSet<&str> =
            Held::ALL.into_iter().map(Held::word).collect();
        assert_eq!(words.len(), KINDS);
        let before = read();
        add(Held::Pager, 7);
        let after = read();
        assert!(after[Held::Pager as usize] >= before[Held::Pager as usize] + 7);
    }
}
