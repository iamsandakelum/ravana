//! Variable refresh in the presenter, spec 15 3.8: the setting read once,
//! the choice of 3.8.4 made with the rate frames are shown at, again
//! whenever that rate or the display changes, and each choice said under
//! target `d3d12` with what it comes to and, where frames judder, why.
//! Where frames go out at once, the driver is asked at the 30th present
//! whether variable refresh is on for the display, NVIDIA's through its
//! driver interface; where none answers, the measure of 3.8.3 reads the
//! swap chain's statistics from then on for 90 intervals. Where the driver
//! says it is off, or the display keeps its fixed refresh, its variable
//! refresh is off in the card's own settings, frames wait for the refresh
//! from then on, and what to turn on is said once.

use std::sync::OnceLock;

use ravana_core::display::Vrr;
use ravana_core::refresh::{self, Choice, Measured, Screen};
use ravana_core::switches::{Flag, Rule, Text};
use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};
use windows::Win32::System::Performance::QueryPerformanceFrequency;

use super::display::Display;

/// The variable refresh asked for.
static VRR: Text = Text::new("RAVANA_VRR");

/// Whether the driver is asked before the measure: `RAVANA_VRR_DRIVER`, on
/// unless 0, which leaves the measure alone to judge.
static VRR_DRIVER: Flag = Flag::new("RAVANA_VRR_DRIVER", Rule::OnUnlessZero);

/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// Presents at once before the measure reads statistics.
const MEASURE_FROM: u32 = 30;

/// Statistics the measure reads: 90 intervals.
const STATISTICS: usize = 91;

/// Presents at once after which the measure judges with what it has.
const MEASURE_UNTIL: u32 = 300;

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
    /// Its own name.
    name: String,
    /// The PCI vendor of the adapter it hangs off.
    vendor: u32,
    /// Its refresh rate.
    refresh: u32,
    /// Its variable refresh range.
    range: Option<(u32, u32)>,
    /// The rate frames are shown at, in bits; none when unlimited.
    rate: Option<u64>,
    /// Whether frames could go out between refreshes, straight to it.
    tearing: bool,
    /// Whether frames went straight to it.
    direct: bool,
    /// The choice.
    choice: Choice,
}

/// The measure on one display.
#[derive(Debug, Default)]
struct Measure {
    /// Presents at once so far.
    presents: u32,
    /// The statistics read: the refreshes counted and the time of the
    /// last, in performance-counter ticks.
    statistics: Vec<(u32, i64)>,
    /// Whether it has judged.
    judged: bool,
}

/// Whether the variable refresh is measured anew for `display` after a
/// choice `made` for one: on another display, or on the same one at
/// another refresh rate, as a mode shown for the game changes it.
fn measured_anew(made: Option<&Made>, display: &Display) -> bool {
    made.is_some_and(|made| made.device != display.device || made.refresh != display.refresh)
}

/// The presenter's variable refresh: the setting, the last choice said,
/// the measure, and whether the card's own settings keep the display's
/// variable refresh off.
#[derive(Debug)]
pub struct Refresh {
    /// The setting.
    setting: Vrr,
    /// The last choice and what it was made for.
    made: Option<Made>,
    /// The measure on the display chosen for.
    measure: Measure,
    /// Whether the measure found the variable refresh off.
    off: bool,
}

