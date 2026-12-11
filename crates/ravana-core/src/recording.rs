//! A run recording the book of created pipelines, as the cover over the
//! game's picture and the warm's console tell it: the step the run is at,
//! eight in all, the pipelines it learned, whether the game made its
//! render phases, the time taken and the time it may still take, every
//! figure read from what the run counts. Each step takes a share of the
//! bar, about the share of a recording's time it took in the runs
//! measured: a step of a known length fills its share as its time passes,
//! another wait fills half of it in [`PACE`] and never all of it, the
//! settling fills it as the quiet window runs down, and the last fills
//! the bar, which no other step reaches. The run tells its progress in
//! [`FILE`] beside the book, a line of `key=value` words, for the warm
//! that started it, and takes the file away as it ends itself.

use std::time::Duration;

use crate::panel::{clock, grouped};

/// How long the book must take nothing new, after the render phases are
/// made, before a recording run ends.
pub const QUIET: Duration = Duration::from_secs(30);

/// The longest a recording run lasts.
pub const MOST: Duration = Duration::from_secs(300);

/// The file beside the book a recording run tells its progress in.
pub const FILE: &str = "recording-progress.txt";

/// The steps a recording run takes.
pub const STEPS: u8 = 8;

/// The bar's length, in the thousandths its shares are counted in.
pub const WHOLE: u16 = 1_000;

/// How long a wait of no known length takes to fill half its share.
const PACE: Duration = Duration::from_secs(10);

/// Where each step's share of the bar starts, in thousandths, by its
/// number less one; the last share ends at [`WHOLE`].
const SHARES: [u16; 8] = [0, 90, 120, 250, 350, 390, 520, WHOLE];

/// The word [`Snapshot::line`] ends with, so a line cut short is refused.
const END: &str = "end";

/// A step of a recording run, numbered from 1 in the order the run takes
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Step {
    /// The game starts; the driver waits for its first screen.
    Starting = 1,
    /// The driver waits on the game's first screen, or goes on 14 s after
    /// the game opened its input without the logo's look seeing it.
    FirstScreen = 2,
    /// Down, then A 7 s later: past a new profile's legal notices, where
    /// they show; the driver cannot see them.
    Notices = 3,
    /// A, Down, A, Down and A: the next screen's two boxes ticked, where
    /// it shows.
    Boxes = 4,
    /// The first A at the start screen.
    Story = 5,
    /// A every 3 s past the opening, until the game makes its render
    /// phases.
    Phases = 6,
    /// The render phases are made; the book takes the last pipelines.
    Settling = 7,
    /// The book is recorded and the game closes.
    Done = 8,
}

impl Step {
    /// Every step, in order.
    pub const ALL: [Self; 8] = [
        Self::Starting,
        Self::FirstScreen,
        Self::Notices,
        Self::Boxes,
        Self::Story,
        Self::Phases,
        Self::Settling,
        Self::Done,
    ];

    /// Its number, 1 to [`STEPS`].
    pub const fn number(self) -> u8 {
        self as u8
    }

    /// The step numbered `number`; none outside 1 to [`STEPS`].
    pub fn from_number(number: u8) -> Option<Self> {
        Self::ALL.get(usize::from(number).checked_sub(1)?).copied()
    }

    /// What the run does in it; of the screens the driver presses past
    /// blind, only as much as holds where they do not show.
    pub const fn words(self) -> &'static str {
        match self {
            Self::Starting => "waiting for the game to start",
            Self::FirstScreen => "at the game's first screen",
            Self::Notices => "passing any legal notices",
            Self::Boxes => "ticking any boxes shown",
            Self::Story => "starting the story",
            Self::Phases => "waiting for the render phases",
            Self::Settling => "settling",
            Self::Done => "done, closing the game",
        }
    }

    /// Its share of the bar, where it starts and where it ends, in
    /// thousandths.
    fn share(self) -> (u16, u16) {
        let at = usize::from(self.number() - 1);
        let start = SHARES.get(at).copied().unwrap_or(WHOLE);
        (start, SHARES.get(at + 1).copied().unwrap_or(WHOLE))
    }
}

/// How long a recording run may still take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// At most this long, before the render phases are made: the rest of
    /// the run's limit.
    AtMost(Duration),
    /// About this long: the rest of the quiet window, or of the limit where
    /// that comes first.
    About(Duration),
    /// Nothing: the run closes.
    Closing,
}

