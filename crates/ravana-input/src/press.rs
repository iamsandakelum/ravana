//! Presses of the pad's buttons at set times, for runs nobody sits at:
//! `RAVANA_PRESS=A@12,A@20` holds A for a fifth of a second from 12 s after
//! the game opens its input, and again from 20 s.

use std::time::Duration;

use crate::pad;

/// How long a press holds its button.
pub const HOLD: Duration = Duration::from_millis(200);

/// A button and when a press of it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// The button.
    pub button: u32,
    /// When it is pressed, after the game opens its input.
    pub at: Duration,
}

/// The presses `text` lists: `button@seconds`, separated by commas.
///
/// # Errors
///
/// Returns what does not read, naming the item.
pub fn parse(text: &str) -> Result<Vec<Press>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            let (name, seconds) = item
                .split_once('@')
                .ok_or_else(|| format!("`{item}` is not button@seconds"))?;
            let button = pad::button_named(name.trim())
                .ok_or_else(|| format!("`{name}` names no button"))?;
            let at = seconds
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .ok_or_else(|| format!("`{seconds}` is not a time in seconds"))?;
            Ok(Press { button, at })
        })
        .collect()
}

/// The buttons `presses` hold at `elapsed`.
#[must_use]
pub fn held(presses: &[Press], elapsed: Duration) -> u32 {
    presses
        .iter()
        .filter(|press| elapsed >= press.at && elapsed < press.at + HOLD)
        .fold(0, |held, press| held | press.button)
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
            tracing::info!(target: "input", presses = presses.len(), "pressing buttons at set times");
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

    use super::{HOLD, Press, held, parse};
    use crate::pad;

    /// Presses read as button and seconds, in any case, with spaces.
    #[test]
    fn reads_presses() {
        assert_eq!(
            parse("A@12, menu@20.5,").unwrap(),
            vec![
                Press {
                    button: pad::A,
                    at: Duration::from_secs(12),
                },
                Press {
                    button: pad::MENU,
                    at: Duration::from_millis(20_500),
                },
            ]
        );
        assert!(parse("A12").is_err());
        assert!(parse("Z@3").is_err());
        assert!(parse("A@-1").is_err());
        assert!(parse("A@soon").is_err());
        assert_eq!(parse(""), Ok(Vec::new()));
    }

    /// A press holds its button from its time for [`HOLD`].
    #[test]
    fn holds_for_a_moment() {
        let presses = parse("A@1,B@1.1").unwrap();
        assert_eq!(held(&presses, Duration::from_millis(999)), 0);
        assert_eq!(held(&presses, Duration::from_millis(1000)), pad::A);
        assert_eq!(held(&presses, Duration::from_millis(1150)), pad::A | pad::B);
        assert_eq!(held(&presses, Duration::from_secs(1) + HOLD), pad::B);
        assert_eq!(held(&presses, Duration::from_secs(2)), 0);
    }
}
