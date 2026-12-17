//! The run's panel drawn from models of each phase: every line its width,
//! no taller than the console, only glyphs the console's font has, and the
//! README's sample exactly as drawn; the warm before play inside it, the
//! panel alone in its view and the game's lines folded in the log view L
//! switches to, and the ending a run without the panel prints in its
//! words.

use std::time::Duration;

use ravana_core::panel::{
    COLOURED, Glyphs, LOWEST, NARROWEST, PLAIN, Palette, Surface, Tone, base, bottom, square_glyph,
    stray_glyphs, visible_width,
};
use ravana_core::progress::{Glance, Progress, Spec, Unit};
use ravana_core::relay::{Event, Level, Record, Tick};
use ravana_core::sheet::Row;
use ravana_core::vitals::bucket;

use super::catalogue::{self, KEYS, Meaning};
use super::ending::Ending;
use super::model::{Above, Doing, Header, Lines, Mark, Model, Phase, Sample, Step, Taken, Window};
use super::render::{View, above, above_lines, render};
use super::{Drawn, Options, WIPE};
use crate::guard::WIDEST;
use crate::warm::tests::{Moment, lines_at};
use crate::words::FIX;

/// Bytes in a gibibyte.
const GIB: f64 = 1_073_741_824.0;

/// The rows of a console the whole panel just fits at its own height, its
/// feed of eight rows, as the README draws it.
const ROWS: usize = 29;

/// `gib` gibibytes in bytes.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "test figures"
)]
fn gib(gib: f64) -> u64 {
    (gib * GIB) as u64
}

/// The run's time `seconds` in.
fn at(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds)
}

/// An event `ms` into the game's log.
fn event(ms: u64, level: Level, target: &str, message: &str, fields: &[(&str, &str)]) -> Event {
    Event {
        ms,
        level,
        target: String::from(target),
        message: String::from(message),
        fields: fields
            .iter()
            .map(|&(name, value)| (String::from(name), String::from(value)))
            .collect(),
    }
}

/// The header of the samples.
fn header() -> Header {
    Header {
        build: String::from("1.0.2.1"),
        console: String::from("Xbox Series X"),
        graphics: Some(String::from(
            "NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47",
        )),
        output: String::from("1440p output"),
        log: String::from(r"%LOCALAPPDATA%\Ravana\logs\game-1796057086.log"),
        ..Header::default()
    }
}

/// The PC's figures of the samples, with the game's working set at `game`
/// GiB.
fn figures(game: f64, read: u64) -> Sample {
    Sample {
        total_ram: gib(31.6),
        free_ram: gib(9.6),
        commit_limit: gib(67.6),
        commit_free: gib(21.5),
        game: gib(game),
        game_peak: gib(game + 1.0),
        read,
    }
}

/// Ticks four times a second from `start` to `to` milliseconds of the
/// game, with frames at 30 a second after `first`, and `hitches` of
/// `(second, microseconds)` among them; the card at `card` GiB of 7.0, the
/// pipelines as given, `upload` bytes a second sent to the card and 18 MB a
/// second read from disk.
struct Play {
    /// Milliseconds into the game the ticks start.
    start: u64,
    /// Milliseconds into the game the frames start.
    first: u64,
    /// Milliseconds into the game the ticks stop.
    to: u64,
    /// Long frames: the second they come in and how long they take.
    hitches: Vec<(u64, u64)>,
    /// The card's memory in use, in GiB.
    card: f64,
    /// Pipelines built and waiting.
    pipelines: (u64, u64),
    /// Bytes sent to the card a second.
    upload: u64,
}

/// Feeds `play` to `model`, whose game started at `started` in the run's
/// time, going on from the frames and bytes it has.
fn play(model: &mut Model, started: f64, play: &Play) {
    let mut frames = model.frames.total();
    let mut uploaded = model.uploaded.total;
    let mut read = model.read.total;
    let mut ms = play.start;
    while ms < play.to {
        ms += 250;
        let quarter = ms / 250;
        let second = (ms - 250) / 1000;
        let mut times = Vec::new();
        if ms > play.first {
            let count = if quarter.is_multiple_of(2) { 7 } else { 8 };
            let mut regular = count;
            for &(when, micros) in &play.hitches {
                if when == second && quarter % 4 == 2 {
                    times.push((u16::try_from(bucket(micros)).unwrap(), 1));
                    regular -= 1;
                }
            }
            times.push((u16::try_from(bucket(33_333)).unwrap(), regular));
            frames += u64::from(count);
        }
        uploaded += play.upload / 4;
        read += 4_500_000;
        let now = at(started) + Duration::from_millis(ms);
        let tick = Tick {
            ms,
            frames,
            longest: 0,
            uploaded,
            card: Some((gib(play.card), gib(7.0))),
            built: play.pipelines.0,
            queued: play.pipelines.1,
            dropped: 0,
            times,
        };
        model.apply(Record::Tick(tick), now);
        if ms.is_multiple_of(1000) {
            model.sample(figures(13.2, read), now);
        }
    }
}

/// What the game logs of note from its start to its start screen, as
/// relayed.
fn start_events() -> [Event; 6] {
    [
        event(
            39,
            Level::INFO,
            "imports",
            "the executable's imports are bound",
            &[
                ("ravana", "112"),
                ("pc", "403"),
                ("game", "72"),
                ("missing", "0"),
            ],
        ),
        event(
            2_630,
            Level::INFO,
            "d3d12",
            "the card's device is ready",
            &[("software", "false")],
        ),
        event(
            2_707,
            Level::INFO,
            "d3d12",
            "presented through: direct scanout",
            &[
                ("display", "ASUS ROG Strix G16 display"),
                ("width", "2560"),
                ("height", "1600"),
                ("refresh_hz", "240"),
            ],
        ),
        event(
            2_986,
            Level::INFO,
            "pace",
            "the title set its frame interval",
            &[("interval_ms", "33.333"), ("period", "3")],
        ),
        event(
            5_100,
            Level::INFO,
            "host",
            "the swap chain is made",
            &[("width", "2560"), ("height", "1440")],
        ),
        event(
            6_800,
            Level::INFO,
            "runtime",
            "the game signed in its user, offline",
            &[("options", "1")],
        ),
    ]
}

/// The views of a run on a console whose keys Ravana reads: the panel
/// alone, L switching to the log view.
const PANEL_VIEW: Lines = Lines {
    log: false,
    key: true,
};

/// The views of a run started with `--verbose` on a console whose keys
/// Ravana reads: the log view, L switching to the panel alone.
const LOG_VIEW: Lines = Lines {
    log: true,
    key: true,
};

/// A model at the start screen, 24 seconds in: the README's sample.
fn readme_sample() -> Model {
    let mut model = Model::new(header(), Some(PANEL_VIEW));
    model.happened(Step::Prepared(at(0.3)), at(0.3));
    model.happened(Step::Warmed(84_600, 84_663), at(0.3));
    model.happened(
        Step::Sound(Some(String::from("Speakers (Realtek(R) Audio)"))),
        at(0.4),
    );
    model.happened(Step::Started, at(0.4));
    let started = 0.4;
    model.apply(Record::Hello(1), at(started));
    for event in start_events() {
        let when = at(started) + Duration::from_millis(event.ms);
        model.apply(Record::Event(event), when);
    }
    let mut hitches = vec![(5, 600_000), (6, 45_000)];
    hitches.extend((7..24).map(|second| (second, 36_000)));
    play(
        &mut model,
        started,
        &Play {
            start: 0,
            first: 5_000,
            to: 23_500,
            hitches,
            card: 4.9,
            pipelines: (51_894, 0),
            upload: 330_000_000,
        },
    );
    model
}

/// The README's sample at a later point: loading, with a warning.
fn loading() -> Model {
    let mut model = readme_sample();
    let started = 0.4;
    model.apply(
        Record::Event(event(
            14_000,
            Level::INFO,
            "dstorage",
            "BCPack tables loaded",
            &[],
        )),
        at(started + 14.0),
    );
    play(
        &mut model,
        started,
        &Play {
            start: 23_500,
            first: 23_500,
            to: 38_000,
            hitches: vec![(30, 900_000), (31, 700_000), (33, 60_000)],
            card: 9.5,
            pipelines: (52_362, 32_305),
            upload: 120_000_000,
        },
    );
    model
}

/// A run that closed after saving.
fn closed() -> Model {
    let mut model = loading();
    let started = 0.4;
    for (ms, target, message) in [
        (39_000, "system", "window closed: suspending the title"),
        (40_100, "system", "title suspended; ending the title"),
    ] {
        model.apply(
            Record::Event(event(ms, Level::INFO, target, message, &[])),
            at(started + 40.0),
        );
    }
    model.end(Ending::Closed, at(41.0));
    model
}

