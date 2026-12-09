//! The run's panel drawn from its model: a header, the status rows, the
//! feed and a footer in a frame as wide and as tall as the console allows,
//! the feed taking the rows the rest leaves, or a few plain lines on a
//! console too small for it or under the log view's lines; and those
//! lines, drawn by the kit to the console's width.

use std::time::Duration;

use ravana_core::logging;
use ravana_core::panel::{self, BRAND, LOWEST, NAME, Palette, Piece, Tone, continued, status_row};
use ravana_core::progress;
use ravana_core::sheet::Row as SheetRow;

use super::FRAME;
use super::ending::Ending;
use super::frames::{Pace, real};
use super::model::{
    Above, Gauge, Mark, Model, Phase, Row, Sound, Strain, Warm, Window, card_strain, commit_strain,
    memory_strain,
};

/// Rows of the feed at the least when there is room; it takes every row
/// the rest of the panel leaves.
const FEED: usize = 8;

/// Rows of the feed at the least when room is short.
const FEED_SHORT: usize = 3;

/// The rows of the panel besides its header, status and feed rows and the
/// lines that end it.
const FRAME_ROWS: usize = 7;

/// Status rows when there is room.
const STATUS: usize = 7;

/// Status rows at the least.
const STATUS_SHORT: usize = 5;

/// Bytes a second read from disk above which the game streams hard, as when
/// it loads.
const HARD_STREAMING: f64 = 200e6;

/// An hour, from which the feed's times show hours.
const HOUR: Duration = Duration::from_secs(3600);

/// The log row of a run stopped before the game started, which wrote no
/// log.
const NO_LOG: &str = "none: the game did not start";

/// How the run's panel is drawn.
#[derive(Debug)]
pub(crate) struct View<'a> {
    /// What it shows.
    pub(crate) model: &'a Model,
    /// The run's time now.
    pub(crate) now: Duration,
    /// The console's columns.
    pub(crate) columns: usize,
    /// The console's rows.
    pub(crate) rows: usize,
    /// Its colours.
    pub(crate) palette: &'a Palette,
}

/// The panel's lines: the framed panel, a row lower than the console, its
/// feed taking every row the rest leaves, though a run stopped before the
/// game started keeps its own height; the compact view on a console too
/// narrow for a frame or lower than [`LOWEST`] rows; or, while the game
/// runs in the log view, its title, frames and footer alone, so that the
/// log has the console's height. Before the game starts, and once the run
/// ended, the whole panel shows. While the warm before play runs, the
/// status rows grow to hold its rows; a console too low for them leaves
/// out the lowest ranked.
pub(crate) fn render(view: &View<'_>) -> Vec<String> {
    if view.model.log_lines().is_some_and(|lines| lines.log) {
        return log_view(view);
    }
    let Some(width) = panel::frame_width(view.columns).filter(|_| view.rows >= LOWEST) else {
        return compact(view);
    };
    let inner = width - 4;
    let room = view.rows - 1;
    let palette = view.palette;
    let mut ending = panel::bottom(width, palette);
    let mut feed_rows = feed(view, inner, FEED);
    let mut header_rows = 3;
    let extra = warm_extra(view.model, inner, palette);
    let mut status_rows = status(view, inner, STATUS + extra);
    let height = |ending: &[String], header: usize, status: &[String], feed: &[String]| {
        FRAME_ROWS + ending.len() + header + status.len() + feed.len()
    };
    if height(&ending, header_rows, &status_rows, &feed_rows) > room {
        ending = vec![panel::base(width, palette)];
    }
    if height(&ending, header_rows, &status_rows, &feed_rows) > room {
        feed_rows = feed(view, inner, FEED_SHORT);
    }
    if height(&ending, header_rows, &status_rows, &feed_rows) > room {
        header_rows = 1;
    }
    if height(&ending, header_rows, &status_rows, &feed_rows) > room {
        status_rows = status(view, inner, STATUS_SHORT + extra);
    }
    if height(&ending, header_rows, &status_rows, &feed_rows) > room {
        let left = room.saturating_sub(height(&ending, header_rows, &[], &feed_rows));
        status_rows = status(view, inner, left);
    }
    let used = height(&ending, header_rows, &status_rows, &feed_rows);
    if used < room {
        feed_rows = feed(view, inner, feed_rows.len() + room - used);
    }
    let mut lines = vec![panel::top(width, palette)];
    lines.push(panel::edge(&title(view, inner), palette));
    lines.push(panel::rule(width, palette));
    for row in header(view, inner).into_iter().skip(3 - header_rows) {
        lines.push(panel::edge(&row, palette));
    }
    lines.push(panel::rule(width, palette));
    for row in status_rows {
        lines.push(panel::edge(&row, palette));
    }
    lines.push(panel::rule(width, palette));
    for row in feed_rows {
        lines.push(panel::edge(&row, palette));
    }
    lines.push(panel::rule(width, palette));
    lines.push(panel::edge(&footer(view, inner), palette));
    lines.extend(ending);
    lines
}

