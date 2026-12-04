//! `ravana-bench frames`: the measure window of a scene's runs turned into
//! rows of plan 3.4's table. Each run is a folder the harness archived:
//! the game's log, whose lines read `seconds.millis level component
//! message  name=value...`, and the RAM and commit samples. The window
//! counts from the line saying the presses start, the clock the presses
//! keep. The meter writes, about once a second, the frame times since its
//! last line (frames, median, 95th and 99th percentiles, longest, how many
//! over 50 and 100 ms), the card's idle time and the drains per frame and
//! the submitting thread's preparing per frame, and every few seconds the
//! frame rate with the time on the card and copying back. The row takes
//! the median and 10th percentile of the seconds' frame rates (their
//! frames over the time since the line before), the medians of their
//! median, 95th and 99th percentile frame times, the longest frame, the
//! frames over 50 and 100 ms summed, the medians of the per-frame figures,
//! and the peaks of the game's working set, of the system's commit and of
//! the card memory the game held, the card's own and the PC's (none in
//! samples from before the sampler read it); the last row is the median of
//! the runs. The old runtime's heartbeat, which
//! gives the frame rate and times as fields, is read too.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The message of the line written when the presses start.
const OPENED: &str = "pressing at set times";

/// One line of a game log.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Line<'a> {
    /// Seconds since logging started.
    pub(crate) seconds: f64,
    /// The message.
    pub(crate) message: &'a str,
    /// The fields after it, by name.
    pub(crate) fields: Vec<(&'a str, &'a str)>,
}

/// The log line `text`, or none for a line of another shape.
pub(crate) fn line(text: &str) -> Option<Line<'_>> {
    let text = text.trim_start();
    let (time, rest) = text.split_once(' ')?;
    let seconds: f64 = time.parse().ok()?;
    let rest = rest.trim_start();
    let (_level, rest) = rest.split_once(' ')?;
    let rest = rest.trim_start();
    let (_component, rest) = rest.split_once(' ')?;
    let mut parts = rest.trim_start().split("  ");
    let message = parts.next()?.trim();
    let fields = parts
        .filter_map(|field| field.trim().split_once('='))
        .collect();
    Some(Line {
        seconds,
        message,
        fields,
    })
}

/// The number `text` starts with, as `33.3ms` or `30,` give it.
fn leading(text: &str) -> Option<f64> {
    let end = text
        .find(|character: char| !(character.is_ascii_digit() || matches!(character, '.' | '-')))
        .unwrap_or(text.len());
    text.get(..end)?.trim_end_matches('.').parse().ok()
}

/// The number right after `label` in `text`.
fn after(text: &str, label: &str) -> Option<f64> {
    let at = text.find(label)? + label.len();
    leading(text.get(at..)?.trim_start())
}

/// The number right before `label` in `text`.
fn before(text: &str, label: &str) -> Option<f64> {
    let head = text.get(..text.find(label)?)?;
    let word = head
        .rsplit(|character: char| character.is_whitespace() || character == '(')
        .next()?;
    leading(word)
}

/// The field `name` of `line`, as a number.
fn field(line: &Line<'_>, name: &str) -> Option<f64> {
    line.fields
        .iter()
        .find(|(field, _)| *field == name)
        .and_then(|(_, value)| leading(value))
}

/// What a line of the meter says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Meter {
    /// The frame times since the meter's last line.
    Times(Second),
    /// The card's idle time per frame, in milliseconds.
    Idle(f64),
    /// The drains per frame: submissions settled with their flights.
    Drains(f64),
    /// The submitting thread's preparing per frame, in milliseconds: in
    /// all, asking the write watch, and refreshing in the lists' steps.
    Preparing([f64; 3]),
    /// The frame rate line: milliseconds a frame on the card and copying
    /// back.
    Rate([f64; 2]),
}

