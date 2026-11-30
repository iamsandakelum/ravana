//! Presses at set times, for runs nobody sits at: `RAVANA_PRESS=A@12,A@20`
//! holds A for a fifth of a second from 12 s after the game opens its input,
//! and again from 20 s. Sticks and triggers are pressed the same way: `LS-Up`
//! and `RS-Down` push a stick fully, `LT` and `RT` pull a trigger fully, and
//! a hold after a `+` keeps any of them longer: `RS-Down@87+1.5`.

use std::time::Duration;

use crate::keys::{self, Binding, Control};
use crate::pad::{self, Pad};

/// How long a press holds unless it says.
pub const HOLD: Duration = Duration::from_millis(200);

/// What is pressed, when, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// The button, stick or trigger.
    pub control: Control,
    /// When it is pressed, after the game opens its input.
    pub at: Duration,
    /// How long it is held.
    pub hold: Duration,
}

impl Press {
    /// Whether it is held at `elapsed`.
    fn held(&self, elapsed: Duration) -> bool {
        elapsed >= self.at && elapsed < self.at + self.hold
    }
}

/// The control named `name`: a button as [`pad::button_named`] names it,
/// `LS-` or `RS-` and `Up`, `Down`, `Left` or `Right` for a stick pushed
/// fully, or `LT` or `RT` for a trigger; any case.
fn control_named(name: &str) -> Option<Control> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "lt" => return Some(Control::LeftTrigger),
        "rt" => return Some(Control::RightTrigger),
        _ => {}
    }
    if let Some((stick, direction)) = lower.split_once('-') {
        let (x, y) = match direction {
            "up" => (0, 1),
            "down" => (0, -1),
            "left" => (-1, 0),
            "right" => (1, 0),
            _ => return None,
        };
        return match stick {
            "ls" => Some(Control::LeftStick(x, y)),
            "rs" => Some(Control::RightStick(x, y)),
            _ => None,
        };
    }
    pad::button_named(&lower).map(Control::Button)
}

/// A time in seconds, as `text` writes it.
fn seconds(text: &str) -> Option<Duration> {
    text.trim()
        .parse::<f64>()
        .ok()
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
}

/// The presses `text` lists, separated by commas: `control@seconds`, or
/// `control@seconds+hold`.
///
/// # Errors
///
/// Returns what does not read, naming the item.
pub fn parse(text: &str) -> Result<Vec<Press>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            let (name, when) = item
                .split_once('@')
                .ok_or_else(|| format!("`{item}` is not control@seconds"))?;
            let control =
                control_named(name.trim()).ok_or_else(|| format!("`{name}` names no control"))?;
            let (at, hold) = match when.split_once('+') {
                Some((at, hold)) => (at, Some(hold)),
                None => (when, None),
            };
            let at = seconds(at).ok_or_else(|| format!("`{at}` is not a time in seconds"))?;
            let hold = match hold {
                Some(hold) => {
                    seconds(hold).ok_or_else(|| format!("`{hold}` is not a hold in seconds"))?
                }
                None => HOLD,
            };
            Ok(Press { control, at, hold })
        })
        .collect()
}

/// The pad `presses` hold at `elapsed`: buttons held, triggers pulled and
/// sticks pushed, a stick pushed two ways at once reaching its rim.
#[must_use]
pub fn pad(presses: &[Press], elapsed: Duration) -> Pad {
    let bindings: Vec<Binding> = presses
        .iter()
        .zip(0_u16..)
        .map(|(press, key)| Binding {
            key,
            control: press.control,
        })
        .collect();
    let held = |key: u16| {
        presses
            .get(usize::from(key))
            .is_some_and(|press| press.held(elapsed))
    };
    keys::virtual_pad(&bindings, held, (0, 0), 0.0)
}

/// The presses `RAVANA_PRESS` asks for; none when it is unset or does not
/// read, which is logged.
#[must_use]
pub fn asked() -> Vec<Press> {
    let Ok(text) = std::env::var("RAVANA_PRESS") else {
        return Vec::new();
    };
    match parse(&text) {
        Ok(presses) => {
            tracing::info!(target: "input", presses = presses.len(), "pressing at set times");
            presses
        }
        Err(why) => {
            tracing::warn!(target: "input", "RAVANA_PRESS does not read: {why}");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{HOLD, Press, parse};
    use crate::keys::Control;
    use crate::pad::{self, Pad};

    /// Buttons, sticks and triggers read, in any case and with spaces, with
    /// a hold when one is given.
    #[test]
    fn reads_presses() {
        assert_eq!(
            parse("A@12, menu@20.5, RS-Down@87+1.5 , lt@3+0.25,").unwrap(),
            vec![
                Press {
                    control: Control::Button(pad::A),
                    at: Duration::from_secs(12),
                    hold: HOLD,
                },
                Press {
                    control: Control::Button(pad::MENU),
                    at: Duration::from_millis(20_500),
                    hold: HOLD,
                },
                Press {
                    control: Control::RightStick(0, -1),
                    at: Duration::from_secs(87),
                    hold: Duration::from_millis(1500),
                },
                Press {
                    control: Control::LeftTrigger,
                    at: Duration::from_secs(3),
                    hold: Duration::from_millis(250),
                },
            ]
        );
        assert_eq!(
            parse("ls@1").unwrap()[0].control,
            Control::Button(pad::LEFT_STICK)
        );
        assert_eq!(
            parse("LS-Left@1").unwrap()[0].control,
            Control::LeftStick(-1, 0)
        );
        assert!(parse("A12").is_err());
        assert!(parse("Z@3").is_err());
        assert!(parse("A@-1").is_err());
        assert!(parse("A@soon").is_err());
        assert!(parse("RS-Back@1").is_err());
        assert!(parse("A@1+long").is_err());
        assert_eq!(parse(""), Ok(Vec::new()));
    }

    /// A press holds from its time for its hold; buttons, triggers and
    /// sticks held at once make one pad, a stick pushed two ways at once
    /// reaching its rim.
    #[test]
    fn holds_and_merges() {
        let presses = parse("A@1,B@1.1,RS-Down@1+2,RT@1.5,LS-Up@2,LS-Right@2").unwrap();
        assert_eq!(
            super::pad(&presses, Duration::from_millis(999)),
            Pad::default()
        );
        let early = super::pad(&presses, Duration::from_millis(1150));
        assert_eq!(early.buttons, pad::A | pad::B);
        assert_eq!((early.right_x, early.right_y), (0.0, -1.0));
        let later = super::pad(&presses, Duration::from_millis(1600));
        assert_eq!(later.buttons, 0);
        assert_eq!((later.right_y, later.right_trigger), (-1.0, 1.0));
        let both = super::pad(&presses, Duration::from_millis(2100));
        assert!((both.left_x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((both.left_y - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert_eq!(both.right_y, -1.0);
        assert_eq!(super::pad(&presses, Duration::from_secs(4)), Pad::default());
    }
}