impl Default for Refresh {
    /// The setting read, nothing chosen yet.
    fn default() -> Self {
        Self {
            setting: setting(),
            made: None,
            measure: Measure::default(),
            off: false,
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
        if measured_anew(self.made.as_ref(), display) {
            self.measure = Measure::default();
            self.off = false;
        }
        let screen = Screen {
            refresh: display.refresh,
            range: display.range,
            possible: tearing && direct && !self.off,
        };
        let choice = refresh::choose(self.setting, rate, screen);
        let made = Made {
            device: display.device.clone(),
            name: display.name.clone(),
            vendor: display.vendor,
            refresh: display.refresh,
            range: display.range,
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
                Ways {
                    tearing,
                    direct,
                    off: self.off,
                },
            ));
            self.made = Some(made);
        }
        choice
    }

    /// Notes a frame presented at once on `chain`: from the 30th such
    /// present on the display, the chain's statistics, and once 90
    /// intervals are in, or 300 presents have gone, spec 15 3.8.3's
    /// verdict. Where the display keeps its fixed refresh, or nothing says
    /// it follows the frames, its variable refresh is off in the card's
    /// own settings: what to turn on is said once, and the choice made
    /// again without it is given back, frames waiting for the refresh.
    pub fn presented(&mut self, chain: &IDXGISwapChain3) -> Option<Choice> {
        let made = self.made.as_ref()?;
        let rate = made.rate.map(f64::from_bits)?;
        if self.measure.judged || !made.choice.tears() || made.refresh == 0 {
            return None;
        }
        self.measure.presents += 1;
        if self.measure.presents < MEASURE_FROM {
            return None;
        }
        if self.measure.presents == MEASURE_FROM
            && let Some(verdict) = by_driver(driver(made.vendor, &made.device))
        {
            self.measure.judged = true;
            if verdict == Measured::InUse {
                return None;
            }
            return Some(self.turned_off(rate, None));
        }
        let mut statistics = DXGI_FRAME_STATISTICS::default();
        if unsafe { chain.GetFrameStatistics(&raw mut statistics) }.is_ok() {
            self.measure
                .statistics
                .push((statistics.SyncRefreshCount, statistics.SyncQPCTime));
        }
        if self.measure.statistics.len() < STATISTICS && self.measure.presents < MEASURE_UNTIL {
            return None;
        }
        self.measure.judged = true;
        let intervals = intervals(&self.measure.statistics, ticks_a_second());
        let (frame, fixed) = (1.0 / rate, 1.0 / f64::from(made.refresh));
        let middle = refresh::median(&intervals).unwrap_or_default() * 1000.0;
        if refresh::measured(&intervals, frame, fixed) == Measured::InUse {
            tracing::info!(target: "d3d12", median_ms = format_args!("{middle:.2}"), "variable refresh follows the frames on {}", made.name);
            return None;
        }
        Some(self.turned_off(rate, Some(middle)))
    }

    /// Takes the display's variable refresh as off in the card's own
    /// settings, the measure's median `middle` in milliseconds when it
    /// measured: what to turn on is said once, and the choice made again
    /// without it, for frames at `rate` a second, is kept and given back.
    fn turned_off(&mut self, rate: f64, middle: Option<f64>) -> Choice {
        let Some(made) = self.made.as_mut() else {
            return Choice::Uneven;
        };
        let advice = refresh::advice(made.vendor);
        let median = middle.map_or_else(String::new, |middle| format!("{middle:.2}"));
        tracing::warn!(target: "d3d12", advice = advice.short, median_ms = median, "vrr: not in use; {} has variable refresh but it is off: {}", made.name, advice.full);
        self.off = true;
        let screen = Screen {
            refresh: made.refresh,
            range: made.range,
            possible: false,
        };
        made.choice = refresh::choose(self.setting, Some(rate), screen);
        made.choice
    }
}

/// What the driver of a card of PCI vendor `vendor` says of variable
/// refresh for the display Windows names `device`: whether it is on, as
/// NVIDIA's driver interface answers, said with all it answered; none for
/// other makers, where it does not answer, or with `RAVANA_VRR_DRIVER` at 0.
fn driver(vendor: u32, device: &str) -> Option<bool> {
    if !VRR_DRIVER.on() || vendor != NVIDIA {
        return None;
    }
    let answer = ravana_sys::nvapi::vrr(device)?;
    tracing::info!(target: "d3d12", enabled = answer.enabled(), possible = answer.possible(), requested = answer.requested(), indicator = answer.indicator(), in_vrr_mode = answer.in_vrr_mode(), "NVIDIA's driver answers whether variable refresh is on for {device}");
    Some(answer.enabled())
}

/// Spec 15 3.8.3's verdict from a driver's `answer`: on, the refresh
/// follows the frames with no measure; off, it does not; no answer, none,
/// and the measure judges.
const fn by_driver(answer: Option<bool>) -> Option<Measured> {
    match answer {
        Some(true) => Some(Measured::InUse),
        Some(false) => Some(Measured::NotInUse),
        None => None,
    }
}

