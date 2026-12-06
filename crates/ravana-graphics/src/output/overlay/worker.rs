//! The overlay's thread: started at the first press of a panel key, at the
//! lowest priority, run for efficiency on the efficiency cores. While no
//! panel shows it sleeps until a key wakes it. While one shows it wakes
//! four times a second: it reads the presents' moments, gathers the full
//! panel's figures once a second, redraws the counter at each wake and the
//! full panel alone at every other, the counter in the corner and the full
//! panel under it when both show, into the handoff's place once the card is
//! past it, and once a second tells what the panels cost the presenter.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::thread::Thread;
use std::time::{Duration, Instant};

use ravana_sys::font::Letters;

use super::figures::{self, Card, Figures};
use super::frames::Frames;
use super::handoff::{Writer, handoff};
use super::paint::{Look, Picture, Type, paint};
use super::panel::Panel;
use super::ring::Reading;
use super::sheets::{self, Output, Placed, Slot};
use super::status::{History, Sources};
use super::{
    BYTES, COUNTER, LAYER_WANTED, LONGEST, NANOS, OUTPUT, PRESENTS, RING, SHOWING, SPENT, STATUS,
    UPLOADS, status,
};
use crate::host::Host;

/// How long the thread rests between wakes while a panel shows.
const TICK: Duration = Duration::from_millis(250);

/// How often the full panel is drawn again.
const FULL_EVERY: Duration = Duration::from_millis(500);

/// How often the full panel's figures are gathered.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);

/// How often the panels' cost to the presenter is told.
const TELL_EVERY: Duration = Duration::from_secs(1);

/// The plain letters' cell height at the system's plain scale, 96 dots
/// per inch, in pixels.
const LETTER_HEIGHT: u32 = 13;

/// The panels' distance from the output's corner at that scale.
const INSET: u32 = 12;

/// The least letters' cell height a panel is made smaller to, to fit a
/// small output.
const LEAST_HEIGHT: u32 = 8;

/// The thread, once started; none when it could not be.
static THREAD: OnceLock<Option<Thread>> = OnceLock::new();

/// Wakes the overlay's thread, starting it the first time.
pub(super) fn wake() {
    if let Some(thread) = THREAD.get_or_init(start) {
        thread.unpark();
    }
}

/// Starts the thread with the drawing side of a new handoff, the
/// presenter's side left for the presenter to take.
fn start() -> Option<Thread> {
    let (writer, reader) = handoff([Slot::default(), Slot::default(), Slot::default()]);
    super::give_reader(reader);
    let started = std::thread::Builder::new()
        .name("ravana-overlay".into())
        .spawn(move || run(writer));
    match started {
        Ok(handle) => Some(handle.thread().clone()),
        Err(error) => {
            tracing::warn!(target: "host", %error, "the overlay's thread was not started; no panel shows");
            None
        }
    }
}

/// Puts the calling thread at the lowest priority on the efficiency cores,
/// run for efficiency.
fn place() {
    let _ = ravana_sys::cpu::set_current_thread_level(-2);
    if let Ok(sets) = ravana_sys::cpu::efficiency_sets()
        && !sets.is_empty()
    {
        let _ = ravana_sys::cpu::keep_current_thread_on(&sets);
    }
    let _ = ravana_sys::cpu::set_current_thread_eco(true);
}

/// The thread's body.
fn run(writer: Writer<Slot>) {
    place();
    let mut worker = Worker::new(writer);
    loop {
        let showing = SHOWING.load(Ordering::Acquire);
        if showing == 0 {
            worker.hidden();
            std::thread::park();
            continue;
        }
        let woke = Instant::now();
        worker.tick(showing, woke);
        std::thread::park_timeout(TICK.saturating_sub(woke.elapsed()));
    }
}

/// The letters' cell height for a display of `dpi` dots per inch.
fn letter_height(dpi: u32) -> u32 {
    (LETTER_HEIGHT * dpi + 48) / 96
}

/// The panels' inset for a display of `dpi` dots per inch.
fn inset(dpi: u32) -> u32 {
    (INSET * dpi + 48) / 96
}

/// What the thread keeps between wakes.
#[derive(Debug)]
struct Worker {
    /// The drawing side of the handoff.
    writer: Writer<Slot>,
    /// Its reading of the presents' moments, while a panel shows.
    reading: Option<Reading>,
    /// Room for the intervals read.
    intervals: Vec<u32>,
    /// The frames read.
    frames: Frames,
    /// The card, once looked at.
    card: Option<Card>,
    /// The full panel's figures as last gathered, and when.
    figures: (Figures, Option<Instant>),
    /// The full panel's history strips.
    history: History,
    /// When the panels were last drawn, what showed then and the output.
    drawn: Option<(Instant, u32, Output)>,
    /// The letters drawn, with their plain cell height.
    letters: Option<(u32, Type)>,
    /// The pictures drawn into: the counter's and the full panel's.
    pictures: [Picture; 2],
    /// Drawings so far.
    number: u64,
    /// When the cost was last told.
    told: Option<Instant>,
}