impl Left {
    /// The time it holds; none once closing.
    pub const fn length(self) -> Duration {
        match self {
            Self::AtMost(length) | Self::About(length) => length,
            Self::Closing => Duration::ZERO,
        }
    }

    /// In words, whole seconds rounded up: "at most 3:48 left", "about
    /// 0:25 left", "closing".
    pub fn words(self) -> String {
        match self {
            Self::AtMost(length) => format!("at most {} left", clock(rounded_up(length), false)),
            Self::About(length) => format!("about {} left", clock(rounded_up(length), false)),
            Self::Closing => String::from("closing"),
        }
    }
}

/// A recording run's progress at a moment, as its counters give it, every
/// time counted from the run's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// The step it is at.
    pub step: Step,
    /// How long it has run.
    pub elapsed: Duration,
    /// When the step began.
    pub began: Duration,
    /// How long the step lasts, where the driver knows.
    pub lasts: Option<Duration>,
    /// The pipelines it learned: those new to the book.
    pub learned: u64,
    /// The pipelines the book holds in all.
    pub book: u64,
    /// The pipelines the book held when last said whole, where known.
    pub expected: Option<u64>,
    /// When the game made its render phases.
    pub phases: Option<Duration>,
    /// When the book last took a pipeline new to it.
    pub last_new: Duration,
    /// Whether the driver went on from the first screen without the
    /// logo's look ever seeing it.
    pub unseen: bool,
}

impl Snapshot {
    /// A run at its start: nothing learned, nothing known.
    pub const fn start() -> Self {
        Self {
            step: Step::Starting,
            elapsed: Duration::ZERO,
            began: Duration::ZERO,
            lasts: None,
            learned: 0,
            book: 0,
            expected: None,
            phases: None,
            last_new: Duration::ZERO,
            unseen: false,
        }
    }

    /// The share of the bar it reached, in thousandths: its step's start,
    /// then as much of the step's share as the step filled; short of the
    /// whole bar until the run is done, so only the last step reads 100 per
    /// cent.
    pub fn reached(&self) -> u16 {
        let (start, end) = self.step.share();
        let reached = start + self.filled(end - start);
        if self.step == Step::Done {
            reached
        } else {
            reached.min(WHOLE - 1)
        }
    }

    /// How much of a share `length` thousandths long the step filled: a
    /// step of a known length as much as its time passed, the settling its
    /// time against that and the time left, another wait half in [`PACE`]
    /// and never all, the last all.
    fn filled(&self, length: u16) -> u16 {
        let whole = u128::from(length);
        let taken = self.elapsed.saturating_sub(self.began).as_millis();
        let part = match (self.step, self.lasts) {
            (Step::Done, _) => whole,
            (Step::Settling, _) => {
                let left = self.left().length().as_millis();
                (whole * taken).checked_div(taken + left).unwrap_or(whole)
            }
            (_, Some(lasts)) if !lasts.is_zero() => {
                let lasts = lasts.as_millis().max(1);
                whole * taken.min(lasts) / lasts
            }
            _ => whole * taken / (taken + PACE.as_millis()),
        };
        u16::try_from(part.min(whole)).unwrap_or(length)
    }

    /// How long the book has taken nothing new since the render phases
    /// were made, at most [`QUIET`]; none before they are.
    pub fn quiet(&self) -> Option<Duration> {
        self.phases.map(|phases| {
            self.elapsed
                .saturating_sub(phases.max(self.last_new))
                .min(QUIET)
        })
    }

    /// How long the run may still take: once the render phases are made
    /// the rest of the quiet window, or of the limit where that comes
    /// first; before, at most the rest of the limit; nothing once done.
    pub fn left(&self) -> Left {
        let limit = MOST.saturating_sub(self.elapsed);
        if self.step == Step::Done {
            return Left::Closing;
        }
        match self.quiet() {
            Some(quiet) => Left::About(QUIET.saturating_sub(quiet).min(limit)),
            None => Left::AtMost(limit),
        }
    }

    /// The step's place among them: "step 6 of 8".
    pub fn place(&self) -> String {
        format!("step {} of {STEPS}", self.step.number())
    }

