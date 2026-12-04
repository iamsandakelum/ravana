//! How frames go to a display, spec 15 3.8.4 and 3.8.5: each waiting for
//! the refresh where the display's refresh rate is a whole number of times
//! the rate frames are shown at, or each going out at once for the display
//! to wait for it where a variable refresh can run, shown again as often
//! as the display's range needs, as the variable refresh setting allows.

use crate::display::Vrr;

/// How near a whole number of refreshes a frame's share must be to count
/// as one: a twentieth of a refresh.
const NEAR_WHOLE: f64 = 0.05;

/// What a display and the PC allow its frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// Its refresh rate, in hertz.
    pub refresh: u32,
    /// The lowest and highest rates of the variable refresh that counts
    /// for it, in hertz.
    pub range: Option<(u32, u32)>,
    /// Whether that variable refresh can run: frames may go out between
    /// refreshes, straight to the display, and nothing says it is off.
    pub possible: bool,
}

/// How frames go to a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Each waits for a refresh and stays this many.
    Whole(u32),
    /// Each goes out at once for the display to wait for it, shown this
    /// many times.
    Variable(u32),
    /// Each waits for a refresh and stays an uneven number of them.
    Uneven,
}

impl Choice {
    /// The sync interval of a present: 0 for frames going out at once,
    /// else 1.
    pub const fn sync_interval(self) -> u32 {
        match self {
            Self::Variable(_) => 0,
            Self::Whole(_) | Self::Uneven => 1,
        }
    }

    /// Whether presents ask to go out between refreshes.
    pub const fn tears(self) -> bool {
        matches!(self, Self::Variable(_))
    }
}

/// The refreshes a frame at `rate` a second stays for on a display
/// refreshing `refresh` times a second, when that is a whole number.
fn whole(rate: f64, refresh: u32) -> Option<u32> {
    let refreshes = f64::from(refresh) / rate;
    (1..=refresh).find(|&count| (f64::from(count) - refreshes).abs() < NEAR_WHOLE)
}

/// Spec 15 3.8.5's repeats: the fewest times a frame at `rate` a second is
/// shown so that the rate it is shown at reaches the range's lowest, while
/// it stays within its highest; none where no number of times does.
fn repeats(rate: f64, (lowest, highest): (u32, u32)) -> Option<u32> {
    (1..=lowest.max(1))
        .find(|&times| rate * f64::from(times) >= f64::from(lowest))
        .filter(|&times| rate * f64::from(times) <= f64::from(highest))
}

