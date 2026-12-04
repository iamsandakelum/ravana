//! How frames go to the display (PLAN decision 6.1.4, the user's rule):
//! where the display's refresh rate is a whole number of times the
//! title's frame rate, each frame waits for the refresh and stays for that
//! many; where it is not and the display has a variable refresh range,
//! each frame goes out at once for the display to show it as long as the
//! title paced it; otherwise frames wait for the refresh and stay for an
//! uneven number of refreshes.

/// How near a whole number of refreshes a frame must be to count as one.
const NEAR_WHOLE: f64 = 0.05;

/// How frames go to the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    /// Each waits for the refresh and stays for this many.
    Whole(u32),
    /// Each goes out at once.
    AtOnce,
    /// Each waits for the refresh and stays for an uneven number of them.
    Uneven,
}

/// The pacing of frames at `rate` a second on a display refreshing
/// `refresh` times a second, with the variable refresh range `range`,
/// where frames may go out between refreshes when `between`.
pub fn pacing(rate: f64, refresh: u32, range: Option<(u32, u32)>, between: bool) -> Pacing {
    let refreshes = f64::from(refresh) / rate.max(1.0);
    if let Some(whole) =
        (1..=refresh).find(|&count| (f64::from(count) - refreshes).abs() < NEAR_WHOLE)
    {
        return Pacing::Whole(whole);
    }
    if between && range.is_some_and(|(lowest, highest)| lowest < highest) {
        return Pacing::AtOnce;
    }
    Pacing::Uneven
}

impl Pacing {
    /// The sync interval of a present: 0 for a frame going out at once,
    /// else 1, the frame clock keeping each frame up for its refreshes.
    pub const fn sync_interval(self) -> u32 {
        match self {
            Self::AtOnce => 0,
            Self::Whole(_) | Self::Uneven => 1,
        }
    }

    /// Whether a present asks to go out between refreshes.
    pub const fn tears(self) -> bool {
        matches!(self, Self::AtOnce)
    }
}