/// A piece of text in a tone.
fn piece(tone: Tone, text: impl Into<String>) -> Piece {
    (tone, text.into())
}

/// The title row: Ravana, its version and the phase; the game's build and
/// the console on the right.
fn title(view: &View<'_>, inner: usize) -> String {
    let model = view.model;
    let phase_tone = match model.phase {
        Phase::Crashed | Phase::Stopped => Tone::Failed,
        _ => Tone::Plain,
    };
    let context = [model.header.build.as_str(), model.header.console.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    panel::title_row(
        &[piece(phase_tone, model.phase.name())],
        &context,
        inner,
        view.palette,
    )
}

/// The header's rows: the graphics card, the display and the log, or that
/// there is none when the run stopped before the game started.
fn header(view: &View<'_>, inner: usize) -> [String; 3] {
    let model = view.model;
    let value = |known: Option<&String>, unknown: &str| match known {
        Some(text) => piece(Tone::Plain, text.as_str()),
        None => piece(Tone::Quiet, unknown),
    };
    let log = if model.stopped_early() {
        piece(Tone::Quiet, NO_LOG)
    } else {
        piece(
            Tone::Plain,
            panel::clip_middle(&model.header.log, inner - panel::LABEL),
        )
    };
    let mut display = vec![value(
        model.header.display.as_ref(),
        "known once the game opens its window",
    )];
    if !model.header.output.is_empty() {
        display.push(piece(Tone::Quiet, " · "));
        display.push(piece(Tone::Plain, model.header.output.as_str()));
    }
    [
        (
            "graphics",
            vec![value(
                model.header.graphics.as_ref(),
                "looked up as Ravana starts",
            )],
        ),
        ("display", display),
        ("log", vec![log]),
    ]
    .map(|(label, value)| panel::label_row(label, &value, inner, view.palette))
}

/// Whether the status rows show the warm before play: while it runs,
/// before the game starts, unless the run has stopped.
fn warm_shown(model: &Model) -> bool {
    model.started.is_none() && model.warming_now() && !model.stopped_early()
}

/// The rows the warm before play adds to the status rows while it runs,
/// `inner` columns wide: each of its stages past the one pipelines row it
/// replaces, and each row its lines take.
fn warm_extra(model: &Model, inner: usize, palette: &Palette) -> usize {
    if !warm_shown(model) {
        return 0;
    }
    let stages = model.warm_rows.len().saturating_sub(1) + usize::from(model.warm_doing.is_some());
    let lines: usize = model
        .warm_lines
        .iter()
        .map(|line| progress::live(line, inner, palette).len())
        .sum();
    stages + lines
}

/// The warm before play's status rows while it runs, each with its rank.
/// First come its stages as its own panel draws them, or the pipelines row
/// while no stage is known. Its lines follow, as its own panel draws them.
/// A low console leaves out the lowest ranked first: stages done or
/// waiting for their turn, then its notes and a stage waiting with a part
/// ready, then a stage under way or in trouble. The workers graph goes
/// last. None while the warm does not show.
fn warm_ranked(view: &View<'_>, inner: usize, cells: usize) -> Option<Vec<(u8, String)>> {
    let model = view.model;
    if !warm_shown(model) {
        return None;
    }
    let palette = view.palette;
    let mut ranked: Vec<(u8, String)> = if model.warm_rows.is_empty() {
        vec![(3, pipelines_row(model, inner, cells, palette))]
    } else {
        let tick = usize::try_from(view.now.as_millis() / FRAME.as_millis()).unwrap_or(0);
        model
            .warm_rows
            .iter()
            .map(|row| {
                let rank = match row.mark {
                    Mark::Busy | Mark::Warning | Mark::Failed => 4,
                    Mark::Waiting if row.filled.is_some_and(|filled| filled > 0.0) => 3,
                    Mark::Waiting | Mark::Done | Mark::Info => 2,
                };
                (rank, row.draw(inner, tick, palette))
            })
            .collect()
    };
    if let Some(doing) = &model.warm_doing {
        let tick = usize::try_from(view.now.as_millis() / FRAME.as_millis()).unwrap_or(0);
        let taken = view.now.saturating_sub(doing.since);
        let row = progress::activity_row(doing.label, &doing.what, taken, inner, tick, palette);
        ranked.push((5, row));
    }
    for line in &model.warm_lines {
        let rank = if matches!(line, SheetRow::Workers { .. }) {
            5
        } else {
            3
        };
        ranked.extend(
            progress::live(line, inner, palette)
                .into_iter()
                .map(|drawn| (rank, drawn)),
        );
    }
    Some(ranked)
}

/// The status rows, `rows` of them at most: the frames, the memory gauges,
/// the pipelines, streaming and where frames go, or how the run ended; the
/// ending alone when the run stopped before the game started. While the
/// warm before play runs, its rows replace the pipelines row.
fn status(view: &View<'_>, inner: usize, rows: usize) -> Vec<String> {
    let model = view.model;
    let palette = view.palette;
    let cells = panel::graphic_cells(inner);
    let mut ranked: Vec<(u8, String)> = if model.stopped_early() {
        Vec::new()
    } else {
        let mut ranked = vec![
            (9, frames_row(view, inner, cells)),
            (8, memory_row(view, inner, cells)),
            (7, card_row(view, inner, cells)),
            (6, commit_row(view, inner, cells)),
        ];
        match warm_ranked(view, inner, cells) {
            Some(warm) => ranked.extend(warm),
            None => ranked.push((3, pipelines_row(model, inner, cells, palette))),
        }
        ranked.push((1, streaming_row(model, inner, palette)));
        ranked
    };
    match model.ending_text() {
        Some((mark, name, text)) => {
            let lines = panel::wrap(&text, inner - NAME);
            for (index, line) in lines.iter().enumerate() {
                let line = [piece(Tone::Plain, line.as_str())];
                if index == 0 {
                    ranked.push((10, status_row(mark, name, None, &line, inner, palette)));
                } else {
                    let rank = match index {
                        1 => 5,
                        2 => 4,
                        _ => 0,
                    };
                    ranked.push((rank, continued(&line, inner, palette)));
                }
            }
        }
        None => ranked.push((2, output_row(model, inner, palette))),
    }
    while ranked.len() > rows {
        let lowest = ranked
            .iter()
            .enumerate()
            .min_by_key(|(index, (rank, _))| (*rank, usize::MAX - index))
            .map(|(index, _)| index);
        if let Some(index) = lowest {
            ranked.remove(index);
        }
    }
    ranked.into_iter().map(|(_, row)| row).collect()
}

/// A trace of `paces`, one cell each.
fn trace(paces: &[Pace], palette: &Palette) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let mut tone = None;
    for pace in paces {
        if tone.is_some_and(|tone| tone != pace.tone()) {
            out.push_str(&palette.paint(tone.unwrap_or(Tone::Quiet), &run));
            run.clear();
        }
        tone = Some(pace.tone());
        run.push(pace.glyph());
    }
    if let Some(tone) = tone {
        out.push_str(&palette.paint(tone, &run));
    }
    out
}

