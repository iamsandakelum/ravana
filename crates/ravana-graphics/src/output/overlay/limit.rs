//! What holds the frame rate down, for the full panel: the work that takes
//! the frame's time, and in it the one thing that takes the most. At 30
//! frames a second or more nothing does. Below that the PC's memory does
//! when it is short, the card's memory when its use is over its budget, and
//! otherwise the longest of the card's busy time, the submitting thread's
//! preparing and one list thread's applying, the list threads' time shared
//! among them, a frame each, so that each is the time one worker had in the
//! frame; the card's taken where the submitting thread spent most of its
//! preparing waiting for it. The relay's landing of flights holds it down
//! when it is longer than each of them, the signals behind the flights
//! waiting for it. Where the card stood idle between flights for more than
//! a fifth of the frame, as the submission line tells it, the card standing
//! idle holds it down, whatever its busy time, and what most freed the line
//! in the card's gaps is what to cut first. Where the card's work holds it
//! down while its driver says the card's heat or its power limit holds its
//! clocks, the heat or the power is named in its place.

use ravana_sys::memory::MemoryStatus;
use ravana_sys::nvml::Reasons;

use super::extended::{PART_NAMES, Second};
use super::figures::{Lists, Pool};
use crate::video::VideoMemory;

/// The frame rate at and above which nothing holds it down.
const HELD_RATE: f64 = 29.5;

/// The PC's free memory under this share of it is short.
const PC_SHORT: f64 = 0.05;

/// Commit left under this many bytes is short.
const COMMIT_SHORT: u64 = 1 << 30;

/// The parts of preparing that are waits for the card, by their place in
/// the meter's order: flight waits.
const WAITS: [&str; 1] = ["FLIGHTS"];

/// The share of the frame the card may stand idle between flights before
/// its standing idle holds the frame rate down.
const IDLE_SHARE: f64 = 0.2;

/// What holds the frame rate down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Limit {
    /// Nothing: 30 frames a second or more.
    Held,
    /// The PC's memory, short.
    PcMemory,
    /// The card's memory, its use over its budget.
    CardMemory,
    /// The card's work.
    Card,
    /// The card's work, its clocks held down by its heat.
    Heat,
    /// The card's work, its clocks held to its power limit.
    Power,
    /// The submitting thread's preparing.
    Submitting,
    /// The list threads' applying of the game's calls.
    Lists,
    /// The relay's landing of flights, the signals behind them waiting.
    Relay,
    /// The card standing idle between flights, the submission line waiting
    /// with nothing it can send.
    Idle,
}

impl Limit {
    /// Its name on the panel.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Held => "NONE",
            Self::PcMemory => "PC MEMORY",
            Self::CardMemory => "CARD MEMORY",
            Self::Card => "GPU",
            Self::Heat => "GPU HEAT",
            Self::Power => "GPU POWER",
            Self::Submitting => "SUBMITTING THREAD",
            Self::Lists => "LIST THREADS",
            Self::Relay => "RELAY THREAD",
            Self::Idle => "GPU IDLE",
        }
    }
}

/// What the limit is judged from.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Inputs<'a> {
    /// Frames a second and the mean frame time in milliseconds.
    pub rate: Option<(f64, f64)>,
    /// How busy the card's 3D engine was, in percent.
    pub busy: Option<f64>,
    /// The meter's last whole second.
    pub second: Option<&'a Second>,
    /// The list threads' last second.
    pub lists: Option<Lists>,
    /// The card's memory as Windows budgets it.
    pub video: Option<VideoMemory>,
    /// The PC's memory.
    pub pc: Option<MemoryStatus>,
    /// The bytes each of the card's pools holds.
    pub pools: &'a [(Pool, u64)],
    /// The process's private bytes.
    pub ram: u64,
    /// The size the scene is drawn at, when an upscaler says.
    pub drawn: Option<[u32; 2]>,
    /// The relay's milliseconds a frame landing flights, when told.
    pub relay: Option<f64>,
    /// The card's milliseconds a frame standing idle between flights, and
    /// what most freed the submission line in them, its word and its
    /// milliseconds, when the line tells them.
    pub idle: Option<(f64, Option<(&'static str, f64)>)>,
    /// What the card's driver says holds its clocks down, where it says.
    pub held: Option<Reasons>,
}

/// What to cut first: a name and a figure with its unit.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cut {
    /// What it is.
    pub name: String,
    /// Its figure.
    pub figure: String,
    /// The figure's unit, empty for none.
    pub unit: &'static str,
}