/// Spec 15 3.8.4's choice for `setting` with frames shown `rate` times a
/// second, none when unlimited, on `screen`: auto waits for the refresh
/// where the refresh is a whole number of frames and takes the variable
/// refresh otherwise; on takes the variable refresh wherever it can run;
/// off always waits for the refresh. A variable refresh that cannot run,
/// or cannot reach the frames' rate by showing them again, leaves frames
/// waiting for the refresh.
pub fn choose(setting: Vrr, rate: Option<f64>, screen: Screen) -> Choice {
    let whole = rate.and_then(|rate| whole(rate, screen.refresh));
    let variable = screen
        .range
        .filter(|&(lowest, highest)| screen.possible && lowest < highest)
        .and_then(|range| rate.map_or(Some(1), |rate| repeats(rate, range)));
    let fixed = whole.map_or(Choice::Uneven, Choice::Whole);
    match (setting, whole, variable) {
        (Vrr::Auto, Some(refreshes), _) => Choice::Whole(refreshes),
        (Vrr::Auto | Vrr::On, _, Some(times)) => Choice::Variable(times),
        _ => fixed,
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Screen, choose, repeats};
    use crate::display::Vrr;

    /// A display refreshing `refresh` times a second with `range`, its
    /// variable refresh possible when `possible`.
    const fn screen(refresh: u32, range: Option<(u32, u32)>, possible: bool) -> Screen {
        Screen {
            refresh,
            range,
            possible,
        }
    }

    /// Case 70 of spec 15, auto: at 30 a second a 240 Hz display waits for
    /// the refresh, 8 a frame; a 100 Hz one with 48 to 100 takes the
    /// variable refresh, each frame shown twice, and waits unevenly with
    /// no range or with frames composed; 75 Hz with 48 to 75 shows each
    /// frame twice and 144 Hz with 70 to 144 three times.
    #[test]
    fn auto_chooses() {
        let auto = |refresh, range, possible| {
            choose(Vrr::Auto, Some(30.0), screen(refresh, range, possible))
        };
        assert_eq!(auto(240, Some((48, 240)), true), Choice::Whole(8));
        assert_eq!(auto(100, Some((48, 100)), true), Choice::Variable(2));
        assert_eq!(auto(100, None, true), Choice::Uneven);
        assert_eq!(auto(75, Some((48, 75)), true), Choice::Variable(2));
        assert_eq!(auto(144, Some((70, 144)), true), Choice::Variable(3));
        assert_eq!(auto(100, Some((48, 100)), false), Choice::Uneven);
    }

    /// Case 71 of spec 15: on takes the variable refresh even where the
    /// refresh is a whole number of frames, each frame shown twice on 48
    /// to 240; off waits for the refresh in every case.
    #[test]
    fn on_and_off_choose() {
        let at = |setting, refresh, range, possible| {
            choose(setting, Some(30.0), screen(refresh, range, possible))
        };
        assert_eq!(at(Vrr::On, 240, Some((48, 240)), true), Choice::Variable(2));
        assert_eq!(at(Vrr::On, 240, Some((48, 240)), false), Choice::Whole(8));
        assert_eq!(at(Vrr::On, 100, None, true), Choice::Uneven);
        assert_eq!(at(Vrr::Off, 240, Some((48, 240)), true), Choice::Whole(8));
        assert_eq!(at(Vrr::Off, 100, Some((48, 100)), true), Choice::Uneven);
        assert_eq!(at(Vrr::Off, 144, Some((70, 144)), true), Choice::Uneven);
    }

    /// Case 73 of spec 15: at 30 a second, 48 to 100 shows each frame
    /// twice, at 60 Hz, 70 to 144 three times, and 48 to 50 cannot be
    /// reached, so the variable refresh is not taken.
    #[test]
    fn repeats_reach_the_range() {
        assert_eq!(repeats(30.0, (48, 100)), Some(2));
        assert_eq!(repeats(30.0, (70, 144)), Some(3));
        assert_eq!(repeats(30.0, (48, 50)), None);
        assert_eq!(repeats(60.0, (48, 240)), Some(1));
        assert_eq!(repeats(300.0, (48, 240)), None);
        assert_eq!(
            choose(Vrr::Auto, Some(30.0), screen(100, Some((48, 50)), true)),
            Choice::Uneven
        );
    }

    /// An unlimited rate is never a whole number of refreshes: the
    /// variable refresh where it can run, each frame shown once, else the
    /// refresh waited for.
    #[test]
    fn unlimited_frames() {
        let range = Some((48, 240));
        assert_eq!(
            choose(Vrr::Auto, None, screen(240, range, true)),
            Choice::Variable(1)
        );
        assert_eq!(
            choose(Vrr::Auto, None, screen(240, range, false)),
            Choice::Uneven
        );
        assert_eq!(
            choose(Vrr::Off, None, screen(240, range, true)),
            Choice::Uneven
        );
        assert_eq!(Choice::Variable(1).sync_interval(), 0);
        assert!(Choice::Variable(2).tears() && !Choice::Whole(8).tears());
    }

    /// A display refreshing 59.94 times a second still takes a frame at 30
    /// as two refreshes.
    #[test]
    fn near_whole_refreshes() {
        let near = Screen {
            refresh: 60,
            range: None,
            possible: false,
        };
        assert_eq!(choose(Vrr::Auto, Some(29.97), near), Choice::Whole(2));
        assert_eq!(choose(Vrr::Auto, Some(40.0), near), Choice::Uneven);
    }
}