/// One second of the meter.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Second {
    /// Frames since the line before.
    pub(crate) frames: f64,
    /// Frames a second, where the line says so itself.
    pub(crate) fps: Option<f64>,
    /// The median frame time in milliseconds.
    pub(crate) median: f64,
    /// The 95th percentile, where the line gives one.
    pub(crate) p95: Option<f64>,
    /// The 99th percentile.
    pub(crate) p99: f64,
    /// The longest frame.
    pub(crate) longest: f64,
    /// Frames over 50 ms, where the line counts them.
    pub(crate) over_50: Option<f64>,
    /// Frames over 100 ms.
    pub(crate) over_100: Option<f64>,
}

/// What `line` says of the meter, if it is one of its lines.
pub(crate) fn meter(line: &Line<'_>) -> Option<Meter> {
    let text = line.message;
    if let Some(rest) = text.strip_prefix("frame times:") {
        return Some(Meter::Times(Second {
            frames: before(rest, " frames")?,
            fps: None,
            median: after(rest, "median ")?,
            p95: after(rest, "p95 "),
            p99: after(rest, "p99 ")?,
            longest: after(rest, "longest ")?,
            over_50: before(rest, " over 50 ms"),
            over_100: before(rest, " over 100 ms"),
        }));
    }
    if text == "frames presented" {
        return Some(Meter::Times(Second {
            frames: field(line, "frames")?,
            fps: field(line, "fps"),
            median: field(line, "frame_ms_p50")?,
            p95: field(line, "frame_ms_p95"),
            p99: field(line, "frame_ms_p99")?,
            longest: field(line, "frame_ms_max")?,
            over_50: field(line, "over_50_ms"),
            over_100: field(line, "over_100_ms"),
        }));
    }
    if text == "frame costs" {
        return Some(Meter::Rate([
            field(line, "card_ms")?,
            field(line, "copy_back_ms").unwrap_or(0.0),
        ]));
    }
    if let Some(rest) = text.strip_prefix("the card's clock per frame:") {
        return Some(Meter::Idle(after(rest, "nothing of ours queued ")?));
    }
    if let Some(rest) = text.strip_prefix("submissions sent ahead per frame:") {
        return Some(Meter::Drains(before(rest, " settles")?));
    }
    if let Some(rest) = text.strip_prefix("preparing per frame, the submitting thread:") {
        return Some(Meter::Preparing([
            leading(rest.trim_start())?,
            before(rest, " asking the write watch").unwrap_or(0.0),
            after(rest, "(refreshes ").unwrap_or(0.0),
        ]));
    }
    if text.contains(" ms/frame (") {
        return Some(Meter::Rate([
            before(text, " on the GPU")?,
            before(text, " copying back").unwrap_or(0.0),
        ]));
    }
    None
}

/// When the presses start in `lines`: the seconds of the line saying so.
pub(crate) fn presses_start(lines: &[Line<'_>]) -> Option<f64> {
    lines
        .iter()
        .find(|line| line.message == OPENED)
        .map(|line| line.seconds)
}

/// The meter of `log` between `from` and `to` seconds after the presses
/// start: the seconds of frame times, each with its frame rate, and the
/// other lines.
///
/// # Errors
///
/// Returns an error when the log never says the presses start.
pub(crate) fn window(log: &str, (from, to): (f64, f64)) -> Result<(Vec<Second>, Vec<Meter>)> {
    let lines: Vec<Line<'_>> = log.lines().filter_map(line).collect();
    let opened = presses_start(&lines).context("the log never says the presses start")?;
    let mut seconds = Vec::new();
    let mut others = Vec::new();
    let mut last_times = None;
    for line in &lines {
        let Some(said) = meter(line) else {
            continue;
        };
        let inside = (from..to).contains(&(line.seconds - opened));
        match said {
            Meter::Times(mut second) => {
                if second.fps.is_none() {
                    second.fps = last_times
                        .map(|last: f64| line.seconds - last)
                        .filter(|interval| *interval > 0.0)
                        .map(|interval| second.frames / interval);
                }
                last_times = Some(line.seconds);
                if inside {
                    seconds.push(second);
                }
            }
            other if inside => others.push(other),
            _ => {}
        }
    }
    Ok((seconds, others))
}

/// A run's row of the table.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Row {
    /// The seconds of the window the meter spoke for.
    pub(crate) seconds: usize,
    /// The median of the seconds' frame rates.
    pub(crate) fps: f64,
    /// Their 10th percentile.
    pub(crate) fps_p10: f64,
    /// The median of the seconds' median frame times.
    pub(crate) median: f64,
    /// The median of their 95th percentiles.
    pub(crate) p95: f64,
    /// The median of their 99th percentiles.
    pub(crate) p99: f64,
    /// The longest frame.
    pub(crate) longest: f64,
    /// Frames over 50 ms.
    pub(crate) over_50: f64,
    /// Frames over 100 ms.
    pub(crate) over_100: f64,
    /// Preparing per frame in milliseconds: in all, asking the write
    /// watch, refreshing.
    pub(crate) preparing: [f64; 3],
    /// Milliseconds a frame on the card, and copying back.
    pub(crate) card: [f64; 2],
    /// The card's idle milliseconds per frame.
    pub(crate) idle: f64,
    /// Drains per frame.
    pub(crate) drains: f64,
    /// The game's largest working set, in MiB.
    pub(crate) ram: f64,
    /// The system's largest commit, in MiB.
    pub(crate) commit: f64,
    /// The most of the card's own memory the game held, in MiB.
    pub(crate) card_memory: f64,
    /// The most of the PC's memory the game held for the card, in MiB.
    pub(crate) card_shared: f64,
}