/// `bytes` in gibibytes to a tenth.
#[expect(
    clippy::cast_precision_loss,
    reason = "memory sizes are far below 2^52 bytes"
)]
fn gigabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / f64::from(1_u32 << 30))
}

/// A pool's name on the panel.
const fn pool_name(pool: Pool) -> &'static str {
    match pool {
        Pool::BlocksFree => "ROOM IN BLOCKS",
        Pool::Textures => "TEXTURES",
        Pool::TitleCopies => "MEMORY COPIES",
        Pool::FedHeap => "FED HEAP",
        Pool::RayTracing => "RAY TRACING",
        Pool::FrameGeneration => "FRAME GENERATION",
        Pool::DescriptorHeaps => "DESCRIPTOR HEAPS",
        Pool::Unnamed => "UNNAMED",
    }
}

/// Whether `pc` is short of memory.
#[expect(
    clippy::cast_precision_loss,
    reason = "memory sizes are far below 2^52 bytes"
)]
fn short(pc: &MemoryStatus) -> bool {
    let free = if pc.total_physical == 0 {
        1.0
    } else {
        pc.available_physical as f64 / pc.total_physical as f64
    };
    free < PC_SHORT || pc.commit_available < COMMIT_SHORT
}

/// The longest part of `second`'s preparing, with its name in short and in
/// full and its milliseconds.
fn longest_part(second: &Second) -> Option<(&'static str, &'static str, f64)> {
    PART_NAMES
        .iter()
        .zip(second.parts)
        .filter(|&(_, ms)| ms > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(&(short, title, _), ms)| (short, title, ms))
}

/// A cut of `ms` milliseconds named `name`.
fn milliseconds(name: &str, ms: f64) -> Cut {
    Cut {
        name: name.to_owned(),
        figure: format!("{ms:.1}"),
        unit: " MS",
    }
}

/// What holds the frame rate down by `inputs`, and what to cut first in
/// it; none before a frame.
pub(super) fn judge(inputs: &Inputs<'_>) -> Option<(Limit, Option<Cut>)> {
    let (rate, frame) = inputs.rate?;
    if rate >= HELD_RATE {
        return Some((Limit::Held, None));
    }
    if inputs.pc.as_ref().is_some_and(short) {
        let cut = Cut {
            name: String::from("GAME RAM"),
            figure: gigabytes(super::figures::game_ram(inputs.ram, inputs.video)),
            unit: " GB",
        };
        return Some((Limit::PcMemory, Some(cut)));
    }
    if inputs.video.is_some_and(|video| video.used > video.budget) {
        let cut = inputs
            .pools
            .iter()
            .filter(|&&(pool, _)| pool != Pool::Unnamed)
            .max_by_key(|&&(_, bytes)| bytes)
            .map(|&(pool, bytes)| Cut {
                name: pool_name(pool).to_owned(),
                figure: gigabytes(bytes),
                unit: " GB",
            });
        return Some((Limit::CardMemory, cut));
    }
    let card = inputs.busy.map(|busy| busy / 100.0 * frame);
    let longest = inputs.second.and_then(longest_part);
    let preparing = inputs.second.map_or(0.0, |second| second.preparing);
    let waiting = longest.is_some_and(|(short, _, _)| WAITS.contains(&short));
    let applying = inputs.lists.map_or(0.0, |lists| lists.per_thread());
    let relay = inputs.relay.unwrap_or(0.0);
    if relay > preparing && relay > applying && card.is_none_or(|card| relay > card) {
        return Some((Limit::Relay, Some(milliseconds("LANDINGS", relay))));
    }
    if let Some((idle, freed)) = inputs.idle
        && idle > frame * IDLE_SHARE
    {
        let cut = freed.map(|(word, ms)| milliseconds(&word.to_uppercase(), ms));
        return Some((Limit::Idle, cut));
    }
    let card_cut = || {
        let drawn = inputs
            .drawn
            .map(|[width, height]| format!("{width}X{height}"));
        Cut {
            name: String::from("RESOLUTION DRAWN"),
            figure: drawn.unwrap_or_else(|| format!("{:.1}", card.unwrap_or(0.0))),
            unit: if inputs.drawn.is_some() { "" } else { " MS" },
        }
    };
    if waiting || card.is_some_and(|card| card >= preparing && card >= applying) {
        let limit = match inputs.held {
            Some(held) if held.heat() => Limit::Heat,
            Some(held) if held.power() => Limit::Power,
            _ => Limit::Card,
        };
        return Some((limit, Some(card_cut())));
    }
    if applying > preparing {
        let cut = inputs
            .lists
            .and_then(|lists| lists.per_call())
            .map(|ms| Cut {
                name: String::from("A CALL"),
                figure: format!("{ms:.2}"),
                unit: " MS",
            });
        return Some((Limit::Lists, cut));
    }
    let cut = longest.map(|(_, title, ms)| milliseconds(title, ms));
    Some((Limit::Submitting, cut))
}

