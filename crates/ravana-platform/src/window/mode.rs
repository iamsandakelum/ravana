//! The mode the game's full screen shows on the monitor it goes on
//! (`RAVANA_MODE_CHANGE`, on unless 0): what a start asked of that
//! monitor, shown while the game fills it and is in front, Windows' test
//! passed first; the desktop's own mode given back when the window leaves
//! full screen, goes to the back, fills another display or the game ends.
//! A mode the monitor does not list, or one Windows refuses, leaves the
//! desktop's mode, said in one line. A window never changes the mode, and
//! nothing asked changes nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::monitor::Mode;
use ravana_core::switches::{Flag, Rule};
use ravana_sys::display::{self, change};

use super::monitor::{self, Asked};

/// Whether full screen shows the mode asked for at all: unless 0.
static MODE_CHANGE: Flag = Flag::new("RAVANA_MODE_CHANGE", Rule::OnUnlessZero);

/// What full screen does with a monitor's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Keeps the desktop's.
    Keep,
    /// Shows this one.
    Change(Mode),
    /// Keeps the desktop's, for this reason.
    Refused(&'static str),
}

/// What full screen does with the mode of a monitor showing `desktop` on
/// its desktop and listing `listed`, `asked` this: the size asked, else the
/// desktop's, at the rate asked, else at the desktop's where that size
/// lists it, else the fastest it lists there; the desktop's kept when that
/// is it, refused when the monitor does not list it. A window keeps it.
pub(crate) fn plan(asked: Asked, desktop: Mode, listed: &[Mode], full_screen: bool) -> Plan {
    if !full_screen || asked == Asked::default() {
        return Plan::Keep;
    }
    let (width, height) = asked.size.unwrap_or((desktop.width, desktop.height));
    let at_size = listed
        .iter()
        .filter(|mode| (mode.width, mode.height) == (width, height));
    let hertz = asked.hertz.unwrap_or_else(|| {
        let rates: Vec<u32> = at_size.map(|mode| mode.hertz).collect();
        if rates.contains(&desktop.hertz) {
            desktop.hertz
        } else {
            rates.into_iter().max().unwrap_or(desktop.hertz)
        }
    });
    let wanted = Mode {
        width,
        height,
        hertz,
    };
    if wanted == desktop {
        Plan::Keep
    } else if listed.contains(&wanted) {
        Plan::Change(wanted)
    } else {
        Plan::Refused("the monitor lists no such mode")
    }
}

/// A step giving a display a mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Gives the display Windows calls this its desktop's mode back.
    Restore(String),
    /// Shows this mode on the display Windows calls this.
    Show(String, Mode),
}

/// The mode the game shows on a display, and one it gave back while the
/// game is at the back, to show again when it comes to the front.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Modes {
    /// The display Windows calls this shows this mode for the game.
    shown: Option<(String, Mode)>,
    /// The mode given back while the game is at the back, and its display.
    resting: Option<(String, Mode)>,
}

impl Modes {
    /// None shown and none resting.
    const NONE: Self = Self {
        shown: None,
        resting: None,
    };

    /// The steps as the window fills the display Windows calls `here`,
    /// `wanted` the mode wanted there: a mode shown on another display, or
    /// one no longer wanted here, given back first, then `wanted` shown
    /// unless it shows already.
    pub(crate) fn fill(&mut self, here: &str, wanted: Option<Mode>) -> Vec<Step> {
        self.resting = None;
        let mut steps = Vec::new();
        if let Some((device, mode)) = self.shown.take() {
            if device.eq_ignore_ascii_case(here) && Some(mode) == wanted {
                self.shown = Some((device, mode));
                return steps;
            }
            steps.push(Step::Restore(device));
        }
        if let Some(mode) = wanted {
            steps.push(Step::Show(here.to_owned(), mode));
        }
        steps
    }

    /// Notes that the display Windows calls `device` shows `mode`.
    pub(crate) fn showing(&mut self, device: &str, mode: Mode) {
        self.shown = Some((device.to_owned(), mode));
    }

    /// The steps as the window leaves full screen or the game ends: the
    /// mode shown given back, none kept to show again.
    pub(crate) fn leave(&mut self) -> Vec<Step> {
        self.resting = None;
        self.shown
            .take()
            .map(|(device, _)| Step::Restore(device))
            .into_iter()
            .collect()
    }

    /// The steps as the game goes to the back: the mode shown given back,
    /// kept to show again.
    pub(crate) fn rest(&mut self) -> Vec<Step> {
        let Some((device, mode)) = self.shown.take() else {
            return Vec::new();
        };
        self.resting = Some((device.clone(), mode));
        vec![Step::Restore(device)]
    }

    /// The steps as the game comes to the front again filling the display
    /// Windows calls `here`: the mode given back at the back shown again
    /// when `here` is its display.
    pub(crate) fn wake(&mut self, here: &str) -> Vec<Step> {
        match self.resting.take() {
            Some((device, mode)) if device.eq_ignore_ascii_case(here) => {
                vec![Step::Show(device, mode)]
            }
            _ => Vec::new(),
        }
    }

