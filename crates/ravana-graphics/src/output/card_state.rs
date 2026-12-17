//! The card's clocks, heat and power, read from NVIDIA's management
//! library once a second on a thread of its own, so no frame waits for its
//! calls: the graphics and memory clocks, the temperature, the power drawn
//! against the limit the driver holds it to, what the driver says holds
//! the clocks down, and the performance state it runs the card in. The
//! frame line tells the last reading and the panels show it. Other makers'
//! cards are not asked, and their figures stay blank.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ravana_sys::nvml::{self, Reading, Reasons};

/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// The wait between readings.
const EVERY: Duration = Duration::from_secs(1);

/// The last reading; none before the first, and on other cards.
static LATEST: Mutex<Option<Reading>> = Mutex::new(None);

/// Whether the reader was started, or found it had no card to read.
static STARTED: AtomicBool = AtomicBool::new(false);

/// The card's last reading, the reader started at the first ask once the
/// host's card is made; none before its first reading and on cards not
/// NVIDIA's.
pub fn latest() -> Option<Reading> {
    if !STARTED.load(Ordering::Acquire) {
        start();
    }
    *LATEST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts reading the host's card on a thread of its own when it is
/// NVIDIA's, once; nothing before the host's card is made.
fn start() {
    let Some(host) = crate::host::made() else {
        return;
    };
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(described) = host
        .adapter()
        .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
    else {
        return;
    };
    if described.VendorId != NVIDIA {
        return;
    }
    let (ids, subsystem) = (
        (described.DeviceId << 16) | described.VendorId,
        described.SubSysId,
    );
    let spawned = std::thread::Builder::new()
        .name(String::from("card state"))
        .spawn(move || {
            let mut read = || nvml::read(ids, subsystem);
            look(&mut read, &LATEST);
            let first = *LATEST.lock().unwrap_or_else(PoisonError::into_inner);
            tracing::info!(target: "host", read = first.is_some(), ids = format_args!("{ids:#010x}"), subsystem = format_args!("{subsystem:#010x}"), "the card's clocks, heat and power, from NVIDIA's driver once a second");
            loop {
                std::thread::sleep(EVERY);
                look(&mut read, &LATEST);
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "host", %error, "the card's clocks, heat and power cannot be read: no thread for them");
    }
}

/// Takes a reading by `read` into `into`; none where it gives none.
fn look(read: &mut impl FnMut() -> Option<Reading>, into: &Mutex<Option<Reading>>) {
    let reading = read();
    *into.lock().unwrap_or_else(PoisonError::into_inner) = reading;
}

/// The names of what holds the clocks down by `reasons`, in this order:
/// the power limit, the heat, and the hardware's own slowdown.
pub(crate) fn held_names(reasons: Reasons) -> Vec<&'static str> {
    [
        (reasons.power(), "POWER"),
        (reasons.heat(), "HEAT"),
        (reasons.slowdown(), "SLOWDOWN"),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .collect()
}

/// `milliwatts` in watts to a tenth.
fn watts(milliwatts: u32) -> String {
    format!("{:.1}", f64::from(milliwatts) / 1_000.0)
}

/// A reading's figures as the frame line tells them, `-` for each the
/// driver gave none of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Told {
    /// The graphics clock in megahertz.
    pub clock: String,
    /// The memory clock in megahertz.
    pub memory_clock: String,
    /// The temperature in degrees Celsius.
    pub celsius: String,
    /// The watts drawn.
    pub watts: String,
    /// The watts the driver holds the card to.
    pub limit: String,
    /// What holds the clocks down, joined by `+`, or `none`.
    pub held: String,
    /// The performance state, `P0` the fastest.
    pub performance_state: String,
    /// The percent of the driver's last sample period the card ran work.
    pub busy: String,
}

/// The frame line's figures of `reading`.
pub(crate) fn told(reading: Option<Reading>) -> Told {
    let reading = reading.unwrap_or_default();
    let shown = |figure: Option<u32>| figure.map_or_else(|| String::from("-"), |n| n.to_string());
    let held = reading.reasons.map_or_else(
        || String::from("-"),
        |reasons| {
            let names = held_names(reasons);
            if names.is_empty() {
                String::from("none")
            } else {
                names.join("+").to_lowercase()
            }
        },
    );
    Told {
        clock: shown(reading.clock),
        memory_clock: shown(reading.memory_clock),
        celsius: shown(reading.celsius),
        watts: reading.milliwatts.map_or_else(|| String::from("-"), watts),
        limit: reading
            .limit_milliwatts
            .map_or_else(|| String::from("-"), watts),
        held,
        performance_state: reading
            .performance_state
            .map_or_else(|| String::from("-"), |state| format!("P{state}")),
        busy: shown(reading.busy),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use ravana_sys::nvml::{Reading, Reasons};

    use super::{held_names, look, told};

    /// A card at 2.1 GHz, its memory at 12 GHz, 71 degrees, drawing 84.6 W
    /// of its 115 W in its fastest performance state, held by `reasons`.
    fn reading(reasons: u64) -> Reading {
        Reading {
            clock: Some(2_130),
            memory_clock: Some(12_001),
            celsius: Some(71),
            milliwatts: Some(84_600),
            limit_milliwatts: Some(115_000),
            reasons: Some(Reasons(reasons)),
            performance_state: Some(0),
            busy: Some(97),
        }
    }

    /// A fake reader's readings are kept one after another as the last
    /// one, and a look that reads nothing leaves none.
    #[test]
    fn keeps_the_last_reading() {
        let latest = Mutex::new(None);
        let mut readings = [None, Some(reading(0x4)), Some(reading(0))].into_iter();
        let mut read = || readings.next().flatten();
        look(&mut read, &latest);
        assert_eq!(*latest.lock().unwrap(), None);
        look(&mut read, &latest);
        assert_eq!(*latest.lock().unwrap(), Some(reading(0x4)));
        look(&mut read, &latest);
        assert_eq!(*latest.lock().unwrap(), Some(reading(0)));
        look(&mut read, &latest);
        assert_eq!(*latest.lock().unwrap(), None);
    }

    /// What holds the clocks down is named power, heat and slowdown in
    /// that order, idling none of them.
    #[test]
    fn names_what_holds_the_clocks() {
        assert_eq!(
            held_names(Reasons(0x8 | 0x20 | 0x4)),
            ["POWER", "HEAT", "SLOWDOWN"]
        );
        assert_eq!(held_names(Reasons(0x40)), ["HEAT"]);
        assert_eq!(held_names(Reasons(0x1)), Vec::<&str>::new());
    }

    /// The frame line tells each figure, the watts to a tenth, what holds
    /// the clocks down joined, the performance state by its name and the
    /// percent busy; none told where nothing holds them, and a dash for
    /// each figure of a card not read.
    #[test]
    fn tells_the_frame_line() {
        let held = told(Some(reading(0x4 | 0x40)));
        assert_eq!(
            [
                held.clock.as_str(),
                held.memory_clock.as_str(),
                held.celsius.as_str(),
                held.watts.as_str(),
                held.limit.as_str(),
                held.held.as_str(),
                held.performance_state.as_str(),
                held.busy.as_str(),
            ],
            [
                "2130",
                "12001",
                "71",
                "84.6",
                "115.0",
                "power+heat",
                "P0",
                "97"
            ]
        );
        let slower = Reading {
            performance_state: Some(8),
            ..reading(0)
        };
        assert_eq!(told(Some(slower)).performance_state, "P8");
        assert_eq!(told(Some(reading(0x1))).held, "none");
        let blank = told(None);
        assert_eq!(
            [
                blank.clock.as_str(),
                blank.memory_clock.as_str(),
                blank.celsius.as_str(),
                blank.watts.as_str(),
                blank.limit.as_str(),
                blank.held.as_str(),
                blank.performance_state.as_str(),
                blank.busy.as_str(),
            ],
            ["-"; 8]
        );
    }
}
