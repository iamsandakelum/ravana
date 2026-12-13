//! The lows of the frame times, as frame-time captures of the presents
//! give them: the 1% low is the rate of the 99th percentile time between
//! presents, the 0.2% low that of the 99.8th. The meter keeps the times of
//! the frames of play in buckets a tenth of a millisecond wide below
//! 100 ms (`ravana_core::vitals`), for the last minute and since the
//! start, and counts those it leaves out, the frames of menus and loading
//! screens; a second is of play when the second before drew the world,
//! [`WORLD_DRAWS`] draws a frame or more.

use ravana_core::vitals::{BUCKETS, bucket, bucket_micros};

/// The draws a frame from which a second counts as drawing the world:
/// menus and loading screens draw a few hundred, the world thousands.
pub const WORLD_DRAWS: f64 = 1_000.0;

/// The share of frames at or under the 1% low's frame time.
const ONE: f64 = 0.99;

/// The share of frames at or under the 0.2% low's frame time.
const FIFTH: f64 = 0.998;

/// Microseconds over which a frame counts as slow.
const SLOW_US: u64 = 50_000;

/// Frame times by bucket, with their count and sum.
#[derive(Debug, Clone)]
pub struct Times {
    /// The frames in each bucket.
    counts: Vec<u32>,
    /// The frames.
    frames: u64,
    /// Their times summed, in microseconds.
    micros: u64,
    /// The longest, in microseconds.
    longest: u64,
    /// Those over 50 ms.
    slow: u64,
}

impl Default for Times {
    /// No frames.
    fn default() -> Self {
        Self {
            counts: vec![0; BUCKETS],
            frames: 0,
            micros: 0,
            longest: 0,
            slow: 0,
        }
    }
}

impl Times {
    /// Counts a frame of `micros` microseconds.
    pub fn add(&mut self, micros: u64) {
        if let Some(count) = self.counts.get_mut(bucket(micros)) {
            *count = count.saturating_add(1);
        }
        self.frames += 1;
        self.micros = self.micros.saturating_add(micros);
        self.longest = self.longest.max(micros);
        self.slow += u64::from(micros > SLOW_US);
    }

    /// Forgets every frame.
    pub fn clear(&mut self) {
        self.counts.fill(0);
        self.frames = 0;
        self.micros = 0;
        self.longest = 0;
        self.slow = 0;
    }

    /// The time at or under which `share` of the frames fall, in
    /// microseconds: the bucket where the count from the shortest first
    /// reaches the share, rounded up; none without frames.
    pub fn quantile(&self, share: f64) -> Option<u64> {
        if self.frames == 0 {
            return None;
        }
        let wanted = (count_f64(self.frames) * share).ceil().max(1.0);
        let mut seen = 0_u64;
        self.counts.iter().enumerate().find_map(|(index, &count)| {
            seen += u64::from(count);
            (count_f64(seen) >= wanted).then(|| bucket_micros(index))
        })
    }

    /// What the frames come to; none without frames.
    pub fn told(&self) -> Option<Told> {
        let rate = |micros: u64| 1e6 / count_f64(micros.max(1));
        let fps = rate(self.micros) * count_f64(self.frames);
        Some(Told {
            frames: self.frames,
            fps,
            low_1: rate(self.quantile(ONE)?),
            low_0_2: rate(self.quantile(FIFTH)?),
            longest_ms: count_f64(self.longest) / 1e3,
            slow: self.slow,
        })
    }
}

/// `count` as a float, exact below 2^52.
#[expect(
    clippy::cast_precision_loss,
    reason = "frame counts and microsecond sums stay far below 2^52"
)]
fn count_f64(count: u64) -> f64 {
    count as f64
}

/// What frames of play come to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Told {
    /// The frames.
    pub frames: u64,
    /// Their rate: the frames over the sum of their times.
    pub fps: f64,
    /// The 1% low, the rate of the 99th percentile frame time.
    pub low_1: f64,
    /// The 0.2% low, the rate of the 99.8th percentile frame time.
    pub low_0_2: f64,
    /// The longest frame, in milliseconds.
    pub longest_ms: f64,
    /// The frames over 50 ms.
    pub slow: u64,
}

/// The lows of the last minute and since the start, and the frames left
/// out since the start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Minute {
    /// The last minute's frames of play; none without one.
    pub last: Option<Told>,
    /// The frames of play since the start; none without one.
    pub session: Option<Told>,
    /// The frames left out since the start.
    pub left_out: u64,
}

/// The frames of play of the last minute and since the start.
#[derive(Debug, Clone, Default)]
pub struct Lows {
    /// The last minute's.
    minute: Times,
    /// Those since the start.
    session: Times,
    /// The frames left out since the start.
    left_out: u64,
}

impl Lows {
    /// Counts a frame of `micros` microseconds, of play when `play`, else
    /// left out.
    pub fn add(&mut self, micros: u64, play: bool) {
        if play {
            self.minute.add(micros);
            self.session.add(micros);
        } else {
            self.left_out += 1;
        }
    }

    /// The minute's lows and the session's, the minute then begun anew.
    pub fn take_minute(&mut self) -> Minute {
        let told = Minute {
            last: self.minute.told(),
            session: self.session.told(),
            left_out: self.left_out,
        };
        self.minute.clear();
        told
    }

    /// The session's lows; none before a frame of play.
    pub fn session(&self) -> Option<Told> {
        self.session.told()
    }