/// A run that crashed after the graphics device was lost.
fn crashed() -> Model {
    let mut model = loading();
    let started = 0.4;
    model.apply(
        Record::Event(event(
            38_500,
            Level::ERROR,
            "d3d12",
            "the graphics device was lost",
            &[("reason", "0x887a0007")],
        )),
        at(started + 38.5),
    );
    for _ in 0..3 {
        model.apply(
            Record::Event(event(
                38_600,
                Level::WARN,
                "d3d12",
                "no block of texture memory",
                &[],
            )),
            at(started + 38.6),
        );
    }
    model.end(
        Ending::Crashed {
            meaning: String::from("the game read memory that was not there"),
            whereabouts: Some(String::from("in its own code")),
        },
        at(70.0),
    );
    model
}

/// A stage of the warm before play: `name`, counted in `unit`, what it
/// `did` and what its row says before it begins, `waits`.
const fn warm_stage(
    name: &'static str,
    unit: Unit,
    did: &'static str,
    waits: &'static str,
) -> Spec {
    Spec {
        name,
        unit,
        did,
        waits,
    }
}

/// The stages of a warm before play with everything to do, as the warm
/// names them: the shaders, the game's compute and graphics pipelines, the
/// book recorded and read, the book's pipelines and the library.
const WARM_STAGES: [Spec; 7] = [
    warm_stage("shaders", Unit::Items, "translated", "waiting"),
    warm_stage("compute", Unit::Items, "built", "after the shaders"),
    warm_stage(
        "graphics",
        Unit::Items,
        "built",
        "after the compute pipelines",
    ),
    warm_stage("record", Unit::Items, "recorded", "after the shaders"),
    warm_stage("book", Unit::Bytes, "read", "after recording"),
    warm_stage("pipelines", Unit::Items, "built", "after the book"),
    warm_stage("library", Unit::Items, "kept", "after the pipelines"),
];

/// The run's panel at `moment` of a warm before play that translates
/// the shaders first and then builds the pipelines. Its stages come from
/// the warm's watch, as the painter takes them, each set as the warm sets
/// it, and its lines are those the warm writes at that moment.
fn warm_moment(moment: Moment) -> Model {
    let (progress, watch) = Progress::silent("", "", Vec::new(), &WARM_STAGES, 0);
    let stage = |place: usize| progress.stage(place);
    let (shaders, pipelines) = (stage(0), stage(5));
    shaders.rate_elsewhere();
    shaders.begin(26_503);
    pipelines.begin(9_184);
    pipelines.reach(7_674);
    pipelines.ready(7_674);
    if moment == Moment::Translating {
        shaders.reach(16_816);
        pipelines.hold("to build", "waiting for the shaders");
    } else {
        shaders.reach(26_503);
        shaders.finish();
        for (place, count) in [(1, "1,804"), (2, "5,870")] {
            stage(place).finish_saying(vec![
                (Tone::Plain, String::from(count)),
                (Tone::Quiet, String::from(" counted with the pipelines")),
            ]);
        }
        stage(3).kept(9_184);
        let book = stage(4);
        book.begin(48_339_763);
        book.reach(48_339_763);
        book.finish();
        pipelines.rate_elsewhere();
    }
    match moment {
        Moment::Building => pipelines.reach(8_874),
        Moment::Done => {
            pipelines.reach(9_184);
            pipelines.finish();
            let library = stage(6);
            library.begin(1_510);
            library.reach(1_510);
            library.finish();
        }
        Moment::Translating | Moment::Switching => {}
    }
    let glances = watch.snapshot();
    let mut model = Model::new(header(), Some(PANEL_VIEW));
    model.happened(Step::Prepared(at(0.3)), at(0.3));
    model.sample(
        Sample {
            total_ram: gib(31.6),
            free_ram: gib(14.3),
            commit_limit: gib(67.6),
            commit_free: gib(27.8),
            ..Sample::default()
        },
        at(0.5),
    );
    if moment == Moment::Done {
        let building = [glance("pipelines", Mark::Busy, 8_874, 9_184, None)];
        model.warming(&building, at(1.0));
    }
    model.warming(&glances, at(1.5));
    model.warm_rows = watch.rows(&glances);
    model.warm_lines = lines_at(moment);
    progress.clear();
    model
}

/// The moments of a warm before play the tests draw, by name.
const MOMENTS: [(&str, Moment); 4] = [
    ("translating", Moment::Translating),
    ("switching", Moment::Switching),
    ("building", Moment::Building),
    ("done", Moment::Done),
];

/// Every state the tests draw, with the time each is drawn at.
fn states() -> Vec<(&'static str, Model, Duration)> {
    let mut preparing = Model::new(header(), None);
    preparing.happened(Step::Prepared(at(1.2)), at(1.2));
    let mut starting = Model::new(header(), None);
    starting.happened(Step::NoWarm, at(0.1));
    starting.happened(Step::Started, at(0.2));
    starting.sample(figures(1.4, 0), at(0.5));
    vec![
        ("preparing", preparing, at(1.5)),
        ("starting", starting, at(3.0)),
        ("start screen", readme_sample(), at(24.0)),
        ("loading", loading(), at(38.4)),
        ("closed", closed(), at(41.0)),
        ("crashed", crashed(), at(70.0)),
        ("quiet", readme_sample(), at(40.0)),
        ("warming", warm_moment(Moment::Building), at(30.0)),
    ]
}

/// The lines of `model` drawn at `now` on a console `columns` by `rows`.
fn draw(
    model: &Model,
    now: Duration,
    columns: usize,
    rows: usize,
    palette: &Palette,
) -> Vec<String> {
    render(&View {
        model,
        now,
        columns,
        rows,
        palette,
    })
}

/// `text` without its escape codes.
fn visible(text: &str) -> String {
    let mut out = String::new();
    let mut escaped = false;
    for glyph in text.chars() {
        match (escaped, glyph) {
            (false, '\x1b') => escaped = true,
            (true, glyph) if glyph.is_ascii_alphabetic() => escaped = false,
            (true, _) => {}
            (false, glyph) => out.push(glyph),
        }
    }
    out
}

/// The lines the text the painter writes shows on the console.
fn shown(text: &str) -> Vec<String> {
    visible(text).lines().map(str::to_owned).collect()
}

/// The text the painter writes for the frame `model` gives at `now` on a
/// console 81 columns by 40 rows without colour, over the frames `drawn`.
fn paint(model: &mut Model, drawn: &mut Drawn, now: Duration) -> Option<String> {
    let taken = model.take_above(super::LINES_A_FRAME, now);
    let lines = draw(model, now, 81, 40, &PLAIN);
    drawn.frame(
        &taken,
        &lines,
        (81, 40),
        &Surface::Lines {
            glyphs: Glyphs::Rounded,
        },
    )
}

/// Every line of the panel is exactly as wide as the panel, coloured or
/// not, at any width it is drawn at, and the panel takes every row of a
/// console 40 rows high but its last.
#[test]
fn lines_align() {
    for (name, model, now) in states() {
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                let lines = draw(&model, now, width + 1, 40, palette);
                assert_eq!(lines.len(), 39, "{name} at {width}");
                for line in &lines {
                    assert_eq!(visible_width(line), width, "{name} at {width}: {line}");
                }
            }
        }
    }
}

/// The panel takes every row of the console but its last, at every height
/// from [`LOWEST`] up: a console too low for the whole panel sees it leave
/// out its credits first, keeping the plain bottom edge, then shrink its
/// feed, its header and its status rows, the feed taking whatever rows the
/// rest leaves; a taller one sees the feed grow by empty rows under its
/// own, the rest as it was. Below that the compact view takes its place.
#[test]
fn fits_height() {
    let model = readme_sample();
    let now = at(24.0);
    assert_eq!(model.feed.rows().len(), 7);
    let whole = draw(&model, now, 81, ROWS, &PLAIN);
    assert_eq!(whole.len(), ROWS - 1);
    assert_eq!(whole[25..], bottom(80, &PLAIN));
    let has = |lines: &[String], text: &str| lines.iter().any(|line| line.contains(text));
    for rows in LOWEST..=80 {
        let lines = draw(&model, now, 81, rows, &PLAIN);
        assert_eq!(lines.len(), rows - 1, "{rows}: {lines:#?}");
        assert_eq!(lines.last(), whole.last(), "{rows}");
        assert_eq!(has(&lines, "Made with"), rows >= ROWS, "{rows}");
        assert_eq!(has(&lines, "│ graphics  "), rows >= 22, "{rows}");
        assert!(has(&lines, "│ log  "), "{rows}");
        assert_eq!(has(&lines, "│ √ streaming "), rows >= 20, "{rows}");
        assert!(has(&lines, "elapsed · L shows the log"), "{rows}");
        if rows < ROWS {
            continue;
        }
        let spare = rows - ROWS;
        assert_eq!(lines[..23], whole[..23], "{rows}");
        let empty = format!("│{}│", " ".repeat(78));
        assert!(
            lines[23..23 + spare].iter().all(|line| *line == empty),
            "{rows}: {lines:#?}"
        );
        assert_eq!(lines[23 + spare..], whole[23..], "{rows}");
    }
    let uncredited = draw(&model, now, 81, ROWS - 1, &PLAIN);
    assert_eq!(uncredited[..23], whole[..23]);
    assert_eq!(uncredited[23], format!("│{}│", " ".repeat(78)));
    assert_eq!(uncredited[24..26], whole[23..25]);
    assert_eq!(uncredited[26..], [base(80, &PLAIN)]);
    let compact = draw(&model, now, 81, LOWEST - 1, &PLAIN);
    assert!(compact.len() <= 4);
    let narrow = draw(&model, now, NARROWEST, 40, &PLAIN);
    assert!(narrow.len() <= 4);
    for line in narrow {
        assert!(visible_width(&line) < NARROWEST, "{line}");
    }
}

