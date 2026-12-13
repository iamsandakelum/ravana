//! What held the frames over 50 ms: at each present the meter reads the
//! running totals of what can hold a frame (`ravana_core::held`), and a
//! frame that slow takes what each total moved by since the present
//! before it. Once a second in which any frame was that slow, one line
//! tells how many there were, the longest, each kind's milliseconds summed
//! over them, and how many of them the submission line spent mostly with
//! nothing in it (the game had not submitted), gathering lists, working or
//! waiting. The line's four states share its time between them; the
//! other kinds overlap them and each other.

use ravana_core::held::{Held, KINDS};

/// Microseconds over which a frame counts as slow.
const SLOW_US: u64 = 50_000;

/// The line's states, which share its time between them.
const LINE: [Held; 4] = [
    Held::LineEmpty,
    Held::LineGathering,
    Held::LineWorking,
    Held::LineWaiting,
];

/// The slow frames of a meter second and what held them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slow {
    /// The frames over 50 ms.
    pub frames: u64,
    /// The longest, in milliseconds.
    pub longest_ms: f64,
    /// Each kind's milliseconds summed over them, by [`Held::ALL`].
    pub ms: [f64; KINDS],
    /// Of them, those the line spent most in each of its states: with
    /// nothing in it, gathering, working and waiting.
    pub mostly: [u64; 4],
}

impl Default for Slow {
    /// No slow frame.
    fn default() -> Self {
        Self {
            frames: 0,
            longest_ms: 0.0,
            ms: [0.0; KINDS],
            mostly: [0; 4],
        }
    }
}

/// Microseconds as milliseconds.
fn ms(micros: u64) -> f64 {
    f64::from(u32::try_from(micros).unwrap_or(u32::MAX)) / 1e3
}

impl Slow {
    /// Counts a frame of `interval` microseconds when it is slow, with what
    /// each kind's total moved by since the present before it, `now` less
    /// `before`.
    pub fn add(&mut self, interval: u64, now: &[u64; KINDS], before: &[u64; KINDS]) {
        if interval <= SLOW_US {
            return;
        }
        self.frames += 1;
        self.longest_ms = self.longest_ms.max(ms(interval));
        let moved: [u64; KINDS] =
            std::array::from_fn(|index| now[index].saturating_sub(before[index]));
        for (sum, &micros) in self.ms.iter_mut().zip(&moved) {
            *sum += ms(micros);
        }
        let most = LINE
            .iter()
            .enumerate()
            .max_by_key(|&(_, &kind)| moved[kind as usize])
            .map(|(place, _)| place);
        if let Some(place) = most.filter(|&place| moved[LINE[place] as usize] > 0) {
            self.mostly[place] += 1;
        }
    }

    /// Says the second's slow frames, when there were any.
    pub fn say(&self) {
        if self.frames == 0 {
            return;
        }
        let by = |kind: Held| format!("{:.1}", self.ms[kind as usize]);
        let mostly = LINE
            .iter()
            .zip(self.mostly)
            .filter(|&(_, count)| count > 0)
            .map(|(kind, count)| format!("{} {count}", kind.word()))
            .collect::<Vec<_>>()
            .join(", ");
        tracing::info!(
            target: "frame_times",
            frames = self.frames,
            longest_ms = format_args!("{:.1}", self.longest_ms),
            line_empty_ms = %by(Held::LineEmpty),
            line_gathering_ms = %by(Held::LineGathering),
            line_working_ms = %by(Held::LineWorking),
            line_waiting_ms = %by(Held::LineWaiting),
            card_idle_ms = %by(Held::CardIdle),
            flight_waits_ms = %by(Held::FlightWaits),
            token_drains_ms = %by(Held::TokenDrains),
            allotments_ms = %by(Held::Allotments),
            present_waits_ms = %by(Held::PresentWaits),
            bake_waits_ms = %by(Held::BakeWaits),
            pipelines_ms = %by(Held::Pipelines),
            faults_ms = %by(Held::Faults),
            streaming_ms = %by(Held::Streaming),
            pager_ms = %by(Held::Pager),
            list_calls_ms = %by(Held::ListCalls),
            at_call_ms = %by(Held::AtCall),
            views_ahead_ms = %by(Held::ViewsAhead),
            mostly = %mostly,
            "frames over 50 ms in the last second and what held them, summed over them: the submission line's time with nothing in it (the game had not submitted), gathering lists, working and waiting, the card idle, and within or beside those the flight waits, streamed levels' drains and allotments on the line, the game's presents waiting for the line, its binds of bakes waiting for every list, draws held for pipelines, guarded-memory write faults, DirectStorage's workers busy (summed over them), the game's calls into streamed memory, its threads inside its list calls (one in 16 timed), applying them at the call, and making views of its per-draw memory at its binds and writes (one in 16 timed), each summed over its threads; then how many the line spent mostly in each of its states"
        );
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::held::{Held, KINDS};

    use super::Slow;

    /// Totals moved by these microseconds, the rest still.
    fn moved(pairs: &[(Held, u64)]) -> [u64; KINDS] {
        let mut totals = [0; KINDS];
        for &(kind, micros) in pairs {
            totals[kind as usize] = micros;
        }
        totals
    }

    /// A frame of 50 ms or less counts nothing; a slower one sums what each
    /// total moved by and counts the line's state it spent most in.
    #[test]
    fn sums_what_held_slow_frames() {
        let mut slow = Slow::default();
        let before = [0; KINDS];
        slow.add(50_000, &moved(&[(Held::LineEmpty, 40_000)]), &before);
        assert_eq!(slow, Slow::default());
        let first = moved(&[
            (Held::LineEmpty, 60_000),
            (Held::LineWorking, 10_000),
            (Held::TokenDrains, 4_000),
        ]);
        slow.add(80_000, &first, &before);
        let second = moved(&[
            (Held::LineEmpty, 70_000),
            (Held::LineWorking, 50_000),
            (Held::TokenDrains, 4_000),
        ]);
        slow.add(120_000, &second, &first);
        assert_eq!(slow.frames, 2);
        assert!((slow.longest_ms - 120.0).abs() < 1e-9);
        assert!((slow.ms[Held::LineEmpty as usize] - 70.0).abs() < 1e-9);
        assert!((slow.ms[Held::LineWorking as usize] - 50.0).abs() < 1e-9);
        assert!((slow.ms[Held::TokenDrains as usize] - 4.0).abs() < 1e-9);
        assert_eq!(slow.mostly, [1, 0, 1, 0]);
    }
}
