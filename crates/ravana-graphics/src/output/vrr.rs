//! Variable refresh in the presenter, spec 15 3.8: the setting read once,
//! the choice of 3.8.4 made with the rate frames are shown at, again
//! whenever that rate or the display changes, and each choice said under
//! target `d3d12` with what it comes to and, where frames judder, why.

use std::sync::OnceLock;

use ravana_core::display::Vrr;
use ravana_core::refresh::{self, Choice, Screen};
use ravana_core::switches::Text;

use super::display::Display;

/// The variable refresh asked for.
static VRR: Text = Text::new("RAVANA_VRR");

/// The variable refresh setting, read once: auto when unset, and when what
/// is set does not read, which is said.
pub fn setting() -> Vrr {
    static SETTING: OnceLock<Vrr> = OnceLock::new();
    *SETTING.get_or_init(|| read(VRR.get()))
}

/// The setting `text` asks for: auto when there is none, and when it does
/// not read, which is said.
fn read(text: Option<&str>) -> Vrr {
    let Some(text) = text else {
        return Vrr::default();
    };
    text.parse().unwrap_or_else(|why| {
        tracing::warn!(target: "d3d12", "RAVANA_VRR does not read, so auto is asked for: {why}");
        Vrr::default()
    })
}

/// The rate frames are shown at, spec 15 3.8.4: the title's frame rate
/// times the frames frame generation shows for each it draws; none when
/// frames are unlimited.
pub fn shown_rate() -> Option<f64> {
    let interval = crate::pacing::frame_interval();
    if interval.is_zero() {
        return None;
    }
    let shown = crate::effective::effective().frame_generation.runs.count();
    Some(f64::from(shown) / interval.as_secs_f64())
}

/// What a choice was made for, and the choice.
#[derive(Debug, Clone, PartialEq)]
struct Made {
    /// The display's device name.
    device: String,
    /// Its refresh rate.
    refresh: u32,
    /// The rate frames are shown at, in bits; none when unlimited.
    rate: Option<u64>,
    /// Whether frames could go out between refreshes, straight to it.
    tearing: bool,
    /// Whether frames went straight to it.
    direct: bool,
    /// The choice.
    choice: Choice,
}

/// The presenter's variable refresh: the setting and the last choice said.
#[derive(Debug)]
pub struct Refresh {
    /// The setting.
    setting: Vrr,
    /// The last choice and what it was made for.
    made: Option<Made>,
}

impl Default for Refresh {
    /// The setting read, nothing chosen yet.
    fn default() -> Self {
        Self {
            setting: setting(),
            made: None,
        }
    }
}

impl Refresh {
    /// How frames go to `display` at `rate` a second, none when unlimited,
    /// where they may go out between refreshes when `tearing` and go
    /// straight to the display when `direct`: the setting's choice, said
    /// when what it was made for or the choice changed.
    pub fn choose(
        &mut self,
        display: &Display,
        rate: Option<f64>,
        tearing: bool,
        direct: bool,
    ) -> Choice {
        let screen = Screen {
            refresh: display.refresh,
            range: display.range,
            possible: tearing && direct,
        };
        let choice = refresh::choose(self.setting, rate, screen);
        let made = Made {
            device: display.device.clone(),
            refresh: display.refresh,
            rate: rate.map(f64::to_bits),
            tearing,
            direct,
            choice,
        };
        if self.made.as_ref() != Some(&made) {
            tell(&said(
                self.setting,
                choice,
                display,
                rate,
                (tearing, direct),
            ));
            self.made = Some(made);
        }
        choice
    }
}

/// Says that the card refused a frame shown at once, so frames wait for
/// the refresh from now on.
pub fn refused() {
    tracing::warn!(target: "d3d12", "vrr: off, the card refused a frame shown at once");
}

/// A line about a choice.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Said {
    /// Whether it warns: frames judder.
    warns: bool,
    /// The message.
    message: String,
    /// The refreshes each frame stays for, or the times each is shown.
    times: u32,
    /// The rate frames are shown at, rounded; 0 when unlimited.
    rate: u32,
    /// Whether the display's variable refresh came over HDMI in the form
    /// only AMD's cards take.
    hdmi: bool,
}

/// `rate` in words: frames a second, or unlimited.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a frame rate rounds to a whole number well within u32"
)]
fn rounded(rate: Option<f64>) -> u32 {
    rate.map_or(0, |rate| rate.round().max(0.0) as u32)
}

