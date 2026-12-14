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
//! and the panels shrink together until all fit the output beside each
//! other, the menu with them, the extended figures folded into two columns
//! before the letters would shrink below the size the full panel gets
//! alone; at ten points and below they are narrowed,
//! folded and shortened as the fit module says, down to the least the
//! letters are ever drawn at, and only an output too small even then cuts
//! off what does not fit. While the settings menu shows, each press wakes
//! the thread, which does it and draws the menu again with the panels'
//! letters when it changed, trying again soon while the place it goes into
//! is still read. While the cover over a recording run's picture shows, it
//! reads the recording's progress at each wake and draws the cover again
//! whenever what it says changed.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use ravana_core::overlay::PanelSize;
use ravana_sys::font::{Letters, Weight};

use super::blend::Blender;
use super::covering;
use super::extended;
use super::figures::{self, Card, Figures};
use super::fit::{self, Pair, Plan, Wanted};
use super::frames::Frames;
use super::handoff::{Writer, handoff};
use super::menu::Side;
use super::paint::{Look, Picture, cover, paint};
use super::panel::Panel;
use super::pill;
use super::ring::Reading;
use super::sheets::{self, Output, Placed, Slot};
use super::status::{Counter, History, Sources};
use super::told;
use super::{
    BYTES, COUNTER, COVER, EXTENDED, LAYER_WANTED, LONGEST, MENU, NANOS, OUTPUT, PRESENTS, RING,
    SHOWING, SPENT, STATUS, UPLOADS, status,
};
use crate::host::Host;
use crate::pipeline::book::progress;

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
pub(super) const LEAST_HEIGHT: u32 = 12;

/// The most sizes of letters kept drawn.
const KEPT_LETTERS: usize = 32;

/// The thread, once started; none when it could not be.
static THREAD: OnceLock<Option<Thread>> = OnceLock::new();

/// Wakes the overlay's thread, starting it the first time.
pub(super) fn wake() {
    if let Some(thread) = THREAD.get_or_init(start) {
        thread.unpark();
    }
}