/// The frames row: the last seconds' pace and rates, or the run's.
fn frames_row(view: &View<'_>, inner: usize, cells: usize) -> String {
    let model = view.model;
    let frames = &model.frames;
    let palette = view.palette;
    let one = |value: f64| format!("{value:.1}");
    if model.ending.is_some() {
        let graphic = trace(&frames.run_trace(cells), palette);
        let (Some(average), Some(low)) = (frames.average(), frames.run_low()) else {
            return status_row(
                Mark::Waiting,
                "frames",
                Some(&graphic),
                &[piece(Tone::Quiet, "no frame was shown")],
                inner,
                palette,
            );
        };
        let target = frames.target_rate();
        let mark = if average >= target * 0.95 && low * 1.2 >= target {
            Mark::Done
        } else {
            Mark::Warning
        };
        let text = [
            piece(Tone::Plain, format!("{} fps", one(average))),
            piece(
                Tone::Quiet,
                format!(" over {} · ", panel::clock(frames.shown_for(), false)),
            ),
            piece(Tone::Plain, format!("1% low {}", one(low))),
        ];
        return status_row(mark, "frames", Some(&graphic), &text, inner, palette);
    }
    let graphic = trace(&frames.trace(cells, view.now), palette);
    if let Some(quiet) = model.quiet(view.now) {
        return status_row(
            Mark::Warning,
            "frames",
            Some(&graphic),
            &[piece(Tone::Warning, quiet)],
            inner,
            palette,
        );
    }
    if frames.hidden() && model.phase < Phase::Closing {
        return status_row(
            Mark::Info,
            "frames",
            Some(&graphic),
            &[piece(Tone::Quiet, "the window can't be seen: none shown")],
            inner,
            palette,
        );
    }
    let (Some(rate), Some(low), Some(time)) = (frames.rate(), frames.low(), frames.frame_time())
    else {
        let waiting = if model.phase >= Phase::Closing {
            "frames have stopped"
        } else {
            "waiting for the first frame"
        };
        return status_row(
            Mark::Waiting,
            "frames",
            Some(&graphic),
            &[piece(Tone::Quiet, waiting)],
            inner,
            palette,
        );
    };
    let mark = if model.phase >= Phase::Closing {
        Mark::Info
    } else if frames.on_time() {
        Mark::Done
    } else {
        Mark::Warning
    };
    let text = [
        piece(Tone::Plain, format!("{} fps", one(rate))),
        piece(Tone::Quiet, " · "),
        piece(Tone::Plain, format!("1% low {}", one(low))),
        piece(Tone::Quiet, " · "),
        piece(Tone::Plain, format!("frame {} ms", one(time))),
    ];
    status_row(mark, "frames", Some(&graphic), &text, inner, palette)
}