/// Why frames judder with `setting` on `display` at `rate`, frames going
/// out between refreshes and straight to it as `(tearing, direct)` say.
fn why_uneven(
    setting: Vrr,
    display: &Display,
    rate: Option<f64>,
    (tearing, direct): (bool, bool),
) -> String {
    if setting == Vrr::Off {
        return String::from("variable refresh is off in Ravana's settings");
    }
    if let Some(words) = display.verdict.words() {
        return words.to_owned();
    }
    let Some((lowest, highest)) = display.range else {
        return format!("{} has no variable refresh", display.name);
    };
    if !tearing {
        return String::from("frames cannot go out between refreshes on this card");
    }
    if !direct {
        return String::from("the desktop composes the frames, so the display keeps its refresh");
    }
    format!(
        "{} frames a second cannot be shown within {lowest} to {highest} Hz",
        rounded(rate)
    )
}

/// How many times a frame is shown, in words.
fn times_words(times: u32) -> String {
    match times {
        1 => String::from("once"),
        2 => String::from("twice"),
        times => format!("{times} times"),
    }
}

/// The line `choice` gives with `setting` on `display` at `rate`, frames
/// going out between refreshes and straight to it as `ways` say.
fn said(
    setting: Vrr,
    choice: Choice,
    display: &Display,
    rate: Option<f64>,
    ways: (bool, bool),
) -> Said {
    let shown = rounded(rate);
    let line = |warns, message, times| Said {
        warns,
        message,
        times,
        rate: shown,
        hdmi: display.verdict.words().is_some(),
    };
    match choice {
        Choice::Whole(refreshes) => line(
            false,
            format!(
                "vrr: not needed; {refreshes} refreshes a frame at {} Hz and {shown} frames a second",
                display.refresh
            ),
            refreshes,
        ),
        Choice::Variable(times) => {
            let (lowest, highest) = display.range.unwrap_or_default();
            let frames = if shown == 0 {
                String::from("unlimited frames")
            } else {
                format!("{shown} frames a second")
            };
            line(
                false,
                format!(
                    "vrr: on (range {lowest} to {highest} Hz); {frames}, each shown {}",
                    times_words(times)
                ),
                times,
            )
        }
        Choice::Uneven => line(
            true,
            format!("vrr: off; {}", why_uneven(setting, display, rate, ways)),
            0,
        ),
    }
}

/// Gives `said` under target `d3d12`, with its figures as fields for the
/// run's panel.
fn tell(said: &Said) {
    let (times, rate, hdmi) = (said.times, said.rate, said.hdmi);
    if said.warns {
        tracing::warn!(target: "d3d12", times, rate, hdmi, "{}", said.message);
    } else {
        tracing::info!(target: "d3d12", times, rate, hdmi, "{}", said.message);
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::display::Vrr;
    use ravana_core::refresh::Choice;

    use super::{Display, read, said};

    /// The laptop's panel, refreshing 240 times a second with a variable
    /// refresh from 48 to 240.
    fn panel() -> Display {
        Display {
            name: String::from("built-in panel"),
            device: String::from(r"\\.\DISPLAY1"),
            refresh: 240,
            range: Some((48, 240)),
            ..Display::default()
        }
    }

    /// The setting reads its keys and leaves an unknown one for auto.
    #[test]
    fn the_setting_reads() {
        assert_eq!(read(Some(" OFF ")), Vrr::Off);
        assert_eq!(read(Some("on")), Vrr::On);
        assert_eq!(read(None), Vrr::Auto);
        assert_eq!(read(Some("gsync")), Vrr::Auto);
    }

    /// Each choice's line begins with its key, waiting for whole refreshes
    /// and the variable refresh telling, an uneven wait warning with why
    /// and the display's name.
    #[test]
    fn choices_are_said() {
        let display = panel();
        let whole = said(
            Vrr::Auto,
            Choice::Whole(8),
            &display,
            Some(30.0),
            (true, true),
        );
        assert!(!whole.warns);
        assert_eq!(
            whole.message,
            "vrr: not needed; 8 refreshes a frame at 240 Hz and 30 frames a second"
        );
        assert_eq!((whole.times, whole.rate), (8, 30));
        let variable = said(
            Vrr::On,
            Choice::Variable(2),
            &display,
            Some(30.0),
            (true, true),
        );
        assert!(!variable.warns);
        assert_eq!(
            variable.message,
            "vrr: on (range 48 to 240 Hz); 30 frames a second, each shown twice"
        );
        let composed = said(
            Vrr::Auto,
            Choice::Uneven,
            &display,
            Some(45.0),
            (true, false),
        );
        assert!(composed.warns);
        assert_eq!(
            composed.message,
            "vrr: off; the desktop composes the frames, so the display keeps its refresh"
        );
        let off = said(Vrr::Off, Choice::Uneven, &display, Some(45.0), (true, true));
        assert!(off.message.starts_with("vrr: off; variable refresh is off"));
        let fixed = Display {
            range: None,
            ..panel()
        };
        let none = said(Vrr::Auto, Choice::Uneven, &fixed, Some(45.0), (true, true));
        assert_eq!(
            none.message,
            "vrr: off; built-in panel has no variable refresh"
        );
        assert!(!none.hdmi);
    }
}
