//! The overlay's thread: started at the first press of a panel key, at the
//! lowest priority, run for efficiency on the efficiency cores. While no
//! panel shows it sleeps until a key wakes it. While one shows it wakes
//! four times a second: it reads the presents' moments, gathers the full
//! panel's figures and the extended figures once a second, redraws the
//! counter at each wake and the larger panels alone at every other, the
//! counter in the corner, the full panel under it and the extended figures
//! beside it, into the handoff's place once the card is past it, and once
//! a second tells what the panels cost the presenter. The
//! counter is a pill drawn again only when its text changes, laid over the
//! picture with a program made here once for the output's format. The
//! letters' size follows the display's scale, as text there does: thirteen
//! points at the medium size, smaller or larger as the settings file says,
//! and the panels shrink together to fit the output, never below ten
//! points; on an output too small even then, what does not fit is cut off
//! at the bottom and the right. While the settings menu shows, each press
//! wakes the thread, which does it and draws the menu again with the
//! panels' letters, at the top in the middle of the output, when it
//! changed, trying again soon while the place it goes into is still read.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use ravana_core::overlay::PanelSize;
use ravana_sys::font::{Letters, Weight};

use super::blend::Blender;
use super::extended;
use super::figures::{self, Card, Figures};
use super::frames::Frames;
use super::handoff::{Writer, handoff};
use super::menu::Side;
use super::paint::{Look, Picture, paint};
use super::panel::Panel;
use super::pill;
use super::ring::Reading;
use super::sheets::{self, Output, Placed, Slot};
use super::status::{Counter, History, Sources};
use super::{
    BYTES, COUNTER, EXTENDED, LAYER_WANTED, LONGEST, MENU, NANOS, OUTPUT, PRESENTS, RING, SHOWING,
    SPENT, STATUS, UPLOADS, status,
};
use crate::host::Host;

/// How long the thread rests between wakes while a panel shows.
const TICK: Duration = Duration::from_millis(250);

/// How long it rests while a drawing of the menu is owed.
const HURRY: Duration = Duration::from_millis(10);

/// How often the full panel is drawn again.
const FULL_EVERY: Duration = Duration::from_millis(500);

/// How often the full panel's figures are gathered.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);

/// How often the panels' cost to the presenter is told.
const TELL_EVERY: Duration = Duration::from_secs(1);

/// The rows' letters' cell height at the medium size, in points at the
/// display's scale: thirteen, text of about eleven points, some 30 pixels
/// on a display at 175 per cent.
const ROW_POINTS: u32 = 13;

/// The least the rows' letters are made when the panels shrink to fit, in
/// points at the display's scale.
const LEAST_POINTS: u32 = 10;

/// The fewest pixels the letters are ever drawn at.
const LEAST_HEIGHT: u32 = 12;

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
        let rest = if worker.menu.owed() { HURRY } else { TICK };
        std::thread::park_timeout(rest.saturating_sub(woke.elapsed()));
    }
}

/// The rows' letters' cell height on a display drawn at `dpi` dots per
/// inch for panels of `size`, at least [`LEAST_HEIGHT`].
fn letter_height(dpi: u32, size: PanelSize) -> u32 {
    let points = ROW_POINTS * dpi * size.twentieths();
    ((points + 720) / 1_440).max(LEAST_HEIGHT)
}

/// The least the rows' letters are made on a display drawn at `dpi` dots
/// per inch, at least [`LEAST_HEIGHT`].
fn least_height(dpi: u32) -> u32 {
    ((LEAST_POINTS * dpi + 36) / 72).max(LEAST_HEIGHT)
}