/// Any console size draws without a fault, and no line is wider than the
/// console.
#[test]
fn draws_at_any_size() {
    for (name, model, now) in [
        states().swap_remove(2),
        states().swap_remove(5),
        states().swap_remove(7),
    ] {
        for columns in 1..=300 {
            for rows in 1..=80 {
                for line in draw(&model, now, columns, rows, &COLOURED) {
                    assert!(
                        visible_width(&line) < columns.max(2),
                        "{name} at {columns}x{rows}: {line}"
                    );
                }
            }
        }
    }
}

/// The panel draws only glyphs of the rounded set, and of the square set
/// once drawn in it; so do the session's sources.
#[test]
fn draws_only_safe_glyphs() {
    for source in [
        include_str!("mod.rs"),
        include_str!("model.rs"),
        include_str!("render.rs"),
        include_str!("frames.rs"),
        include_str!("catalogue.rs"),
        include_str!("ending.rs"),
        include_str!("tests.rs"),
    ] {
        assert_eq!(stray_glyphs(source), Vec::<char>::new());
    }
    for (name, model, now) in states() {
        for line in draw(&model, now, 81, 40, &PLAIN) {
            assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{name}: {line}");
            let square = Glyphs::Square.draw(&line);
            assert!(square.chars().all(square_glyph), "{name}: {square}");
        }
    }
}

/// The feed's rows fit the panel at 80 columns: text, figure and all.
#[test]
fn feed_rows_fit() {
    let mut model = Model::new(header(), None);
    model.happened(Step::Started, at(0.0));
    for (index, (target, key, _, meaning)) in KEYS.iter().enumerate() {
        let message = match meaning {
            Meaning::Route => String::from("presented through: composed"),
            _ => (*key).to_owned(),
        };
        let level = match meaning {
            Meaning::BootstrapFailed => Level::ERROR,
            _ => Level::INFO,
        };
        let ms = u64::try_from(index).unwrap() * 100;
        model.event(
            &event(
                ms,
                level,
                target,
                &message,
                &[("missing", "12"), ("ms", "2630")],
            ),
            at(1.0),
        );
    }
    model.event(
        &event(9_000, Level::WARN, "pipelines", "late", &[]),
        at(9.0),
    );
    model.event(&event(9_100, Level::ERROR, "game", "odd", &[]), at(9.1));
    for row in model.feed.rows() {
        let width = row.text.chars().count() + row.detail.chars().count() + 1;
        assert!(width <= 67, "{} {}", row.text, row.detail);
    }
}

/// The README shows the panel exactly as it is drawn at the start screen,
/// 80 columns wide on a console just tall enough for it, without colour.
#[test]
fn readme_shows_the_panel() {
    let block = draw(&readme_sample(), at(24.0), 81, ROWS, &PLAIN).join("\n");
    let readme = include_str!("../../../../README.md").replace("\r\n", "\n");
    assert!(
        readme.contains(&block),
        "README.md should show the run's panel as drawn:\n{block}"
    );
}

/// The frame a run stopped before the game started leaves on a console of
/// Ravana's own, 80 columns wide and without colour, at its own height on
/// any console taller.
const STOPPED: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta1 · stopped                                   Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
│ display   known once the game opens its window                               │
│ log       none: the game did not start                                       │
├──────────────────────────────────────────────────────────────────────────────┤
│ × stopped     no game found: C:\\Users\\you\\Downloads, the folder ravana.exe   │
│               is in, has no MicrosoftGame.Config · put ravana.exe in the     │
│               game's folder, the one with MicrosoftGame.Config, or name the  │
│               folder with --game-dir or in ravana.toml                       │
├──────────────────────────────────────────────────────────────────────────────┤
│ × 00:00  stopped before the game started                                     │
├──────────────────────────────────────────────────────────────────────────────┤
│ 0:00 elapsed                                 any key here closes this window │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

/// On a console 160 columns wide and 50 rows high the panel is as wide
/// and as tall as the console allows: every line 159 columns, 49 of them;
/// each bar and the frames' trace at their widest, 46 cells, the text after
/// them at column 61 with the room past it; the feed's own rows followed by
/// empty ones down to the footer, its hint on the frame's right edge, and
/// the credits on the console's last rows.
#[test]
fn fills_a_wide_tall_console() {
    let model = readme_sample();
    let lines = draw(&model, at(24.0), 160, 50, &PLAIN);
    assert_eq!(lines.len(), 49);
    for line in &lines {
        assert_eq!(visible_width(line), 159, "{line}");
    }
    let starts = |at: usize, text: &str| assert!(lines[at].starts_with(text), "{}", lines[at]);
    let ends = |at: usize, text: &str| assert!(lines[at].ends_with(text), "{}", lines[at]);
    let text = |at: usize| -> String { lines[at].chars().skip(2 + 60).collect() };
    assert!(text(7).starts_with(" 30.0 fps · 1% low "), "{}", lines[7]);
    assert!(
        text(8).starts_with(" game 13.2 of 31.6 GiB"),
        "{}",
        lines[8]
    );
    ends(16, " 84,600 of 84,663 │");
    starts(21, "│ √ 00:07  signed in, offline ");
    let empty = format!("│{}│", " ".repeat(157));
    assert!(
        lines[22..44].iter().all(|line| *line == empty),
        "{lines:#?}"
    );
    starts(45, "│ 0:24 elapsed · L shows the log ");
    ends(45, " Ctrl+C here closes the game and saves │");
    ends(47, " Made with ♥ in Sri Lanka │");
    assert_eq!(lines[48], base(159, &PLAIN));
}

/// A run stopped before the game started keeps its last frame: the phase
/// stopped, the ending alone in the status block and whole at every width,
/// the feed not padded, the log row saying there is none, the key that
/// closes the window on a console of Ravana's own and no hint on another,
/// every line exactly as wide as the frame; the whole frame on any console
/// it fits, its credits alone left out on one a row lower; it draws at any
/// size.
#[test]
fn stops_before_the_game_starts() {
    let mut model = Model::new(
        Header {
            build: String::new(),
            output: String::new(),
            ..header()
        },
        None,
    );
    model.window = Window::Own;
    let error = format!(
        "no game found: C:\\Users\\you\\Downloads, the folder ravana.exe is in, has no \
         MicrosoftGame.Config · {FIX}"
    );
    model.end(Ending::Stopped(error.clone()), at(0.0));
    assert_eq!(model.phase, Phase::Stopped);
    for rows in [19, 25, 40] {
        assert_eq!(
            draw(&model, at(0.0), 81, rows, &PLAIN).join("\n"),
            STOPPED,
            "{rows} rows"
        );
    }
    let whole: Vec<&str> = STOPPED.lines().collect();
    let low = draw(&model, at(0.0), 81, LOWEST, &PLAIN);
    assert_eq!(low[..15], whole[..15]);
    assert_eq!(low[15..], [base(80, &PLAIN)]);
    for width in NARROWEST..=WIDEST {
        for palette in [&COLOURED, &PLAIN] {
            for line in draw(&model, at(0.0), width + 1, 40, palette) {
                assert_eq!(visible_width(&line), width, "{width}: {line}");
            }
        }
        let shown = draw(&model, at(0.0), width + 1, 40, &PLAIN).join(" ");
        for word in error.split(' ') {
            assert!(shown.contains(word), "{width}: {word}");
        }
    }
    for columns in 1..=120 {
        for rows in [1, 10, LOWEST - 1, 40] {
            for line in draw(&model, at(0.0), columns, rows, &COLOURED) {
                assert!(
                    visible_width(&line) < columns.max(2),
                    "{columns}x{rows}: {line}"
                );
            }
        }
    }
    model.window = Window::Shared;
    let lines = draw(&model, at(0.0), 81, 40, &PLAIN);
    assert_eq!(
        lines[lines.len() - 4],
        format!("│ {:<76} │", "0:00 elapsed")
    );
    let compact: Vec<String> = draw(&model, at(0.0), 60, 40, &PLAIN)
        .iter()
        .map(|line| line.trim_end().to_owned())
        .collect();
    assert_eq!(compact.len(), 3, "{compact:#?}");
    assert_eq!(compact[0], "RAVANA 0.9.0-beta1 · stopped · 0:00");
    assert!(compact[1].starts_with("× no game found: "), "{compact:#?}");
    assert_eq!(compact[2], "log none: the game did not start");
}