/// Whether the thread runs, started the first time.
pub(super) fn running() -> bool {
    THREAD.get_or_init(start).is_some()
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
pub(super) fn letter_height(dpi: u32, size: PanelSize) -> u32 {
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
    /// The letters drawn, each size with its cell height, the newest
    /// first.
    letters: Vec<(u32, Letters)>,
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
    /// The cover last handed over and the output it was drawn for.
    covered: Option<(Panel, Output)>,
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
            letters: Vec::new(),
            pictures: std::array::from_fn(|_| Picture::default()),
            counted: None,
            blender: None,
            menu: Side::new(),
            covered: None,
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
        self.covered = None;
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
        let figures_shown = showing & (STATUS | EXTENDED) != 0;
        if figures_shown
            && self
                .figures
                .1
                .is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY)
        {
            let card = self.card.get_or_insert_with(|| Card::of(host));
            self.figures = (figures::gather(card, now), Some(now));
        }
        if figures_shown
            && self
                .extended
                .1
                .is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY)
        {
            let gathered = extended::Figures {
                second: figures::extended_second(),
                line: figures::extended_line(),
                read: self.read_speed(now),
                lists: figures::lists(),
                memory: figures::memory(),
                video: self.figures.0.video,
                busy: self.figures.0.busy,
                frame: None,
                told: told::gather(),
                screen: super::screen::told(),
                output: output.map(|output| (output.width, output.height)),
                card_state: self.figures.0.card_state,
                reflex: crate::reflex::shown(),
            };
            self.extended = (gathered, Some(now));
        }
        if let Some(output) = output {
            if showing & COVER != 0 {
                self.draw_cover(host, output, now);
            } else {
                self.draw_when_due(host, showing, output, now);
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

    /// Draws the panels of `showing` for `output` on `host` at `now` when
    /// they are due: when what shows or the output changed, the menu owes a
    /// drawing, or, for the counter and the larger panels, their time to
    /// be drawn again came.
    fn draw_when_due(&mut self, host: &Host, showing: u32, output: Output, now: Instant) {
        let every = if showing & COUNTER == 0 {
            FULL_EVERY
        } else {
            TICK
        };
        let panels = showing & (COUNTER | STATUS | EXTENDED) != 0;
        let due = self.drawn.is_none_or(|(at, shown, drawn_for)| {
            shown != showing
                || drawn_for != output
                || (panels && now.saturating_duration_since(at) >= every.saturating_sub(TICK / 4))
        }) || self.menu.owed();
        if due {
            self.draw(host, showing, output, now);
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
    /// the full panel and the extended figures, any absent; the extended
    /// figures leave out what the full panel shows beside them, and read the
    /// frame time it reads. With the extended figures alone, the full panel
    /// as it would be drawn too, its size measuring theirs.
    fn panels(
        &mut self,
        host: &Host,
        showing: u32,
        output: Output,
    ) -> (Option<Counter>, [Option<Panel>; 2], Option<Panel>) {
        let summary = self.frames.summary();
        let generated = crate::upscale::shown_per_frame();
        let counter = (showing & COUNTER != 0).then(|| {
            let setting = crate::effective::effective().frame_generation.runs;
            status::counter(&summary, generated, setting)
        });
        let built = (showing & (STATUS | EXTENDED) != 0).then(|| {
            if showing & STATUS != 0 {
                self.history.add(&summary, &self.figures.0);
            }
            let card = self.card.get_or_insert_with(|| Card::of(host));
            status::full(Sources {
                summary: &summary,
                figures: &self.figures.0,
                machine: &card.machine,
                history: &self.history,
                output: Some(output),
                second: self.extended.0.second.as_ref(),
                lists: self.extended.0.lists,
                relay: self.extended.0.told.relay.map(|relay| relay.landing),
                gaps: self.extended.0.told.gaps.as_ref(),
                shapes: crate::output::shapes::shapes(),
                applied: status::Applied::now(),
            })
        });
        let (full, measured) = if showing & STATUS != 0 {
            (built, None)
        } else {
            (None, built)
        };
        let more = (showing & EXTENDED != 0).then(|| {
            let beside = full.as_ref().map_or_default(status::facts);
            let figures = extended::Figures {
                frame: summary.rate.map(|(_, mean)| mean),
                ..self.extended.0.clone()
            };
            extended::panel(&figures, &beside)
        });
        (counter, [full, more], measured)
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

    /// Draws the panels of `showing` for `output` on `host` at `now` as
    /// the fit module places them, the letters as large as lets all fit,
    /// and hands them over once the card is past the place they go into.
    fn draw(&mut self, host: &Host, showing: u32, output: Output, now: Instant) {
        let (counter, panels, measured) = self.panels(host, showing, output);
        let blender = if counter.is_some() {
            self.blender(host, output)
        } else {
            None
        };
        let counter = counter.filter(|_| blender.is_some());
        let dpi = super::dpi();
        let start = letter_height(dpi, super::panel_size());
        let readable = least_height(dpi).min(start);
        let drawn_pill = match &counter {
            Some(counter) => {
                let Some(size) = self.pill(counter, start) else {
                    return;
                };
                Some((size, start))
            }
            None => None,
        };
        let menu = (showing & MENU != 0).then(|| self.menu.columns());
        let Some((height, plan)) = choose_panels(
            &mut self.letters,
            (output, start, readable),
            drawn_pill,
            [&panels[0], &panels[1], &measured],
            menu,
        ) else {
            return;
        };
        if let Some(counter) = &counter
            && self.pill(counter, height).is_none()
        {
            return;
        }
        let Some(letters) = letters_for(&mut self.letters, height) else {
            return;
        };
        let look = Look::of(letters);
        let at = inset(height);
        let mut corners = plan.corners;
        corners[0] = counter.as_ref().map(|_| (at, at));
        for (panel, picture) in [&plan.full, &plan.more]
            .into_iter()
            .zip(&mut self.pictures[1..3])
        {
            if let Some(panel) = panel {
                paint(panel, letters, &look, picture);
            }
        }
        if let Some(most) = plan.menu {
            let picture = &mut self.pictures[3];
            let (width, _) = self.menu.paint(output, (letters, &look), at, most, picture);
            corners[3] = Some((fit::menu_left(output.width, at, plan.right, width), at));
        }
        cut_to(output, at, &mut corners, &mut self.pictures);
        let menu = corners[3];
        if let Some(corner) = menu {
            self.menu.placed(corner);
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
        if sheets::fill(slot, host, output, &placed, (self.number, blender.as_ref())) {
            self.writer.publish();
            self.drawn = Some((now, showing, output));
            if menu.is_some() {
                self.menu.handed();
            }
        }
    }
}

impl Worker {
    /// Draws the cover over the whole of `output` for the presenter, at
    /// `now`, alone, when what it says changed since it was last handed
    /// over: the panels' ground with [`covering::panel`] of the recording's
    /// progress now in its middle, in letters as large as
    /// [`covering::height`] gives.
    fn draw_cover(&mut self, host: &Host, output: Output, now: Instant) {
        let recording = progress::snapshot();
        let panel = covering::panel(&recording, progress::shown(&recording));
        if self
            .covered
            .as_ref()
            .is_some_and(|(drawn, drawn_for)| *drawn == panel && *drawn_for == output)
        {
            return;
        }
        let sizes = (super::dpi(), super::panel_size());
        let Some(height) = covering::height(&mut self.letters, sizes, &panel, output) else {
            return;
        };
        let Some(letters) = letters_for(&mut self.letters, height) else {
            return;
        };
        let look = Look::of(letters);
        let [_, card, sheet, _] = &mut self.pictures;
        paint(&panel, letters, &look, card);
        cover(card, (output.width, output.height), sheet);
        let slot = self.writer.place();
        if slot.read_until > host.finished() {
            return;
        }
        slot.retired.clear();
        slot.layer = None;
        self.number += 1;
        let placed = [Placed {
            picture: &self.pictures[2],
            at: (0, 0),
        }];
        if sheets::fill(slot, host, output, &placed, (self.number, None)) {
            self.writer.publish();
            self.drawn = Some((now, COVER, output));
            self.covered = Some((panel, output));
        }
    }
}

/// The friendly letters' cell height of the counter's pill for rows'
/// letters `height` pixels high: a third larger.
const fn pill_height(height: u32) -> u32 {
    height * 4 / 3
}

/// `bytes` in megabytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's bytes read are far below 2^52"
)]
fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 20)
}

/// `size` drawn at letters `from` pixels high as large again at letters
/// `to` high, rounded up.
fn scaled(size: Pair, from: u32, to: u32) -> Pair {
    let grown = |length: u32| {
        let from = u64::from(from.max(1));
        u32::try_from((u64::from(length) * u64::from(to)).div_ceil(from)).unwrap_or(u32::MAX)
    };
    (grown(size.0), grown(size.1))
}

/// The letters' height and the plan for the panels `full` and `more`, the
/// counter's pill `counted` at the height it was drawn at, and the menu
/// `menu` letters across, in `output`, the letters drawn into `kept`: the
/// largest height from `start` down at which all fit whole; squeezed at
/// and below `readable`, the height down to three quarters of it that
/// loses the fewest lines, the larger of two that lose as many; below that
/// the first at which all fit; at [`LEAST_HEIGHT`] the nearest plan when
/// none does; none when Windows draws no letters.
fn choose(
    kept: &mut Vec<(u32, Letters)>,
    (output, start, readable): (Output, u32, u32),
    counted: Option<(Pair, u32)>,
    (full, more): (Option<&Panel>, Option<&Panel>),
    menu: Option<usize>,
) -> Option<(u32, Plan)> {
    let lines = |full: Option<&Panel>, more: Option<&Panel>| {
        full.map_or(0, |panel| panel.lines.len()) + more.map_or(0, |panel| panel.lines.len())
    };
    let built = lines(full, more);
    let floor = (readable * 3 / 4).max(LEAST_HEIGHT);
    let mut best: Option<(usize, u32, Plan)> = None;
    let mut height = start.max(LEAST_HEIGHT);
    loop {
        let look = Look::of(letters_for(kept, height)?);
        let wanted = Wanted {
            counter: counted.map(|(size, drawn)| scaled(size, drawn, height)),
            full,
            more,
            menu,
        };
        let room = (output.width, output.height);
        let plan = fit::plan(room, inset(height), &look, &wanted, height <= readable);
        if plan.fits {
            let lost = built.saturating_sub(lines(plan.full.as_ref(), plan.more.as_ref()));
            if lost == 0 {
                return Some((height, plan));
            }
            if best.as_ref().is_none_or(|(least, _, _)| lost < *least) {
                best = Some((lost, height, plan));
            }
            if height <= floor {
                break;
            }
        } else if height <= LEAST_HEIGHT {
            return Some(best.map_or((height, plan), |(_, chosen, kept_plan)| (chosen, kept_plan)));
        }
        height -= 1;
    }
    best.map(|(_, chosen, plan)| (chosen, plan))
}

/// The letters' height and the plan for the full panel, the extended
/// figures and the menu as [`choose_folding`] gives them, the extended
/// figures folding before the letters would shrink below the size the full
/// panel, shown or else `measured`, gets alone: of `panels`, the full panel,
/// the extended figures and the full panel measured.
fn choose_panels(
    kept: &mut Vec<(u32, Letters)>,
    sizes: (Output, u32, u32),
    counted: Option<(Pair, u32)>,
    [full, more, measured]: [&Option<Panel>; 3],
    menu: Option<usize>,
) -> Option<(u32, Plan)> {
    let fold_at = more.as_ref().map_or(sizes.1, |_| {
        fold_height(kept, sizes, counted, full.as_ref().or(measured.as_ref()))
    });
    choose_folding(
        kept,
        sizes,
        counted,
        (full.as_ref(), more.as_ref()),
        (menu, fold_at),
    )
}

/// The letters' height the full panel `full` gets alone in `output`, the
/// counter's pill `counted` above it, as [`choose`] gives it, below which
/// the extended figures fold rather than shrink; `start` without one.
fn fold_height(
    kept: &mut Vec<(u32, Letters)>,
    (output, start, readable): (Output, u32, u32),
    counted: Option<(Pair, u32)>,
    full: Option<&Panel>,
) -> u32 {
    full.and_then(|full| {
        choose(
            kept,
            (output, start, readable),
            counted,
            (Some(full), None),
            None,
        )
    })
    .map_or(start, |(height, _)| height)
}

/// The letters' height and the plan for the panels `full` and `more`, the
/// counter's pill `counted` at the height it was drawn at, and the menu
/// `menu` letters across, in `output`, the letters drawn into `kept`, as
/// [`choose`] gives them with the extended figures `more` folded into two
/// columns before the letters would shrink below `fold_at`: the largest
/// height from `start` down to `fold_at` at which all fit whole as built,
/// else the largest there at which they fit with the extended figures
/// folded, else as [`choose`] gives; none when Windows draws no letters.
fn choose_folding(
    kept: &mut Vec<(u32, Letters)>,
    (output, start, readable): (Output, u32, u32),
    counted: Option<(Pair, u32)>,
    (full, more): (Option<&Panel>, Option<&Panel>),
    (menu, fold_at): (Option<usize>, u32),
) -> Option<(u32, Plan)> {
    if let Some(more) = more {
        let top = start.max(LEAST_HEIGHT);
        for folding in [false, true] {
            for height in (fold_at.clamp(LEAST_HEIGHT, top)..=top).rev() {
                let look = Look::of(letters_for(kept, height)?);
                let folded = folding.then(|| look.folded(more));
                let wanted = Wanted {
                    counter: counted.map(|(size, drawn)| scaled(size, drawn, height)),
                    full,
                    more: Some(folded.as_ref().unwrap_or(more)),
                    menu,
                };
                let room = (output.width, output.height);
                let plan = fit::plan(room, inset(height), &look, &wanted, false);
                if plan.fits {
                    return Some((height, plan));
                }
            }
        }
    }
    choose(kept, (output, start, readable), counted, (full, more), menu)
}

/// Cuts each of `pictures` placed at `corners` to what of it fits `output`
/// `at` from its edges, letting go of the place of one with nothing left:
/// only on an output too small for anything else.
fn cut_to(output: Output, at: u32, corners: &mut [Option<Pair>; 4], pictures: &mut [Picture]) {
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

/// The letters kept in `kept` for letters a cell `height` pixels high, in
/// the heavier cut, drawn the first time each height is asked for, the
/// oldest let go past [`KEPT_LETTERS`] sizes; none when Windows draws none.
pub(super) fn letters_for(kept: &mut Vec<(u32, Letters)>, height: u32) -> Option<&Letters> {
    match kept.iter().position(|(drawn, _)| *drawn == height) {
        Some(0) => {}
        Some(at) => {
            let found = kept.remove(at);
            kept.insert(0, found);
        }
        None => {
            let letters = ravana_sys::font::monospace(height, Weight::Heavy)?;
            tracing::info!(target: "host", face = %letters.face, height, "the panels' letters are drawn");
            kept.insert(0, (height, letters));
            kept.truncate(KEPT_LETTERS);
        }
    }
    kept.first().map(|(_, letters)| letters)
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

    use std::path::PathBuf;
    use std::time::Instant;

    use ravana_core::graphics::FrameGeneration;

    use super::{
        LEAST_HEIGHT, choose_folding, cut_to, fold_height, inset, least_height, letter_height,
        letters_for, pill_height, scaled,
    };
    use crate::output::overlay::fit::{self, Pair};
    use crate::output::overlay::menu::Side;
    use crate::output::overlay::paint::{Look, Picture, paint};
    use crate::output::overlay::sheets::Output;
    use crate::output::overlay::{pill, scenes, status};

    /// The outputs the panels are previewed on: the user's own panel, a
    /// 21:9 and a 32:9 display, and a small one.
    const PREVIEWED: [(u32, u32); 4] =
        [(2_560, 1_600), (3_440, 1_440), (5_120, 1_440), (1_280, 720)];

    /// The rows' letters follow the display's scale: thirteen points at
    /// the medium size, 30 pixels at 175 per cent, 26 at 150 and 17 at
    /// 100, smaller for the small size and larger for the large; the least
    /// readable is ten points; the inset follows the letters; a size drawn
    /// at one height grows with it, rounded up.
    #[test]
    fn sizes_letters() {
        assert_eq!(letter_height(168, PanelSize::Medium), 30);
        assert_eq!(letter_height(144, PanelSize::Medium), 26);
        assert_eq!(letter_height(96, PanelSize::Medium), 17);
        assert_eq!(letter_height(168, PanelSize::Small), 26);
        assert_eq!(letter_height(168, PanelSize::Large), 36);
        assert_eq!(letter_height(24, PanelSize::Small), LEAST_HEIGHT);
        assert_eq!((least_height(168), least_height(72)), (23, LEAST_HEIGHT));
        assert_eq!((inset(20), inset(30)), (16, 24));
        assert_eq!(scaled((150, 40), 30, 15), (75, 20));
        assert_eq!(scaled((151, 41), 30, 15), (76, 21));
    }

    /// The rectangles of what `plan` places at letters `height` high, the
    /// counter `counter` drawn at 30: left, top, right and bottom.
    fn rectangles(
        plan: &fit::Plan,
        look: &Look,
        (room, at): (Pair, u32),
        counter: Option<Pair>,
    ) -> Vec<[u32; 4]> {
        let menu = plan.menu.map(|columns| {
            let across = u32::try_from(columns).unwrap() * look.advance() + 2 * look.margin();
            (across, room.1 - 2 * at)
        });
        let sizes = [
            counter,
            plan.full.as_ref().map(|panel| look.size(panel)),
            plan.more.as_ref().map(|panel| look.size(panel)),
            menu,
        ];
        plan.corners
            .iter()
            .zip(sizes)
            .filter_map(|(corner, size)| {
                let ((left, top), (wide, tall)) = ((*corner)?, size?);
                Some([left, top, left + wide, top + tall])
            })
            .collect()
    }

    /// Every panel fits every output whole, alone and with the others, at
    /// every size the settings file offers, at the user's display's scale,
    /// at a laptop's and at a desktop's: 2560 by 1600, 32:9's 5120 by 1440,
    /// 21:9's 3440 by 1440 and 2560 by 1080, 1920 by 1080, 1280 by 800,
    /// 1280 by 720 and 960 by 540, each inside the output, none
    /// over another, nothing cut off, with every figure the panels show
    /// filled in, the extended figures beside the full panel leaving out
    /// what it shows; on 2560 by 1600 at 168 dots per inch and the medium
    /// size all fit with every line, the full panel unfolded; and on 2560
    /// by 1600, without the menu, the extended figures fold rather than
    /// have their letters shrink below the size the full panel gets alone.
    #[test]
    fn fits_every_output() {
        let mut kept = Vec::new();
        let alone = scenes::more();
        let outputs = [
            (2_560, 1_600),
            (5_120, 1_440),
            (3_440, 1_440),
            (2_560, 1_080),
            (1_920, 1_080),
            (1_280, 800),
            (1_280, 720),
            (960, 540),
        ];
        for (width, height) in outputs {
            let output = Output {
                width,
                height,
                format: 28,
            };
            let full = scenes::full(output);
            let beside = scenes::more_beside(&status::facts(&full));
            for (dpi, size) in [168, 144, 96]
                .into_iter()
                .flat_map(|dpi| PanelSize::ALL.map(|size| (dpi, size)))
            {
                let start = letter_height(dpi, size);
                let readable = least_height(dpi).min(start);
                for set in 1_u8..16 {
                    let counter = (set & 1 != 0).then_some(((150, 40), 30));
                    let more = if set & 2 == 0 { &alone } else { &beside };
                    let panels = (
                        (set & 2 != 0).then_some(&full),
                        (set & 4 != 0).then_some(more),
                    );
                    let menu = (set & 8 != 0).then_some(72);
                    let fold_at =
                        fold_height(&mut kept, (output, start, readable), counter, Some(&full));
                    let (letters, plan) = choose_folding(
                        &mut kept,
                        (output, start, readable),
                        counter,
                        panels,
                        (menu, fold_at),
                    )
                    .unwrap();
                    let at = inset(letters);
                    let look = Look::of(letters_for(&mut kept, letters).unwrap());
                    let case = format!("{width}x{height} at {dpi} dpi, {size:?}, set {set}");
                    assert!(plan.fits, "{case}");
                    let counter = counter.map(|(size, drawn)| scaled(size, drawn, letters));
                    let placed = rectangles(&plan, &look, ((width, height), at), counter);
                    for (index, rect) in placed.iter().enumerate() {
                        assert!(
                            rect[0] >= at
                                && rect[1] >= at
                                && rect[2] + at <= width
                                && rect[3] + at <= height,
                            "{case}: {rect:?}"
                        );
                        for other in &placed[index + 1..] {
                            let apart = rect[2] <= other[0]
                                || other[2] <= rect[0]
                                || rect[3] <= other[1]
                                || other[3] <= rect[1];
                            assert!(apart, "{case}: {rect:?} {other:?}");
                        }
                    }
                    if (width, height, dpi, size) == (2_560, 1_600, 168, PanelSize::Medium) {
                        for (panel, built) in [(&plan.full, &full), (&plan.more, more)] {
                            if let Some(panel) = panel {
                                assert_eq!(panel.lines.len(), built.lines.len(), "{case}");
                            }
                        }
                        assert!(
                            plan.full.as_ref().is_none_or(|full| full.fold == 0),
                            "{case}"
                        );
                    }
                    if (width, height) == (2_560, 1_600) && set & 4 != 0 && set & 8 == 0 {
                        assert!(letters >= fold_at, "{case}: {letters} under {fold_at}");
                    }
                }
            }
        }
    }

    /// The dots an inch the previews are drawn at: those
    /// `RAVANA_PREVIEW_DPI` names, else 144, 150 per cent.
    fn preview_dpi() -> u32 {
        std::env::var("RAVANA_PREVIEW_DPI")
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(144)
    }

    /// The four panels as each output of [`PREVIEWED`] shows them, for a
    /// look by eye: with `RAVANA_PREVIEW_DIR` set, each is written there as
    /// `panels-<width>x<height>.png`, the counter, the full panel, the
    /// extended figures beside it and the settings menu at their places
    /// over black, at 150 per cent, or the dots an inch `RAVANA_PREVIEW_DPI`
    /// names (168 for 175 per cent), and the medium size, every one inside
    /// the output and none over another.
    #[test]
    fn previews_the_panels() {
        let Some(folder) = std::env::var_os("RAVANA_PREVIEW_DIR").map(PathBuf::from) else {
            return;
        };
        let dpi = preview_dpi();
        let mut kept = Vec::new();
        let start = letter_height(dpi, PanelSize::Medium);
        let readable = least_height(dpi).min(start);
        for (width, height) in PREVIEWED {
            let output = Output {
                width,
                height,
                format: 28,
            };
            let full = scenes::full(output);
            let beside = scenes::more_beside(&status::facts(&full));
            let counter = status::counter(&scenes::summary(), Some(2.0), FrameGeneration::Dlss2x);
            let mut pictures: [Picture; 4] = Default::default();
            assert!(pill::paint(
                &counter.pieces,
                counter.dot,
                pill_height(start),
                &mut pictures[0]
            ));
            let pill_size = Some(((pictures[0].width, pictures[0].height), start));
            let mut menu = Side::new();
            assert!(menu.wake(&scenes::machine(), Some(output), Instant::now()));
            let fold_at = fold_height(&mut kept, (output, start, readable), pill_size, Some(&full));
            let (letters, plan) = choose_folding(
                &mut kept,
                (output, start, readable),
                pill_size,
                (Some(&full), Some(&beside)),
                (Some(menu.columns()), fold_at),
            )
            .unwrap();
            assert!(plan.fits, "{width}x{height}");
            assert!(pill::paint(
                &counter.pieces,
                counter.dot,
                pill_height(letters),
                &mut pictures[0]
            ));
            let at = inset(letters);
            let glyphs = letters_for(&mut kept, letters).unwrap();
            let look = Look::of(glyphs);
            let mut corners = plan.corners;
            corners[0] = Some((at, at));
            for (panel, picture) in [&plan.full, &plan.more]
                .into_iter()
                .zip(&mut pictures[1..3])
            {
                if let Some(panel) = panel {
                    paint(panel, glyphs, &look, picture);
                }
            }
            if let Some(most) = plan.menu {
                let (wide, _) = menu.paint(output, (glyphs, &look), at, most, &mut pictures[3]);
                corners[3] = Some((fit::menu_left(width, at, plan.right, wide), at));
            }
            cut_to(output, at, &mut corners, &mut pictures);
            let placed: Vec<[u32; 4]> = pictures
                .iter()
                .zip(corners)
                .filter_map(|(picture, corner)| {
                    let (left, top) = corner?;
                    Some([left, top, left + picture.width, top + picture.height])
                })
                .collect();
            assert_eq!(placed.len(), 4, "{width}x{height}");
            for (index, rect) in placed.iter().enumerate() {
                assert!(
                    rect[2] <= width && rect[3] <= height,
                    "{width}x{height}: {rect:?}"
                );
                for other in &placed[index + 1..] {
                    let apart = rect[2] <= other[0]
                        || other[2] <= rect[0]
                        || rect[3] <= other[1]
                        || other[3] <= rect[1];
                    assert!(apart, "{width}x{height}: {rect:?} {other:?}");
                }
            }
            let mut rgb = vec![0_u8; usize::try_from(width * height * 3).unwrap()];
            for (picture, corner) in pictures.iter().zip(corners) {
                let Some((left, top)) = corner else {
                    continue;
                };
                for row in 0..picture.height {
                    for column in 0..picture.width {
                        let from = usize::try_from(row * picture.width + column).unwrap();
                        let to =
                            usize::try_from(((top + row) * width + left + column) * 3).unwrap();
                        rgb[to..to + 3].copy_from_slice(&picture.pixels[from]);
                    }
                }
            }
            let png = crate::output::capture::pixels::png(width, height, &rgb);
            std::fs::write(folder.join(format!("panels-{width}x{height}.png")), png).unwrap();
        }
    }
}