/// The panels' distance from the output's corner and from each other for
/// letters a cell `height` pixels high.
fn inset(height: u32) -> u32 {
    (height * 4 / 5).max(2)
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
    /// The extended figures as last gathered, and when.
    extended: (extended::Figures, Option<Instant>),
    /// The bytes the process had read at the last look, and when.
    disk: Option<(Instant, u64)>,
    /// When the panels were last drawn, what showed then and the output.
    drawn: Option<(Instant, u32, Output)>,
    /// The letters drawn, with their cell height.
    letters: Option<(u32, Letters)>,
    /// The pictures drawn into: the counter's, the full panel's, the
    /// extended figures' and the menu's.
    pictures: [Picture; 4],
    /// The counter's line the counter's picture holds, and the height of
    /// the letters it was drawn at.
    counted: Option<(Counter, u32)>,
    /// The program covered panels are laid with, for the output's format,
    /// or that it could not be made for it.
    blender: Option<Result<Arc<Blender>, u32>>,
    /// The settings menu's side.
    menu: Side,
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
            extended: (extended::Figures::default(), None),
            disk: None,
            drawn: None,
            letters: None,
            pictures: std::array::from_fn(|_| Picture::default()),
            counted: None,
            blender: None,
            menu: Side::new(),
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
        self.extended.1 = None;
        self.disk = None;
        self.drawn = None;
        self.told = None;
        self.menu.closed();
    }

    /// A wake at `now` while the panels of `showing` show.
    fn tick(&mut self, showing: u32, now: Instant) {
        let Some(host) = crate::host::host() else {
            return;
        };
        let output = Output::from_word(OUTPUT.load(Ordering::Acquire));
        let showing = if showing & MENU == 0 {
            self.menu.closed();
            showing
        } else {
            let card = self.card.get_or_insert_with(|| Card::of(host));
            if self.menu.wake(&card.machine, output, now) {
                showing
            } else {
                SHOWING.load(Ordering::Acquire)
            }
        };
        if showing == 0 {
            return;
        }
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
        if showing & EXTENDED != 0
            && self
                .extended
                .1
                .is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY)
        {
            let gathered = extended::Figures {
                second: figures::extended_second(),
                line: figures::extended_line(),
                read: self.read_speed(now),
            };
            self.extended = (gathered, Some(now));
        }
        if let Some(output) = output {
            let every = if showing & COUNTER == 0 {
                FULL_EVERY
            } else {
                TICK
            };
            let panels = showing & (COUNTER | STATUS | EXTENDED) != 0;
            let due = self.drawn.is_none_or(|(at, shown, drawn_for)| {
                shown != showing
                    || drawn_for != output
                    || (panels
                        && now.saturating_duration_since(at) >= every.saturating_sub(TICK / 4))
            }) || self.menu.owed();
            if due {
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

    /// The megabytes a second the process read since the last look, at
    /// `now`; none at the first.
    fn read_speed(&mut self, now: Instant) -> Option<f64> {
        let read = ravana_sys::process::own_io()?.read;
        let (then, before) = self.disk.replace((now, read))?;
        let seconds = now.saturating_duration_since(then).as_secs_f64();
        (seconds > 0.0).then(|| megabytes(read.saturating_sub(before)) / seconds)
    }

    /// The panels of `showing` for `output` on `host`: the counter's line,
    /// the full panel and the extended figures, any absent.
    fn panels(
        &mut self,
        host: &Host,
        showing: u32,
        output: Output,
    ) -> (Option<Counter>, [Option<Panel>; 2]) {
        let summary = self.frames.summary();
        let generated = crate::upscale::generation::shown_per_frame();
        let counter = (showing & COUNTER != 0).then(|| {
            let setting = crate::effective::effective().frame_generation.runs;
            status::counter(&summary, generated, setting)
        });
        let full = (showing & STATUS != 0).then(|| {
            self.history.add(&summary, &self.figures.0);
            let card = self.card.get_or_insert_with(|| Card::of(host));
            status::full(Sources {
                summary: &summary,
                figures: &self.figures.0,
                machine: &card.machine,
                history: &self.history,
                output: Some(output),
            })
        });
        let more = (showing & EXTENDED != 0).then(|| extended::panel(&self.extended.0));
        (counter, [full, more])
    }

    /// The counter's pill for `counter` with the rows' letters `height`
    /// high, drawn again only when its line or its height changed: its
    /// width and height; none when Windows draws no text.
    fn pill(&mut self, counter: &Counter, height: u32) -> Option<(u32, u32)> {
        let kept = self
            .counted
            .as_ref()
            .is_some_and(|(line, at)| line == counter && *at == height);
        if !kept {
            let picture = &mut self.pictures[0];
            if !pill::paint(&counter.pieces, counter.dot, pill_height(height), picture) {
                self.counted = None;
                return None;
            }
            self.counted = Some((counter.clone(), height));
        }
        Some((self.pictures[0].width, self.pictures[0].height))
    }

    /// The program covered panels are laid with on `host` for `output`,
    /// made the first time and again for another format; none when it
    /// cannot be made, said once a format.
    fn blender(&mut self, host: &Host, output: Output) -> Option<Arc<Blender>> {
        let made = match &self.blender {
            Some(Ok(blender)) if blender.format() == output.format => {
                return Some(Arc::clone(blender));
            }
            Some(Err(format)) if *format == output.format => return None,
            _ => Blender::new(host.device(), output.format),
        };
        match made {
            Ok(blender) => {
                let blender = Arc::new(blender);
                self.blender = Some(Ok(Arc::clone(&blender)));
                Some(blender)
            }
            Err(error) => {
                tracing::warn!(target: "host", %error, format = output.format, "the covered panels' program was not made; the counter does not show");
                self.blender = Some(Err(output.format));
                None
            }
        }
    }

    /// Where the menu's picture goes in `output` when it `shows`: painted
    /// again with the panels' letters when it changed, `at` from the top
    /// and in the middle across, cut to what fits; none when it does not
    /// show or no letters are drawn.
    fn menu_corner(&mut self, shows: bool, output: Output, at: u32) -> Option<(u32, u32)> {
        if !shows {
            return None;
        }
        let (_, letters) = self.letters.as_ref()?;
        let look = Look::of(letters);
        let picture = &mut self.pictures[3];
        let (width, _) = self.menu.paint(output, (letters, &look), at, picture);
        let corner = (output.width.saturating_sub(width) / 2, at);
        picture.crop(
            output.width.saturating_sub(corner.0),
            output.height.saturating_sub(at),
        );
        if picture.width == 0 || picture.height == 0 {
            return None;
        }
        self.menu.placed(corner);
        Some(corner)
    }

    /// Draws the panels of `showing` for `output` on `host` at `now`, the
    /// full panel under the counter and the extended figures beside it,
    /// made smaller together when they do not fit, the menu at the top in
    /// the middle over them, and hands them over once the card is past the
    /// place they go into.
    fn draw(&mut self, host: &Host, showing: u32, output: Output, now: Instant) {
        let (counter, panels) = self.panels(host, showing, output);
        let blender = if counter.is_some() {
            self.blender(host, output)
        } else {
            None
        };
        let counter = counter.filter(|_| blender.is_some());
        let dpi = super::dpi();
        let mut height = letter_height(dpi, super::panel_size());
        let least = least_height(dpi).min(height);
        let sizes = loop {
            let at = inset(height);
            let room = (
                output.width.saturating_sub(2 * at),
                output.height.saturating_sub(2 * at),
            );
            let Some(letters) = letters_for(&mut self.letters, height) else {
                return;
            };
            let look = Look::of(letters);
            let [full_size, more_size] = panels
                .each_ref()
                .map(|panel| panel.as_ref().map(|panel| look.size(panel)));
            let counter_size = match &counter {
                Some(counter) => {
                    let Some(size) = self.pill(counter, height) else {
                        return;
                    };
                    Some(size)
                }
                None => None,
            };
            let sizes = [counter_size, full_size, more_size];
            let (_, (width, tall)) = arrange(sizes, at);
            if (width <= room.0 && tall <= room.1) || height <= least {
                break sizes;
            }
            height = fitted(height, (width, tall), room, least);
        };
        let Some(letters) = letters_for(&mut self.letters, height) else {
            return;
        };
        let look = Look::of(letters);
        for (panel, picture) in panels.iter().zip(&mut self.pictures[1..3]) {
            if let Some(panel) = panel {
                paint(panel, letters, &look, picture);
            }
        }
        let at = inset(height);
        let (mut corners, _) = arrange(sizes, at);
        cut_to(output, at, &mut corners, &mut self.pictures);
        let menu = self.menu_corner(showing & MENU != 0, output, at);
        let corners = [corners[0], corners[1], corners[2], menu];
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
        if sheets::fill(slot, host, output, &placed, (self.number, blender.as_ref())) {
            self.writer.publish();
            self.drawn = Some((now, showing, output));
            if menu.is_some() {
                self.menu.handed();
            }
        }
    }
}

/// The friendly letters' cell height of the counter's pill for rows'
/// letters `height` pixels high: a third larger.
const fn pill_height(height: u32) -> u32 {
    height * 4 / 3
}

/// A width and height, or a place's left and top, in pixels.
type Pair = (u32, u32);

/// `bytes` in megabytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's bytes read are far below 2^52"
)]
fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 20)
}