/// The phase only moves forward.
#[test]
fn phases_move_forward() {
    let mut model = readme_sample();
    assert_eq!(model.phase, Phase::StartScreen);
    model.event(
        &event(30_000, Level::INFO, "host", "the swap chain is made", &[]),
        at(31.0),
    );
    assert_eq!(model.phase, Phase::StartScreen);
    model.event(
        &event(31_000, Level::INFO, "dstorage", "BCPack tables loaded", &[]),
        at(32.0),
    );
    assert_eq!(model.phase, Phase::Story);
    model.end(Ending::Closed, at(40.0));
    assert_eq!(model.phase, Phase::Closed);
    model.event(
        &event(41_000, Level::INFO, "dstorage", "BCPack tables loaded", &[]),
        at(42.0),
    );
    assert_eq!(model.phase, Phase::Closed);
}

/// Spec 15's start lines read as rows: what upscales as the line says it,
/// and an upscaler or frame generation asked for that does not run as a
/// warning naming whose it is and why.
#[test]
fn start_lines_read_as_rows() {
    let mut model = Model::new(header(), None);
    model.happened(Step::Started, at(0.0));
    let why = [("kind", "AMD FSR"), ("reason", "not in this build yet")];
    model.event(
        &event(
            10,
            Level::INFO,
            "d3d12",
            "upscaling: the game's own upscaler, as the console",
            &[],
        ),
        at(0.5),
    );
    model.event(
        &event(
            20,
            Level::WARN,
            "d3d12",
            "upscaling: refused; asked fsr-quality: not in this build yet",
            &why,
        ),
        at(0.5),
    );
    model.event(
        &event(
            30,
            Level::WARN,
            "d3d12",
            "frame generation: runs off; asked fsr-2x: not in this build yet",
            &why,
        ),
        at(0.5),
    );
    let rows: Vec<(Mark, &str)> = model
        .feed
        .rows()
        .rev()
        .take(3)
        .map(|row| (row.mark, row.text.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                Mark::Warning,
                "AMD FSR frame generation runs off: not in this build yet"
            ),
            (
                Mark::Warning,
                "AMD FSR can't run, the game's own upscales: not in this build yet"
            ),
            (Mark::Info, "the game's own upscaler, as the console"),
        ]
    );
    assert_eq!(model.warnings, 2);
}

/// Spec 15's variable refresh lines read as rows: whole refreshes with
/// how many, the variable refresh pacing frames, frames juddering with
/// the frame rate's multiple to set, and with DisplayPort to use where
/// the display's variable refresh over HDMI needs an AMD card.
#[test]
fn variable_refresh_reads_as_rows() {
    let mut model = Model::new(header(), None);
    model.happened(Step::Started, at(0.0));
    for (ms, level, message, fields) in [
        (
            10,
            Level::INFO,
            "vrr: not needed; 8 refreshes a frame at 240 Hz and 30 frames a second",
            [("times", "8"), ("rate", "30"), ("hdmi", "false")],
        ),
        (
            20,
            Level::INFO,
            "vrr: on (range 48 to 100 Hz); 30 frames a second, each shown twice",
            [("times", "2"), ("rate", "30"), ("hdmi", "false")],
        ),
        (
            30,
            Level::WARN,
            "vrr: off; built-in panel has no variable refresh",
            [("times", "0"), ("rate", "40"), ("hdmi", "false")],
        ),
        (
            40,
            Level::WARN,
            "vrr: off; only AMD's cards take this display's variable refresh over HDMI",
            [("times", "0"), ("rate", "30"), ("hdmi", "true")],
        ),
        (
            50,
            Level::WARN,
            "vrr: not in use; built-in panel has variable refresh but it is off: turn on G-SYNC for this display",
            [
                ("advice", "turn on G-SYNC in the NVIDIA app"),
                ("median_ms", "4.17"),
                ("hdmi", "false"),
            ],
        ),
    ] {
        model.event(&event(ms, level, "d3d12", message, &fields), at(0.5));
    }
    let rows: Vec<(Mark, &str)> = model
        .feed
        .rows()
        .rev()
        .take(5)
        .map(|row| (row.mark, row.text.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                Mark::Warning,
                "variable refresh off: turn on G-SYNC in the NVIDIA app"
            ),
            (
                Mark::Warning,
                "variable refresh over HDMI needs an AMD card: use DisplayPort"
            ),
            (
                Mark::Warning,
                "frames judder: use a multiple of 40 Hz or turn on variable refresh"
            ),
            (Mark::Info, "variable refresh paces every frame"),
            (
                Mark::Info,
                "each frame shows for 8 refreshes: nothing to set"
            ),
        ]
    );
    assert_eq!(model.warnings, 3);
}

/// Warnings the catalogue does not know are counted on one row per area,
/// repeats on one row, and crash reports never count.
#[test]
fn counts_on_one_row() {
    let mut model = Model::new(header(), None);
    model.happened(Step::Started, at(0.0));
    let rows = model.feed.rows().len();
    for index in 0..5 {
        model.event(
            &event(
                index * 10,
                Level::WARN,
                "d3d12",
                "a texture view the card would not take",
                &[],
            ),
            at(1.0),
        );
    }
    model.event(&event(100, Level::WARN, "xg", "odd layout", &[]), at(1.0));
    model.event(
        &event(
            200,
            Level::ERROR,
            "crash",
            "illegal instruction at game+0x1234\n  #0 game+0x1234",
            &[],
        ),
        at(1.0),
    );
    assert_eq!(model.feed.rows().len(), rows + 1);
    let row = model.feed.rows().next_back().unwrap();
    assert_eq!(row.text, "graphics warnings");
    assert_eq!(row.detail, "6");
    assert_eq!(model.warnings, 6);
    assert_eq!(model.errors, 0);
    assert_eq!(model.reports.len(), 1);
    for second in 0..3 {
        model.event(
            &event(
                1_000 * second,
                Level::INFO,
                "host",
                "the window is minimised: nothing is shown until it is restored",
                &[],
            ),
            at(2.0),
        );
    }
    let hidden = model.feed.rows().next_back().unwrap();
    assert_eq!(
        hidden.text,
        "the game's window can't be seen: no frames are shown"
    );
    assert_eq!(hidden.detail, "3 times");
}

/// A card over its budget is told once, and again only after it was back
/// under it for a while.
#[test]
fn tells_the_card_once() {
    let mut model = Model::new(header(), None);
    model.happened(Step::Started, at(0.0));
    let card = |model: &mut Model, ms: u64, used: f64| {
        model.apply(
            Record::Tick(Tick {
                ms,
                card: Some((gib(used), gib(7.0))),
                ..Tick::default()
            }),
            at(0.0),
        );
    };
    let told = |model: &Model| {
        model
            .feed
            .rows()
            .filter(|row| row.text == "the card is over its memory budget")
            .count()
    };
    for ms in (0..5_000).step_by(250) {
        card(&mut model, ms, 9.5);
    }
    assert_eq!(told(&model), 1);
    card(&mut model, 5_000, 5.0);
    for ms in (5_250..8_000).step_by(250) {
        card(&mut model, ms, 9.5);
    }
    assert_eq!(told(&model), 1);
    for ms in (8_000..20_000).step_by(250) {
        card(&mut model, ms, 5.0);
    }
    for ms in (20_000..23_000).step_by(250) {
        card(&mut model, ms, 9.5);
    }
    assert_eq!(told(&model), 2);
}

/// A game that stops showing frames or saying anything is told of on the
/// frames row at once and in the feed after a while.
#[test]
fn tells_a_quiet_game() {
    let mut model = readme_sample();
    assert_eq!(model.quiet(at(24.0)), None);
    let quiet = model.quiet(at(30.0)).unwrap();
    assert!(quiet.starts_with("no word from the game for"), "{quiet}");
    model.sample(figures(13.2, 0), at(40.0));
    assert!(
        model
            .feed
            .rows()
            .any(|row| row.text == "no word from the game for 10 s")
    );
    let mut stalled = readme_sample();
    let frames = stalled.frames.total();
    stalled.apply(
        Record::Tick(Tick {
            ms: 30_000,
            frames,
            ..Tick::default()
        }),
        at(30.0),
    );
    let quiet = stalled.quiet(at(30.5)).unwrap();
    assert!(quiet.starts_with("no new frame for"), "{quiet}");
}

/// A window that can't be seen shows no frames, which is no stall, and its
/// time is left out of the run's average.
#[test]
fn hidden_window_is_no_stall() {
    let mut model = readme_sample();
    let started = 0.4;
    let hidden = "the window is minimised: nothing is shown until it is restored";
    model.apply(
        Record::Event(event(23_500, Level::INFO, "host", hidden, &[])),
        at(started + 23.5),
    );
    let frames = model.frames.total();
    for ms in (23_750..=53_500).step_by(250) {
        let now = at(started) + Duration::from_millis(ms);
        model.apply(
            Record::Tick(Tick {
                ms,
                frames,
                ..Tick::default()
            }),
            now,
        );
        model.sample(figures(13.2, 0), now);
    }
    let now = at(started + 53.5);
    assert_eq!(model.quiet(now), None);
    let lines = draw(&model, now, 81, 40, &PLAIN);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("» frames") && line.contains("can't be seen")),
        "{lines:#?}"
    );
    model.apply(
        Record::Event(event(
            53_500,
            Level::INFO,
            "host",
            "the window is restored; frames are shown again",
            &[],
        )),
        now,
    );
    play(
        &mut model,
        started,
        &Play {
            start: 53_500,
            first: 53_500,
            to: 60_000,
            hitches: Vec::new(),
            card: 4.9,
            pipelines: (51_894, 0),
            upload: 0,
        },
    );
    assert!(
        !model.feed.rows().any(|row| row.mark == Mark::Warning),
        "{:#?}",
        model.feed.rows().collect::<Vec<_>>()
    );
    let average = model.frames.average().unwrap();
    assert!((29.0..31.0).contains(&average), "{average}");
}