    /// The frames left out since the start.
    pub fn left_out(&self) -> u64 {
        self.left_out
    }
}

/// Says the frames of play of `minute`, the last minute's and the
/// session's: their count and rate, the 1% and 0.2% lows, the longest and
/// those over 50 ms, with the frames left out.
pub fn say_minute(minute: &Minute) {
    let (last, session) = (
        minute.last.unwrap_or(EMPTY),
        minute.session.unwrap_or(EMPTY),
    );
    tracing::info!(
        target: "frame_times",
        minute_frames = last.frames,
        minute_fps = format_args!("{:.1}", last.fps),
        minute_low_1_fps = format_args!("{:.1}", last.low_1),
        minute_low_0_2_fps = format_args!("{:.1}", last.low_0_2),
        minute_longest_ms = format_args!("{:.1}", last.longest_ms),
        minute_over_50_ms = last.slow,
        frames = session.frames,
        fps = format_args!("{:.1}", session.fps),
        low_1_fps = format_args!("{:.1}", session.low_1),
        low_0_2_fps = format_args!("{:.1}", session.low_0_2),
        longest_ms = format_args!("{:.1}", session.longest_ms),
        over_50_ms = session.slow,
        left_out = minute.left_out,
        "frame time lows of play, the last minute and since the start: the 1% and 0.2% lows are the rates of the 99th and 99.8th percentile times between presents; menus and loading screens are left out"
    );
}

/// Says the session's frames of play at its end, as [`say_minute`] says
/// them since the start.
pub fn say_session(session: Option<Told>, left_out: u64) {
    let told = session.unwrap_or(EMPTY);
    tracing::info!(
        target: "frame_times",
        frames = told.frames,
        fps = format_args!("{:.1}", told.fps),
        low_1_fps = format_args!("{:.1}", told.low_1),
        low_0_2_fps = format_args!("{:.1}", told.low_0_2),
        longest_ms = format_args!("{:.1}", told.longest_ms),
        over_50_ms = told.slow,
        left_out,
        "frame time lows of play over the whole session, at its end"
    );
}

/// The figures said where there are no frames.
const EMPTY: Told = Told {
    frames: 0,
    fps: 0.0,
    low_1: 0.0,
    low_0_2: 0.0,
    longest_ms: 0.0,
    slow: 0,
};

#[cfg(test)]
mod tests {
    use super::{Lows, Times};

    /// A thousand frames, 980 of 33.3 ms, 15 of 50 ms and 5 of 80 ms: the
    /// 99th percentile is 50 ms and the 99.8th 80 ms, so the lows are 20
    /// and 12.5 frames a second; the rate is the frames over their summed
    /// time; nothing before a frame.
    #[test]
    fn lows_are_rates_of_percentile_times() {
        let mut times = Times::default();
        assert!(times.told().is_none());
        for _ in 0..980 {
            times.add(33_300);
        }
        for _ in 0..15 {
            times.add(50_000);
        }
        for _ in 0..5 {
            times.add(80_000);
        }
        let told = times.told().unwrap();
        assert_eq!(told.frames, 1000);
        assert!((told.low_1 - 20.0).abs() < 1e-9, "{}", told.low_1);
        assert!((told.low_0_2 - 12.5).abs() < 1e-9, "{}", told.low_0_2);
        let summed = 980.0 * 33_300.0 + 15.0 * 50_000.0 + 5.0 * 80_000.0;
        assert!((told.fps - 1000.0 * 1e6 / summed).abs() < 1e-9);
        assert!((told.longest_ms - 80.0).abs() < 1e-9);
        assert_eq!(told.slow, 5);
    }

    /// The rank is rounded up: with 99 frames of 30 ms and one of 200 ms
    /// the 99th percentile is still 30 ms, with 98 and two it is 200 ms;
    /// a frame past 2 s falls in the last bucket.
    #[test]
    fn rank_is_rounded_up() {
        let mut times = Times::default();
        for _ in 0..99 {
            times.add(30_000);
        }
        times.add(200_000);
        assert_eq!(times.quantile(0.99), Some(30_000));
        times.clear();
        for _ in 0..98 {
            times.add(30_000);
        }
        times.add(200_000);
        times.add(200_000);
        assert_eq!(times.quantile(0.99), Some(200_000));
        times.add(9_000_000);
        assert_eq!(times.quantile(1.0), Some(2_000_000));
    }

    /// Frames left out count apart; the minute begins anew at each take
    /// while the session keeps every frame of play.
    #[test]
    fn minutes_and_the_session() {
        let mut lows = Lows::default();
        for _ in 0..100 {
            lows.add(33_000, true);
        }
        lows.add(4_000, false);
        let first = lows.take_minute();
        assert_eq!(first.last.unwrap().frames, 100);
        assert_eq!(first.session.unwrap().frames, 100);
        assert_eq!(first.left_out, 1);
        for _ in 0..50 {
            lows.add(60_000, true);
        }
        let second = lows.take_minute();
        assert_eq!(second.last.unwrap().frames, 50);
        assert!((second.last.unwrap().low_1 - 1e6 / 60_000.0).abs() < 1e-9);
        assert_eq!(second.session.unwrap().frames, 150);
        assert!(lows.take_minute().last.is_none());
        assert_eq!(lows.session().unwrap().frames, 150);
        assert_eq!(lows.left_out(), 1);
    }
}