/// The value at `share` percent of `values`, by the rank below; 0 for
/// none.
fn percentile(mut values: Vec<f64>, share: usize) -> f64 {
    values.sort_by(f64::total_cmp);
    match values.len() {
        0 => 0.0,
        count => values
            .get((count - 1) * share / 100)
            .copied()
            .unwrap_or(0.0),
    }
}

/// The row of a window's `seconds` and `others`, and of the samples in
/// `memory`, a CSV of the harness's sampler.
pub(crate) fn row(seconds: &[Second], others: &[Meter], memory: &str) -> Row {
    let of = |pick: fn(&Second) -> Option<f64>| -> Vec<f64> {
        seconds.iter().filter_map(pick).collect()
    };
    let median_of =
        |pick: fn(&Meter) -> Option<f64>| percentile(others.iter().filter_map(pick).collect(), 50);
    let (mut ram, mut commit) = (0.0_f64, 0.0_f64);
    let (mut card_memory, mut card_shared) = (0.0_f64, 0.0_f64);
    for sample in memory.lines().skip(1) {
        let columns: Vec<f64> = sample
            .split(',')
            .filter_map(|value| value.trim().parse().ok())
            .collect();
        if let (Some(&game), Some(&committed)) = (columns.get(1), columns.get(5)) {
            ram = ram.max(game);
            commit = commit.max(committed);
        }
        if let (Some(&own), Some(&shared)) = (columns.get(8), columns.get(9)) {
            card_memory = card_memory.max(own);
            card_shared = card_shared.max(shared);
        }
    }
    Row {
        seconds: seconds.len(),
        fps: percentile(of(|second| second.fps), 50),
        fps_p10: percentile(of(|second| second.fps), 10),
        median: percentile(of(|second| Some(second.median)), 50),
        p95: percentile(of(|second| second.p95), 50),
        p99: percentile(of(|second| Some(second.p99)), 50),
        longest: of(|second| Some(second.longest))
            .into_iter()
            .fold(0.0, f64::max),
        over_50: of(|second| second.over_50).iter().sum(),
        over_100: of(|second| second.over_100).iter().sum(),
        preparing: [0, 1, 2].map(|part| {
            percentile(
                others
                    .iter()
                    .filter_map(|said| match said {
                        Meter::Preparing(parts) => parts.get(part).copied(),
                        _ => None,
                    })
                    .collect(),
                50,
            )
        }),
        card: [0, 1].map(|part| {
            percentile(
                others
                    .iter()
                    .filter_map(|said| match said {
                        Meter::Rate(parts) => parts.get(part).copied(),
                        _ => None,
                    })
                    .collect(),
                50,
            )
        }),
        idle: median_of(|said| match said {
            Meter::Idle(idle) => Some(*idle),
            _ => None,
        }),
        drains: median_of(|said| match said {
            Meter::Drains(drains) => Some(*drains),
            _ => None,
        }),
        ram,
        commit,
        card_memory,
        card_shared,
    }
}

