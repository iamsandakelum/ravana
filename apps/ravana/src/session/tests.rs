//! The run's panel drawn from models of each phase: every line its width,
//! no taller than the console, only glyphs the console's font has, and the
//! README's sample exactly as drawn.

use std::time::Duration;

use ravana_core::panel::{
    COLOURED, Glyphs, LOWEST, NARROWEST, PLAIN, Palette, WIDEST, square_glyph, stray_glyphs,
    visible_width,
};
use ravana_core::relay::{Event, Level, Record, Tick};
use ravana_core::vitals::bucket;

use super::catalogue::{self, KEYS, Meaning};
use super::ending::Ending;
use super::model::{Header, Lines, Mark, Model, Phase, Sample, Step, Window};
use super::render::{View, render};
use crate::run::Renewed;
use crate::words::FIX;

/// Bytes in a gibibyte.
const GIB: f64 = 1_073_741_824.0;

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
            "NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44",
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
fn start_events() -> [Event; 8] {
    [
        event(
            39,
            Level::INFO,
            "ravana_rt",
            "imports bound; running TLS callbacks",
            &[
                ("ravana", "112"),
                ("libraries", "72"),
                ("host", "403"),
                ("stubbed", "0"),
            ],
        ),
        event(
            2_630,
            Level::INFO,
            "d3d12",
            "the PC's graphics device is ready",
            &[("ms", "2630")],
        ),
        event(
            2_707,
            Level::INFO,
            "d3d12",
            "presented through: direct scanout",
            &[
                ("display", "NE160QDM-NZC"),
                ("width", "2560"),
                ("height", "1600"),
                ("refresh_hz", "240"),
            ],
        ),
        event(
            2_712,
            Level::INFO,
            "window",
            "the game's window is titled",
            &[
                ("mode", "2560x1600 @ 240 Hz"),
                ("display", "ASUS ROG Strix G16 display"),
            ],
        ),
        event(
            2_986,
            Level::INFO,
            "d3d12",
            "the game set its frame interval",
            &[("interval_ms", "33.333"), ("period", "3")],
        ),
        event(
            5_100,
            Level::INFO,
            "d3d12",
            "the game presented its first frame",
            &[("planes", "1")],
        ),
        event(
            6_800,
            Level::INFO,
            "runtime",
            "the game signed in its user, offline",
            &[("options", "1")],
        ),
        event(
            6_900,
            Level::INFO,
            "saves",
            "game saves opened",
            &[("root", "S:")],
        ),
    ]
}

/// A model at the start screen, 24 seconds in: the README's sample.
fn readme_sample() -> Model {
    let mut model = Model::new(header(), None);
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
            "storage",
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
        (
            39_000,
            "system",
            "the game is suspended so it can save before it ends",
        ),
        (39_500, "saves", "the game saved"),
        (40_100, "system", "the game ended"),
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
        lines_above: false,
    })
}

/// Every line of the panel is exactly as wide as the panel, coloured or
/// not, at any width it is drawn at.
#[test]
fn lines_align() {
    for (name, model, now) in states() {
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                let lines = draw(&model, now, width + 1, 40, palette);
                assert_eq!(lines.len(), 26, "{name} at {width}");
                for line in &lines {
                    assert_eq!(visible_width(line), width, "{name} at {width}: {line}");
                }
            }
        }
    }
}