/// The performance counter's ticks a second.
pub(super) fn ticks_a_second() -> i64 {
    let mut frequency = 0_i64;
    if unsafe { QueryPerformanceFrequency(&raw mut frequency) }.is_err() {
        return 0;
    }
    frequency
}

/// The intervals between refreshes, in seconds, that `statistics` give,
/// each the time between two readings over the refreshes counted between
/// them, the counter ticking `frequency` times a second; readings that
/// counted no refresh or went back give none.
#[expect(
    clippy::cast_precision_loss,
    reason = "the ticks between two refreshes and a second's ticks are far below 2^52"
)]
pub(super) fn intervals(statistics: &[(u32, i64)], frequency: i64) -> Vec<f64> {
    if frequency <= 0 {
        return Vec::new();
    }
    statistics
        .windows(2)
        .filter_map(|pair| {
            let refreshes = pair[1]
                .0
                .checked_sub(pair[0].0)
                .filter(|&count| count > 0)?;
            let ticks = pair[1]
                .1
                .checked_sub(pair[0].1)
                .filter(|&ticks| ticks > 0)?;
            Some(ticks as f64 / frequency as f64 / f64::from(refreshes))
        })
        .collect()
}

/// Says that DXGI refused `count` presents between refreshes in a row, so
/// frames wait for the refresh from now on, or, `free`, unlimited ones go
/// out at once without tearing. DXGI refuses one for reasons of its own, a
/// swap chain made without tearing among them, never for the display's
/// variable refresh.
pub fn refused(count: u32, free: bool) {
    if free {
        tracing::warn!(target: "d3d12", count, "vrr: tearing refused; DXGI refused {count} presents between refreshes in a row, so unlimited frames go out at once without tearing from now on");
    } else {
        tracing::warn!(target: "d3d12", count, "vrr: tearing refused; DXGI refused {count} presents between refreshes in a row, so frames wait for each refresh from now on");
    }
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

/// What let frames go out at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ways {
    /// Whether frames may go out between refreshes.
    tearing: bool,
    /// Whether they go straight to the display.
    direct: bool,
    /// Whether the measure found the variable refresh off in the card's
    /// settings.
    off: bool,
}