/// The median of `rows`, figure by figure.
pub(crate) fn median(rows: &[Row]) -> Row {
    let column = |pick: fn(&Row) -> f64| percentile(rows.iter().map(pick).collect(), 50);
    Row {
        seconds: rows.iter().map(|row| row.seconds).min().unwrap_or(0),
        fps: column(|row| row.fps),
        fps_p10: column(|row| row.fps_p10),
        median: column(|row| row.median),
        p95: column(|row| row.p95),
        p99: column(|row| row.p99),
        longest: column(|row| row.longest),
        over_50: column(|row| row.over_50),
        over_100: column(|row| row.over_100),
        preparing: [
            column(|row| row.preparing[0]),
            column(|row| row.preparing[1]),
            column(|row| row.preparing[2]),
        ],
        card: [column(|row| row.card[0]), column(|row| row.card[1])],
        idle: column(|row| row.idle),
        drains: column(|row| row.drains),
        ram: column(|row| row.ram),
        commit: column(|row| row.commit),
        card_memory: column(|row| row.card_memory),
        card_shared: column(|row| row.card_shared),
    }
}

/// `row` as a line of the table, named `name`.
fn shown(name: &str, row: &Row) -> String {
    format!(
        "{name}\n  {} s: fps {:.1} (p10 {:.1}); frame ms median {:.1}, p95 {:.1}, p99 {:.1}, longest {:.1}; over 50 ms {}, over 100 ms {}; preparing {:.1} ms a frame (write watch {:.1}, refreshes {:.1}); card {:.1} ms, copying back {:.1} ms, idle {:.1} ms; drains {:.2} a frame; RAM {:.0} MiB, commit {:.0} MiB; card memory {:.0} MiB, the PC's for the card {:.0} MiB",
        row.seconds,
        row.fps,
        row.fps_p10,
        row.median,
        row.p95,
        row.p99,
        row.longest,
        row.over_50,
        row.over_100,
        row.preparing[0],
        row.preparing[1],
        row.preparing[2],
        row.card[0],
        row.card[1],
        row.idle,
        row.drains,
        row.ram,
        row.commit,
        row.card_memory,
        row.card_shared
    )
}

/// The game log a run folder holds: the newest `game-*.log` by name.
///
/// # Errors
///
/// Returns an error when the folder holds none.
pub(crate) fn game_log(run: &Path) -> Result<PathBuf> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(run)
        .with_context(|| format!("reading {}", run.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            let game = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("game-"));
            let log = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("log"));
            game && log
        })
        .collect();
    logs.sort();
    logs.pop()
        .with_context(|| format!("no game log in {}", run.display()))
}

