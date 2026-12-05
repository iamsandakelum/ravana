//! How frames go to a display, spec 15 3.8.3 to 3.8.6: each waiting for
//! the refresh where the display's refresh rate is a whole number of times
//! the rate frames are shown at, or each going out at once for the display
//! to wait for it where a variable refresh can run, shown again as often
//! as the display's range needs, as the variable refresh setting allows;
//! unlimited frames where no variable refresh can run going out at once,
//! tearing, so nothing holds them back; whether the refresh then follows
//! the frames, from the intervals the display refreshed at; and what to
//! turn on where it does not.

use crate::display::Vrr;

/// How near a whole number of refreshes a frame's share must be to count
/// as one: a twentieth of a refresh.
const NEAR_WHOLE: f64 = 0.05;

/// How near a frame's interval, or a part of it, the refreshes must come
/// for the refresh to follow the frames: within a twentieth.
const FOLLOWS: f64 = 0.05;

/// How near the fixed refresh's interval the refreshes must come for the
/// display to keep it: within a fiftieth.
const KEEPS: f64 = 0.02;

/// The fewest intervals the measure judges by.
const FEWEST_INTERVALS: usize = 30;

/// The most times a frame may be shown that the measure allows for.
const MOST_SHOWN: u32 = 3;

/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;

/// Intel's PCI vendor id.
const INTEL: u32 = 0x8086;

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
    /// Each goes out at once, unlimited, with no variable refresh to wait
    /// for it: between refreshes, tearing, where the card allows it.
    Free,
}

impl Choice {
    /// The sync interval of a present: 0 for frames going out at once,
    /// else 1.
    pub const fn sync_interval(self) -> u32 {
        match self {
            Self::Variable(_) | Self::Free => 0,
            Self::Whole(_) | Self::Uneven => 1,
        }
    }

    /// Whether presents ask to go out between refreshes.
    pub const fn tears(self) -> bool {
        matches!(self, Self::Variable(_) | Self::Free)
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
/// waiting for the refresh, but for unlimited frames, which then go out at
/// once, tearing, so that unlimited is never held to the refresh, as the
/// user asked; off still waits for it.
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
        (Vrr::Auto | Vrr::On, _, None) if rate.is_none() => Choice::Free,
        _ => fixed,
    }
}

/// What the measure found of a variable refresh, spec 15 3.8.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measured {
    /// The refresh follows the frames.
    InUse,
    /// The display keeps its fixed refresh.
    NotInUse,
    /// Nothing to judge by: too few intervals, or neither.
    Unknown,
}

/// `values`' median; none for none.
pub fn median(values: &[f64]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len() / 2).copied()
}

/// Whether `value` is within `share` of `target`.
fn near(value: f64, target: f64, share: f64) -> bool {
    (value - target).abs() <= target * share
}

/// Spec 15 3.8.3's measure, from the `intervals` a display refreshed at
/// while frames went out at once `frame` seconds apart, its fixed refresh
/// `fixed` seconds apart: in use where their median is within a twentieth
/// of the frame's interval, or of a half or third of it where frames are
/// shown again, and more than a twentieth from the fixed interval; not
/// in use within a fiftieth of the fixed interval; unknown with fewer
/// than 30 intervals or neither, which is taken as not in use.
pub fn measured(intervals: &[f64], frame: f64, fixed: f64) -> Measured {
    if intervals.len() < FEWEST_INTERVALS {
        return Measured::Unknown;
    }
    let Some(middle) = median(intervals) else {
        return Measured::Unknown;
    };
    let follows = (1..=MOST_SHOWN).any(|times| near(middle, frame / f64::from(times), FOLLOWS));
    if follows && !near(middle, fixed, FOLLOWS) {
        Measured::InUse
    } else if near(middle, fixed, KEEPS) {
        Measured::NotInUse
    } else {
        Measured::Unknown
    }
}

/// What to turn on where a display's variable refresh is off in the
/// card's own settings, spec 15 3.8.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Advice {
    /// In full, for the log.
    pub full: &'static str,
    /// Short, for the run's panel.
    pub short: &'static str,
}