    /// Forgets a mode shown or kept for a display `there` says is no
    /// longer on the desktop.
    pub(crate) fn forget_gone(&mut self, there: impl Fn(&str) -> bool) {
        if self
            .shown
            .as_ref()
            .is_some_and(|(device, _)| !there(device))
        {
            self.shown = None;
        }
        if self
            .resting
            .as_ref()
            .is_some_and(|(device, _)| !there(device))
        {
            self.resting = None;
        }
    }
}

/// The modes the game shows.
static MODES: Mutex<Modes> = Mutex::new(Modes::NONE);

/// The modes the game shows, to step.
fn modes() -> std::sync::MutexGuard<'static, Modes> {
    MODES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `mode` as Windows' display settings take it.
const fn listed(mode: Mode) -> display::Mode {
    display::Mode {
        width: mode.width,
        height: mode.height,
        hertz: mode.hertz,
    }
}

/// The display Windows calls `device`, without the `\\.\` before its name.
fn bare(device: &str) -> &str {
    device.trim_start_matches(r"\\.\")
}

/// Takes `steps`, each said in a line, a mode shown only once Windows'
/// test passes; whether a display's mode changed.
fn take(steps: Vec<Step>) -> bool {
    let mut changed = false;
    for step in steps {
        match step {
            Step::Restore(device) => {
                let back = change::restore(&device);
                tracing::info!(target: "window", device = bare(&device), back, "the display shows its desktop's mode again");
                changed = true;
            }
            Step::Show(device, mode) => {
                if !change::takes(&device, listed(mode)) {
                    tracing::info!(target: "window", device = bare(&device), "the display keeps its desktop's mode: Windows' test refuses {mode}");
                    continue;
                }
                match change::show(&device, listed(mode)) {
                    Ok(()) => {
                        modes().showing(&device, mode);
                        tracing::info!(target: "window", device = bare(&device), "the display shows {mode} while the game fills it");
                        changed = true;
                    }
                    Err(code) => {
                        tracing::info!(target: "window", device = bare(&device), code, "the display keeps its desktop's mode: Windows refuses {mode}");
                    }
                }
            }
        }
    }
    changed
}

/// The mode the game's full screen shows on the display Windows calls
/// `here`: none unless it is the monitor the game goes on, with a mode
/// asked of it that it lists and the switch on; a refusal said once.
fn wanted_on(here: &str) -> Option<Mode> {
    static REFUSED_SAID: AtomicBool = AtomicBool::new(false);
    if !MODE_CHANGE.on() {
        return None;
    }
    let chosen = monitor::chosen()?;
    if !here.eq_ignore_ascii_case(&chosen.monitor.device) {
        return None;
    }
    let desktop = change::desktop_mode(here).map_or_else(
        || chosen.monitor.desktop(),
        |mode| Mode {
            width: mode.width,
            height: mode.height,
            hertz: mode.hertz,
        },
    );
    match plan(chosen.asked, desktop, &chosen.monitor.modes, true) {
        Plan::Change(mode) => Some(mode),
        Plan::Keep => None,
        Plan::Refused(why) => {
            if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
                tracing::info!(target: "window", device = bare(here), "the display keeps its desktop's mode: {why}");
            }
            None
        }
    }
}

/// The size the monitor the game goes on shows while full screen fills
/// it: the mode asked of it where full screen changes to it, else its
/// desktop's; none when Windows lists no display.
pub(crate) fn full_screen_size() -> Option<(u32, u32)> {
    let chosen = monitor::chosen()?;
    let device = &chosen.monitor.device;
    let shown = wanted_on(device).map(|mode| (mode.width, mode.height));
    Some(shown.unwrap_or_else(|| desktop_size(device, chosen.monitor.size)))
}

/// The size the desktop keeps for the display Windows calls `device`, else
/// `listed`, the size its record gave.
pub(crate) fn desktop_size(device: &str, listed: (u32, u32)) -> (u32, u32) {
    change::desktop_mode(device).map_or(listed, |mode| (mode.width, mode.height))
}

/// Whether full screen on the display Windows calls `here` shows a mode
/// asked of it.
pub(crate) fn wants(here: &str) -> bool {
    wanted_on(here).is_some()
}

/// Gives the displays their modes as the window fills the display Windows
/// calls `here`; whether one changed.
pub(crate) fn at_fill(here: &str) -> bool {
    let wanted = wanted_on(here);
    let steps = modes().fill(here, wanted);
    take(steps)
}

/// Gives the desktop its mode back as the window leaves full screen or the
/// game ends; whether one changed.
pub(crate) fn at_leave() -> bool {
    let steps = modes().leave();
    take(steps)
}

/// Gives the desktop its mode back as the game goes to the back, to show
/// again in front; whether one changed.
pub(crate) fn at_rest() -> bool {
    let steps = modes().rest();
    take(steps)
}