/// Where the counter, the full panel and the extended figures go, of
/// `sizes`, any absent, `at` from the output's corner and from each other:
/// the counter in the corner, the full panel under it, and the extended
/// figures beside the full panel, or where the full panel would be without
/// it; and the width and height of them together.
fn arrange(sizes: [Option<Pair>; 3], at: u32) -> ([Option<Pair>; 3], Pair) {
    let [counter, full, more] = sizes;
    let below = counter.map_or(at, |counter| at + counter.1 + at);
    let corners = [
        counter.map(|_| (at, at)),
        full.map(|_| (at, below)),
        more.map(|_| full.map_or((at, below), |full| (at + full.0 + at, below))),
    ];
    let (mut width, mut tall) = (0, 0);
    for (corner, size) in corners.iter().zip(sizes) {
        if let (Some((left, top)), Some((wide, high))) = (corner, size) {
            width = width.max(left + wide - at);
            tall = tall.max(top + high - at);
        }
    }
    (corners, (width, tall))
}

/// Cuts each of `pictures` placed at `corners` to what of it fits `output`
/// `at` from its edges, letting go of the place of one with nothing left.
fn cut_to(output: Output, at: u32, corners: &mut [Option<Pair>; 3], pictures: &mut [Picture]) {
    for (corner, picture) in corners.iter_mut().zip(pictures) {
        if let Some((left, top)) = *corner {
            picture.crop(
                output.width.saturating_sub(at + left),
                output.height.saturating_sub(at + top),
            );
            if picture.width == 0 || picture.height == 0 {
                *corner = None;
            }
        }
    }
}