#[cfg(test)]
mod tests {
    use ravana_sys::memory::MemoryStatus;
    use ravana_sys::nvml::Reasons;

    use super::{Inputs, Limit, judge};
    use crate::output::overlay::extended::{PART_NAMES, Second};
    use crate::output::overlay::figures::{Lists, Pool};
    use crate::video::VideoMemory;

    /// A second of a 50 ms frame whose preparing takes 30 ms, `part` the
    /// longest of its parts at 20 ms.
    fn second(part: &str) -> Second {
        let mut parts = [0.0; PART_NAMES.len()];
        for (slot, &(short, _, _)) in parts.iter_mut().zip(&PART_NAMES) {
            *slot = if short == part { 20.0 } else { 1.0 };
        }
        Second {
            frame: 50.0,
            preparing: 30.0,
            parts,
            ..Second::default()
        }
    }

    /// The PC's memory with `free` of 32 GiB free and plenty to commit.
    fn pc(free: u64) -> MemoryStatus {
        MemoryStatus {
            total_physical: 32 << 30,
            available_physical: free,
            commit_limit: 64 << 30,
            commit_available: 16 << 30,
        }
    }

    /// At 30 frames a second nothing holds it down; below, the PC's memory
    /// when short, the card's memory over its budget with its largest pool,
    /// the relay when its landing is longer than the card's, the
    /// submitting thread's and a list thread's time, the flights waited for
    /// its landings, the card when busiest or waited for, the list threads
    /// when they take longest, with a call's cost, and else the submitting
    /// thread with its longest part.
    #[test]
    fn names_the_limit() {
        let sends = second("SENDS");
        let pools = [(Pool::Textures, 2 << 30), (Pool::TitleCopies, 1 << 30)];
        let base = Inputs {
            rate: Some((20.0, 50.0)),
            busy: Some(40.0),
            second: Some(&sends),
            lists: Some(Lists {
                applied: 70.0,
                applying: 10.0,
                threads: 1.0,
            }),
            video: Some(VideoMemory {
                budget: 7 << 30,
                used: 6 << 30,
                shared_budget: 0,
                shared_used: 0,
            }),
            pc: Some(pc(10 << 30)),
            pools: &pools,
            ram: 12 << 30,
            drawn: Some([1706, 960]),
            ..Inputs::default()
        };
        let held = Inputs {
            rate: Some((30.0, 33.3)),
            ..base
        };
        assert_eq!(judge(&held), Some((Limit::Held, None)));
        assert_eq!(judge(&Inputs { rate: None, ..base }), None);
        let (limit, cut) = judge(&base).unwrap();
        assert_eq!(limit, Limit::Submitting);
        assert_eq!(cut.unwrap().name, "SENDS");
        let short = Inputs {
            pc: Some(pc(1 << 30)),
            ..base
        };
        let (limit, cut) = judge(&short).unwrap();
        assert_eq!(
            (limit, cut.unwrap().figure),
            (Limit::PcMemory, String::from("6.0"))
        );
        let over = Inputs {
            video: Some(VideoMemory {
                budget: 7 << 30,
                used: 8 << 30,
                shared_budget: 0,
                shared_used: 0,
            }),
            ..base
        };
        let (limit, cut) = judge(&over).unwrap();
        assert_eq!(
            (limit, cut.unwrap().name),
            (Limit::CardMemory, String::from("TEXTURES"))
        );
        let busy = Inputs {
            busy: Some(90.0),
            ..base
        };
        let (limit, cut) = judge(&busy).unwrap();
        assert_eq!(
            (limit, cut.unwrap().figure),
            (Limit::Card, String::from("1706X960"))
        );
        let waits = second("FLIGHTS");
        let waited = Inputs {
            second: Some(&waits),
            ..base
        };
        assert_eq!(judge(&waited).unwrap().0, Limit::Card);
        let lists = Inputs {
            lists: Some(Lists {
                applied: 70.0,
                applying: 35.0,
                threads: 1.0,
            }),
            ..base
        };
        let (limit, cut) = judge(&lists).unwrap();
        assert_eq!(
            (limit, cut.unwrap().figure),
            (Limit::Lists, String::from("0.50"))
        );
        let landing = Inputs {
            relay: Some(36.0),
            second: Some(&waits),
            ..base
        };
        let (limit, cut) = judge(&landing).unwrap();
        let cut = cut.unwrap();
        assert_eq!(
            (limit, cut.name.as_str(), cut.figure.as_str()),
            (Limit::Relay, "LANDINGS", "36.0")
        );
        let shorter = Inputs {
            relay: Some(12.0),
            ..base
        };
        assert_eq!(judge(&shorter).unwrap().0, Limit::Submitting);
    }