/// The advice for a card of PCI vendor `vendor`: G-SYNC in the NVIDIA
/// app, where NVIDIA's drivers keep it from release 610.47, FreeSync in
/// AMD Software, Adaptive Sync in Intel's settings, the card's settings
/// for any other maker.
pub const fn advice(vendor: u32) -> Advice {
    match vendor {
        NVIDIA => Advice {
            full: "turn on G-SYNC for this display in the NVIDIA app",
            short: "turn on G-SYNC in the NVIDIA app",
        },
        AMD => Advice {
            full: "turn on FreeSync for this display in AMD Software",
            short: "turn on FreeSync in AMD Software",
        },
        INTEL => Advice {
            full: "turn on Adaptive Sync for this display in Intel's graphics settings",
            short: "turn on Adaptive Sync in Intel's settings",
        },
        _ => Advice {
            full: "turn on variable refresh for this display in the graphics card's settings",
            short: "turn it on in the graphics card's settings",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Measured, Screen, advice, choose, measured, repeats};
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
    /// variable refresh where it can run, each frame shown once; where it
    /// cannot, the display having none, the card refusing to tear or the
    /// desktop composing, each frame goes out at once and tears, auto and
    /// on alike, so nothing holds unlimited to the refresh; off still waits
    /// for it.
    #[test]
    fn unlimited_frames() {
        let range = Some((48, 240));
        assert_eq!(
            choose(Vrr::Auto, None, screen(240, range, true)),
            Choice::Variable(1)
        );
        assert_eq!(
            choose(Vrr::Auto, None, screen(240, range, false)),
            Choice::Free
        );
        assert_eq!(
            choose(Vrr::Auto, None, screen(60, None, true)),
            Choice::Free
        );
        assert_eq!(
            choose(Vrr::On, None, screen(144, None, false)),
            Choice::Free
        );
        assert_eq!(
            choose(Vrr::Off, None, screen(240, range, true)),
            Choice::Uneven
        );
        assert_eq!(
            choose(Vrr::Off, None, screen(60, None, true)),
            Choice::Uneven
        );
        assert_eq!(
            choose(Vrr::Auto, Some(90.0), screen(240, None, true)),
            Choice::Uneven
        );
        assert_eq!(Choice::Variable(1).sync_interval(), 0);
        assert_eq!(Choice::Free.sync_interval(), 0);
        assert!(Choice::Variable(2).tears() && !Choice::Whole(8).tears());
        assert!(Choice::Free.tears() && !Choice::Uneven.tears());
    }

    /// Case 72 of spec 15's verdicts: refreshes 16.67 ms apart with frames
    /// 33.3 ms apart on a display whose fixed refresh is 10 ms follow the
    /// frames, each shown twice; 10 ms apart keep the fixed refresh; too
    /// few, or neither, judge nothing.
    #[test]
    fn the_measure_judges() {
        let (frame, fixed) = (0.0333, 0.010);
        assert_eq!(measured(&[0.016_67; 90], frame, fixed), Measured::InUse);
        assert_eq!(measured(&[0.0333; 90], frame, fixed), Measured::InUse);
        assert_eq!(measured(&[0.010; 90], frame, fixed), Measured::NotInUse);
        assert_eq!(measured(&[0.010_1; 90], frame, fixed), Measured::NotInUse);
        assert_eq!(measured(&[], frame, fixed), Measured::Unknown);
        assert_eq!(measured(&[0.016_67; 20], frame, fixed), Measured::Unknown);
        assert_eq!(measured(&[0.013; 90], frame, fixed), Measured::Unknown);
        let mut mixed = vec![0.0333; 50];
        mixed.extend([0.010; 40]);
        assert_eq!(measured(&mixed, frame, fixed), Measured::InUse);
    }

    /// Case 74 of spec 15: NVIDIA's cards are told of G-SYNC, AMD's of
    /// FreeSync, Intel's of Adaptive Sync, and the short words fit the
    /// panel.
    #[test]
    fn advice_by_maker() {
        assert!(advice(0x10DE).full.contains("G-SYNC"));
        assert!(advice(0x1002).full.contains("FreeSync"));
        assert!(advice(0x8086).full.contains("Adaptive Sync"));
        assert!(advice(0x1234).full.contains("graphics card's settings"));
        for vendor in [0x10DE, 0x1002, 0x8086, 0] {
            assert!(advice(vendor).short.len() <= 43, "{}", advice(vendor).short);
        }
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