/// A gauge's row: its bar filled to its use, or its peak once the run
/// ended, its mark and tone from `strain`, and `text`.
fn gauge_row(
    view: &View<'_>,
    name: &str,
    gauge: &Gauge,
    strain: Strain,
    text: &[Piece],
    (inner, cells): (usize, usize),
) -> String {
    let ended = view.model.ending.is_some();
    let bar = panel::bar(gauge.fraction(ended), cells, strain.tone(), view.palette);
    status_row(strain.mark(), name, Some(&bar), text, inner, view.palette)
}

/// A row with nothing known yet: its waiting mark, an empty bar, and
/// `why`.
fn unknown_row(view: &View<'_>, name: &str, why: &str, (inner, cells): (usize, usize)) -> String {
    let bar = panel::bar(0.0, cells, Tone::Quiet, view.palette);
    status_row(
        Mark::Waiting,
        name,
        Some(&bar),
        &[piece(Tone::Quiet, why)],
        inner,
        view.palette,
    )
}

/// The memory row: the game's working set against the PC's memory, and
/// the memory free.
fn memory_row(view: &View<'_>, inner: usize, cells: usize) -> String {
    let model = view.model;
    let memory = &model.memory;
    if memory.limit == 0 || model.started.is_none() {
        return unknown_row(view, "memory", "read once the game starts", (inner, cells));
    }
    let gib = panel::gib;
    let text = if model.ending.is_some() {
        vec![
            piece(Tone::Quiet, "game peak "),
            piece(
                Tone::Plain,
                format!("{} of {} GiB", gib(memory.peak), gib(memory.limit)),
            ),
        ]
    } else {
        vec![
            piece(Tone::Quiet, "game "),
            piece(
                Tone::Plain,
                format!("{} of {} GiB", gib(memory.used), gib(memory.limit)),
            ),
            piece(Tone::Quiet, " · "),
            piece(Tone::Plain, format!("{} GiB free", gib(model.free_ram))),
        ]
    };
    gauge_row(
        view,
        "memory",
        memory,
        memory_strain(memory),
        &text,
        (inner, cells),
    )
}

/// The card row: its memory in use against its budget.
fn card_row(view: &View<'_>, inner: usize, cells: usize) -> String {
    let Some(card) = view.model.card else {
        return unknown_row(
            view,
            "card",
            "known once the graphics device is ready",
            (inner, cells),
        );
    };
    let gib = panel::gib;
    let text = if view.model.ending.is_some() {
        vec![
            piece(Tone::Quiet, "peak "),
            piece(
                Tone::Plain,
                format!("{} of {} GiB", gib(card.peak), gib(card.limit)),
            ),
            piece(Tone::Quiet, " budget"),
        ]
    } else {
        vec![
            piece(
                Tone::Plain,
                format!("{} of {} GiB", gib(card.used), gib(card.limit)),
            ),
            piece(Tone::Quiet, " budget"),
        ]
    };
    gauge_row(
        view,
        "card",
        &card,
        card_strain(&card),
        &text,
        (inner, cells),
    )
}