/// The panel is never taller than the console leaves room for, shrinking
/// its feed, then its header, then its status rows; below that the compact
/// view takes its place.
#[test]
fn fits_height() {
    let model = readme_sample();
    let now = at(24.0);
    let heights: Vec<usize> = (LOWEST..=30)
        .map(|rows| draw(&model, now, 81, rows, &PLAIN).len())
        .collect();
    for (rows, height) in (LOWEST..=30).zip(&heights) {
        assert!(*height < rows, "{height} rows on a console {rows} high");
    }
    assert_eq!(draw(&model, now, 81, 27, &PLAIN).len(), 26);
    assert_eq!(draw(&model, now, 81, 26, &PLAIN).len(), 21);
    assert_eq!(draw(&model, now, 81, 21, &PLAIN).len(), 19);
    assert_eq!(draw(&model, now, 81, 19, &PLAIN).len(), 17);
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
    for (name, model, now) in [states().swap_remove(2), states().swap_remove(5)] {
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
            Meaning::DeviceLost | Meaning::NoFrames | Meaning::BootstrapFailed => Level::ERROR,
            _ => Level::INFO,
        };
        let ms = u64::try_from(index).unwrap() * 100;
        model.event(
            &event(
                ms,
                level,
                target,
                &message,
                &[("stubbed", "12"), ("ms", "2630")],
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
/// 80 columns wide and without colour.
#[test]
fn readme_shows_the_panel() {
    let block = draw(&readme_sample(), at(24.0), 81, 40, &PLAIN).join("\n");
    let readme = include_str!("../../../../README.md").replace("\r\n", "\n");
    assert!(
        readme.contains(&block),
        "README.md should show the run's panel as drawn:\n{block}"
    );
}

/// The frame a run stopped before the game started leaves on a console of
/// Ravana's own, 80 columns wide and without colour.
const STOPPED: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · stopped                                         Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44                 │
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
╰─ Released under GPL-3.0 license ────────────────── Made with ♥ in Sri Lanka ─╯";

/// A run stopped before the game started keeps its last frame: the phase
/// stopped, the ending alone in the status block and whole at every width,
/// the feed not padded, the log row saying there is none, the key that
/// closes the window on a console of Ravana's own and no hint on another,
/// every line exactly as wide as the frame; it draws at any size.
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
    assert_eq!(draw(&model, at(0.0), 81, 40, &PLAIN).join("\n"), STOPPED);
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
        lines[lines.len() - 2],
        format!("│ {:<76} │", "0:00 elapsed")
    );
    let compact: Vec<String> = draw(&model, at(0.0), 60, 40, &PLAIN)
        .iter()
        .map(|line| line.trim_end().to_owned())
        .collect();
    assert_eq!(compact.len(), 3, "{compact:#?}");
    assert_eq!(compact[0], "RAVANA 1.0.0 · stopped · 0:00");
    assert!(compact[1].starts_with("× no game found: "), "{compact:#?}");
    assert_eq!(compact[2], "log none: the game did not start");
}

/// News of the cache renewed for this build's translator is a row of the
/// feed under the program prepared, never a line printed under the panel:
/// cleared is news, not cleared a warning, and nothing to clear no row.
#[test]
fn cache_notice_is_a_feed_row() {
    let mut model = Model::new(header(), None);
    model.happened(Step::Prepared(at(0.3)), at(0.3));
    model.happened(Step::Renewed(Renewed::Cleared), at(0.3));
    let row = model.feed.rows().next_back().unwrap();
    assert_eq!(
        (row.mark, row.text.as_str()),
        (Mark::Info, "shaders are translated again for this build")
    );
    let lines = draw(&model, at(1.0), 81, 40, &PLAIN);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("│ » 00:00  shaders are translated again for this build ")),
        "{lines:#?}"
    );
    let rows = model.feed.rows().len();
    model.happened(Step::Renewed(Renewed::Nothing), at(0.4));
    assert_eq!(model.feed.rows().len(), rows);
    model.happened(
        Step::Renewed(Renewed::Failed(String::from(
            "Access is denied. (os error 5)",
        ))),
        at(0.4),
    );
    let row = model.feed.rows().next_back().unwrap();
    assert_eq!(row.mark, Mark::Warning);
    assert_eq!(
        row.text,
        "the old shader cache was not cleared: Access is denied. (os error 5)"
    );
}

/// The phase only moves forward.
#[test]
fn phases_move_forward() {
    let mut model = readme_sample();
    assert_eq!(model.phase, Phase::StartScreen);
    model.event(
        &event(
            30_000,
            Level::INFO,
            "d3d12",
            "the game presented its first frame",
            &[],
        ),
        at(31.0),
    );
    assert_eq!(model.phase, Phase::StartScreen);
    model.event(
        &event(31_000, Level::INFO, "storage", "BCPack tables loaded", &[]),
        at(32.0),
    );
    assert_eq!(model.phase, Phase::Story);
    model.end(Ending::Closed, at(40.0));
    assert_eq!(model.phase, Phase::Closed);
    model.event(
        &event(41_000, Level::INFO, "storage", "BCPack tables loaded", &[]),
        at(42.0),
    );
    assert_eq!(model.phase, Phase::Closed);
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
            &event(1_000 * second, Level::INFO, "saves", "the game saved", &[]),
            at(2.0),
        );
    }
    let saved = model.feed.rows().next_back().unwrap();
    assert_eq!(saved.text, "the game saved");
    assert_eq!(saved.detail, "3 times");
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
    let hidden = "the window can't be seen: frames keep the game's pace without the display";
    model.apply(
        Record::Event(event(23_500, Level::INFO, "d3d12", hidden, &[])),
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
            "d3d12",
            "the window is visible again",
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
        text.starts_with("the game saved and closed normally after "),
        "{text}"
    );
    let crashed = crashed();
    let (mark, name, text) = crashed.ending_text().unwrap();
    assert_eq!((mark, name), (Mark::Failed, "crashed"));
    assert_eq!(
        text,
        "the game read memory that was not there, in its own code after the graphics device \
         was lost · the log has the details"
    );
    assert_eq!(crashed.phase, Phase::Crashed);
    assert_eq!(catalogue::area("cpu"), "processor");
}

/// Above the panel, warnings and errors show as they come, and every line
/// does with `--verbose`.
#[test]
fn shows_warnings_and_errors_above_the_panel() {
    let problems_only = Lines {
        colour: false,
        every: false,
    };
    let mut problems = Model::new(header(), Some(problems_only));
    let mut every = Model::new(
        header(),
        Some(Lines {
            every: true,
            ..problems_only
        }),
    );
    for model in [&mut problems, &mut every] {
        for (ms, level) in [(10, Level::INFO), (20, Level::WARN), (30, Level::ERROR)] {
            model.event(&event(ms, level, "storage", "a line", &[]), at(1.0));
        }
    }
    let shown = problems.take_raw(10);
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(|line| !line.contains("INFO")));
    assert_eq!(every.take_raw(10).len(), 3);
}