/// The summary tells how the run ended, with what failed before a crash.
#[test]
fn sums_up() {
    let closed = closed();
    let (mark, name, text) = closed.ending_text().unwrap();
    assert_eq!((mark, name), (Mark::Done, "closed"));
    assert!(
        text.starts_with("the game closed normally after "),
        "{text}"
    );
    let crashed = crashed();
    let (mark, name, text) = crashed.ending_text().unwrap();
    assert_eq!((mark, name), (Mark::Failed, "crashed"));
    assert_eq!(
        text,
        "the game read memory that was not there, in its own code after graphics errors · the \
         log has the details"
    );
    assert_eq!(crashed.phase, Phase::Crashed);
    assert_eq!(catalogue::area("cpu"), "processor");
}

/// In the panel view no line is kept for above the panel, not even a
/// warning or an error, and no frame prints one, while the footer counts
/// them and the feed's rows rise; without the key it is the same.
#[test]
fn keeps_nothing_above_the_panel() {
    for lines in [
        PANEL_VIEW,
        Lines {
            key: false,
            ..PANEL_VIEW
        },
    ] {
        let mut model = readme_sample();
        model.lines = Some(lines);
        let mut drawn = Drawn::default();
        let first = paint(&mut model, &mut drawn, at(24.0)).unwrap();
        assert_eq!(shown(&first), draw(&model, at(24.0), 81, 40, &PLAIN));
        for (ms, level) in [
            (24_000, Level::INFO),
            (24_010, Level::WARN),
            (24_020, Level::ERROR),
        ] {
            model.event(&event(ms, level, "storage", "a line", &[]), at(24.0));
        }
        assert_eq!((model.warnings, model.errors), (1, 1));
        let rows: Vec<&str> = model.feed.rows().map(|row| row.text.as_str()).collect();
        assert!(
            rows.contains(&"storage warnings") && rows.contains(&"storage errors"),
            "{rows:#?}"
        );
        let text = paint(&mut model, &mut drawn, at(26.0)).unwrap();
        let panel = draw(&model, at(26.0), 81, 40, &PLAIN);
        assert_eq!(shown(&text), panel);
        assert!(!text.contains("a line") && !text.contains(WIPE));
        let footer = if lines.key {
            "│ 0:26 elapsed · 1 warning · 1 error · L shows the log "
        } else {
            "│ 0:26 elapsed · 1 warning · 1 error "
        };
        let last = &panel[panel.len() - 4];
        assert!(last.starts_with(footer), "{last}");
        assert_eq!(model.take_above(100, at(27.0)), Taken::default());
    }
}

/// The run's panel while the warm before play builds the pipelines not yet
/// built, as its mockup has it: no panel of its own, the pipelines row and
/// a busy row of the feed following its watch, the footer saying Ctrl+C
/// stops it; 80 columns wide at its own height and without colour, the
/// lines that end it left to [`bottom`].
const WARMING: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta1 · preparing                       1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
│ display   known once the game opens its window · 1440p output                │
│ log       %LOCALAPPDATA%\\Ravana\\logs\\game-1796057086.log                     │
├──────────────────────────────────────────────────────────────────────────────┤
│ · frames      ······················ waiting for the first frame             │
│ · memory      ────────────────────── read once the game starts               │
│ · card        ────────────────────── known once the graphics device is ready │
│ √ commit      ━━━━━━━━━━━━━───────── 39.8 of 67.6 GiB · 27.8 GiB left        │
│ ● pipelines   ━━━━━━━━━━╸─────────── 1,186 built · 1,340 waiting · 6/s       │
│ · streaming   nothing read yet                                               │
│ · output      frames known once shown                                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ 00:00  the game's program is prepared                                      │
│ ● 00:01  building pipelines ahead of play · 4:16.5            1,186 of 2,526 │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
├──────────────────────────────────────────────────────────────────────────────┤
│ 4:18 elapsed                       Ctrl+C here stops; the next start goes on │";

/// A stage of the warm before play as its watch sees it.
fn glance(name: &'static str, mark: Mark, done: u64, total: u64, rate: Option<f64>) -> Glance {
    Glance {
        name,
        unit: if name == "book" {
            Unit::Bytes
        } else {
            Unit::Items
        },
        mark,
        done,
        total,
        rate,
    }
}

/// While the warm before play builds, its lines sit under the pipelines
/// row across the panel, as `ravana warm` shows them: what it built,
/// queued, refused and set aside, then its workers; once warmed they are
/// gone.
#[test]
fn warm_lines_sit_under_the_pipelines_row() {
    let mut model = Model::new(header(), Some(PANEL_VIEW));
    model.happened(Step::Prepared(at(0.3)), at(0.3));
    let building = [
        glance("shaders", Mark::Done, 26_503, 26_503, None),
        glance("pipelines", Mark::Busy, 143, 2_314, Some(5.8)),
    ];
    model.warming(&building, at(1.5));
    model.warm_lines = vec![
        Row::text(vec![
            (Tone::Quiet, String::from("built ")),
            (Tone::Done, String::from("143")),
            (Tone::Quiet, String::from(" · queued 2,171")),
        ]),
        Row::text(vec![
            (Tone::Quiet, String::from("workers ")),
            (Tone::Plain, String::from("3 of 16 building")),
        ]),
    ];
    let detailed = draw(&model, at(30.0), 81, 40, &PLAIN);
    let row = detailed
        .iter()
        .position(|line| line.starts_with("│ ● pipelines "))
        .unwrap();
    assert!(
        detailed[row + 1].starts_with("│ built 143 · queued 2,171 "),
        "{detailed:#?}"
    );
    assert!(
        detailed[row + 2].starts_with("│ workers 3 of 16 building "),
        "{detailed:#?}"
    );
    model.happened(Step::Warmed(2_314, 2_314), at(60.0));
    model.warming(&building, at(60.5));
    let after = draw(&model, at(61.0), 81, 40, &PLAIN);
    assert!(
        !after.iter().any(|line| line.contains("3 of 16 building")),
        "{after:#?}"
    );
}

/// The run's panel shows the warm before play as `ravana warm` draws it,
/// one phase after the other. While the shaders are translated, the
/// pipelines wait for them with what is ready and what is left to build,
/// and the one workers graph shows the translators. Then the same graph
/// turns to the builders on the same columns, first starting, then
/// building, while the pipelines' row counts the work now beside what was
/// ready. Done, the graph is gone. Stages with nothing of their own to do
/// say so, and no row shows a zero rate or a time of 0.0 s. The panel
/// fills every console from 18 to 80 rows. The workers graph stays on the
/// lowest of them, and the pipelines' counts stay from 20 rows while the
/// shaders are translated.
#[test]
fn the_warm_shows_one_phase_after_the_other() {
    let now = at(30.0);
    let mut columns = Vec::new();
    for (name, moment) in MOMENTS {
        let model = warm_moment(moment);
        let drawn = draw(&model, now, 121, 40, &PLAIN);
        let wide = drawn.join("\n");
        assert!(
            !wide.contains(" 0/s") && !wide.contains(" 0.0 s"),
            "{name}: {wide}"
        );
        for (start, part) in shown_at(moment) {
            assert!(
                has_row(&drawn, start, part),
                "{name}: {start}{part}: {wide}"
            );
        }
        assert_eq!(
            has_row(
                &drawn,
                "│ » left out    ",
                "1,002 by design (ray tracing off)"
            ),
            matches!(moment, Moment::Building | Moment::Done),
            "{name}: {wide}"
        );
        if let Some(line) = drawn.iter().find(|line| line.contains(" busy ·")) {
            columns.push(column(line, " busy"));
        }
        fills_every_height(name, moment, &model, now);
    }
    assert_eq!(columns.len(), 3);
    assert!(
        columns.windows(2).all(|pair| pair[0] == pair[1]),
        "{columns:?}"
    );
}