impl Worker {
    /// A worker filling `writer`'s places.
    fn new(writer: Writer<Slot>) -> Self {
        Self {
            writer,
            reading: None,
            intervals: Vec::new(),
            frames: Frames::default(),
            card: None,
            figures: (Figures::default(), None),
            history: History::default(),
            drawn: None,
            letters: None,
            pictures: [Picture::default(), Picture::default()],
            number: 0,
            told: None,
        }
    }

    /// No panel shows: the frames, figures and history are forgotten, to
    /// start anew when one shows again.
    fn hidden(&mut self) {
        self.reading = None;
        self.frames.clear();
        self.figures.1 = None;
        self.history = History::default();
        self.drawn = None;
        self.told = None;
    }

    /// A wake at `now` while the panels of `showing` show.
    fn tick(&mut self, showing: u32, now: Instant) {
        let Some(host) = crate::host::host() else {
            return;
        };
        let reading = self.reading.get_or_insert_with(|| Reading::from_now(&RING));
        self.intervals.clear();
        reading.read(&RING, &mut self.intervals);
        self.frames.add(&self.intervals);
        let full = showing & STATUS != 0;
        if full
            && self
                .figures
                .1
                .is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY)
        {
            let card = self.card.get_or_insert_with(|| Card::of(host));
            self.figures = (figures::gather(card, now), Some(now));
        }
        if let Some(output) = Output::from_word(OUTPUT.load(Ordering::Acquire)) {
            let every = if showing & COUNTER == 0 {
                FULL_EVERY
            } else {
                TICK
            };
            let due = self.drawn.is_none_or(|(at, shown, drawn_for)| {
                shown != showing
                    || drawn_for != output
                    || now.saturating_duration_since(at) >= every.saturating_sub(TICK / 4)
            });
            if due && showing & (COUNTER | STATUS) != 0 {
                self.draw(host, showing, output, now);
            }
        }
        if self
            .told
            .is_none_or(|at| now.saturating_duration_since(at) >= TELL_EVERY)
        {
            if self.told.is_some() {
                tell();
            } else {
                take_spent();
            }
            self.told = Some(now);
        }
    }

    /// The panels of `showing` for `output` on `host`: the counter and the
    /// full panel, either absent.
    fn panels(&mut self, host: &Host, showing: u32, output: Output) -> [Option<Panel>; 2] {
        let summary = self.frames.summary();
        let generated = crate::upscale::generation::shown_per_frame();
        let counter = (showing & COUNTER != 0).then(|| status::counter(&summary, generated));
        let full = (showing & STATUS != 0).then(|| {
            self.history.add(&summary, &self.figures.0);
            let card = self.card.get_or_insert_with(|| Card::of(host));
            status::full(Sources {
                summary: &summary,
                generated,
                figures: &self.figures.0,
                machine: &card.machine,
                history: &self.history,
                output: Some(output),
            })
        });
        [counter, full]
    }

    /// Draws the panels of `showing` for `output` on `host` at `now`, the
    /// full panel under the counter when both show, made smaller together
    /// when they do not fit, and hands them over once the card is past the
    /// place they go into.
    fn draw(&mut self, host: &Host, showing: u32, output: Output, now: Instant) {
        let panels = self.panels(host, showing, output);
        let dpi = ravana_sys::window::dpi(crate::output::present::window()).unwrap_or(96);
        let at = inset(dpi);
        let room = (
            output.width.saturating_sub(2 * at),
            output.height.saturating_sub(2 * at),
        );
        let mut height = letter_height(dpi);
        loop {
            let Some(letters) = letters_for(&mut self.letters, height) else {
                return;
            };
            let look = Look::of(letters);
            let sizes = panels
                .each_ref()
                .map(|panel| panel.as_ref().map(|panel| look.size(panel)));
            let (_, (width, tall)) = stack(sizes, at);
            if (width <= room.0 && tall <= room.1) || height <= LEAST_HEIGHT {
                break;
            }
            height = fitted(height, (width, tall), room);
        }
        let Some(letters) = letters_for(&mut self.letters, height) else {
            return;
        };
        let look = Look::of(letters);
        let mut sizes = [None; 2];
        for ((panel, picture), size) in panels.iter().zip(&mut self.pictures).zip(&mut sizes) {
            if let Some(panel) = panel {
                paint(panel, letters, &look, picture);
                *size = Some((picture.width, picture.height));
            }
        }
        let (corners, (width, tall)) = stack(sizes, at);
        if width + 2 * at > output.width || tall + 2 * at > output.height {
            return;
        }
        let slot = self.writer.place();
        if slot.read_until > host.finished() {
            return;
        }
        slot.retired.clear();
        if slot
            .layer
            .as_ref()
            .is_some_and(|layer| layer.output != output)
        {
            slot.layer = None;
        }
        if slot.layer.is_none()
            && LAYER_WANTED.swap(false, Ordering::Relaxed)
            && crate::upscale::generation::running()
        {
            slot.layer = sheets::layer(host.device(), output);
        }
        self.number += 1;
        let placed: Vec<Placed<'_>> = self
            .pictures
            .iter()
            .zip(corners)
            .filter_map(|(picture, corner)| {
                Some(Placed {
                    picture,
                    at: corner?,
                })
            })
            .collect();
        if sheets::fill(slot, host, output, &placed, self.number) {
            self.writer.publish();
            self.drawn = Some((now, showing, output));
        }
    }
}