    /// The card standing idle between flights for more than a fifth of the
    /// frame holds the frame rate down even where the card is the busiest,
    /// with what most freed the line in its gaps to cut first, and without
    /// a cut where nothing did; standing idle less, the card holds it down;
    /// the relay's longer landing is named before it.
    #[test]
    fn names_the_card_standing_idle() {
        let sends = second("SENDS");
        let busy = Inputs {
            rate: Some((20.0, 50.0)),
            busy: Some(90.0),
            second: Some(&sends),
            pc: Some(pc(10 << 30)),
            drawn: Some([1706, 960]),
            idle: Some((20.0, Some(("ungathered", 13.4)))),
            ..Inputs::default()
        };
        let (limit, cut) = judge(&busy).unwrap();
        let cut = cut.unwrap();
        assert_eq!(
            (limit, cut.name.as_str(), cut.figure.as_str(), cut.unit),
            (Limit::Idle, "UNGATHERED", "13.4", " MS")
        );
        let short_gaps = Inputs {
            idle: Some((8.0, Some(("ungathered", 6.0)))),
            ..busy
        };
        assert_eq!(judge(&short_gaps).unwrap().0, Limit::Card);
        let nothing_freed = Inputs {
            idle: Some((20.0, None)),
            ..busy
        };
        assert_eq!(judge(&nothing_freed), Some((Limit::Idle, None)));
        let landing = Inputs {
            relay: Some(50.0),
            ..busy
        };
        assert_eq!(judge(&landing).unwrap().0, Limit::Relay);
    }

    /// A second of a frame of `frame` milliseconds whose preparing takes
    /// `preparing`, sends its longest part.
    fn preparing(frame: f64, preparing: f64) -> Second {
        Second {
            frame,
            preparing,
            ..second("SENDS")
        }
    }