/// The letters' cell height that makes a panel of `size` drawn at
/// `height` fit `room`, below `height` and at least `least`.
fn fitted(height: u32, size: (u32, u32), room: (u32, u32), least: u32) -> u32 {
    let scaled =
        |have: u32, fits: u32| u64::from(height) * u64::from(fits) / u64::from(have.max(1));
    let smaller = scaled(size.0, room.0).min(scaled(size.1, room.1));
    u32::try_from(smaller)
        .unwrap_or(height)
        .min(height - 1)
        .max(least)
}

/// The letters kept in `kept` for letters a cell `height` pixels high, in
/// the heavier cut, drawn the first time and again when the height
/// changes; none when Windows draws none.
fn letters_for(kept: &mut Option<(u32, Letters)>, height: u32) -> Option<&Letters> {
    if kept.as_ref().is_none_or(|(drawn, _)| *drawn != height) {
        let letters = ravana_sys::font::monospace(height, Weight::Heavy)?;
        tracing::info!(target: "host", face = %letters.face, height, "the panels' letters are drawn");
        *kept = Some((height, letters));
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
    use ravana_core::overlay::PanelSize;

    use super::{LEAST_HEIGHT, arrange, fitted, inset, least_height, letter_height};

    /// The counter stands in the corner, the full panel under it and the
    /// extended figures beside the full panel, or under the counter
    /// without it; each alone stands in the corner; together they take the
    /// room between and around them.
    #[test]
    fn places_the_panels() {
        let (counter, full, more) = (Some((150, 40)), Some((400, 900)), Some((380, 700)));
        assert_eq!(
            arrange([counter, full, None], 12),
            ([Some((12, 12)), Some((12, 64)), None], (400, 952))
        );
        assert_eq!(
            arrange([counter, full, more], 12),
            (
                [Some((12, 12)), Some((12, 64)), Some((424, 64))],
                (792, 952)
            )
        );
        assert_eq!(
            arrange([counter, None, more], 12),
            ([Some((12, 12)), None, Some((12, 64))], (380, 752))
        );
        assert_eq!(
            arrange([None, None, more], 12),
            ([None, None, Some((12, 12))], (380, 700))
        );
        assert_eq!(
            arrange([counter, None, None], 12),
            ([Some((12, 12)), None, None], (150, 40))
        );
        assert_eq!(arrange([None; 3], 12), ([None; 3], (0, 0)));
    }

    /// The rows' letters follow the display's scale: thirteen points at
    /// the medium size, 30 pixels at 175 per cent, 26 at 150 and 17 at
    /// 100, smaller for the small size and larger for the large; the inset
    /// follows the letters; a panel too large for its room is drawn
    /// smaller in proportion, always smaller than before and never below
    /// the least for the scale, ten points.
    #[test]
    fn sizes_letters_to_fit() {
        assert_eq!(letter_height(168, PanelSize::Medium), 30);
        assert_eq!(letter_height(144, PanelSize::Medium), 26);
        assert_eq!(letter_height(96, PanelSize::Medium), 17);
        assert_eq!(letter_height(168, PanelSize::Small), 26);
        assert_eq!(letter_height(168, PanelSize::Large), 36);
        assert_eq!(letter_height(24, PanelSize::Small), LEAST_HEIGHT);
        assert_eq!((least_height(168), least_height(72)), (23, LEAST_HEIGHT));
        assert_eq!((inset(20), inset(30)), (16, 24));
        assert_eq!(fitted(30, (800, 1_700), (2_000, 1_500), 23), 26);
        assert_eq!(fitted(30, (800, 1_510), (2_000, 1_500), 23), 29);
        assert_eq!(fitted(30, (800, 3_000), (2_000, 1_000), 23), 23);
    }
}