/// Shows again the mode given back at the back, as the game comes to the
/// front filling the display Windows calls `here`; whether one changed.
pub(crate) fn at_wake(here: &str) -> bool {
    let steps = modes().wake(here);
    take(steps)
}

/// Forgets a mode shown on a display no longer on the desktop.
pub(crate) fn forget_gone() {
    modes().forget_gone(|device| monitor::screen(device).is_some());
}

#[cfg(test)]
mod tests {
    use ravana_core::monitor::Mode;

    use super::{Asked, Modes, Plan, Step, plan};

    /// The mode `width` by `height` at `hertz`.
    const fn mode(width: u32, height: u32, hertz: u32) -> Mode {
        Mode {
            width,
            height,
            hertz,
        }
    }

    /// The modes a made-up panel lists, its desktop showing the first.
    const LISTED: [Mode; 5] = [
        mode(2560, 1600, 240),
        mode(2560, 1600, 60),
        mode(1920, 1200, 240),
        mode(1920, 1200, 60),
        mode(1920, 1080, 120),
    ];

    /// What is asked: `size` and `hertz`.
    const fn asked(size: Option<(u32, u32)>, hertz: Option<u32>) -> Asked {
        Asked { size, hertz }
    }

    /// Nothing asked, a window and the desktop's own mode asked keep the
    /// desktop's mode; a listed mode asked changes to it, a size alone at
    /// the desktop's rate where listed, else the fastest at that size, and
    /// a rate alone at the desktop's size; a mode the monitor does not list
    /// is refused with the reason.
    #[test]
    fn full_screen_changes_only_to_a_listed_mode() {
        let desktop = LISTED[0];
        let change = |asked| plan(asked, desktop, &LISTED, true);
        assert_eq!(change(Asked::default()), Plan::Keep);
        assert_eq!(change(asked(Some((2560, 1600)), Some(240))), Plan::Keep);
        assert_eq!(
            plan(asked(Some((1920, 1200)), Some(60)), desktop, &LISTED, false),
            Plan::Keep
        );
        assert_eq!(
            change(asked(Some((1920, 1200)), Some(60))),
            Plan::Change(mode(1920, 1200, 60))
        );
        assert_eq!(
            change(asked(Some((1920, 1200)), None)),
            Plan::Change(mode(1920, 1200, 240))
        );
        assert_eq!(
            change(asked(Some((1920, 1080)), None)),
            Plan::Change(mode(1920, 1080, 120))
        );
        assert_eq!(
            change(asked(None, Some(60))),
            Plan::Change(mode(2560, 1600, 60))
        );
        assert_eq!(
            change(asked(Some((1234, 567)), None)),
            Plan::Refused("the monitor lists no such mode")
        );
        assert_eq!(
            change(asked(None, Some(144))),
            Plan::Refused("the monitor lists no such mode")
        );
    }

    /// Filling the display shows the mode wanted there once; leaving full
    /// screen gives the desktop its mode back; going to the back gives it
    /// back and coming to the front shows it again; the end gives it back,
    /// and nothing is left to give back after.
    #[test]
    fn modes_shown_are_given_back() {
        let wanted = mode(1920, 1200, 60);
        let mut modes = Modes::default();
        let show = vec![Step::Show(String::from("A"), wanted)];
        let restore = vec![Step::Restore(String::from("A"))];
        assert_eq!(modes.fill("A", Some(wanted)), show);
        modes.showing("A", wanted);
        assert_eq!(modes.fill("a", Some(wanted)), []);
        assert_eq!(modes.leave(), restore);
        assert_eq!(modes.fill("A", Some(wanted)), show);
        modes.showing("A", wanted);
        assert_eq!(modes.rest(), restore);
        assert_eq!(modes.rest(), []);
        assert_eq!(modes.wake("A"), show);
        modes.showing("A", wanted);
        assert_eq!(modes.leave(), restore);
        assert_eq!(modes.leave(), []);
        assert_eq!(modes.wake("A"), []);
    }

    /// A window filling another display than the one showing the mode gives
    /// that one its desktop's mode back and shows nothing on the other; one
    /// coming to the front on another display shows nothing; and a mode
    /// shown on a display that is gone is forgotten.
    #[test]
    fn another_display_gets_no_mode_and_the_first_its_own_back() {
        let wanted = mode(1920, 1200, 60);
        let mut modes = Modes::default();
        assert_eq!(modes.fill("A", Some(wanted)).len(), 1);
        modes.showing("A", wanted);
        assert_eq!(modes.fill("B", None), [Step::Restore(String::from("A"))]);
        assert_eq!(modes.leave(), []);
        modes.showing("A", wanted);
        assert_eq!(modes.rest(), [Step::Restore(String::from("A"))]);
        assert_eq!(modes.wake("B"), []);
        assert_eq!(modes.wake("A"), []);
        modes.showing("A", wanted);
        modes.forget_gone(|device| device != "A");
        assert_eq!(modes.leave(), []);
        assert_eq!(modes, Modes::default());
    }
}
