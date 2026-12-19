//! Presses at set times, for runs nobody sits at: `RAVANA_PRESS=A@12,A@20`
//! holds the pad's A for a fifth of a second from 12 s after the game opens
//! its input, and again from 20 s. Sticks and triggers are pressed the
//! same way (`LS-Up`, `RS-Down`, `LT`, `RT`), and a hold after a `+` keeps
//! any press longer: `RS-Down@87+1.5`. Keys, mouse buttons, the wheel and
//! mouse motion go through the keys as if pressed: `key:Enter@46`,
//! `mouse:Left@52+0.5`, `wheel:Down*3@67`, `move:+300,0@46+0.5`. Pad
//! presses can be added while the game runs as well, timed from then.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::action::{Control, Stick};
use crate::key::Key;
use crate::pad::{self, Pad};

/// How long a press holds unless it says.
pub const HOLD: Duration = Duration::from_millis(200);

/// When the game opened its input: the clock the presses, and whatever
/// else is timed by them, count from.
static OPENED: OnceLock<Instant> = OnceLock::new();

/// Notes that the game opens its input, the first time: the instant the
/// presses count from.
pub(crate) fn open() -> Instant {
    *OPENED.get_or_init(Instant::now)
}

/// The time since the game opened its input, the clock `RAVANA_PRESS`
/// counts from; none before it did.
pub fn since_opened() -> Option<Duration> {
    OPENED.get().map(Instant::elapsed)
}

/// Pad presses asked for while the game runs, on the presses' clock, as
/// the run recording the book drives the game's first screens.
static ADDED: Mutex<Vec<Press>> = Mutex::new(Vec::new());

/// How long an asked press is kept after it ends.
const KEPT_AFTER: Duration = Duration::from_secs(1);

/// Presses the pad's `control` now, for [`HOLD`]; nothing before the game
/// opened its input.
pub fn press_now(control: Control) {
    press_from_now(&[Press {
        what: What::Pad(control),
        at: Duration::ZERO,
        hold: HOLD,
    }]);
}

/// Presses the pad presses of `presses`, their times counted from now
/// instead of from the game's opening of its input; how many. Keys, the
/// wheel and the mouse are left out, and everything before the game opened
/// its input.
pub fn press_from_now(presses: &[Press]) -> usize {
    let Some(now) = since_opened() else {
        return 0;
    };
    let mut added = ADDED.lock().unwrap_or_else(PoisonError::into_inner);
    let before = added.len();
    added.extend(
        presses
            .iter()
            .filter(|press| matches!(press.what, What::Pad(_)))
            .map(|press| Press {
                at: now + press.at,
                ..*press
            }),
    );
    added.len() - before
}

/// What a press does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// Presses a control of the pad itself.
    Pad(Control),
    /// Holds a key or mouse button, through the keys.
    Key(Key),
    /// Turns the wheel this many notches.
    Wheel(Key, u8),
    /// Moves the mouse this far, right and down, over the hold.
    Move(i32, i32),
}

/// What is pressed, when, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// What.
    pub what: What,
    /// When, after the game opens its input.
    pub at: Duration,
    /// For how long.
    pub hold: Duration,
}

impl Press {
    /// Whether it is held at `elapsed`.
    fn held(&self, elapsed: Duration) -> bool {
        elapsed >= self.at && elapsed < self.at + self.hold
    }
}

/// The pad control `name` names: a button as [`pad::button_named`] names
/// it, `LS-` or `RS-` and a direction, or `LT` or `RT`; any case.
fn control_named(name: &str) -> Option<Control> {
    let lower = name.to_ascii_lowercase();
    let control = match lower.as_str() {
        "lt" => Control::LeftTrigger,
        "rt" => Control::RightTrigger,
        "ls-up" => Control::LeftStickUp,
        "ls-down" => Control::LeftStickDown,
        "ls-left" => Control::LeftStickLeft,
        "ls-right" => Control::LeftStickRight,
        "rs-up" => Control::RightStickUp,
        "rs-down" => Control::RightStickDown,
        "rs-left" => Control::RightStickLeft,
        "rs-right" => Control::RightStickRight,
        _ => {
            let bit = pad::button_named(&lower)?;
            return crate::action::ALL_CONTROLS
                .into_iter()
                .find(|control| control.button() == Some(bit));
        }
    };
    Some(control)
}

/// A time in seconds, as `text` writes it.
fn seconds(text: &str) -> Option<Duration> {
    text.trim()
        .parse::<f64>()
        .ok()
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
}