/// The commit row: the PC's commit in use against its limit, and what is
/// left.
fn commit_row(view: &View<'_>, inner: usize, cells: usize) -> String {
    let commit = &view.model.commit;
    if commit.limit == 0 {
        return unknown_row(view, "commit", "read once a second", (inner, cells));
    }
    let gib = panel::gib;
    let text = if view.model.ending.is_some() {
        vec![
            piece(Tone::Quiet, "peak "),
            piece(
                Tone::Plain,
                format!("{} of {} GiB", gib(commit.peak), gib(commit.limit)),
            ),
        ]
    } else {
        vec![
            piece(
                Tone::Plain,
                format!("{} of {} GiB", gib(commit.used), gib(commit.limit)),
            ),
            piece(Tone::Quiet, " · "),
            piece(
                Tone::Plain,
                format!("{} GiB left", gib(commit.limit.saturating_sub(commit.used))),
            ),
        ]
    };
    gauge_row(
        view,
        "commit",
        commit,
        commit_strain(commit),
        &text,
        (inner, cells),
    )
}

/// The pipelines row: those built against those asked for; before the
/// game starts, those the warm before play builds.
fn pipelines_row(model: &Model, inner: usize, cells: usize, palette: &Palette) -> String {
    let (built, queued) = model.pipelines;
    let grouped = panel::grouped;
    if model.started.is_none()
        && let Some(row) = warming_row(model.warm, inner, cells, palette)
    {
        return row;
    }
    if built + queued == 0 {
        let bar = panel::bar(0.0, cells, Tone::Quiet, palette);
        return status_row(
            Mark::Waiting,
            "pipelines",
            Some(&bar),
            &[piece(Tone::Quiet, "none asked for yet")],
            inner,
            palette,
        );
    }
    let fraction = real(built) / real(built + queued);
    let (mark, tone, waiting) = if queued > 0 {
        (
            Mark::Busy,
            Tone::Accent,
            format!("{} waiting", grouped(queued)),
        )
    } else {
        (Mark::Done, Tone::Done, String::from("none waiting"))
    };
    let bar = panel::bar(fraction, cells, tone, palette);
    let text = [
        piece(Tone::Plain, format!("{} built", grouped(built))),
        piece(Tone::Quiet, " · "),
        piece(Tone::Plain, waiting),
    ];
    status_row(mark, "pipelines", Some(&bar), &text, inner, palette)
}

/// The pipelines row of the warm before play: next, after the shaders and
/// the pack; being built, with those waiting and the rate; or built. None
/// while nothing is known of the warm, or it is over with none to show.
fn warming_row(warm: Warm, inner: usize, cells: usize, palette: &Palette) -> Option<String> {
    let grouped = panel::grouped;
    let (mark, fraction, text) = match warm {
        Warm::Unknown | Warm::Over => return None,
        Warm::Next => (
            Mark::Waiting,
            0.0,
            vec![piece(Tone::Quiet, "built ahead of play next")],
        ),
        Warm::Building { done, total, rate } => {
            let mut text = vec![
                piece(Tone::Plain, format!("{} built", grouped(done))),
                piece(Tone::Quiet, " · "),
                piece(
                    Tone::Plain,
                    format!("{} waiting", grouped(total.saturating_sub(done))),
                ),
            ];
            if let Some(rate) = rate {
                text.push(piece(Tone::Quiet, " · "));
                text.push(piece(Tone::Plain, format!("{}/s", grouped(whole(rate)))));
            }
            (Mark::Busy, share(done, total), text)
        }
        Warm::Ready { ready, total } => {
            let text = if ready >= total {
                vec![
                    piece(Tone::Plain, format!("{} built", grouped(ready))),
                    piece(Tone::Quiet, " · "),
                    piece(Tone::Plain, "none waiting"),
                ]
            } else {
                vec![
                    piece(
                        Tone::Plain,
                        format!("{} of {}", grouped(ready), grouped(total)),
                    ),
                    piece(Tone::Quiet, " built"),
                ]
            };
            (Mark::Done, share(ready, total), text)
        }
    };
    let bar = panel::bar(fraction, cells, mark.tone(), palette);
    Some(status_row(
        mark,
        "pipelines",
        Some(&bar),
        &text,
        inner,
        palette,
    ))
}