    /// What the run does now: the step's words, the settling's with how
    /// long no new pipeline came, and at the first screen that the driver
    /// went on without seeing it where so; short enough for a status row's
    /// text on a console 80 columns wide with the percentage after it.
    pub fn doing(&self) -> String {
        match (self.step, self.quiet()) {
            (Step::Settling, Some(quiet)) => {
                format!("settling: nothing new for {}", clock(quiet, false))
            }
            (Step::FirstScreen, _) if self.unseen => {
                String::from("first screen not seen: going on")
            }
            (step, _) => step.words().to_owned(),
        }
    }

    /// The pipelines the book holds, and the count a whole book held where
    /// [`Snapshot::against`] gives it: "60,012", "60,012 of about 88,798".
    pub fn held(&self) -> String {
        match self.against() {
            Some(against) => format!("{} {against}", grouped(self.book)),
            None => grouped(self.book),
        }
    }

    /// The count a whole book held, where known and still above the book's
    /// count: "of about 88,798"; none once the book holds as many, as that
    /// count is then no total the run still works towards.
    pub fn against(&self) -> Option<String> {
        self.expected
            .filter(|&expected| expected > self.book)
            .map(|expected| format!("of about {}", grouped(expected)))
    }

    /// Whether the game made its render phases: "yes" or "not yet".
    pub const fn phases_made(&self) -> &'static str {
        if self.phases.is_some() {
            "yes"
        } else {
            "not yet"
        }
    }

    /// The line [`FILE`] holds for it with `shown` thousandths of the bar
    /// shown: `key=value` words, times in milliseconds, a dash for none and
    /// 1 for yes, then [`END`].
    pub fn line(&self, shown: u16) -> String {
        let time = |value: Option<Duration>| {
            value.map_or_else(|| String::from("-"), |at| millis(at).to_string())
        };
        let count =
            |value: Option<u64>| value.map_or_else(|| String::from("-"), |count| count.to_string());
        format!(
            "step={} elapsed={} began={} lasts={} learned={} book={} expected={} phases={} last_new={} unseen={} shown={shown} {END}\n",
            self.step.number(),
            millis(self.elapsed),
            millis(self.began),
            time(self.lasts),
            self.learned,
            self.book,
            count(self.expected),
            time(self.phases),
            millis(self.last_new),
            u8::from(self.unseen),
        )
    }

    /// The progress and the thousandths shown that a line of [`FILE`]
    /// holds; none for a line cut short or not of that form.
    pub fn read(line: &str) -> Option<(Self, u16)> {
        let mut words: Vec<&str> = line.split_whitespace().collect();
        if words.pop() != Some(END) {
            return None;
        }
        let value = |key: &str| {
            words
                .iter()
                .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
        };
        let number = |key: &str| value(key)?.parse::<u64>().ok();
        let maybe = |key: &str| match value(key)? {
            "-" => Some(None),
            text => text.parse::<u64>().ok().map(Some),
        };
        let shown = u16::try_from(number("shown")?).ok()?.min(WHOLE);
        let snapshot = Self {
            step: Step::from_number(u8::try_from(number("step")?).ok()?)?,
            elapsed: Duration::from_millis(number("elapsed")?),
            began: Duration::from_millis(number("began")?),
            lasts: maybe("lasts")?.map(Duration::from_millis),
            learned: number("learned")?,
            book: number("book")?,
            expected: maybe("expected")?,
            phases: maybe("phases")?.map(Duration::from_millis),
            last_new: Duration::from_millis(number("last_new")?),
            unseen: match number("unseen")? {
                0 => false,
                1 => true,
                _ => return None,
            },
        };
        Some((snapshot, shown))
    }
}

/// The share of the bar shown, which only moves forward.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shown(u16);

impl Shown {
    /// Moves to `reached` thousandths, where that is further on: the
    /// thousandths shown now.
    pub fn reach(&mut self, reached: u16) -> u16 {
        self.0 = self.0.max(reached.min(WHOLE));
        self.0
    }
}

/// `thousandths` of the bar as a whole percentage, rounded down, so only
/// the whole bar reads 100.
pub const fn percent(thousandths: u16) -> u16 {
    thousandths / 10
}

/// `value` in whole milliseconds.
fn millis(value: Duration) -> u64 {
    u64::try_from(value.as_millis()).unwrap_or(u64::MAX)
}

/// `value` rounded up to whole seconds.
fn rounded_up(value: Duration) -> Duration {
    Duration::from_secs(value.as_secs() + u64::from(value.subsec_nanos() > 0))
}

#[cfg(test)]
mod tests;