/// What `name` names: a pad control, or `key:`, `mouse:`, `wheel:` or
/// `move:` and its argument.
fn what_named(name: &str) -> Result<What, String> {
    let name = name.trim();
    let Some((kind, argument)) = name.split_once(':') else {
        return control_named(name)
            .map(What::Pad)
            .ok_or_else(|| format!("`{name}` names no control"));
    };
    match kind.to_ascii_lowercase().as_str() {
        "key" => Key::named(argument)
            .filter(|key| !key.is_wheel() && !key.is_mouse_button())
            .map(What::Key)
            .ok_or_else(|| format!("`{argument}` names no key")),
        "mouse" => {
            let number = match argument.to_ascii_lowercase().as_str() {
                "left" => 1,
                "right" => 2,
                "middle" => 3,
                "x1" => 4,
                "x2" => 5,
                _ => return Err(format!("`{argument}` names no mouse button")),
            };
            Ok(What::Key(Key::mouse(number)))
        }
        "wheel" => {
            let (direction, count) = match argument.split_once('*') {
                Some((direction, count)) => (
                    direction,
                    count
                        .trim()
                        .parse::<u8>()
                        .ok()
                        .filter(|count| *count > 0)
                        .ok_or_else(|| format!("`{count}` is not a count of notches"))?,
                ),
                None => (argument, 1),
            };
            let key = match direction.trim().to_ascii_lowercase().as_str() {
                "up" => Key::WHEEL_UP,
                "down" => Key::WHEEL_DOWN,
                "left" => Key::WHEEL_LEFT,
                "right" => Key::WHEEL_RIGHT,
                _ => return Err(format!("`{direction}` is not up, down, left or right")),
            };
            Ok(What::Wheel(key, count))
        }
        "move" => {
            let (x, y) = argument
                .split_once(',')
                .ok_or_else(|| format!("`{argument}` is not x,y"))?;
            let count = |text: &str| {
                text.trim()
                    .trim_start_matches('+')
                    .parse::<i32>()
                    .map_err(|_| format!("`{text}` is not a count of motion"))
            };
            Ok(What::Move(count(x)?, count(y)?))
        }
        _ => Err(format!("`{kind}:` is not key:, mouse:, wheel: or move:")),
    }
}