/// Rows the run's panel shows at `moment` of the warm before play, 121
/// columns wide: how each starts, and a part of it.
fn shown_at(moment: Moment) -> [(&'static str, &'static str); 3] {
    match moment {
        Moment::Translating => [
            ("│ · compute ", "after the shaders"),
            (
                "│ · pipelines ",
                "7,674 ready · 1,510 to build · waiting for the shaders",
            ),
            ("│ ● translating ", "32 of 32 busy · 16,816 of 26,503"),
        ],
        Moment::Switching => [
            ("│ √ compute ", "1,804 counted with the pipelines"),
            ("│ ● pipelines ", "7,674 ready · 0 of 1,510 built"),
            ("│ ● building ", " 0 of 24 busy · starting"),
        ],
        Moment::Building => [
            ("│ √ compute ", "1,804 counted with the pipelines"),
            ("│ ● pipelines ", "7,674 ready · 1,200 of 1,510 built"),
            (
                "│ ● building ",
                "24 of 24 busy · 1,200 of 1,510 built · 6/s",
            ),
        ],
        Moment::Done => [
            ("│ √ compute ", "1,804 counted with the pipelines"),
            ("│ √ pipelines ", "7,674 ready · 1,510 built"),
            ("│ √ library ", "1,510 kept"),
        ],
    }
}

/// `model`, the run's panel at `moment` of the warm before play, `name`d,
/// fills every console 81 columns wide from `LOWEST` to 80 rows at `now`.
/// Its workers graph stays on each while a phase runs, and the pipelines'
/// counts stay from 20 rows while the shaders are translated.
fn fills_every_height(name: &str, moment: Moment, model: &Model, now: Duration) {
    for rows in LOWEST..=80 {
        let drawn = draw(model, now, 81, rows, &PLAIN);
        assert_eq!(drawn.len(), rows - 1, "{name} {rows}: {drawn:#?}");
        assert!(
            drawn.iter().all(|row| visible_width(row) == 80),
            "{name} {rows}: {drawn:#?}"
        );
        assert_eq!(
            drawn.iter().any(|line| line.contains(" busy ·")),
            moment != Moment::Done,
            "{name} {rows}: {drawn:#?}"
        );
        if moment == Moment::Translating && rows >= 20 {
            assert!(
                has_row(&drawn, "│ · pipelines ", "7,674 ready"),
                "{name} {rows}: {drawn:#?}"
            );
        }
    }
}

/// Whether one of the `drawn` lines starts with `start` and holds `part`.
fn has_row(drawn: &[String], start: &str, part: &str) -> bool {
    drawn
        .iter()
        .any(|line| line.starts_with(start) && line.contains(part))
}

/// The column, counted in characters, where `word` first starts in `line`.
fn column(line: &str, word: &str) -> Option<usize> {
    line.char_indices()
        .position(|(at, _)| line[at..].starts_with(word))
}

/// The run's panel through a warm before play driven step by step, every
/// 250 ms: the game's program prepared, the warm getting ready, the shader
/// archive read, the translation, getting the builders ready, naming
/// records, the builders starting, building, keeping the library, and the
/// game started. Each frame differs from the one before it, so no frame
/// stands still through any hand-off. With `RAVANA_PREVIEW_DIR` set the
/// frames are written to `run-timelapse.txt`.
#[test]
fn the_preparing_view_never_stands_still() {
    let (progress, watch) = Progress::silent("", "", Vec::new(), &WARM_STAGES, 0);
    let stage = |place: usize| progress.stage(place);
    let mut model = Model::new(header(), Some(PANEL_VIEW));
    let mut frames = Vec::new();
    let mut previous: Option<Vec<String>> = None;
    for step in 0..=44_u32 {
        let t = f64::from(step) / 4.0;
        let now = at(t);
        match step {
            0 => model.happened(Step::Preparing, now),
            4 => {
                model.happened(Step::Prepared(now), now);
                model.happened(Step::Warming, now);
            }
            12 => {
                stage(0).begin(26_503);
                stage(5).begin(9_184);
                stage(5).reach(7_674);
                stage(5).ready(7_674);
            }
            20 => {
                stage(0).reach(26_503);
                stage(0).finish();
                for (place, count) in [(1, "1,804"), (2, "5,870")] {
                    stage(place).finish_saying(vec![
                        (Tone::Plain, String::from(count)),
                        (Tone::Quiet, String::from(" counted with the pipelines")),
                    ]);
                }
                stage(3).kept(9_184);
                stage(4).begin(48_339_763);
                stage(4).reach(48_339_763);
                stage(4).finish();
            }
            36 => {
                stage(5).reach(9_184);
                stage(5).finish();
                stage(6).begin(1_510);
            }
            40 => {
                stage(6).reach(1_510);
                stage(6).finish();
                model.happened(Step::Warmed(9_184, 9_184), now);
                model.happened(Step::Launching, now);
            }
            44 => model.happened(Step::Started, now),
            _ => {}
        }
        let doing = |label: &'static str, what: &str, since: f64| Doing {
            label,
            what: String::from(what),
            since: at(since),
        };
        model.warm_doing = match step {
            8..12 => Some(doing("translating", "reading the shader archive", 2.0)),
            20..24 => Some(doing("building", "getting the builders ready", 5.0)),
            24..28 => Some(doing("building", "naming 1,510 pipelines of the book", 6.0)),
            36..40 => Some(doing(
                "library",
                "keeping 1,510 pipelines in the library",
                9.0,
            )),
            _ => None,
        };
        if (8..40).contains(&step) {
            if (12..20).contains(&step) {
                stage(0).reach(u64::from(step - 11) * 3_000);
            }
            if (30..36).contains(&step) {
                stage(5).reach(7_674 + u64::from(step - 29) * 200);
            }
            let glances = watch.snapshot();
            model.warming(&glances, now);
            model.warm_rows = watch.rows(&glances);
            model.warm_lines = match step {
                12..20 => lines_at(Moment::Translating),
                28..30 => lines_at(Moment::Switching),
                30..36 => lines_at(Moment::Building),
                _ => Vec::new(),
            };
        }
        let frame = draw(&model, now, 81, 40, &PLAIN);
        if let Some(previous) = &previous {
            assert_ne!(
                &frame,
                previous,
                "the frame at {t} s is the one at {} s",
                t - 0.25
            );
        }
        frames.push(format!("--- {t:.2} s ---\n{}", frame.join("\n")));
        previous = Some(frame);
    }
    progress.clear();
    if let Some(folder) = std::env::var_os("RAVANA_PREVIEW_DIR").map(std::path::PathBuf::from) {
        std::fs::write(folder.join("run-timelapse.txt"), frames.join("\n")).unwrap();
    }
}

/// The run's panel at each moment of the warm before play, written out
/// to look at by eye: with `RAVANA_PREVIEW_DIR` set, each is written there
/// as `run-warm-<moment>-<columns>x<rows>.txt` without colour, at the
/// README's 81 by 29 and 81 by 40, a usual 121 by 30, a wider 141 by 40,
/// the widest, a low 81 by 24 and the lowest.
#[test]
fn previews_the_warm_in_the_run_panel() {
    let Some(folder) = std::env::var_os("RAVANA_PREVIEW_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    for (name, moment) in MOMENTS {
        let model = warm_moment(moment);
        for (columns, rows) in [
            (81, ROWS),
            (81, 40),
            (121, 30),
            (141, 40),
            (WIDEST + 1, 50),
            (81, 24),
            (81, LOWEST),
        ] {
            let drawn = draw(&model, at(30.0), columns, rows, &PLAIN).join("\n");
            let file = format!("run-warm-{name}-{columns}x{rows}.txt");
            std::fs::write(folder.join(file), drawn).unwrap();
        }
    }
}

/// The warm before play draws in the run's panel: while the shaders are
/// translated a busy row of the feed says so and the pipelines come next;
/// while the pipelines are built their row counts them and the same feed
/// row says so, as the mockup has it, and nothing mentions L before the
/// game starts. Warmed turns that row done where it stands, and a look
/// after it changes nothing; a warm that failed keeps its reason.
#[test]
fn warm_feeds_the_panel() {
    let mut model = Model::new(header(), Some(PANEL_VIEW));
    model.happened(Step::Prepared(at(0.3)), at(0.3));
    model.sample(
        Sample {
            total_ram: gib(31.6),
            free_ram: gib(14.3),
            commit_limit: gib(67.6),
            commit_free: gib(27.8),
            ..Sample::default()
        },
        at(0.5),
    );
    let translating = [
        glance("shaders", Mark::Busy, 12_000, 26_503, Some(400.0)),
        glance("book", Mark::Waiting, 0, 0, None),
        glance("pipelines", Mark::Waiting, 0, 0, None),
    ];
    model.warming(&translating, at(1.0));
    let early = draw(&model, at(30.0), 81, 40, &PLAIN);
    let has = |lines: &[String], start: &str, end: &str| {
        lines
            .iter()
            .any(|line| line.starts_with(start) && line.trim_end_matches([' ', '│']).ends_with(end))
    };
    assert!(
        has(
            &early,
            "│ ● 00:01  translating shaders ahead of play ",
            " 12,000 of 26,503"
        ),
        "{early:#?}"
    );
    assert!(
        has(&early, "│ · pipelines   ─", "─ built ahead of play next"),
        "{early:#?}"
    );
    let building = [
        glance("shaders", Mark::Done, 26_503, 26_503, None),
        glance("book", Mark::Done, 411_670_118, 411_670_118, None),
        glance("pipelines", Mark::Busy, 1_186, 2_526, Some(5.8)),
    ];
    model.warming(&building, at(1.5));
    assert_eq!(
        draw(&model, at(258.0), 81, ROWS, &PLAIN).join("\n"),
        format!("{WARMING}\n{}", bottom(80, &PLAIN).join("\n"))
    );
    model.happened(Step::Warmed(2_526, 2_526), at(259.0));
    model.warming(&building, at(259.5));
    let row = model.feed.rows().next_back().unwrap();
    assert_eq!(
        (row.mark, row.at, row.text.as_str(), row.detail.as_str()),
        (
            Mark::Done,
            at(1.0),
            "pipelines built ahead of play",
            "2,526 of 2,526"
        )
    );
    let done = draw(&model, at(260.0), 81, ROWS, &PLAIN);
    assert!(
        has(
            &done,
            "│ √ pipelines   ━━━━━━━━━━━━━━━━━━━━━━ 2,526 built",
            "2,526 built · none waiting"
        ),
        "{done:#?}"
    );
    assert!(done[24].starts_with("│ 4:20 elapsed  "), "{done:#?}");
    let mut failed = Model::new(header(), None);
    failed.warming(&translating, at(1.0));
    failed.happened(
        Step::WarmFailed(String::from(
            "the game's image did not answer as a pipeline builder",
        )),
        at(2.0),
    );
    let row = failed.feed.rows().next_back().unwrap();
    assert_eq!(
        (row.mark, row.text.as_str()),
        (
            Mark::Warning,
            "pipelines were not built ahead: the game's image did not answer as a pipeline \
             builder · they are built as the game asks"
        )
    );
}