/// `part` over `whole`, nothing when the whole is.
fn share(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        real(part) / real(whole)
    }
}

/// `rate` to the nearest whole, at least nothing.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a rate a second, positive and shown rounded"
)]
fn whole(rate: f64) -> u64 {
    rate.max(0.0).round() as u64
}

/// The streaming row: what the game reads from disk and sends to the
/// card, a second or in all.
fn streaming_row(model: &Model, inner: usize, palette: &Palette) -> String {
    if model.started.is_none() {
        return status_row(
            Mark::Waiting,
            "streaming",
            None,
            &[piece(Tone::Quiet, "nothing read yet")],
            inner,
            palette,
        );
    }
    let text = if model.ending.is_some() {
        vec![
            piece(Tone::Plain, format!("{} GiB", panel::gib(model.read.total))),
            piece(Tone::Quiet, " read from disk · "),
            piece(
                Tone::Plain,
                format!("{} GiB", panel::gib(model.uploaded.total)),
            ),
            piece(Tone::Quiet, " sent to the card"),
        ]
    } else {
        vec![
            piece(
                Tone::Plain,
                panel::megabytes_a_second(model.read.per_second),
            ),
            piece(Tone::Quiet, " from disk · "),
            piece(
                Tone::Plain,
                panel::megabytes_a_second(model.uploaded.per_second),
            ),
            piece(Tone::Quiet, " to the card"),
        ]
    };
    let mark = if model.ending.is_none() && model.read.per_second > HARD_STREAMING {
        Mark::Busy
    } else {
        Mark::Done
    };
    status_row(mark, "streaming", None, &text, inner, palette)
}

/// The output row: where frames go, and where sound goes.
fn output_row(model: &Model, inner: usize, palette: &Palette) -> String {
    let (mut mark, route) = match model.direct {
        None => (Mark::Waiting, piece(Tone::Quiet, "frames known once shown")),
        Some(true) => (Mark::Done, piece(Tone::Plain, "straight to the display")),
        Some(false) => (Mark::Info, piece(Tone::Plain, "through Windows")),
    };
    let mut text = vec![route];
    match &model.sound {
        Some(Sound::Device(device)) => {
            text.push(piece(Tone::Quiet, " · sound on "));
            text.push(piece(Tone::Plain, device.as_str()));
        }
        Some(Sound::Missing) => {
            mark = Mark::Warning;
            text.push(piece(Tone::Quiet, " · "));
            text.push(piece(Tone::Warning, "no sound device"));
        }
        None => {}
    }
    status_row(mark, "output", None, &text, inner, palette)
}

/// The feed's last `rows` rows, padded with empty ones unless the run
/// stopped before the game started, when its frame is kept as it is.
fn feed(view: &View<'_>, inner: usize, rows: usize) -> Vec<String> {
    let model = view.model;
    let shown: Vec<&Row> = model
        .feed
        .rows()
        .rev()
        .take(rows)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let long = view.now >= HOUR;
    let live = shown.iter().rposition(|row| row.mark == Mark::Busy);
    let mut lines: Vec<String> = shown
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let taken = view.now.saturating_sub(row.since);
            let text = if live == Some(index) && taken >= Duration::from_millis(100) {
                format!("{} · {}", row.text, step_clock(taken))
            } else {
                row.text.clone()
            };
            panel::timed_row(
                row.mark,
                &panel::feed_clock(row.at, long),
                &text,
                &row.detail,
                inner,
                view.palette,
            )
        })
        .collect();
    while lines.len() < rows && !model.stopped_early() {
        lines.push(" ".repeat(inner));
    }
    lines
}

/// How long the step under way has taken, `taken`, to a tenth of a second
/// so that it moves at every redraw: 4.2 s, then 1:05.3. Shown from a
/// tenth of a second up.
fn step_clock(taken: Duration) -> String {
    let tenths = taken.as_millis() / 100;
    let seconds = tenths / 10;
    if seconds < 60 {
        format!("{seconds}.{} s", tenths % 10)
    } else {
        format!("{}:{:02}.{}", seconds / 60, seconds % 60, tenths % 10)
    }
}