/// The items of `text`: separated by commas, a `move:` keeping the comma
/// between its two counts.
fn items(text: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for piece in text.split(',') {
        match items.last_mut() {
            Some(open) if open.trim_start().starts_with("move:") && !open.contains('@') => {
                open.push(',');
                open.push_str(piece);
            }
            _ => items.push(piece.to_owned()),
        }
    }
    items
        .into_iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// The presses `text` lists, separated by commas: `what@seconds`, or
/// `what@seconds+hold`.
///
/// # Errors
///
/// Returns what does not read, naming the item.
pub fn parse(text: &str) -> Result<Vec<Press>, String> {
    items(text)
        .iter()
        .map(|item| {
            let (name, when) = item
                .rsplit_once('@')
                .ok_or_else(|| format!("`{item}` is not what@seconds"))?;
            let what = what_named(name)?;
            let (at, hold) = match when.split_once('+') {
                Some((at, hold)) => (at, Some(hold)),
                None => (when, None),
            };
            let at = seconds(at).ok_or_else(|| format!("`{at}` is not a time in seconds"))?;
            let hold = match (hold, what) {
                (Some(hold), _) => {
                    seconds(hold).ok_or_else(|| format!("`{hold}` is not a hold in seconds"))?
                }
                (None, What::Move(..)) => Duration::ZERO,
                (None, _) => HOLD,
            };
            Ok(Press { what, at, hold })
        })
        .collect()
}

/// The presses `RAVANA_PRESS` asks for, and what of them is done.
#[derive(Debug, Clone, Default)]
pub struct Schedule {
    /// The presses.
    presses: Vec<Press>,
    /// For each press, how much of it is done: notches turned or motion
    /// moved, as a fraction of a million.
    done: Vec<u32>,
}

impl Schedule {
    /// A schedule of `presses`.
    #[must_use]
    pub fn new(presses: Vec<Press>) -> Self {
        let done = vec![0; presses.len()];
        Self { presses, done }
    }

    /// The presses `RAVANA_PRESS` asks for; none when it is unset or does
    /// not read, which is logged.
    #[must_use]
    pub fn asked() -> Self {
        let Ok(text) = std::env::var("RAVANA_PRESS") else {
            return Self::default();
        };
        match parse(&text) {
            Ok(presses) => {
                tracing::info!(target: "input", presses = presses.len(), "pressing at set times");
                Self::new(presses)
            }
            Err(why) => {
                tracing::warn!(target: "input", "RAVANA_PRESS does not read: {why}");
                Self::default()
            }
        }
    }

    /// The pad the pad presses hold at `elapsed`: buttons held, triggers
    /// pulled and sticks pushed, a stick pushed two ways reaching its rim.
    #[must_use]
    pub fn pad(&self, elapsed: Duration) -> Pad {
        let mut pad = Pad::default();
        let mut sticks = [(0_i8, 0_i8); 2];
        let mut added = ADDED.lock().unwrap_or_else(PoisonError::into_inner);
        added.retain(|press| press.at + press.hold + KEPT_AFTER > elapsed);
        for press in self
            .presses
            .iter()
            .chain(added.iter())
            .filter(|press| press.held(elapsed))
        {
            let What::Pad(control) = press.what else {
                continue;
            };
            if let Some(bit) = control.button() {
                pad.buttons |= bit;
            } else if let Some((side, (x, y))) = control.stick() {
                let at = usize::from(side == Stick::Right);
                sticks[at] = (
                    sticks[at].0.saturating_add(x),
                    sticks[at].1.saturating_add(y),
                );
            } else if control == Control::LeftTrigger {
                pad.left_trigger = 1.0;
            } else {
                pad.right_trigger = 1.0;
            }
        }
        let rim = |(x, y): (i8, i8)| {
            let (x, y) = (f32::from(x.signum()), f32::from(y.signum()));
            if x != 0.0 && y != 0.0 {
                (
                    x * std::f32::consts::FRAC_1_SQRT_2,
                    y * std::f32::consts::FRAC_1_SQRT_2,
                )
            } else {
                (x, y)
            }
        };
        (pad.left_x, pad.left_y) = rim(sticks[0]);
        (pad.right_x, pad.right_y) = rim(sticks[1]);
        pad
    }

    /// Whether `key` is held by a press at `elapsed`.
    #[must_use]
    pub fn holds(&self, key: Key, elapsed: Duration) -> bool {
        self.presses
            .iter()
            .any(|press| press.what == What::Key(key) && press.held(elapsed))
    }

    /// The keys the presses can hold.
    pub fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.presses.iter().filter_map(|press| match press.what {
            What::Key(key) => Some(key),
            _ => None,
        })
    }

    /// The wheel's notches due by `elapsed` and not yet turned.
    pub fn notches(&mut self, elapsed: Duration) -> Vec<Key> {
        let mut due = Vec::new();
        for (press, done) in self.presses.iter().zip(&mut self.done) {
            if let What::Wheel(key, count) = press.what
                && elapsed >= press.at
                && *done < u32::from(count)
            {
                due.extend(std::iter::repeat_n(
                    key,
                    usize::from(count) - usize::try_from(*done).unwrap_or(0),
                ));
                *done = u32::from(count);
            }
        }
        due
    }

    /// The mouse's motion due by `elapsed` and not yet moved, right and
    /// down, spread evenly over each move's hold.
    pub fn motion(&mut self, elapsed: Duration) -> (i32, i32) {
        let mut moved = (0_i64, 0_i64);
        for (press, done) in self.presses.iter().zip(&mut self.done) {
            let What::Move(x, y) = press.what else {
                continue;
            };
            if elapsed < press.at {
                continue;
            }
            let fraction = if press.hold.is_zero() {
                1_000_000
            } else {
                let into = elapsed.saturating_sub(press.at).as_micros();
                u32::try_from((into * 1_000_000 / press.hold.as_micros().max(1)).min(1_000_000))
                    .unwrap_or(1_000_000)
            };
            let share = |total: i32, part: u32| i64::from(total) * i64::from(part) / 1_000_000;
            moved.0 += share(x, fraction) - share(x, *done);
            moved.1 += share(y, fraction) - share(y, *done);
            *done = fraction;
        }
        (
            i32::try_from(moved.0).unwrap_or(0),
            i32::try_from(moved.1).unwrap_or(0),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{HOLD, Press, Schedule, What, open, parse, press_from_now, since_opened};
    use crate::action::Control;
    use crate::key::Key;
    use crate::pad::{self, Pad};

    /// Pad controls, keys, mouse buttons, the wheel and motion read, in
    /// any case and with spaces, with a hold when one is given.
    #[test]
    fn reads_presses() {
        let presses =
            parse("A@12, menu@20.5, RS-Down@87+1.5 , lt@3+0.25, key:Enter@46, mouse:Left@52+0.5, wheel:Down*3@67, move:+300,0@46+0.5, move:-5,7@1,")
                .unwrap();
        assert_eq!(
            presses[..4],
            [
                Press {
                    what: What::Pad(Control::A),
                    at: Duration::from_secs(12),
                    hold: HOLD,
                },
                Press {
                    what: What::Pad(Control::Menu),
                    at: Duration::from_millis(20_500),
                    hold: HOLD,
                },
                Press {
                    what: What::Pad(Control::RightStickDown),
                    at: Duration::from_secs(87),
                    hold: Duration::from_millis(1500),
                },
                Press {
                    what: What::Pad(Control::LeftTrigger),
                    at: Duration::from_secs(3),
                    hold: Duration::from_millis(250),
                },
            ]
        );
        assert_eq!(presses[4].what, What::Key(Key::named("Enter").unwrap()));
        assert_eq!(presses[5].what, What::Key(Key::mouse(1)));
        assert_eq!(presses[5].hold, Duration::from_millis(500));
        assert_eq!(presses[6].what, What::Wheel(Key::WHEEL_DOWN, 3));
        assert_eq!(presses[7].what, What::Move(300, 0));
        assert_eq!(presses[8].what, What::Move(-5, 7));
        assert_eq!(presses[8].hold, Duration::ZERO);
        assert_eq!(
            parse("ls@1").unwrap()[0].what,
            What::Pad(Control::LeftStickPress)
        );
        for wrong in [
            "A12",
            "Z@3",
            "A@-1",
            "A@soon",
            "RS-Back@1",
            "A@1+long",
            "key:Wobble@1",
            "key:WheelUp@1",
            "mouse:Fourth@1",
            "wheel:Sideways@1",
            "wheel:Up*0@1",
            "move:3@1",
            "jump:A@1",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
        assert_eq!(parse(""), Ok(Vec::new()));
    }

    /// Pad presses hold from their time for their hold, and make one pad.
    #[test]
    fn holds_and_merges() {
        let schedule = Schedule::new(
            parse("A@1,B@1.1,RS-Down@1+2,RT@1.5,LS-Up@2,LS-Right@2,key:W@1").unwrap(),
        );
        assert_eq!(schedule.pad(Duration::from_millis(999)), Pad::default());
        let early = schedule.pad(Duration::from_millis(1150));
        assert_eq!(early.buttons, pad::A | pad::B);
        assert_eq!((early.right_x, early.right_y), (0.0, -1.0));
        let later = schedule.pad(Duration::from_millis(1600));
        assert_eq!(
            (later.buttons, later.right_y, later.right_trigger),
            (0, -1.0, 1.0)
        );
        let both = schedule.pad(Duration::from_millis(2100));
        assert!((both.left_x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert_eq!(schedule.pad(Duration::from_secs(4)), Pad::default());
        let w = Key::named("W").unwrap();
        assert!(schedule.holds(w, Duration::from_millis(1100)));
        assert!(!schedule.holds(w, Duration::from_millis(1300)));
        assert_eq!(schedule.keys().collect::<Vec<_>>(), vec![w]);
    }

    /// Notches turn once when due; motion is spread over its hold and adds
    /// up to the whole.
    #[test]
    fn notches_and_motion() {
        let mut schedule =
            Schedule::new(parse("wheel:Up*2@1, move:+100,-40@2+0.5, move:7,0@3").unwrap());
        assert_eq!(schedule.notches(Duration::from_millis(900)), Vec::new());
        assert_eq!(
            schedule.notches(Duration::from_secs(1)),
            vec![Key::WHEEL_UP, Key::WHEEL_UP]
        );
        assert_eq!(schedule.notches(Duration::from_secs(2)), Vec::new());
        assert_eq!(schedule.motion(Duration::from_millis(1999)), (0, 0));
        let half = schedule.motion(Duration::from_millis(2250));
        assert_eq!(half, (50, -20));
        let rest = schedule.motion(Duration::from_secs(5));
        assert_eq!((half.0 + rest.0, half.1 + rest.1), (107, -40));
        assert_eq!(schedule.motion(Duration::from_secs(6)), (0, 0));
    }

    /// Presses from now hold from their time counted from now, the pad's
    /// only; an hour on, so no other test's pad sees them.
    #[test]
    fn presses_from_now() {
        open();
        let presses = parse("A@3600+1, key:W@3600+1, RS-Left@3600.5+0.2").unwrap();
        assert_eq!(press_from_now(&presses), 2);
        let now = since_opened().unwrap();
        let schedule = Schedule::default();
        let held = schedule.pad(now + Duration::from_millis(3_600_600));
        assert_eq!(held.buttons, pad::A);
        assert_eq!((held.right_x, held.right_y), (-1.0, 0.0));
        let after = schedule.pad(now + Duration::from_secs(3602));
        assert_eq!(after, Pad::default());
    }

    /// The clock opens once: every later opening gives the first instant,
    /// and the time since it counts on.
    #[test]
    fn the_clock_opens_once() {
        let first = open();
        assert_eq!(open(), first);
        let since = since_opened().unwrap();
        assert!(since <= first.elapsed());
    }
}