/// Runs `ravana-bench frames` with the arguments after its name:
/// `--window <from>-<to>` and the run folders.
///
/// # Errors
///
/// Returns an error for arguments it does not take or a run it cannot
/// read.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let usage = "ravana-bench frames --window <from>-<to> <run folder>...";
    let (Some("--window"), Some(span)) = (args.first().map(String::as_str), args.get(1)) else {
        bail!("usage: {usage}");
    };
    let (from, to) = span
        .split_once('-')
        .and_then(|(from, to)| {
            Some((
                from.trim().parse::<f64>().ok()?,
                to.trim().parse::<f64>().ok()?,
            ))
        })
        .with_context(|| format!("the window is <from>-<to> seconds, not {span}"))?;
    let runs = &args[2..];
    if runs.is_empty() {
        bail!("usage: {usage}");
    }
    let mut out = String::new();
    let mut rows = Vec::new();
    for run in runs {
        let folder = Path::new(run);
        let log = std::fs::read_to_string(game_log(folder)?)?;
        let memory = std::fs::read_to_string(folder.join("memory.csv")).unwrap_or_default();
        let (seconds, others) = window(&log, (from, to))?;
        let row = row(&seconds, &others, &memory);
        let _ = writeln!(out, "{}", shown(run, &row));
        rows.push(row);
    }
    let _ = writeln!(out, "{}", shown("median of the runs", &median(&rows)));
    print!("{out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{Meter, line, median, meter, row, window};

    /// A log whose presses start at 2.25 s and whose meter speaks each
    /// second from 3 s to 12 s, 25 frames a second but for one slow second
    /// of 10, with the card idle 7.5 ms a frame and a frame-rate line at 5
    /// and 10 s.
    fn log() -> String {
        let mut text = String::from(
            "    0.120  INFO   core       starting\n    2.250  INFO   input      pressing at set times  presses=4\n",
        );
        for second in 3..=12 {
            let (frames, longest, over) = if second == 7 {
                (10, 250.0, 3)
            } else {
                (25, 41.0, 0)
            };
            let _ = writeln!(
                text,
                "   {second:>2}.500  INFO   frame_times frame times: {frames} frames, median 40.0 ms, p95 41.0, p99 {longest:.1}, longest {longest:.1}; {over} over 50 ms, {over} over 100 ms"
            );
            let _ = writeln!(
                text,
                "   {second:>2}.501  INFO   host       the card's clock per frame: nothing of ours queued 7.5 ms (the card about 80% busy by this count), 0.1 ms of that"
            );
            let _ = writeln!(
                text,
                "   {second:>2}.501  INFO   host       submissions sent ahead per frame: 4.0 in 0.5 settles (1.0 flights each time)"
            );
            let _ = writeln!(
                text,
                "   {second:>2}.502  INFO   host       preparing per frame, the submitting thread: 6.0 ms in its submissions: 1.5 asking the write watch (0.0 of them), 0.0 putting, 2.0 in the lists' steps (refreshes 1.25 in 4 flushes"
            );
            if second % 5 == 0 {
                let _ = writeln!(
                    text,
                    "   {second:>2}.503  INFO   host       25.0 fps, 40.0 ms/frame (6.0 preparing: copies 0.5 ms 1.0 MB, textures 1.0 ms 2.0 MB; 30.0 on the GPU; 0.5 copying back 0.1 MB), 900 draws/frame"
                );
            }
        }
        text
    }

    /// A line splits into its time, message and fields, and each kind of
    /// meter line reads; another shape is none.
    #[test]
    fn reads_the_meter() {
        let read = line("   12.345  INFO   queue      frames presented  frames=30  fps=29.9  frame_ms_p50=33.40  frame_ms_p99=36.00  frame_ms_max=40.25").unwrap();
        assert!((read.seconds - 12.345).abs() < 1e-9);
        assert_eq!(read.message, "frames presented");
        let Some(Meter::Times(second)) = meter(&read) else {
            panic!("a heartbeat is a second of frame times");
        };
        assert_eq!(second.fps, Some(29.9));
        assert!((second.longest - 40.25).abs() < 1e-9);
        assert_eq!(line("no time here"), None);
        let times = line("    9.500  INFO   frame_times frame times: 12 frames, median 81.5 ms, p95 90.0, p99 120.5, longest 120.5; 4 over 50 ms, 1 over 100 ms").unwrap();
        let Some(Meter::Times(second)) = meter(&times) else {
            panic!("frame times read");
        };
        assert_eq!(
            (second.frames, second.p95, second.over_50, second.over_100),
            (12.0, Some(90.0), Some(4.0), Some(1.0))
        );
        let rate = line("   10.000  INFO   host       25.0 fps, 40.0 ms/frame (6.0 preparing: copies 0.5 ms 1.0 MB, textures 1.0 ms 2.0 MB; 30.0 on the GPU; 0.5 copying back 0.1 MB), 900 draws/frame").unwrap();
        assert_eq!(meter(&rate), Some(Meter::Rate([30.0, 0.5])));
    }

    /// The fresh runtime's meter lines read as the spec build's do: the
    /// frames presented with their rate, median, 95th and 99th
    /// percentiles, longest and frames over 50 and 100 ms, and what a
    /// frame cost on the card and copying back.
    #[test]
    fn reads_the_fresh_meter() {
        let times = line("    7.250  INFO   frame_times frames presented  frames=18  fps=17.5  frame_ms_p50=55.5  frame_ms_p95=71.0  frame_ms_p99=88.5  frame_ms_max=88.5  over_50_ms=11  over_100_ms=0").unwrap();
        let Some(Meter::Times(second)) = meter(&times) else {
            panic!("the fresh frames read");
        };
        assert_eq!(
            (
                second.frames,
                second.fps,
                second.p95,
                second.over_50,
                second.over_100
            ),
            (18.0, Some(17.5), Some(71.0), Some(11.0), Some(0.0))
        );
        assert!((second.median - 55.5).abs() < 1e-9 && (second.p99 - 88.5).abs() < 1e-9);
        let costs = line("    7.251  INFO   host       frame costs  ms_per_frame=57.1  preparing_ms=4.5  copies_ms=0.2  copies_mb=0.8  textures_ms=1.5  textures_mb=2.5  card_ms=37.5  copy_back_ms=0.7  copy_back_mb=0.3  draws=2100  dropped=0  dropped_being_made=0  indirect=12").unwrap();
        assert_eq!(meter(&costs), Some(Meter::Rate([37.5, 0.7])));
    }

    /// The window counts from the presses' start; each second's rate is
    /// its frames over the time since the line before; the row takes the
    /// medians, the 10th percentile, the longest, the sums and the peaks,
    /// card memory among them where the samples have it.
    #[test]
    fn makes_a_row_of_a_window() {
        let (seconds, others) = window(&log(), (2.0, 8.0)).unwrap();
        assert_eq!(seconds.len(), 6);
        let earlier = "seconds,game_ws_mib,game_private_mib,launcher_ws_mib,launcher_private_mib,committed_mib,free_commit_mib\n0,100,50,10,5,20000,30000\n";
        assert!(row(&seconds, &others, earlier).card_memory.abs() < 1e-9);
        let memory = "seconds,game_ws_mib,game_private_mib,launcher_ws_mib,launcher_private_mib,committed_mib,free_commit_mib,game_in_front,game_card_mib,game_card_shared_mib\n0,100,50,10,5,20000,30000,1,700,90\n10,9000,8000,10,5,41000,10000,1,6900,350\n20,8000,8000,10,5,39000,12000,0,6100,410\n";
        let made = row(&seconds, &others, memory);
        assert!(
            (made.card_memory - 6900.0).abs() < 1e-9 && (made.card_shared - 410.0).abs() < 1e-9
        );
        assert!((made.fps - 25.0).abs() < 1e-9);
        assert!((made.fps_p10 - 10.0).abs() < 1e-9);
        assert!((made.median - 40.0).abs() < 1e-9 && (made.p95 - 41.0).abs() < 1e-9);
        assert!((made.longest - 250.0).abs() < 1e-9);
        assert!((made.over_50 - 3.0).abs() < 1e-9);
        assert!((made.idle - 7.5).abs() < 1e-9 && (made.drains - 0.5).abs() < 1e-9);
        assert_eq!(made.preparing, [6.0, 1.5, 1.25]);
        assert_eq!(made.card, [30.0, 0.5]);
        assert!((made.ram - 9000.0).abs() < 1e-9 && (made.commit - 41000.0).abs() < 1e-9);
        let slower = super::Row {
            fps: 20.0,
            ..made.clone()
        };
        assert!((median(&[made.clone(), slower, made]).fps - 25.0).abs() < 1e-9);
        assert!(window("    1.000  INFO   frame_times frame times: 3 frames, median 1.0 ms, p95 1.0, p99 1.0, longest 1.0; 0 over 50 ms, 0 over 100 ms", (0.0, 9.0)).is_err());
    }
}