/// In the log view a run of the same warning is drawn once, then a quiet
/// row under it says how many more times it came, once a second passes
/// without it or another line comes; a line with another field is not the
/// same line, and the rows are set in under the message.
#[test]
fn repeats_fold() {
    let mut model = Model::new(header(), Some(LOG_VIEW));
    let warning = |ms: u64, size: &str| {
        event(
            ms,
            Level::WARN,
            "d3d12",
            "no block of texture memory",
            &[("size", size)],
        )
    };
    for index in 0..12 {
        model.event(&warning(1_000 + index, "4096"), at(1.0));
    }
    let first = model.take_above(100, at(1.5)).lines;
    assert_eq!(first.len(), 1, "{first:#?}");
    assert!(
        matches!(&first[0], Above::Logged(line) if line.message == "no block of texture memory")
    );
    assert_eq!(model.take_above(100, at(2.1)).lines, [Above::Again(11)]);
    assert_eq!(
        above(&Above::Again(11), 81, &PLAIN),
        [format!("{}the same line 11 more times", " ".repeat(30))]
    );
    for (ms, size) in [(3_000, "4096"), (3_010, "8192"), (3_020, "8192")] {
        model.event(&warning(ms, size), at(3.0));
    }
    model.event(
        &event(3_030, Level::ERROR, "storage", "a read failed", &[]),
        at(3.0),
    );
    let next = model.take_above(100, at(3.0)).lines;
    assert_eq!(next.len(), 4, "{next:#?}");
    assert!(matches!(&next[0], Above::Logged(line) if line.fields[0].1 == "4096"));
    assert!(matches!(&next[1], Above::Logged(line) if line.fields[0].1 == "8192"));
    assert_eq!(next[2], Above::Again(1));
    assert!(matches!(&next[3], Above::Logged(line) if line.level == Level::ERROR));
}

/// L switches between the views only while the game runs and Ravana reads
/// the console's keys: the panel view, the default, shows the whole panel
/// alone, and the log view the game's lines over the panel cut to its
/// title, frames and footer. Before the game starts and once the run ended
/// L changes nothing and the whole panel shows without a word of it, and
/// without the key nothing mentions L.
#[test]
fn the_key_switches_the_view() {
    let mut model = readme_sample();
    let wide = draw(&model, at(24.0), 105, ROWS, &PLAIN);
    assert_eq!(wide.len(), 28);
    assert!(
        wide[24].starts_with("│ 0:24 elapsed · L shows the log ")
            && wide[24].ends_with(" Ctrl+C here closes the game and saves │"),
        "{}",
        wide[24]
    );
    model.event(
        &event(24_010, Level::WARN, "storage", "a slow read", &[]),
        at(24.0),
    );
    model.switch();
    assert_eq!(model.lines, Some(LOG_VIEW));
    let compact = draw(&model, at(24.0), 81, 40, &PLAIN);
    assert_eq!(compact.len(), 3, "{compact:#?}");
    assert_eq!(
        compact[0].trim_end(),
        "RAVANA 0.9.0-beta1 · start screen · 0:24"
    );
    assert!(compact[1].starts_with("frames 30.0 fps"), "{compact:#?}");
    assert!(
        compact[2].starts_with("0:24 elapsed · 1 warning · the log · L shows the panel"),
        "{compact:#?}"
    );
    model.switch();
    assert_eq!(model.lines, Some(PANEL_VIEW));
    let whole = draw(&model, at(24.0), 81, ROWS, &PLAIN);
    assert_eq!(whole.len(), 28, "{whole:#?}");
    assert!(
        whole[24].starts_with("│ 0:24 elapsed · 1 warning · L shows the log "),
        "{}",
        whole[24]
    );
    let unkeyed = Lines {
        key: false,
        ..LOG_VIEW
    };
    model.lines = Some(unkeyed);
    model.switch();
    assert_eq!(model.lines, Some(unkeyed));
    let lines = draw(&model, at(24.0), 81, 40, &PLAIN);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(lines.iter().all(|line| !line.contains("L shows")));
    let mut waiting = Model::new(header(), Some(PANEL_VIEW));
    waiting.switch();
    assert_eq!(waiting.lines, Some(PANEL_VIEW));
    assert_eq!(waiting.take_above(10, at(1.0)), Taken::default());
    let mut ended = closed();
    ended.switch();
    assert_eq!(ended.lines, Some(PANEL_VIEW));
    ended.lines = Some(LOG_VIEW);
    let summary = draw(&ended, at(41.0), 81, ROWS, &PLAIN);
    assert_eq!(summary.len(), 28);
    assert!(summary.iter().all(|line| !line.contains("L shows")));
}

/// Each of the game's lines as the tests name it: its message, its text as
/// it came, or how many more times the line before it came.
fn named(entry: &Above) -> String {
    match entry {
        Above::Logged(line) => line.message.clone(),
        Above::Raw(text) => text.clone(),
        Above::Again(count) => format!("{count} more"),
    }
}

/// Logs a line of every level after the README's sample, line 0 to line 3,
/// debug first.
fn four_levels(model: &mut Model) {
    let levels = [Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR];
    for (index, level) in (0_u64..).zip(levels) {
        model.event(
            &event(
                24_000 + index,
                level,
                "storage",
                &format!("line {index}"),
                &[],
            ),
            at(24.0),
        );
    }
}

/// L switches to the log view, which starts from the game's newest lines,
/// every level of them kept while the panel showed alone, oldest first,
/// then takes each new line as it comes. Its first frame clears the
/// console's visible screen and draws from its top the newest lines alone
/// that fit over the panel cut to its compact form, each whole, with no
/// count of a line left out at their top.
#[test]
fn the_log_view_starts_from_the_recent_lines() {
    let mut model = readme_sample();
    four_levels(&mut model);
    assert_eq!(model.take_above(100, at(24.0)), Taken::default());
    model.switch();
    let taken = model.take_above(100, at(24.5));
    assert!(taken.fresh);
    let mut recent: Vec<String> = start_events()
        .iter()
        .map(|event| event.message.clone())
        .collect();
    recent.extend((0..4).map(|index| format!("line {index}")));
    assert_eq!(taken.lines.iter().map(named).collect::<Vec<_>>(), recent);
    model.event(
        &event(25_000, Level::INFO, "storage", "line 4", &[]),
        at(25.0),
    );
    let next = model.take_above(100, at(25.0));
    assert!(!next.fresh);
    assert_eq!(next.lines.iter().map(named).collect::<Vec<_>>(), ["line 4"]);
    model.switch();
    model.switch();
    let newest = model.take_above(2, at(25.5));
    assert!(newest.fresh);
    assert_eq!(
        newest.lines.iter().map(named).collect::<Vec<_>>(),
        ["line 3", "line 4"]
    );
    let mut painted = readme_sample();
    four_levels(&mut painted);
    let mut drawn = Drawn::default();
    assert!(paint(&mut painted, &mut drawn, at(24.0)).is_some());
    painted.switch();
    let text = paint(&mut painted, &mut drawn, at(24.5)).unwrap();
    assert!(text.starts_with(WIPE), "{text:?}");
    let lines = shown(&text);
    let (log, panel) = lines.split_at(lines.len() - 3);
    assert_eq!(panel, draw(&painted, at(24.5), 81, 40, &PLAIN));
    assert_eq!(log, above_lines(&taken.lines, 81, None, &PLAIN));
    let fit = above_lines(&taken.lines, 81, Some(4), &PLAIN);
    assert_eq!(fit.len(), 4, "{fit:#?}");
    for (row, index) in fit.iter().zip(0..) {
        assert!(row.ends_with(&format!("line {index}")), "{row}");
    }
    let raw = |text: &str| Above::Raw(String::from(text));
    let folded = [raw("first"), Above::Again(3), raw("second")];
    assert_eq!(
        above_lines(&folded, 81, Some(2), &PLAIN),
        above(&raw("second"), 81, &PLAIN)
    );
    assert_eq!(above_lines(&folded, 81, Some(3), &PLAIN).len(), 3);
}