/// Why frames judder with `setting` on `display` at `rate`, as `ways`
/// let frames go out.
fn why_uneven(setting: Vrr, display: &Display, rate: Option<f64>, ways: Ways) -> String {
    if setting == Vrr::Off {
        return String::from("variable refresh is off in Ravana's settings");
    }
    if let Some(words) = display.verdict.words() {
        return words.to_owned();
    }
    let Some((lowest, highest)) = display.range else {
        return format!("{} has no variable refresh", display.name);
    };
    if !ways.tearing {
        return String::from("frames cannot go out between refreshes on this card");
    }
    if ways.off {
        return format!(
            "variable refresh is off for {} in the card's own settings",
            display.name
        );
    }
    if !ways.direct {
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

/// The line `choice` gives with `setting` on `display` at `rate`, as
/// `ways` let frames go out.
fn said(setting: Vrr, choice: Choice, display: &Display, rate: Option<f64>, ways: Ways) -> Said {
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
        Choice::Free => line(
            false,
            format!(
                "vrr: none in use, as {}; unlimited frames go out at once{}",
                why_uneven(setting, display, rate, ways),
                if ways.tearing { " and tear" } else { "" }
            ),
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

    use super::{
        Display, Measured, Refresh, Ways, by_driver, intervals, measured_anew, read, said,
    };

    /// Frames free to go out at once, straight to the display.
    const WAYS: Ways = Ways {
        tearing: true,
        direct: true,
        off: false,
    };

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
        let whole = said(Vrr::Auto, Choice::Whole(8), &display, Some(30.0), WAYS);
        assert!(!whole.warns);
        assert_eq!(
            whole.message,
            "vrr: not needed; 8 refreshes a frame at 240 Hz and 30 frames a second"
        );
        assert_eq!((whole.times, whole.rate), (8, 30));
        let variable = said(Vrr::On, Choice::Variable(2), &display, Some(30.0), WAYS);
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
            Ways {
                direct: false,
                ..WAYS
            },
        );
        assert!(composed.warns);
        assert_eq!(
            composed.message,
            "vrr: off; the desktop composes the frames, so the display keeps its refresh"
        );
        let off = said(Vrr::Off, Choice::Uneven, &display, Some(45.0), WAYS);
        assert!(off.message.starts_with("vrr: off; variable refresh is off"));
        let fixed = Display {
            range: None,
            ..panel()
        };
        let none = said(Vrr::Auto, Choice::Uneven, &fixed, Some(45.0), WAYS);
        assert_eq!(
            none.message,
            "vrr: off; built-in panel has no variable refresh"
        );
        assert!(!none.hdmi);
    }

    /// Unlimited frames with no variable refresh in use go out at once:
    /// on a display without one they tear, said without warning and with
    /// why; where the card refuses to tear they still go out at once,
    /// without tearing.
    #[test]
    fn unlimited_frames_go_out_at_once() {
        let fixed = Display {
            range: None,
            ..panel()
        };
        let free = said(Vrr::Auto, Choice::Free, &fixed, None, WAYS);
        assert!(!free.warns);
        assert_eq!(
            free.message,
            "vrr: none in use, as built-in panel has no variable refresh; unlimited frames go out at once and tear"
        );
        assert_eq!((free.times, free.rate), (0, 0));
        let refused = said(
            Vrr::Auto,
            Choice::Free,
            &panel(),
            None,
            Ways {
                tearing: false,
                ..WAYS
            },
        );
        assert_eq!(
            refused.message,
            "vrr: none in use, as frames cannot go out between refreshes on this card; unlimited frames go out at once"
        );
    }

    /// Statistics a refresh apart give its interval; readings that
    /// counted no refresh, or went back, give none; no counter, none.
    #[test]
    fn statistics_give_intervals() {
        let ticks = 10_000_000;
        let read = [
            (100, 0),
            (101, 333_000),
            (101, 333_000),
            (103, 666_000),
            (102, 700_000),
        ];
        let found = intervals(&read, ticks);
        assert_eq!(found.len(), 2);
        assert!((found[0] - 0.0333).abs() < 1e-9, "{found:?}");
        assert!((found[1] - 0.016_65).abs() < 1e-9, "{found:?}");
        assert_eq!(intervals(&read, 0), Vec::<f64>::new());
    }

    /// The measure's off: frames judder because the card's settings keep
    /// the display's variable refresh off.
    #[test]
    fn off_in_the_card() {
        let off = said(
            Vrr::Auto,
            Choice::Uneven,
            &panel(),
            Some(45.0),
            Ways { off: true, ..WAYS },
        );
        assert_eq!(
            off.message,
            "vrr: off; variable refresh is off for built-in panel in the card's own settings"
        );
    }

    /// The measure starts again on another display, and on the same display
    /// at another refresh rate, as a mode shown for the game changes it;
    /// on the same display at the same rate what it found is kept.
    #[test]
    fn a_new_display_or_rate_is_measured_anew() {
        let mut refresh = Refresh::default();
        assert!(!measured_anew(refresh.made.as_ref(), &panel()));
        refresh.choose(&panel(), Some(30.0), true, true);
        refresh.off = true;
        refresh.choose(&panel(), Some(30.0), true, true);
        assert!(refresh.off);
        let slower = Display {
            refresh: 60,
            ..panel()
        };
        assert!(measured_anew(refresh.made.as_ref(), &slower));
        refresh.choose(&slower, Some(30.0), true, true);
        assert!(!refresh.off);
        refresh.off = true;
        let other = Display {
            device: String::from(r"\\.\DISPLAY2"),
            ..slower
        };
        refresh.choose(&other, Some(30.0), true, true);
        assert!(!refresh.off);
    }

    /// Case 90 of spec 15: a driver answering on needs no measure, one
    /// answering off turns variable refresh off, and no answer leaves the
    /// measure to judge.
    #[test]
    fn drivers_judge_first() {
        assert_eq!(by_driver(Some(true)), Some(Measured::InUse));
        assert_eq!(by_driver(Some(false)), Some(Measured::NotInUse));
        assert_eq!(by_driver(None), None);
    }
}