/// A width and height, or a place's left and top, in pixels.
type Pair = (u32, u32);

/// Where the counter and the full panel go, of `sizes`, either absent,
/// `at` from the output's corner and from each other: the counter in the
/// corner and the full panel under it, or either alone in the corner; and
/// the width and height of the two together.
fn stack(sizes: [Option<Pair>; 2], at: u32) -> ([Option<Pair>; 2], Pair) {
    match sizes {
        [Some(counter), Some(full)] => (
            [Some((at, at)), Some((at, at + counter.1 + at))],
            (counter.0.max(full.0), counter.1 + at + full.1),
        ),
        [Some(only), None] => ([Some((at, at)), None], only),
        [None, Some(only)] => ([None, Some((at, at))], only),
        [None, None] => ([None, None], (0, 0)),
    }
}

/// The letters' cell height that makes a panel of `size` drawn at
/// `height` fit `room`, below `height` and at least [`LEAST_HEIGHT`].
fn fitted(height: u32, size: (u32, u32), room: (u32, u32)) -> u32 {
    let scaled =
        |have: u32, fits: u32| u64::from(height) * u64::from(fits) / u64::from(have.max(1));
    let smaller = scaled(size.0, room.0).min(scaled(size.1, room.1));
    u32::try_from(smaller)
        .unwrap_or(height)
        .min(height - 1)
        .max(LEAST_HEIGHT)
}

/// The letters kept in `kept` at a cell `height` pixels high, drawn the
/// first time and again when the height changes; none when Windows draws
/// none.
fn letters_for(kept: &mut Option<(u32, Type)>, height: u32) -> Option<&Type> {
    if kept.as_ref().is_none_or(|(drawn, _)| *drawn != height) {
        let plain: Letters = ravana_sys::font::monospace(height)?;
        let large = ravana_sys::font::monospace(height * 2)?;
        tracing::info!(target: "host", face = %plain.face, height, "the panels' letters are drawn");
        *kept = Some((height, Type { plain, large }));
    }
    kept.as_ref().map(|(_, letters)| letters)
}

/// What the presenter spent since the last line, the counts starting
/// again: presents, nanoseconds, uploads, bytes and the longest present.
fn take_spent() -> [u64; 5] {
    SPENT
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Tells what the panels cost the presenter over the last second: the
/// presents that drew them, the microseconds a present on average and at
/// the longest, the uploads, and the kilobytes the card copied a present.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's nanoseconds and bytes are far below 2^52"
)]
fn tell() {
    let spent = take_spent();
    let presents = spent[PRESENTS];
    if presents == 0 {
        return;
    }
    let each = |total: u64| total as f64 / presents as f64;
    tracing::info!(
        target: "host",
        presents,
        us_a_present = format_args!("{:.1}", each(spent[NANOS]) / 1_000.0),
        longest_us = format_args!("{:.1}", spent[LONGEST] as f64 / 1_000.0),
        uploads = spent[UPLOADS],
        card_kib_a_present = format_args!("{:.0}", each(spent[BYTES]) / 1_024.0),
        "the panels' cost to the presenter"
    );
}

#[cfg(test)]
mod tests {
    use super::{LEAST_HEIGHT, fitted, inset, letter_height, stack};

    /// The counter stands in the corner and the full panel under it, each
    /// alone in the corner when the other is hidden; the two together take
    /// the room between them.
    #[test]
    fn stacks_the_counter_over_the_panel() {
        let (counter, full) = (Some((150, 40)), Some((400, 900)));
        assert_eq!(
            stack([counter, full], 12),
            ([Some((12, 12)), Some((12, 64))], (400, 952))
        );
        assert_eq!(
            stack([counter, None], 12),
            ([Some((12, 12)), None], (150, 40))
        );
        assert_eq!(
            stack([None, full], 12),
            ([None, Some((12, 12))], (400, 900))
        );
        assert_eq!(stack([None, None], 12), ([None, None], (0, 0)));
    }

    /// Letters and the inset grow with the display's scale; a panel too
    /// large for its room is drawn smaller in proportion, always smaller
    /// than before and never below the least height.
    #[test]
    fn sizes_letters_to_fit() {
        assert_eq!((letter_height(96), inset(96)), (13, 12));
        assert_eq!((letter_height(144), inset(144)), (20, 18));
        assert_eq!(fitted(13, (400, 800), (1_000, 600)), 9);
        assert_eq!(fitted(13, (400, 800), (1_000, 790)), 12);
        assert_eq!(fitted(13, (900, 300), (600, 1_000)), 8);
        assert_eq!(fitted(9, (400, 2_000), (1_000, 100)), LEAST_HEIGHT);
    }
}