/// The footer, `width` columns wide: its left and its hint on the right,
/// the hint left out whole when the two do not fit, as the kit does. A
/// left wider than the footer leaves out its counts whole, the lines only
/// in the log first, then the warnings and then the errors, so that the
/// view and its key show whole.
fn footer(view: &View<'_>, width: usize) -> String {
    let Footer {
        time,
        mut counts,
        key,
        hint,
    } = footer_parts(view);
    let fixed = panel::pieces_width(&key) + time.1.chars().count();
    let wide = |counts: &[(u8, Piece)]| {
        fixed
            + counts
                .iter()
                .map(|(_, (_, text))| text.chars().count())
                .sum::<usize>()
    };
    while wide(&counts) > width
        && let Some(least) = counts
            .iter()
            .enumerate()
            .min_by_key(|(_, (rank, _))| *rank)
            .map(|(index, _)| index)
    {
        counts.remove(least);
    }
    let mut left = vec![time];
    left.extend(counts.into_iter().map(|(_, piece)| piece));
    left.extend(key);
    panel::spread(&left, &[piece(Tone::Quiet, hint)], width, view.palette)
}

/// The footer's parts, its left in order.
#[derive(Debug)]
struct Footer {
    /// The time elapsed or played.
    time: Piece,
    /// The counts after it, each ranked by how long it stays when room is
    /// short: the warnings, the errors and the lines only in the log.
    counts: Vec<(u8, Piece)>,
    /// While the game runs and L switches the view: L shows the log, or in
    /// the log view, the log · L shows the panel.
    key: Vec<Piece>,
    /// The hint on the right.
    hint: &'static str,
}

/// The footer's parts. The hint says how to close the game, how to stop
/// the warm before play, where every line is, or, for a run stopped on a
/// console of Ravana's own, that a key closes the window.
fn footer_parts(view: &View<'_>) -> Footer {
    let model = view.model;
    let time = match (&model.ending, model.started) {
        (Some((_, ended)), Some(started)) => piece(
            Tone::Plain,
            format!(
                "{} played",
                panel::clock(ended.saturating_sub(started), false)
            ),
        ),
        _ => piece(
            Tone::Plain,
            format!("{} elapsed", panel::clock(view.now, false)),
        ),
    };
    let counted =
        |count: u64, one: &str, many: &str| format!(" · {}", panel::counted(count, one, many));
    let mut counts = Vec::new();
    if model.warnings > 0 {
        counts.push((
            2,
            piece(
                Tone::Warning,
                counted(model.warnings, "warning", "warnings"),
            ),
        ));
    }
    if model.errors > 0 {
        counts.push((
            3,
            piece(Tone::Failed, counted(model.errors, "error", "errors")),
        ));
    }
    let unshown = model.dropped + model.above_dropped;
    if unshown > 0 {
        counts.push((
            1,
            piece(
                Tone::Quiet,
                counted(unshown, "line only in the log", "lines only in the log"),
            ),
        ));
    }
    let key = match model.log_lines().filter(|lines| lines.key) {
        Some(lines) if lines.log => vec![
            piece(Tone::Quiet, " · the log · "),
            piece(Tone::Bold, "L"),
            piece(Tone::Quiet, " shows the panel"),
        ],
        Some(_) => vec![
            piece(Tone::Quiet, " · "),
            piece(Tone::Bold, "L"),
            piece(Tone::Quiet, " shows the log"),
        ],
        None => Vec::new(),
    };
    let running = model.started.is_some() && model.phase < Phase::Closing;
    let hint = match &model.ending {
        Some((Ending::Stopped(_), _)) if model.window == Window::Own => crate::stopped::KEY,
        Some(_) if !model.stopped_early() => "every line is in the log",
        None if running => "Ctrl+C here closes the game and saves",
        None if model.warming_now() => "Ctrl+C here stops; the next start goes on",
        _ => "",
    };
    Footer {
        time,
        counts,
        key,
        hint,
    }
}

/// The panel in the log view: its title, its frames and its footer on
/// three plain lines, no line reaching the console's last column, so that
/// the log has the console's height.
fn log_view(view: &View<'_>) -> Vec<String> {
    let width = view.columns.saturating_sub(1).max(1);
    let mut lines = vec![
        compact_title(view, width),
        compact_frames(view.model, width, view.palette),
        footer(view, width),
    ];
    lines.truncate(view.rows.saturating_sub(1).max(1));
    lines
}