    /// Where the card holds the frame rate down its heat is named in its
    /// place where the driver says heat holds its clocks, its power where
    /// the power limit does, with the card's cut, but not where the clocks
    /// idle, nor where the card is not the limit.
    #[test]
    fn names_the_cards_heat_and_power() {
        let sends = second("SENDS");
        let pools = [(Pool::Textures, 2 << 30)];
        let busy = Inputs {
            rate: Some((20.0, 50.0)),
            busy: Some(90.0),
            second: Some(&sends),
            lists: Some(Lists {
                applied: 70.0,
                applying: 10.0,
                threads: 1.0,
            }),
            video: None,
            pc: Some(pc(10 << 30)),
            pools: &pools,
            ram: 12 << 30,
            drawn: Some([1706, 960]),
            relay: None,
            idle: None,
            held: Some(Reasons(0x4 | 0x20)),
        };
        let (limit, cut) = judge(&busy).unwrap();
        assert_eq!(
            (limit.name(), cut.unwrap().figure),
            ("GPU HEAT", String::from("1706X960"))
        );
        let capped = Inputs {
            held: Some(Reasons(0x4)),
            ..busy
        };
        assert_eq!(judge(&capped).unwrap().0.name(), "GPU POWER");
        let idle = Inputs {
            held: Some(Reasons(0x1)),
            ..busy
        };
        assert_eq!(judge(&idle).unwrap().0, Limit::Card);
        let behind = Inputs {
            busy: Some(40.0),
            ..capped
        };
        assert_eq!(judge(&behind).unwrap().0, Limit::Submitting);
    }

    /// Like with like, a frame each: the card's busy share of the frame,
    /// the submitting thread's preparing, and one list thread's applying,
    /// the threads' time shared among eight. Under the palms of the run at
    /// 10.9 frames a second the card busy 74% of 91.7 ms is the limit,
    /// though the threads spent 419 ms in all; in the low view at 17.0 the
    /// card busy 85% of 58.9 ms is; with the card's busy time not read,
    /// eight threads' 224 ms, 28 ms a thread, do not pass 28.5 ms of
    /// preparing, while 419 ms, 52.4 a thread, pass 47.3; and one thread's
    /// 35 ms passes 30 ms of preparing.
    #[test]
    fn judges_like_with_like() {
        let pools = [];
        let lists = |applying: f64, threads: f64| {
            Some(Lists {
                applied: 46_436.0,
                applying,
                threads,
            })
        };
        let palms = preparing(91.7, 47.3);
        let base = Inputs {
            rate: Some((10.9, 91.7)),
            busy: Some(74.0),
            second: Some(&palms),
            lists: lists(419.0, 8.0),
            video: None,
            pc: Some(pc(10 << 30)),
            pools: &pools,
            ram: 21 << 30,
            drawn: Some([1280, 720]),
            relay: None,
            idle: None,
            held: None,
        };
        assert_eq!(judge(&base).unwrap().0, Limit::Card);
        let low_second = preparing(58.9, 28.5);
        let low = Inputs {
            rate: Some((17.0, 58.9)),
            busy: Some(85.0),
            second: Some(&low_second),
            lists: lists(224.0, 8.0),
            ..base
        };
        assert_eq!(judge(&low).unwrap().0, Limit::Card);
        let unread = Inputs { busy: None, ..low };
        assert_eq!(judge(&unread).unwrap().0, Limit::Submitting);
        let (limit, cut) = judge(&Inputs { busy: None, ..base }).unwrap();
        assert_eq!(limit, Limit::Lists);
        assert_eq!(cut.unwrap().figure, "0.01");
        let one_second = preparing(50.0, 30.0);
        let one = Inputs {
            rate: Some((20.0, 50.0)),
            busy: Some(40.0),
            second: Some(&one_second),
            lists: lists(35.0, 1.0),
            ..base
        };
        assert_eq!(judge(&one).unwrap().0, Limit::Lists);
    }
}