/// L again leaves the log view: its first frame clears the console's
/// visible screen and draws the whole panel alone from its top, no line of
/// the log above it, and the frames after it print none of the game's
/// lines, a warning only counted.
#[test]
fn switching_back_draws_the_panel_alone() {
    let mut model = readme_sample();
    let mut drawn = Drawn::default();
    assert!(paint(&mut model, &mut drawn, at(24.0)).is_some());
    model.switch();
    assert!(
        paint(&mut model, &mut drawn, at(24.2))
            .unwrap()
            .starts_with(WIPE)
    );
    model.event(
        &event(24_300, Level::WARN, "storage", "a slow read", &[]),
        at(24.3),
    );
    let more = paint(&mut model, &mut drawn, at(24.4)).unwrap();
    assert!(!more.contains(WIPE));
    let more = shown(&more);
    assert_eq!(more.len(), 4, "{more:#?}");
    assert!(more[0].ends_with("a slow read"), "{more:#?}");
    model.switch();
    let back = paint(&mut model, &mut drawn, at(24.6)).unwrap();
    assert!(back.starts_with(WIPE), "{back:?}");
    let panel = draw(&model, at(24.6), 81, 40, &PLAIN);
    assert_eq!(panel.len(), 39, "{panel:#?}");
    assert_eq!(shown(&back), panel);
    assert!(
        panel[35].starts_with("│ 0:24 elapsed · 1 warning · L shows the log "),
        "{}",
        panel[35]
    );
    model.event(
        &event(24_700, Level::WARN, "storage", "a slower read", &[]),
        at(24.7),
    );
    let after = paint(&mut model, &mut drawn, at(24.8)).unwrap();
    assert!(!after.contains(WIPE) && !after.contains("a slower read"));
    assert_eq!(shown(&after), draw(&model, at(24.8), 81, 40, &PLAIN));
}

/// The footer's left names the view and its key, whole at every width the
/// panel takes and in both palettes: L shows the log under the whole
/// panel, the log · L shows the panel in the log view's compact form. The
/// hint stays on the right where it fits after them; a short room leaves
/// out the hint first, then the counts, the lines only in the log first
/// and the errors last. Nothing is cut, and the footer fills its room.
#[test]
fn the_footer_names_the_view_at_every_width() {
    let hint = "Ctrl+C here closes the game and saves";
    let mut calm = readme_sample();
    let mut crowded = readme_sample();
    crowded.warnings = 12_345;
    crowded.errors = 1_234;
    crowded.dropped = 123_456;
    for log in [false, true] {
        for model in [&mut calm, &mut crowded] {
            model.lines = Some(Lines { log, ..PANEL_VIEW });
        }
        let (words, hinted, warned, dropped) = if log {
            ("the log · L shows the panel", 80, 75, 107)
        } else {
            ("L shows the log", 72, 67, 99)
        };
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                let footer = |model: &Model| {
                    let lines = draw(model, at(24.0), width + 1, 40, palette);
                    let line = if log {
                        &lines[2]
                    } else {
                        &lines[lines.len() - 4]
                    };
                    assert_eq!(visible_width(line), width, "{width}: {line}");
                    visible(line)
                };
                let few = footer(&calm);
                assert!(
                    few.contains(&format!("0:24 elapsed · {words}")),
                    "{width}: {few}"
                );
                assert_eq!(few.contains(hint), width >= hinted, "{width}: {few}");
                let many = footer(&crowded);
                assert!(
                    many.contains(words) && many.contains(" · 1,234 errors · "),
                    "{width}: {many}"
                );
                assert!(!many.contains('…'), "{width}: {many}");
                assert_eq!(
                    many.contains("12,345 warnings"),
                    width >= warned,
                    "{width}: {many}"
                );
                assert_eq!(
                    many.contains("123,456 lines only in the log"),
                    width >= dropped,
                    "{width}: {many}"
                );
            }
        }
    }
}

/// `--verbose` starts in the log view, and without it the panel view
/// shows. Before the game starts there is no log yet, so the whole panel
/// shows and nothing mentions L; once it started every line comes above
/// the panel cut to its title, frames and footer, at any size, and L
/// switches to the panel alone.
#[test]
fn verbose_starts_in_the_log_view() {
    let verbose = Options {
        warm: true,
        verbose: true,
        alone: false,
    };
    assert_eq!(verbose.lines(true), LOG_VIEW);
    let quiet = Options {
        verbose: false,
        ..verbose
    };
    assert_eq!(quiet.lines(true), PANEL_VIEW);
    let mut model = Model::new(header(), Some(verbose.lines(true)));
    model.happened(Step::Prepared(at(0.3)), at(0.3));
    let before = draw(&model, at(0.5), 81, ROWS, &PLAIN);
    assert_eq!(before.len(), 28, "{before:#?}");
    assert!(before.iter().all(|line| !line.contains("L shows")));
    model.happened(Step::Started, at(0.6));
    model.event(&event(10, Level::INFO, "storage", "a line", &[]), at(0.7));
    let taken = model.take_above(10, at(0.7));
    assert!(!taken.fresh);
    assert_eq!(
        taken.lines.iter().map(named).collect::<Vec<_>>(),
        ["a line"]
    );
    let lines = draw(&model, at(1.0), 81, 40, &PLAIN);
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(
        lines[2].starts_with("0:01 elapsed · the log · L shows the panel"),
        "{lines:#?}"
    );
    for columns in 1..=120 {
        for rows in [1, 2, 3, 40] {
            for line in draw(&model, at(1.0), columns, rows, &COLOURED) {
                assert!(
                    visible_width(&line) < columns.max(2),
                    "{columns}x{rows}: {line}"
                );
            }
        }
    }
    model.switch();
    assert!(model.take_above(10, at(1.1)).fresh);
    let panel = draw(&model, at(1.1), 81, ROWS, &PLAIN);
    assert_eq!(panel.len(), 28, "{panel:#?}");
    assert!(
        panel[24].starts_with("│ 0:01 elapsed · L shows the log "),
        "{}",
        panel[24]
    );
}

/// A run without the panel ends in the panel's own words, with the status
/// in hex after them: a crash the log reports reads as the panel's ending
/// row; a game that closed by itself has no status after its words.
#[test]
fn plain_ending_matches_the_panel() {
    let log = std::env::temp_dir().join(format!("ravana-ending-{}.log", std::process::id()));
    std::fs::write(
        &log,
        "   41.207  ERROR  crash      access violation at game+0x1a2b3c\n  while reading 0x0\n",
    )
    .unwrap();
    let (mark, name, text) =
        super::plain_ending(&log, 0xC000_0005_u32.cast_signed(), Duration::from_secs(41));
    let _ = std::fs::remove_file(&log);
    let mut model = Model::new(header(), None);
    model.happened(Step::Started, at(0.0));
    model.end(
        Ending::Crashed {
            meaning: String::from("the game read memory that was not there"),
            whereabouts: Some(String::from("in its own code")),
        },
        at(41.0),
    );
    let (panel_mark, panel_name, panel_text) = model.ending_text().unwrap();
    assert_eq!((mark, name), (panel_mark, panel_name));
    assert_eq!(text, format!("{panel_text} (0xC0000005)"));
    assert_eq!(
        text,
        "the game read memory that was not there, in its own code · the log has the details \
         (0xC0000005)"
    );
    let empty = std::env::temp_dir().join(format!("ravana-closed-{}.log", std::process::id()));
    std::fs::write(&empty, "").unwrap();
    let ending = super::plain_ending(&empty, 0, Duration::from_secs(40));
    let _ = std::fs::remove_file(&empty);
    assert_eq!(
        ending,
        (
            Mark::Done,
            "closed",
            String::from("the game closed normally after 0:40")
        )
    );
}

/// T8 F6: the warm before play leaves one line in the game's log after
/// what the run starts with, its fields as the warm gave them, or why it
/// could not go on.
#[test]
fn writes_the_warm_in_one_line() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("game.log");
    let ready = crate::warm::Ahead::Ready {
        ready: 4,
        total: 5,
        fields: vec![
            ("ready", String::from("4")),
            ("books", String::from("compute 4/5")),
        ],
    };
    super::write_warm(&log, &ready).unwrap();
    super::write_warm(&log, &crate::warm::Ahead::Failed(String::from("no card"))).unwrap();
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].contains("the warm before play is done  ready=4  books=compute 4/5"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("the warm before play could not go on  reason=no card"),
        "{}",
        lines[1]
    );
}