/// The compact title, `width` columns wide: Ravana and its version, the
/// phase and the time.
fn compact_title(view: &View<'_>, width: usize) -> String {
    panel::fit(
        &[
            piece(Tone::Title, BRAND),
            piece(
                Tone::Plain,
                format!(
                    " · {} · {}",
                    view.model.phase.name(),
                    panel::clock(view.now, false)
                ),
            ),
        ],
        width,
        view.palette,
    )
}

/// The compact frames line, `width` columns wide: the frame rate and the
/// 1% low, now or over the run, and the card's memory.
fn compact_frames(model: &Model, width: usize, palette: &Palette) -> String {
    let frames = &model.frames;
    let rates = match (frames.rate(), frames.low()) {
        (Some(rate), Some(low)) if model.ending.is_none() => {
            format!("frames {rate:.1} fps · 1% low {low:.1}")
        }
        _ => match (frames.average(), frames.run_low()) {
            (Some(average), Some(low)) => {
                format!("frames {average:.1} fps · 1% low {low:.1}")
            }
            _ => String::from("frames none yet"),
        },
    };
    let card = model.card.map_or_else(String::new, |card| {
        format!(
            " · card {} of {} GiB",
            panel::gib(card.used),
            panel::gib(card.limit)
        )
    });
    panel::fit(
        &[piece(Tone::Plain, format!("{rates}{card}"))],
        width,
        palette,
    )
}

/// The lines `entry` takes above the panel on a console `columns` wide, as
/// the kit draws a log's lines.
pub(crate) fn above(entry: &Above, columns: usize, palette: &Palette) -> Vec<String> {
    match entry {
        Above::Logged(line) => logging::rows(line, columns, palette),
        Above::Raw(text) => logging::raw_rows(text, columns, palette),
        Above::Again(count) => logging::again(*count, columns, palette),
    }
}

/// The lines `entries` take above the panel on a console `columns` wide;
/// given `room`, those of the newest entries alone that fit in that many
/// rows, each entry whole, and no count of a line left out at their top.
pub(crate) fn above_lines(
    entries: &[Above],
    columns: usize,
    room: Option<usize>,
    palette: &Palette,
) -> Vec<String> {
    let Some(room) = room else {
        return entries
            .iter()
            .flat_map(|entry| above(entry, columns, palette))
            .collect();
    };
    let mut kept: Vec<(&Above, Vec<String>)> = Vec::new();
    let mut used = 0;
    for entry in entries.iter().rev() {
        let lines = above(entry, columns, palette);
        used += lines.len();
        if used > room {
            break;
        }
        kept.push((entry, lines));
    }
    if kept
        .last()
        .is_some_and(|(entry, _)| matches!(entry, Above::Again(_)))
    {
        kept.pop();
    }
    kept.into_iter()
        .rev()
        .flat_map(|(_, lines)| lines)
        .collect()
}

/// The compact view: a few plain lines for a console too small for the
/// panel; without the frames for a run stopped before the game started.
fn compact(view: &View<'_>) -> Vec<String> {
    let model = view.model;
    let width = view.columns.saturating_sub(1).max(1);
    let palette = view.palette;
    let mut lines = vec![compact_title(view, width)];
    if !model.stopped_early() {
        lines.push(compact_frames(model, width, palette));
    }
    let news = match model.ending_text() {
        Some((mark, _, text)) => Some((mark, text)),
        None => model.feed.rows().next_back().map(|row| {
            (
                row.mark,
                format!("{}  {}", panel::clock(row.at, true), row.text),
            )
        }),
    };
    if let Some((mark, text)) = news {
        lines.push(panel::fit(
            &[
                piece(mark.tone(), mark.glyph().to_string()),
                piece(Tone::Plain, format!(" {text}")),
            ],
            width,
            palette,
        ));
    }
    let log = if model.stopped_early() {
        piece(Tone::Quiet, NO_LOG)
    } else {
        piece(
            Tone::Plain,
            panel::clip_middle(&model.header.log, width.saturating_sub(4)),
        )
    };
    lines.push(panel::fit(
        &[piece(Tone::Quiet, "log "), log],
        width,
        palette,
    ));
    lines.truncate(view.rows.saturating_sub(1).max(1));
    lines
}
